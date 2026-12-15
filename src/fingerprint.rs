//! Content-aware fingerprint of the workspace, used to answer one question:
//! "did the agent actually change anything since the last command?"
//!
//! The naive version hashes `git status --porcelain`, but that output only
//! contains status *letters*: if `src/main.rs` is already modified, editing it
//! again leaves the status string identical and the guard would wrongly report
//! "no progress" forever. So the fingerprint hashes the *contents* of every
//! file git reports as changed or untracked, and falls back to a bounded
//! directory walk outside a repository.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Never hash more than this many files in one hook invocation.
pub const DEFAULT_MAX_FILES: usize = 400;
/// Give up (and report what we have) after this long.
pub const DEFAULT_BUDGET_MS: u64 = 700;
/// Files larger than this are sampled instead of fully hashed.
const SAMPLE_THRESHOLD: u64 = 1 << 20;
/// Bytes taken from the head and tail of an oversized file.
const SAMPLE_BYTES: usize = 64 * 1024;
/// Hard cap on directories visited by the walk fallback.
const MAX_WALK_ENTRIES: usize = 20_000;

/// Directories that are always generated artifacts, never hand-edited source.
pub const DEFAULT_SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".cache",
    ".next",
    ".nuxt",
    ".parcel-cache",
    ".tox",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".gradle",
    ".terraform",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Derived from `git status` plus file contents.
    Git,
    /// Derived from a bounded directory walk (no repository).
    Walk,
    /// Fingerprinting failed; the guard must not reset its counter on this.
    Unavailable,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Git => "git",
            Source::Walk => "walk",
            Source::Unavailable => "unavailable",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Fingerprint {
    pub hash: String,
    pub source: Source,
    /// Number of files folded into the hash.
    pub files: usize,
    /// True when the file budget or the time budget cut the work short.
    pub truncated: bool,
    pub elapsed_ms: u64,
}

impl Fingerprint {
    fn unavailable(elapsed: Instant) -> Fingerprint {
        Fingerprint {
            hash: String::new(),
            source: Source::Unavailable,
            files: 0,
            truncated: false,
            elapsed_ms: elapsed.elapsed().as_millis() as u64,
        }
    }
}

/// FNV-1a 64. Not cryptographic, and that is fine: this only has to detect
/// "something is different" between two consecutive hook calls.
struct Fnv {
    hash: u64,
}

impl Fnv {
    fn new() -> Self {
        Fnv {
            hash: 0xcbf2_9ce4_8422_2325,
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.hash ^= byte as u64;
            self.hash = self.hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn update_str(&mut self, text: &str) {
        self.update(text.as_bytes());
        self.update(&[0xff]);
    }

    fn finish(&self) -> String {
        format!("{:016x}", self.hash)
    }
}

/// Compute the fingerprint for `root`.
pub fn compute(root: &Path, max_files: usize, budget_ms: u64, skip_dirs: &[String]) -> Fingerprint {
    let start = Instant::now();
    let deadline = start + Duration::from_millis(budget_ms);
    if !root.is_dir() {
        return Fingerprint::unavailable(start);
    }

    let files = git_changed_files(root, skip_dirs, deadline);
    let (files, source, mut truncated) = match files {
        Some(files) => (files, Source::Git, false),
        None => match walk_files(root, skip_dirs, deadline) {
            Some(files) => (files, Source::Walk, false),
            None => return Fingerprint::unavailable(start),
        },
    };

    let mut hasher = Fnv::new();
    hasher.update_str(source.label());
    let mut hashed = 0usize;
    for path in &files {
        if hashed >= max_files || Instant::now() > deadline {
            truncated = true;
            break;
        }
        let rel = relative_label(root, path);
        hasher.update_str(&rel);
        match File::open(path) {
            Ok(file) => {
                let size = file.metadata().map(|m| m.len()).unwrap_or(0);
                if size > SAMPLE_THRESHOLD {
                    hash_sampled(&mut hasher, &file, size);
                    hasher.update_str(&format!("sampled:{}", size));
                } else {
                    let mut buf = Vec::new();
                    if BufReader::new(file).read_to_end(&mut buf).is_ok() {
                        hasher.update(&buf);
                    }
                    hasher.update(format!("len:{}", buf.len()).as_bytes());
                }
            }
            Err(_) => {
                // Deleted between listing and hashing: the path itself is the signal.
                hasher.update(b"<gone>");
            }
        }
        hashed += 1;
    }
    // Fold in the file count so "one more untracked file" is always visible.
    hasher.update_str(&format!("files:{}", files.len()));

    Fingerprint {
        hash: hasher.finish(),
        source,
        files: hashed,
        truncated,
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

fn hash_sampled(hasher: &mut Fnv, file: &File, size: u64) {
    let mut reader = match file.try_clone() {
        Ok(reader) => reader,
        Err(_) => return,
    };
    let head_len = SAMPLE_BYTES.min(size as usize);
    let mut head = vec![0u8; head_len];
    let _ = reader.read_exact(&mut head);
    hasher.update(&head);
    hasher.update_str(&format!("head:{}", head.len()));

    let tail_start = size.saturating_sub(SAMPLE_BYTES as u64);
    if tail_start > 0 && reader.seek(SeekFrom::Start(tail_start)).is_ok() {
        let mut tail = vec![0u8; (size - tail_start) as usize];
        let _ = reader.read_exact(&mut tail);
        hasher.update(&tail);
        hasher.update_str(&format!("tail:{}", tail.len()));
    }
}

/// Run a child process, killing it if it blows the time budget.
fn capture(command: &mut Command, deadline: Instant) -> Option<Vec<u8>> {
    command.stdin(Stdio::null()).stderr(Stdio::null());
    let mut child = command.stdout(Stdio::piped()).spawn().ok()?;
    let stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut stream = match stdout {
            Some(s) => s,
            None => return Vec::new(),
        };
        let mut buf = Vec::new();
        let _ = stream.read_to_end(&mut buf);
        buf
    });

    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = reader.join().unwrap_or_default();
                if status.success() {
                    return Some(output);
                }
                return None;
            }
            Ok(None) => {
                if Instant::now() > deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(_) => return None,
        }
    }
}

