//! End-to-end tests: drive the real binary exactly the way FreeHand does, by
//! piping a JSON payload into `momentum-guard pre` / `post` and checking the exit
//! status. Each test gets its own temporary workspace and state directory so the
//! counters can never leak between tests (or into a developer's real state).

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_momentum-guard");

/// A throwaway workspace plus the state directory the guard writes to.
struct Sandbox {
    root: PathBuf,
    state: PathBuf,
}

impl Sandbox {
    fn new(tag: &str) -> Sandbox {
        let unique = format!(
            "momentum-guard-test-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0)
        );
        let root = std::env::temp_dir().join(&unique).join("workspace");
        let state = std::env::temp_dir().join(&unique).join("state");
        std::fs::create_dir_all(&root).expect("create workspace");
        Sandbox { root, state }
    }

    /// Initialise a git repository with one committed file.
    fn git_repo(&mut self) {
        self.git("init -q");
        self.git("config user.email guard@example.com");
        self.git("config user.name Momentum-Guard");
        self.write("README.md", "# sandbox\n");
        self.git("add -A");
        self.git("commit -qm initial");
    }

    fn git(&self, args: &str) {
        let parts: Vec<String> = args.split(' ').map(|s| s.to_string()).collect();
        let output = Command::new("git")
            .args(&parts)
            .current_dir(&self.root)
            .output()
            .expect("git is available");
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn write(&self, relative: &str, content: &str) {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, content).expect("write file");
    }

    fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.root.join(relative)).expect("read file")
    }

    fn exists(&self, relative: &str) -> bool {
        self.root.join(relative).exists()
    }

    /// Run a hook mode with a FreeHand-shaped payload.
    fn hook(&self, mode: &str, command: &str) -> Run {
        self.hook_session(mode, command, "session-a")
    }

    fn hook_session(&self, mode: &str, command: &str, session: &str) -> Run {
        let payload = format!(
            "{{\"session\":\"{}\",\"cwd\":\"{}\",\"command\":{}}}",
            json_escape(session),
            json_escape(&self.root.to_string_lossy()),
            json_string(command)
        );
        self.raw(mode, &payload, &[])
    }

    /// Run a hook with a payload cwd of the caller's choosing. The hook process
    /// itself still runs in the sandbox, so a cwd that does not exist can only
    /// be recovered by falling back to the process directory.
    fn hook_with_cwd(&self, mode: &str, command: &str, cwd: &str) -> Run {
        let payload = format!(
            "{{\"session\":\"session-a\",\"cwd\":{},\"command\":{}}}",
            json_string(cwd),
            json_string(command)
        );
        self.raw(mode, &payload, &[])
    }

    fn raw(&self, mode: &str, stdin: &str, extra_env: &[(&str, &str)]) -> Run {
        let mut command = Command::new(BIN);
        command.arg(mode);
        command.current_dir(&self.root);
        command.stdin(std::process::Stdio::piped());
        command.stdout(std::process::Stdio::piped());
        command.stderr(std::process::Stdio::piped());
        // Deterministic configuration: no user config file, no inherited knobs.
        command.env("MOMENTUM_STATE_DIR", &self.state);
        command.env(
            "MOMENTUM_GUARD_CONFIG",
            "/nonexistent/momentum-guard-test.json",
        );
        for key in [
            "MOMENTUM_THRESHOLD",
            "MOMENTUM_HARD_CAP",
            "MOMENTUM_STALE_SECS",
            "MOMENTUM_MAX_FILES",
            "MOMENTUM_GUARD_BUDGET_MS",
            "MOMENTUM_GUARD_DISABLE",
            "MOMENTUM_GUARD_OUTPUT",
            "MOMENTUM_GUARD_RESET_ON_TURN",
            "MOMENTUM_GUARD_DEBUG",
            "MOMENTUM_GUARD_SKIP_DIRS",
        ] {
            command.env_remove(key);
        }
        for (key, value) in extra_env {
            command.env(key, value);
        }
        use std::io::Write;
        let mut child = command.spawn().expect("spawn momentum-guard");
        child
            .stdin
            .as_mut()
            .expect("stdin")
            .write_all(stdin.as_bytes())
            .expect("write payload");
        let output = child.wait_with_output().expect("wait");
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        }
    }

    /// Fingerprint the workspace through the public debug mode.
    fn fingerprint(&self) -> String {
        let output = Command::new(BIN)
            .arg("fingerprint")
            .arg(&self.root)
            .env(
                "MOMENTUM_GUARD_CONFIG",
                "/nonexistent/momentum-guard-test.json",
            )
            .output()
            .expect("run fingerprint");
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        text.lines()
            .find_map(|line| line.strip_prefix("hash:"))
            .map(|hash| hash.trim().to_string())
            .unwrap_or_default()
    }

    /// Which strategy produced the fingerprint: `git`, `walk` or `unavailable`.
    fn fingerprint_source(&self) -> String {
        let output = Command::new(BIN)
            .arg("fingerprint")
            .arg(&self.root)
            .env(
                "MOMENTUM_GUARD_CONFIG",
                "/nonexistent/momentum-guard-test.json",
            )
            .output()
            .expect("run fingerprint");
        let text = String::from_utf8_lossy(&output.stdout).to_string();
        text.lines()
            .find_map(|line| line.strip_prefix("source:"))
            .map(|source| source.trim().to_string())
            .unwrap_or_default()
    }

    fn state_text(&self) -> String {
        std::fs::read_dir(&self.state)
            .map(|entries| {
                let mut text = String::new();
                for entry in entries.flatten() {
                    if let Ok(content) = std::fs::read_to_string(entry.path()) {
                        text.push_str(&content);
                    }
                }
                text
            })
            .unwrap_or_default()
    }

    fn streak(&self) -> u32 {
        self.state_text()
            .lines()
            .find_map(|line| line.strip_prefix("streak:"))
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(0)
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if let Some(parent) = self.root.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Run {
    fn blocked(&self) -> bool {
        self.code != 0
    }

    fn message(&self) -> String {
        format!("{}\n{}", self.stdout, self.stderr)
    }
}

fn json_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn json_string(text: &str) -> String {
    format!("\"{}\"", json_escape(text))
}

/// Inspect `count` times, returning the results.
fn inspect_many(sandbox: &Sandbox, count: usize) -> Vec<Run> {
    (0..count)
        .map(|i| sandbox.hook("pre", &format!("cat README.md # {}", i)))
        .collect()
}

#[test]
fn blocks_only_after_the_threshold_is_reached() {
    let mut sandbox = Sandbox::new("threshold");
    sandbox.git_repo();
    let threshold = 5;

    for run in inspect_many(&sandbox, threshold) {
        assert!(
            !run.blocked(),
            "inspection {} was blocked too early",
            run.message()
        );
    }
    assert_eq!(sandbox.streak(), threshold as u32);

    let blocked = sandbox.hook("pre", "cat README.md");
    assert!(
        blocked.blocked(),
        "expected the next inspection to be blocked"
    );
    assert_eq!(blocked.code, 1);
    let message = blocked.message();
    assert!(
        message.contains("MOMENTUM GUARD"),
        "message was: {}",
        message
    );
    assert!(
        message.contains("cat README.md"),
        "message was: {}",
        message
    );
    // The counter is not advanced by a blocked command, so the block is stable.
    assert_eq!(sandbox.streak(), threshold as u32);
}

#[test]
fn block_message_lists_recent_inspections_and_how_to_escape() {
    let mut sandbox = Sandbox::new("message");
    sandbox.git_repo();
    sandbox.hook("pre", "rg -n TODO src");
    sandbox.hook("pre", "ls -la");
    for _ in 0..4 {
        sandbox.hook("pre", "cat README.md");
    }
    let blocked = sandbox.hook("pre", "git status");
    assert!(blocked.blocked());
    let message = blocked.message();
    assert!(
        message.contains("rg -n TODO src"),
        "missing history: {}",
        message
    );
    assert!(
        message.contains("MOMENTUM_THRESHOLD"),
        "missing escape hatch: {}",
        message
    );
    assert!(
        message.contains("edit or create a file"),
        "missing guidance: {}",
        message
    );
}

#[test]
fn editing_a_file_resets_the_counter() {
    let mut sandbox = Sandbox::new("reset");
    sandbox.git_repo();
    for _ in 0..4 {
        sandbox.hook("pre", "cat README.md");
    }
    assert_eq!(sandbox.streak(), 4);

    sandbox.write("README.md", "# sandbox, edited\n");
    assert!(sandbox.exists("README.md"));
    assert_eq!(sandbox.read("README.md"), "# sandbox, edited\n");
    sandbox.hook("post", "true");
    assert_eq!(sandbox.streak(), 0, "a real edit must reset the counter");

    for _ in 0..5 {
        assert!(!sandbox.hook("pre", "cat README.md").blocked());
    }
}

#[test]
fn editing_an_already_modified_file_counts_as_progress() {
    // Regression test for the naive `git status --porcelain` fingerprint: the
    // status line for README.md stays ` M README.md` no matter how many times it
    // is edited, so only a content-aware fingerprint notices the progress.
    let mut sandbox = Sandbox::new("already-modified");
    sandbox.git_repo();
    sandbox.write("README.md", "# first edit\n");
    sandbox.hook("post", "true");
    let baseline = sandbox.fingerprint();

    sandbox.write("README.md", "# second edit\n");
    sandbox.hook("post", "true");
    assert_ne!(
        baseline,
        sandbox.fingerprint(),
        "content change must change the fingerprint"
    );

    sandbox.write("README.md", "# third edit\n");
    sandbox.hook("pre", "cat README.md");
    sandbox.hook("post", "true");
    assert_eq!(
        sandbox.streak(),
        0,
        "status string alone would have hidden this edit"
    );
}

#[test]
fn mutating_commands_reset_the_counter_without_waiting_for_post() {
    let mut sandbox = Sandbox::new("mutate");
    sandbox.git_repo();
    for _ in 0..4 {
        sandbox.hook("pre", "cat README.md");
    }
    sandbox.hook("pre", "rm -f README.md");
    assert_eq!(sandbox.streak(), 0);
    for _ in 0..5 {
        assert!(!sandbox.hook("pre", "ls").blocked());
    }
}

#[test]
fn verification_and_unknown_commands_are_never_blocked() {
    let mut sandbox = Sandbox::new("verify");
    sandbox.git_repo();
    for _ in 0..12 {
        let run = sandbox.hook("pre", "cargo test --quiet");
        assert!(
            !run.blocked(),
            "tests must never be blocked: {}",
            run.message()
        );
        let run = sandbox.hook("pre", "python3 mystery_script.py");
        assert!(
            !run.blocked(),
            "unknown commands must never be blocked: {}",
            run.message()
        );
    }
    assert_eq!(
        sandbox.streak(),
        0,
        "verification runs do not count as inspections"
    );
}

#[test]
fn writing_commands_are_allowed_even_past_the_threshold() {
    let mut sandbox = Sandbox::new("allow-writes");
    sandbox.git_repo();
    for _ in 0..8 {
        sandbox.hook("pre", "cat README.md");
    }
    assert!(sandbox.hook("pre", "cat README.md").blocked());
    for command in [
        "sed -i 's/sandbox/edited/' README.md",
        "mkdir -p src/hooks",
        "echo note >> README.md",
        "git add -A",
        "git commit -qm 'wip'",
    ] {
        let run = sandbox.hook("pre", command);
        assert!(
            !run.blocked(),
            "`{}` was blocked: {}",
            command,
            run.message()
        );
    }
}

#[test]
fn interleaved_reads_hit_the_hard_cap() {
    let mut sandbox = Sandbox::new("hard-cap");
    sandbox.git_repo();
    let extra = [("MOMENTUM_THRESHOLD", "100"), ("MOMENTUM_HARD_CAP", "3")];
    for _ in 0..3 {
        assert!(!sandbox
            .raw("pre", &payload(&sandbox.root, "cat README.md"), &extra)
            .blocked());
        // A neutral command in between does not clear the total counter.
        sandbox.raw("pre", &payload(&sandbox.root, "python3 helper.py"), &extra);
    }
    let blocked = sandbox.raw("pre", &payload(&sandbox.root, "cat README.md"), &extra);
    assert!(
        blocked.blocked(),
        "hard cap should stop read-spam: {}",
        blocked.message()
    );
}

#[test]
fn disable_environment_variable_turns_the_guard_off() {
    let mut sandbox = Sandbox::new("disable");
    sandbox.git_repo();
    let extra = [("MOMENTUM_GUARD_DISABLE", "1")];
    for _ in 0..10 {
        let run = sandbox.raw("pre", &payload(&sandbox.root, "cat README.md"), &extra);
        assert!(
            !run.blocked(),
            "guard should be disabled: {}",
            run.message()
        );
    }
}

#[test]
fn a_new_session_starts_from_zero() {
    let mut sandbox = Sandbox::new("session");
    sandbox.git_repo();
    for _ in 0..4 {
        sandbox.hook_session("pre", "cat README.md", "session-a");
    }
    assert_eq!(sandbox.streak(), 4);
    let run = sandbox.hook_session("pre", "cat README.md", "session-b");
    assert!(
        !run.blocked(),
        "a new session must not inherit the streak: {}",
        run.message()
    );
    assert_eq!(sandbox.streak(), 1);
}

#[test]
fn stale_state_is_ignored() {
    let mut sandbox = Sandbox::new("stale");
    sandbox.git_repo();
    for _ in 0..4 {
        sandbox.hook("pre", "cat README.md");
    }
    // Rewrite the state file as if it were written six hours ago.
    let state_dir = sandbox.state.clone();
    for entry in std::fs::read_dir(&state_dir).expect("state dir") {
        let path = entry.expect("entry").path();
        let text = std::fs::read_to_string(&path).expect("state");
        let aged: String = text
            .lines()
            .map(|line| match line.split_once(':') {
                Some(("updated_at", _)) => "updated_at: 1".to_string(),
                Some((key, _)) => format!("{}: {}", key, line.split_once(':').unwrap().1.trim()),
                None => line.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(&path, aged).expect("rewrite state");
    }
    let extra = [("MOMENTUM_STALE_SECS", "60")];
    let run = sandbox.raw("pre", &payload(&sandbox.root, "cat README.md"), &extra);
    assert!(
        !run.blocked(),
        "stale counters must not block: {}",
        run.message()
    );
}

#[test]
fn works_outside_a_git_repository() {
    let sandbox = Sandbox::new("no-git");
    for _ in 0..5 {
        assert!(
            !sandbox.hook("pre", "cat README.md").blocked(),
            "seed file missing"
        );
        sandbox.write("README.md", "# plain directory\n");
    }
    sandbox.write("src/main.rs", "fn main() {}\n");
    sandbox.hook("post", "true");
    assert_eq!(
        sandbox.streak(),
        0,
        "the walk fallback must detect new files"
    );
    let first = sandbox.fingerprint();
    sandbox.write("src/lib.rs", "pub fn f() {}\n");
    sandbox.hook("post", "true");
    assert_ne!(first, sandbox.fingerprint());
}

#[test]
fn fails_open_on_bad_input() {
    let mut sandbox = Sandbox::new("fail-open");
    sandbox.git_repo();
    let cases = vec![
        ("pre", "".to_string()),
        ("pre", "this is not json".to_string()),
        ("pre", "{\"command\": }".to_string()),
        ("post", "".to_string()),
        ("post-turn", "".to_string()),
        ("nonsense-mode", "".to_string()),
    ];
    for (mode, stdin) in cases {
        let run = sandbox.raw(mode, &stdin, &[]);
        assert_eq!(
            run.code, 0,
            "mode `{}` with stdin {:?} must fail open",
            mode, stdin
        );
    }
    // A corrupt state file must not wedge anything either.
    std::fs::create_dir_all(&sandbox.state).expect("state dir");
    std::fs::write(
        sandbox.state.join("corrupt.state"),
        "\u{0} garbage \u{0} streak: NaN\n",
    )
    .expect("write corrupt state");
    let run = sandbox.hook("pre", "cat README.md");
    assert_eq!(
        run.code,
        0,
        "corrupt state must fail open: {}",
        run.message()
    );
}

#[test]
fn empty_and_missing_commands_are_allowed() {
    let mut sandbox = Sandbox::new("empty");
    sandbox.git_repo();
    let payload_without_command = format!(
        r#"{{"session":"s","cwd":"{}"}}"#,
        json_escape(&sandbox.root.to_string_lossy())
    );
    let run = sandbox.raw("pre", &payload_without_command, &[]);
    assert_eq!(run.code, 0);
    let empty_command = format!(
        r#"{{"session":"s","cwd":"{}","command":"   "}}"#,
        json_escape(&sandbox.root.to_string_lossy())
    );
    assert_eq!(sandbox.raw("pre", &empty_command, &[]).code, 0);
}

#[test]
fn nested_payload_shapes_are_understood() {
    let mut sandbox = Sandbox::new("nested");
    sandbox.git_repo();
    let nested = format!(
        r#"{{"meta":{{"session_id":"s-nested"}},"input":{{"workdir":"{}","cmd":"cat README.md"}}}}"#,
        json_escape(&sandbox.root.to_string_lossy())
    );
    let run = sandbox.raw("pre", &nested, &[]);
    assert_eq!(
        run.code,
        0,
        "nested payload was not understood: {}",
        run.message()
    );
    assert_eq!(
        sandbox.streak(),
        1,
        "the nested command should have been counted"
    );
}

#[test]
fn agent_session_files_are_never_policed() {
    let mut sandbox = Sandbox::new("runtime-files");
    sandbox.git_repo();
    for _ in 0..10 {
        let run = sandbox.hook(
            "pre",
            "cat /home/agent/.freehand/sessions/2026/transcript.json",
        );
        assert!(
            !run.blocked(),
            "reading the agent transcript must be allowed: {}",
            run.message()
        );
    }
    assert_eq!(sandbox.streak(), 0);
}

#[test]
fn reset_and_state_subcommands_work() {
    let mut sandbox = Sandbox::new("subcommands");
    sandbox.git_repo();
    for _ in 0..3 {
        sandbox.hook("pre", "cat README.md");
    }
    assert_eq!(sandbox.streak(), 3);
    let run = sandbox.raw("reset", "", &[]);
    assert_eq!(run.code, 0);
    assert_eq!(sandbox.streak(), 0);
    let state = sandbox.raw("state", "", &[]);
    assert_eq!(state.code, 0);
    assert!(
        state.stdout.contains("session:"),
        "state output was: {}",
        state.stdout
    );
    let doctor = sandbox.raw("doctor", "", &[]);
    assert_eq!(doctor.code, 0);
    assert!(
        doctor.stdout.contains("threshold:"),
        "doctor output was: {}",
        doctor.stdout
    );
    let version = sandbox.raw("version", "", &[]);
    assert!(
        version.stdout.contains("momentum-guard"),
        "version output: {}",
        version.stdout
    );
}

#[test]
fn post_turn_can_reset_counters() {
    let mut sandbox = Sandbox::new("post-turn");
    sandbox.git_repo();
    for _ in 0..3 {
        sandbox.hook("pre", "cat README.md");
    }
    sandbox.raw("post-turn", "", &[("MOMENTUM_GUARD_RESET_ON_TURN", "1")]);
    assert_eq!(sandbox.streak(), 0);

    for _ in 0..3 {
        sandbox.hook("pre", "cat README.md");
    }
    sandbox.raw("post-turn", "", &[]);
    assert_eq!(
        sandbox.streak(),
        3,
        "without the flag the counter survives the turn"
    );
}

#[test]
fn fingerprints_ignore_generated_directories() {
    let mut sandbox = Sandbox::new("skip-dirs");
    sandbox.git_repo();
    sandbox.hook("post", "true");
    let before = sandbox.fingerprint();
    sandbox.write("target/debug/junk.bin", "noise");
    sandbox.write("node_modules/pkg/index.js", "noise");
    sandbox.hook("post", "true");
    assert_eq!(
        before,
        sandbox.fingerprint(),
        "build output should not look like progress"
    );
    sandbox.write("src/real.rs", "fn real() {}");
    sandbox.hook("post", "true");
    assert_ne!(
        before,
        sandbox.fingerprint(),
        "real source changes must count"
    );
}

#[test]
fn fingerprint_uses_git_inside_a_repository() {
    // Regression test: `git status` has no `--relative` option, so an argument
    // list copied from `git diff` made every repository fall through to the
    // directory walk and the git strategy never ran at all.
    let mut sandbox = Sandbox::new("git-source");
    sandbox.git_repo();
    assert_eq!(
        sandbox.fingerprint_source(),
        "git",
        "a checkout must be fingerprinted through git status"
    );

    // The git strategy reports only what changed, and a second edit of an
    // already-modified file still has to be visible.
    let clean = sandbox.fingerprint();
    sandbox.write("README.md", "# edited once\n");
    let once = sandbox.fingerprint();
    assert_ne!(clean, once);
    assert_eq!(sandbox.fingerprint_source(), "git");
    sandbox.write("README.md", "# edited twice\n");
    let twice = sandbox.fingerprint();
    assert_ne!(once, twice, "a second edit must change the fingerprint");

    // Only this workspace counts: changes elsewhere in the same checkout are
    // outside the directory the agent works in.
    let parent = sandbox.root.parent().expect("parent of workspace");
    std::fs::write(parent.join("outside.txt"), "elsewhere\n").expect("write outside");
    assert_eq!(
        sandbox.fingerprint(),
        twice,
        "files outside the workspace must not change its fingerprint"
    );

    // Outside a repository the bounded walk is the fallback.
    let plain = std::env::temp_dir().join(format!(
        "momentum-guard-plain-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&plain).expect("create plain dir");
    let output = Command::new(BIN)
        .arg("fingerprint")
        .arg(&plain)
        .output()
        .expect("run fingerprint");
    let _ = std::fs::remove_dir_all(&plain);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("source:       walk"),
        "expected the walk fallback, got: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn a_heredoc_edit_counts_as_progress() {
    // Regression test: agents edit through `python3 - <<'PY'` now. The body is
    // stdin for the introducer, so it must not be judged as shell - and an edit
    // made that way is progress like any other, not a reason to block.
    let mut sandbox = Sandbox::new("heredoc");
    sandbox.git_repo();
    for _ in 0..4 {
        sandbox.hook("pre", "cat README.md");
    }
    assert_eq!(sandbox.streak(), 4);

    let edit = "python3 - <<'PY'\nfrom pathlib import Path\nPath('notes.txt').write_text('hi')\nPY\ncat notes.txt";
    let run = sandbox.hook("pre", edit);
    assert!(
        !run.blocked(),
        "an edit must never be blocked, got: {}",
        run.message()
    );
    assert_eq!(sandbox.streak(), 0, "a heredoc edit is progress");
}

#[test]
fn a_read_only_heredoc_is_not_progress() {
    // The mirror image: reading through stdin changes nothing, so it may not
    // reset the counter - but it is also never blocked.
    let mut sandbox = Sandbox::new("heredoc-read");
    sandbox.git_repo();
    for _ in 0..4 {
        sandbox.hook("pre", "cat README.md");
    }
    let read = "python3 - <<'PY'\nprint(open('README.md').read())\nPY";
    let run = sandbox.hook("pre", read);
    assert!(!run.blocked(), "{}", run.message());
    assert_eq!(sandbox.streak(), 4, "reading through stdin changed nothing");
}

#[test]
fn a_missing_payload_cwd_falls_back_to_the_hooks_directory() {
    // Regression test for the FreeHand headless wiring defect: the hook payload
    // carries the config's default workdir (`/app`) instead of the directory the
    // agent works in. Taken at face value that collapses every project into one
    // state file and leaves the fingerprint permanently unavailable, so the
    // guard blocks agents that are demonstrably making progress.
    let mut sandbox = Sandbox::new("cwd-fallback");
    sandbox.git_repo();
    let missing = "/nonexistent/momentum-guard-workspace";

    for _ in 0..4 {
        let run = sandbox.hook_with_cwd("pre", "cat README.md", missing);
        assert!(!run.blocked(), "{}", run.message());
    }
    assert_eq!(
        sandbox.streak(),
        4,
        "the counters must follow the project, not the reported cwd"
    );

    // An edit is invisible to a guard that fingerprinted the wrong directory.
    sandbox.write("README.md", "# edited through the fallback\n");
    sandbox.hook_with_cwd("post", "true", missing);
    assert_eq!(
        sandbox.streak(),
        0,
        "a real edit must be seen from the fallback root"
    );

    for _ in 0..5 {
        assert!(!sandbox
            .hook_with_cwd("pre", "cat README.md", missing)
            .blocked());
    }
}

#[test]
fn a_workspace_that_cannot_be_fingerprinted_is_never_blocked() {
    // Fail open on missing evidence. With no fingerprint the guard cannot tell
    // "nothing changed" from "cannot look", and blocking on that is how a hook
    // wedges the agent it is meant to keep moving.
    let mut sandbox = Sandbox::new("no-fingerprint");
    sandbox.git_repo();
    // A zero time budget makes every fingerprint unavailable.
    let budget = [
        ("MOMENTUM_THRESHOLD", "2"),
        ("MOMENTUM_GUARD_BUDGET_MS", "0"),
    ];
    for _ in 0..4 {
        let run = sandbox.raw("pre", &payload(&sandbox.root, "cat README.md"), &budget);
        assert!(
            !run.blocked(),
            "an uninspectable workspace must fail open, got: {}",
            run.message()
        );
    }
    assert_eq!(
        sandbox.streak(),
        2,
        "the counter still grows, it just never blocks"
    );
}

fn payload(root: &Path, command: &str) -> String {
    format!(
        "{{\"session\":\"s\",\"cwd\":{},\"command\":{}}}",
        json_string(&root.to_string_lossy()),
        json_string(command)
    )
}
