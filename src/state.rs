//! Per-project guard state, persisted between hook invocations.
//!
//! Hooks are separate short-lived processes, so "how many read-only commands in
//! a row" has to live on disk. The file is a tiny line-oriented format (no
//! dependency on a serde stack) written atomically via a temporary file plus
//! rename, so a killed hook can never leave a half-written state behind.

use std::fs;
use std::path::{Path, PathBuf};

use crate::fingerprint::now_secs;

/// Maximum number of recent inspection commands kept for the block message.
const MAX_RECENT: usize = 6;

#[derive(Debug, Clone, Default)]
pub struct State {
    /// FreeHand session the counters belong to. A different session resets.
    pub session: String,
    /// Consecutive read-only commands since the last observed change.
    pub streak: u32,
    /// Total read-only commands since the last observed change (not just
    /// consecutive ones), so alternating reads with neutral commands still adds
    /// up to a stall.
    pub inspections_since_change: u32,
    /// Fingerprint of the working tree at the last `post_bash`.
    pub fingerprint: String,
    pub fingerprint_source: String,
    pub updated_at: u64,
    pub recent: Vec<String>,
}

impl State {
    /// Forget the counters but keep the fingerprint, which is still valid.
    pub fn reset_counters(&mut self) {
        self.streak = 0;
        self.inspections_since_change = 0;
        self.recent.clear();
    }

    pub fn record_inspection(&mut self, command: &str) {
        self.streak = self.streak.saturating_add(1);
        self.inspections_since_change = self.inspections_since_change.saturating_add(1);
        self.recent.push(clip(command, 160));
        if self.recent.len() > MAX_RECENT {
            let excess = self.recent.len() - MAX_RECENT;
            self.recent.drain(0..excess);
        }
        self.updated_at = now_secs();
    }

    pub fn record_fingerprint(&mut self, fingerprint: &str, source: &str) {
        self.fingerprint = fingerprint.to_string();
        self.fingerprint_source = source.to_string();
        self.updated_at = now_secs();
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str("version: 1\n");
        out.push_str(&format!("session: {}\n", self.session));
        out.push_str(&format!("streak: {}\n", self.streak));
        out.push_str(&format!(
            "inspections_since_change: {}\n",
            self.inspections_since_change
        ));
        out.push_str(&format!("fingerprint: {}\n", self.fingerprint));
        out.push_str(&format!(
            "fingerprint_source: {}\n",
            self.fingerprint_source
        ));
        out.push_str(&format!("updated_at: {}\n", self.updated_at));
        for entry in &self.recent {
            out.push_str(&format!("recent: {}\n", entry));
        }
        out
    }

    pub fn from_text(text: &str) -> State {
        let mut state = State::default();
        for line in text.lines() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, value) = match line.split_once(':') {
                Some(pair) => pair,
                None => continue,
            };
            let value = value.trim();
            match key.trim() {
                "version" => {}
                "session" => state.session = value.to_string(),
                "streak" => state.streak = value.parse().unwrap_or(0),
                "inspections_since_change" => {
                    state.inspections_since_change = value.parse().unwrap_or(0)
                }
                "fingerprint" => state.fingerprint = value.to_string(),
                "fingerprint_source" => state.fingerprint_source = value.to_string(),
                "updated_at" => state.updated_at = value.parse().unwrap_or(0),
                "recent" => state.recent.push(value.to_string()),
                _ => {}
            }
        }
        state
    }
}

/// Directory holding the state files.
pub fn state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("MOMENTUM_STATE_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(dir) = std::env::var("MOMENTUM_GUARD_STATE_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Ok(base) = std::env::var("XDG_STATE_HOME") {
        if !base.trim().is_empty() {
            return Path::new(&base).join("momentum-guard");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            return Path::new(&home).join(".local/state/momentum-guard");
        }
    }
    PathBuf::from("/tmp").join(format!("momentum-guard-{}", uid()))
}