/// Absolute path of the repository containing `root`, or `None` outside one.
///
/// `git status --porcelain` prints paths relative to the *repository root*,
/// which is not `root` when the hook happens to run inside a subdirectory, so
/// the toplevel has to be resolved before reported paths can be turned into
/// file names. It also doubles as the "is this a checkout" test: outside a
/// repository `rev-parse` fails and the caller falls back to the walk.
fn git_toplevel(root: &Path, deadline: Instant) -> Option<PathBuf> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--show-toplevel", "--quiet"]);
    let output = capture(&mut command, deadline)?;
    let text = String::from_utf8_lossy(&output).trim().to_string();
    if text.is_empty() {
        return None;
    }
    Some(PathBuf::from(text))
}

/// Paths (absolute) of everything git reports as changed, staged or untracked.
fn git_changed_files(root: &Path, skip_dirs: &[String], deadline: Instant) -> Option<Vec<PathBuf>> {
    let toplevel = git_toplevel(root, deadline)?;
    let mut command = Command::new("git");
    command.arg("-C").arg(root).args([
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
        "--no-renames",
        "--ignore-submodules=all",
    ]);
    let output = capture(&mut command, deadline)?;
    let text = String::from_utf8_lossy(&output);

    // Canonicalise both sides: the agent's working directory and the toplevel
    // can reach the same checkout through different (symlinked) paths, and a
    // deleted file cannot be canonicalised because it is no longer there.
    let root_abs = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let toplevel_abs = std::fs::canonicalize(&toplevel).unwrap_or(toplevel.clone());
    let mut paths = Vec::new();
    for entry in text.split('\0') {
        // Format: two status characters, a space, then the path.
        if entry.len() < 4 {
            continue;
        }
        let path = &entry[3..];
        if path.is_empty() {
            continue;
        }
        let absolute = toplevel_abs.join(path);
        // A checkout can be wider than the directory the agent works in: only
        // changes inside `root` say something about this workspace.
        let relative = match absolute.strip_prefix(&root_abs) {
            Ok(relative) => relative,
            Err(_) => continue,
        };
        // Generated directories are skipped here too, exactly as the walk does:
        // a repository without a `.gitignore` still reports `target/` and
        // `node_modules/` as untracked, and build output is not progress.
        if is_generated(relative, skip_dirs) {
            continue;
        }
        paths.push(absolute);
    }
    paths.sort();
    paths.dedup();
    Some(paths)
}

/// Directory walk used when the workspace is not a git checkout.
fn walk_files(root: &Path, skip_dirs: &[String], deadline: Instant) -> Option<Vec<PathBuf>> {
    if !root.is_dir() {
        return None;
    }
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0usize;

    while let Some(dir) = stack.pop() {
        if Instant::now() > deadline {
            return None; // time ran out: report "unavailable" rather than a partial view
        }
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if skip_dirs.contains(&name) {
                continue;
            }
            let file_type = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            if file_type.is_dir() {
                children.push(path);
            } else if file_type.is_file() {
                out.push(path);
            }
            // symlinks and special files are ignored on purpose
        }
        children.sort();
        visited += children.len() + out.len();
        stack.extend(children);
        if visited > MAX_WALK_ENTRIES {
            break;
        }
    }

    out.sort();
    out.dedup();
    Some(out)
}

/// Path relative to `root`, with forward slashes, for stable hashing.
fn relative_label(root: &Path, path: &Path) -> String {
    let rel = path.strip_prefix(root).unwrap_or(path);
    let mut parts: Vec<String> = Vec::new();
    for component in rel.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::Prefix(prefix) => {
                parts.push(prefix.as_os_str().to_string_lossy().to_string())
            }
            // An absolute path outside the root keeps its leading slash.
            Component::RootDir => parts.push(String::new()),
            Component::CurDir | Component::ParentDir => {}
        }
    }
    let label = parts.join("/");
    if label.is_empty() {
        ".".to_string()
    } else {
        label
    }
}

/// True when any directory inside `relative` is a generated artifact.
fn is_generated(relative: &Path, skip_dirs: &[String]) -> bool {
    relative.components().any(|component| match component {
        Component::Normal(part) => skip_dirs
            .iter()
            .any(|skip| skip == part.to_string_lossy().as_ref()),
        _ => false,
    })
}

/// Current unix time, or 0 when the clock is unusable.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_is_stable_and_order_sensitive() {
        let mut a = Fnv::new();
        a.update_str("src/main.rs");
        let mut b = Fnv::new();
        b.update_str("src/main.rs");
        assert_eq!(a.finish(), b.finish());
        assert_eq!(a.finish().len(), 16);

        let mut c = Fnv::new();
        c.update_str("src/main.rs");
        c.update(b"x");
        assert_ne!(b.finish(), c.finish());
    }

    #[test]
    fn relative_label_normalises() {
        let root = Path::new("/tmp/proj");
        assert_eq!(
            relative_label(root, Path::new("/tmp/proj/src/main.rs")),
            "src/main.rs"
        );
        assert_eq!(relative_label(root, Path::new("/other/x")), "/other/x");
    }

    #[test]
    fn walk_on_missing_directory_is_unavailable() {
        let missing = Path::new("/definitely/not/here/momentum-guard");
        let fp = compute(missing, 10, 200, &[]);
        assert_eq!(fp.source, Source::Unavailable);
    }
}
