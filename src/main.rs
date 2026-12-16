//! momentum-guard - FreeHand lifecycle hooks that keep an agent moving.
//!
//! FreeHand gives the model a single `bash` tool and lets the user register
//! lifecycle hooks in `~/.freehand/config.json`. That makes this binary the
//! natural place to enforce one rule: *do not read the workspace in circles*.
//!
//! Wiring (see README.md and `install.sh`):
//!
//! ```text
//! pre_bash  -> momentum-guard pre    blocks read-only commands once the agent
//!                                     has inspected without changing anything
//! post_bash -> momentum-guard post   re-fingerprints the workspace and resets
//!                                     the counter when a file actually changed
//! ```
//!
//! Design rules this crate sticks to:
//!
//! 1. **Fail open.** A hook bug must never wedge the agent: unexpected input,
//!    unreadable state, a missing `git`, or even a panic all result in "allow".
//! 2. **Fail fast.** Every command pays for this hook, so fingerprinting has a
//!    time budget and a file budget, and the guard never touches the network.
//! 3. **Only inspections are blocked.** Tests, builds and edits always pass.

mod classify;
mod fingerprint;
mod payload;
mod policy;
mod state;

use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;

use classify::{Action, Verdict};
use fingerprint::Source;
use policy::Policy;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Stdin payloads are small; refuse anything larger than this.
const MAX_STDIN_BYTES: usize = 4 * 1024 * 1024;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&args)))
        .unwrap_or_else(|_| {
            eprintln!(
                "momentum-guard: internal error while running the hook; allowing the command."
            );
            0
        });
    if code != 0 {
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
    }
    std::process::exit(code);
}

fn run(args: &[String]) -> i32 {
    let policy = Policy::load();
    let requested = args.first().map(|s| s.as_str()).unwrap_or("");

    if requested.is_empty() && !std::io::stdin().is_terminal() {
        return run_pre(&policy);
    }

    match requested {
        "pre" => run_pre(&policy),
        "post" => run_post(&policy),
        "post-turn" | "post_turn" | "postturn" => run_post_turn(&policy),
        "classify" => run_classify(&policy, &args[1..]),
        "fingerprint" => run_fingerprint(&policy, args.get(1).map(|s| s.as_str())),
        "state" => run_state(&policy),
        "reset" => run_reset(&policy),
        "doctor" => run_doctor(&policy),
        "version" | "--version" | "-V" => {
            println!("momentum-guard {}", VERSION);
            0
        }
        "help" | "--help" | "-h" => {
            print_usage();
            0
        }
        other => {
            eprintln!("momentum-guard: unknown mode `{}`", other);
            print_usage();
            0
        }
    }
}

fn print_usage() {
    println!(
        "momentum-guard {} - keep a FreeHand agent editing instead of reading

USAGE
  momentum-guard pre          pre_bash hook: block read-only commands once nothing
                              has changed in the workspace for too long
  momentum-guard post         post_bash hook: fingerprint the workspace, reset the
                              counter when a file changed
  momentum-guard post-turn    post_turn hook: optional counter reset per turn
  momentum-guard classify C.. print the verdict for a command line
  momentum-guard fingerprint [DIR]
                              print the workspace fingerprint
  momentum-guard state        print the stored counters for the current directory
  momentum-guard reset        clear the counters for the current directory
  momentum-guard doctor       print configuration and sanity checks

INPUT
  Hooks read a JSON payload from stdin (`session`, `cwd`, `command`). With no
  arguments and piped stdin the guard assumes `pre`.

EXIT STATUS
  0  allow the command (also used for every internal error: the guard fails open)
  1  block the command; the message on stderr is shown to the model
     (override with MOMENTUM_GUARD_BLOCK_EXIT_CODE / MOMENTUM_GUARD_OUTPUT=stdout)

ENVIRONMENT
  MOMENTUM_THRESHOLD                 consecutive inspections before blocking (default 5)
  MOMENTUM_GUARD_THRESHOLD           same, long form
  MOMENTUM_HARD_CAP                  total inspections since last change (default 15)
  MOMENTUM_STALE_SECS                ignore counters older than this (default 21600)
  MOMENTUM_GUARD_DISABLE=1           turn the guard off
  MOMENTUM_STATE_DIR                 where counters are stored
  MOMENTUM_GUARD_CONFIG              read a JSON config file from this path
  MOMENTUM_MAX_FILES                 file budget for fingerprinting (default 400)
  MOMENTUM_GUARD_BUDGET_MS           time budget for fingerprinting (default 700)
  MOMENTUM_GUARD_SKIP_DIRS           extra directories to skip (comma separated)
  MOMENTUM_GUARD_OUTPUT=stdout       send the block message to stdout instead of stderr
  MOMENTUM_GUARD_RESET_ON_TURN=1     reset the counter at the end of every turn
  MOMENTUM_GUARD_DEBUG=1             log every decision to stderr
",
        VERSION
    );
}