fn uid() -> String {
    // No libc dependency: reuse the effective uid from /proc when available.
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                line.strip_prefix("Uid:")
                    .and_then(|rest| rest.split_whitespace().next().map(str::to_string))
            })
        })
        .unwrap_or_else(|| "0".to_string())
}

/// State file for one project directory: readable slug plus a hash of the full
/// path, so two checkouts with the same basename never share a counter.
pub fn state_path(root: &Path) -> PathBuf {
    let absolute = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let slug = absolute
        .file_name()
        .map(|name| {
            let text = name.to_string_lossy();
            let cleaned: String = text
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '-'
                    }
                })
                .collect();
            if cleaned.is_empty() {
                "project".to_string()
            } else {
                cleaned
            }
        })
        .unwrap_or_else(|| "project".to_string());
    let digest = {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in absolute.to_string_lossy().as_bytes() {
            hash ^= *byte as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("{:08x}", hash)
    };
    state_dir().join(format!("{}-{}.state", slug, digest))
}

pub fn load(path: &Path) -> State {
    match fs::read_to_string(path) {
        Ok(text) => State::from_text(&text),
        Err(_) => State::default(),
    }
}

/// Write atomically; a failure here is not worth reporting (fail-open).
pub fn save(path: &Path, state: &State) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), now_secs()));
    match fs::write(&tmp, state.to_text()) {
        Ok(()) => {
            if fs::rename(&tmp, path).is_err() {
                let _ = fs::remove_file(&tmp);
            }
        }
        Err(_) => {
            let _ = fs::remove_file(&tmp);
        }
    }
}

fn clip(text: &str, limit: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| {
            if c == '\n' || c == '\r' || c == '\t' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let trimmed = flat.trim();
    if trimmed.chars().count() <= limit {
        return trimmed.to_string();
    }
    let kept: String = trimmed.chars().take(limit.saturating_sub(1)).collect();
    format!("{}…", kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_text() {
        let mut state = State {
            session: "sess-1".into(),
            ..State::default()
        };
        state.record_inspection("cat a.rs");
        state.record_fingerprint("deadbeef", "git");
        let path = std::env::temp_dir().join(format!("mg-state-{}.txt", std::process::id()));
        save(&path, &state);
        let loaded = load(&path);
        let _ = fs::remove_file(&path);
        assert_eq!(loaded.session, "sess-1");
        assert_eq!(loaded.streak, 1);
        assert_eq!(loaded.inspections_since_change, 1);
        assert_eq!(loaded.fingerprint, "deadbeef");
        assert_eq!(loaded.recent, vec!["cat a.rs".to_string()]);
    }

    #[test]
    fn corrupt_state_falls_back_to_defaults() {
        let path = std::env::temp_dir().join(format!("mg-state-bad-{}.txt", std::process::id()));
        fs::write(&path, "not: a: state: file\nstreak: banana\n").unwrap();
        let loaded = load(&path);
        let _ = fs::remove_file(&path);
        assert_eq!(loaded.streak, 0);
        assert!(loaded.recent.is_empty());
    }

    #[test]
    fn missing_state_file_is_defaults() {
        let loaded = load(Path::new("/nonexistent/momentum-guard-state.state"));
        assert_eq!(loaded.streak, 0);
    }

    #[test]
    fn recent_list_is_capped_and_newlines_flattened() {
        let mut state = State::default();
        for i in 0..10 {
            state.record_inspection(&format!("cat file{}\nwith newline", i));
        }
        assert_eq!(state.recent.len(), MAX_RECENT);
        assert!(state.recent.iter().all(|entry| !entry.contains('\n')));
        assert_eq!(state.streak, 10);
    }

    #[test]
    fn state_paths_differ_for_same_basename() {
        let a = state_path(Path::new("/tmp/alpha/repo"));
        let b = state_path(Path::new("/tmp/beta/repo"));
        assert_ne!(a, b);
    }
}