// ---------------------------------------------------------------- pre_bash ---

fn run_pre(policy: &Policy) -> i32 {
    if policy.disable {
        return 0;
    }
    let stdin = read_stdin();
    let json = payload::parse(&stdin).ok();
    let session = find_text(
        json.as_ref(),
        &["session", "session_id", "sessionId", "conversation_id"],
    );
    let cwd = find_text(
        json.as_ref(),
        &["cwd", "workdir", "working_dir", "project_dir", "directory"],
    );
    let command = find_text(
        json.as_ref(),
        &["command", "cmd", "script", "input", "tool_input"],
    );

    let command = match command {
        Some(command) if !command.trim().is_empty() => command,
        _ => {
            debug_log(policy, "no command in payload; allowing");
            return 0;
        }
    };

    let verdict = classify::classify(&command);
    debug_log(
        policy,
        &format!(
            "pre: `{}` -> {}",
            clip(&command, 80),
            verdict.action.label()
        ),
    );

    let root = resolve_root(cwd.as_deref());
    // Fail open when the workspace cannot be inspected at all. Without a
    // fingerprint the guard has no evidence that the agent stopped making
    // progress, and blocking on missing evidence is exactly how a hook wedges
    // the agent it is supposed to keep moving.
    if !root.is_dir() {
        debug_log(
            policy,
            &format!("pre: `{}` is not a directory; allowing", root.display()),
        );
        return 0;
    }
    let path = state::state_path(&root);
    let mut current = state::load(&path);
    refresh_session(&mut current, session.as_deref(), policy.stale_after_secs);

    // Take a baseline the first time the guard sees a project, otherwise the
    // first `post` has nothing to compare against and a genuine first edit
    // would look like "no progress".
    if current.fingerprint.is_empty() {
        let baseline =
            fingerprint::compute(&root, policy.max_files, policy.budget_ms, &policy.skip_dirs);
        if baseline.source != Source::Unavailable {
            current.record_fingerprint(&baseline.hash, baseline.source.label());
            debug_log(
                policy,
                &format!(
                    "pre: baseline fingerprint {} recorded",
                    baseline.source.label()
                ),
            );
        }
    }

    if verdict.action != Action::Inspect {
        if verdict.action == Action::Mutate {
            // A command that can change the world counts as progress, even when
            // it turns out not to touch this workspace (`git push`, `kill`).
            current.reset_counters();
            state::save(&path, &current);
        }
        return 0;
    }

    let limit_hit =
        current.streak >= policy.threshold || current.inspections_since_change >= policy.hard_cap;
    if limit_hit {
        if current.fingerprint.is_empty() {
            // The baseline could not be taken, so "nothing has changed" is an
            // assumption rather than an observation. Allow, and say so.
            debug_log(
                policy,
                "pre: no workspace fingerprint; failing open instead of blocking",
            );
            return 0;
        }
        emit_block(policy, &current, &command, &verdict);
        return policy.block_exit_code;
    }

    current.record_inspection(&command);
    state::save(&path, &current);
    0
}

fn emit_block(policy: &Policy, current: &state::State, command: &str, verdict: &Verdict) {
    let next = current.streak.saturating_add(1);
    let mut out = String::new();
    out.push_str(&format!(
        "MOMENTUM GUARD blocked this command: {} read-only commands in a row with no file changes.\n",
        next
    ));
    out.push_str(&format!(
        "Last inspection was `{}` ({}).\n\n",
        clip(command, 120),
        verdict.reason
    ));

    if !current.recent.is_empty() {
        out.push_str("Recent inspections, none of which changed the workspace:\n");
        for (index, entry) in current.recent.iter().enumerate() {
            out.push_str(&format!("  {}. {}\n", index + 1, entry));
        }
        out.push('\n');
    }

    out.push_str("Make the change now and read again afterwards: edit or create a file, apply a\n\
                  patch, or run the tests to confirm what you already believe. Reading more of the\n\
                  same tree cannot move the task forward.\n\n");
    out.push_str(&format!(
        "Limits: {} consecutive inspections, {} total since the last change \
(MOMENTUM_THRESHOLD / MOMENTUM_HARD_CAP).\n\
Bypass if this is a false positive: MOMENTUM_GUARD_DISABLE=1 momentum-guard reset\n",
        policy.threshold, policy.hard_cap
    ));

    if policy.stdout_output {
        println!("{}", out.trim_end());
    } else {
        eprintln!("{}", out.trim_end());
    }
}

// ---------------------------------------------------------------- post_bash --

fn run_post(policy: &Policy) -> i32 {
    if policy.disable {
        return 0;
    }
    let stdin = read_stdin();
    let json = payload::parse(&stdin).ok();
    let cwd = find_text(
        json.as_ref(),
        &["cwd", "workdir", "working_dir", "project_dir", "directory"],
    );
    let root = resolve_root(cwd.as_deref());

    let fingerprint =
        fingerprint::compute(&root, policy.max_files, policy.budget_ms, &policy.skip_dirs);
    if fingerprint.source == Source::Unavailable {
        debug_log(
            policy,
            "post: workspace fingerprint unavailable; keeping counters",
        );
        return 0;
    }

    let path = state::state_path(&root);
    let mut current = state::load(&path);
    let changed = !current.fingerprint.is_empty() && current.fingerprint != fingerprint.hash;
    if changed {
        current.reset_counters();
    }
    current.record_fingerprint(&fingerprint.hash, fingerprint.source.label());
    state::save(&path, &current);
    debug_log(
        policy,
        &format!(
            "post: {} fingerprint {} ({} files, {} ms){}",
            fingerprint.source.label(),
            &fingerprint.hash[..fingerprint.hash.len().min(12)],
            fingerprint.files,
            fingerprint.elapsed_ms,
            if changed {
                " - workspace changed, counter reset"
            } else {
                ""
            }
        ),
    );
    0
}

// ---------------------------------------------------------------- post_turn --

fn run_post_turn(policy: &Policy) -> i32 {
    if policy.disable {
        return 0;
    }
    let stdin = read_stdin();
    let json = payload::parse(&stdin).ok();
    let cwd = find_text(
        json.as_ref(),
        &["cwd", "workdir", "working_dir", "project_dir", "directory"],
    );
    let root = resolve_root(cwd.as_deref());
    let path = state::state_path(&root);
    let mut current = state::load(&path);
    if policy.reset_on_turn {
        current.reset_counters();
        state::save(&path, &current);
        debug_log(policy, "post-turn: counters reset");
    }
    0
}

// ------------------------------------------------------------- debug modes ---

fn run_classify(policy: &Policy, args: &[String]) -> i32 {
    let command = if args.is_empty() {
        let stdin = read_stdin();
        payload::parse(&stdin)
            .ok()
            .and_then(|json| find_text(Some(&json), &["command", "cmd", "script"]))
            .unwrap_or_default()
    } else {
        args.join(" ")
    };
    let verdict = classify::classify(&command);
    println!(
        "{:<8} {}\n         reason: {}\n         program: {}",
        verdict.action.label(),
        clip(&command, 100),
        verdict.reason,
        if verdict.program.is_empty() {
            "(none)"
        } else {
            &verdict.program
        }
    );
    debug_log(policy, "classify");
    0
}

fn run_fingerprint(policy: &Policy, dir: Option<&str>) -> i32 {
    let root = resolve_root(dir);
    let fingerprint =
        fingerprint::compute(&root, policy.max_files, policy.budget_ms, &policy.skip_dirs);
    println!("root:         {}", root.display());
    println!("source:       {}", fingerprint.source.label());
    println!("hash:         {}", fingerprint.hash);
    println!(
        "files:        {}{}",
        fingerprint.files,
        if fingerprint.truncated {
            " (truncated)"
        } else {
            ""
        }
    );
    println!("elapsed_ms:   {}", fingerprint.elapsed_ms);
    0
}

fn run_state(policy: &Policy) -> i32 {
    let root = resolve_root(None);
    let path = state::state_path(&root);
    let current = state::load(&path);
    println!("state file: {}", path.display());
    print!("{}", current.to_text());
    debug_log(policy, "state");
    0
}

fn run_reset(policy: &Policy) -> i32 {
    let root = resolve_root(None);
    let path = state::state_path(&root);
    let mut current = state::load(&path);
    let fingerprint = current.fingerprint.clone();
    let source = current.fingerprint_source.clone();
    current.reset_counters();
    if !fingerprint.is_empty() {
        current.record_fingerprint(&fingerprint, &source);
    }
    state::save(&path, &current);
    println!("cleared counters for {}", root.display());
    debug_log(policy, "reset: counters cleared");
    0
}

fn run_doctor(policy: &Policy) -> i32 {
    let root = resolve_root(None);
    println!("momentum-guard {}", VERSION);
    println!("threshold:            {}", policy.threshold);
    println!("hard_cap:             {}", policy.hard_cap);
    println!("disabled:             {}", policy.disable);
    println!("block exit code:      {}", policy.block_exit_code);
    println!(
        "block output:         {}",
        if policy.stdout_output {
            "stdout"
        } else {
            "stderr"
        }
    );
    println!("reset on turn:        {}", policy.reset_on_turn);
    println!(
        "config file:          {}",
        match &policy.config_path {
            Some(p) => p.display().to_string(),
            None => "(none)".into(),
        }
    );
    println!("state dir:            {}", state::state_dir().display());
    println!(
        "state file (cwd):     {}",
        state::state_path(&root).display()
    );
    println!("workspace:            {}", root.display());
    let fingerprint =
        fingerprint::compute(&root, policy.max_files, policy.budget_ms, &policy.skip_dirs);
    println!(
        "fingerprint:          {} via {} ({} files, {} ms)",
        if fingerprint.hash.is_empty() {
            "(unavailable)".to_string()
        } else {
            fingerprint.hash
        },
        fingerprint.source.label(),
        fingerprint.files,
        fingerprint.elapsed_ms
    );
    println!(
        "git on PATH:          {}",
        if command_exists("git") { "yes" } else { "no" }
    );
    println!();
    for sample in [
        "cat src/main.rs",
        "rg -n TODO src",
        "cargo test",
        "sed -i s/a/b/ f.rs",
        "python3 tool.py",
    ] {
        let verdict = classify::classify(sample);
        println!(
            "classify {:<24} -> {} ({})",
            clip(sample, 24),
            verdict.action.label(),
            verdict.reason
        );
    }
    0
}

// ----------------------------------------------------------------- helpers ---

fn find_text(json: Option<&payload::Json>, keys: &[&str]) -> Option<String> {
    json.and_then(|value| value.find_text(keys))
}

/// The directory the counters belong to.
///
/// The payload cwd normally wins. When it does not name an existing directory
/// the hook process's own cwd is used instead: `freehand --json -p` attaches
/// its hooks before the session config is loaded, so every headless payload
/// carries the default workdir (`/app`) no matter where the agent works. Trusting
/// that would collapse every repository into one state file and leave the
/// fingerprint permanently unavailable - a guard that cannot see the workspace
/// it is guarding. Falling back keeps the counters per project.
fn resolve_root(cwd: Option<&str>) -> PathBuf {
    let process_cwd = || std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match cwd.map(str::trim).filter(|s| !s.is_empty()) {
        Some(text) => {
            let path = PathBuf::from(text);
            let reported = if path.is_absolute() {
                path
            } else {
                process_cwd().join(path)
            };
            if reported.is_dir() {
                reported
            } else {
                process_cwd()
            }
        }
        None => process_cwd(),
    }
}

/// Keep the fingerprint, drop the counters when the session or the age of the
/// state file means they no longer describe this run.
fn refresh_session(current: &mut state::State, session: Option<&str>, stale_after_secs: u64) {
    let now = fingerprint::now_secs();
    let stale = current.updated_at > 0 && now.saturating_sub(current.updated_at) > stale_after_secs;
    if stale {
        current.reset_counters();
    }
    if let Some(session) = session.map(str::trim).filter(|s| !s.is_empty()) {
        if !current.session.is_empty() && current.session != session {
            current.reset_counters();
        }
        current.session = session.to_string();
    }
}

fn read_stdin() -> String {
    if std::io::stdin().is_terminal() {
        return String::new();
    }
    let mut buffer = Vec::new();
    let limit = MAX_STDIN_BYTES.min(8 * 1024 * 1024);
    if std::io::stdin()
        .take(limit as u64)
        .read_to_end(&mut buffer)
        .is_ok()
    {
        String::from_utf8_lossy(&buffer).into_owned()
    } else {
        String::new()
    }
}

fn debug_log(policy: &Policy, message: &str) {
    if policy.verbose {
        eprintln!("[momentum-guard] {}", message);
    }
}

fn command_exists(program: &str) -> bool {
    std::env::var("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

fn clip(text: &str, limit: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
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
    fn clip_flattens_control_characters() {
        assert_eq!(clip("a\nb\tc", 20), "a b c");
        let long = clip(&"x".repeat(50), 10);
        assert_eq!(long.chars().count(), 10);
    }

    #[test]
    fn resolve_root_handles_relative_and_absolute() {
        assert!(resolve_root(Some("/tmp")).is_absolute());
        assert!(resolve_root(Some(".")).is_absolute());
        assert!(resolve_root(None).is_absolute());
    }

    #[test]
    fn session_change_resets_counters() {
        let mut current = state::State {
            session: "old".into(),
            ..state::State::default()
        };
        current.record_inspection("cat a");
        refresh_session(&mut current, Some("new"), 21_600);
        assert_eq!(current.streak, 0);
        assert_eq!(current.session, "new");
    }

    #[test]
    fn same_session_keeps_counters() {
        let mut current = state::State {
            session: "same".into(),
            ..state::State::default()
        };
        current.record_inspection("cat a");
        refresh_session(&mut current, Some("same"), 21_600);
        assert_eq!(current.streak, 1);
    }
}
