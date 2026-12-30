//! Decides what a bash command *means* before the guard judges it.
//!
//! FreeHand gives the model exactly one tool (`bash`), so every action the
//! agent takes - reading a file, searching the tree, editing code, running the
//! test suite - arrives here as a shell string. The classifier turns that
//! string into one of four verdicts:
//!
//! * [`Action::Inspect`] - read-only exploration (`cat`, `rg`, `ls`, `git diff`).
//!   These are the only commands the guard is allowed to block.
//! * [`Action::Verify`] - tests, type checks, builds. Productive, never blocked.
//! * [`Action::Mutate`]  - anything that can change state on disk or remotely
//!   (`sed -i`, `git commit`, `echo hi > file`). Never blocked, and it resets
//!   the "no progress" counter.
//! * [`Action::Neutral`] - anything the guard does not recognise. Always allowed:
//!   an unrecognised command must never be the reason work stops.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Inspect,
    Verify,
    Mutate,
    Neutral,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::Inspect => "inspect",
            Action::Verify => "verify",
            Action::Mutate => "mutate",
            Action::Neutral => "neutral",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub action: Action,
    /// Best-effort program name that produced the verdict (empty if unknown).
    pub program: String,
    /// Short human-readable explanation, used by `momentum-guard classify`.
    pub reason: String,
}

impl Verdict {
    fn new(action: Action, program: impl Into<String>, reason: impl Into<String>) -> Self {
        Verdict {
            action,
            program: program.into(),
            reason: reason.into(),
        }
    }
}

/// Programs that only ever read. Everything else defaults to neutral.
const INSPECTORS: &[&str] = &[
    "cat",
    "zcat",
    "head",
    "tail",
    "less",
    "more",
    "bat",
    "rg",
    "ag",
    "ack",
    "grep",
    "egrep",
    "fgrep",
    "zgrep",
    "find",
    "fd",
    "fdfind",
    "ls",
    "ll",
    "la",
    "l",
    "tree",
    "wc",
    "file",
    "stat",
    "du",
    "df",
    "pwd",
    "sed",
    "awk",
    "gawk",
    "jq",
    "yq",
    "column",
    "sort",
    "uniq",
    "cut",
    "tr",
    "nl",
    "tac",
    "rev",
    "strings",
    "xxd",
    "hexdump",
    "od",
    "md5sum",
    "sha1sum",
    "sha256sum",
    "diff",
    "cmp",
    "readlink",
    "realpath",
    "basename",
    "dirname",
    "which",
    "whereis",
    "locate",
    "printenv",
    "id",
    "uname",
    "hostname",
    "date",
    "whoami",
    "ps",
    "lsof",
    "ss",
    "netstat",
    "dig",
    "host",
    "nslookup",
    "git",
    "hg",
    "svn",
    "svnlook",
    "docker",
    "podman",
    "kubectl",
    "helm",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "pip",
    "pip3",
    "cargo",
    "rustup",
    "go",
    "lsblk",
    "mount",
    "sw_vers",
    "sysctl",
    "ulimit",
    "getent",
    "groups",
    "tty",
    "tput",
];

/// Test runners / checkers. Never blocked, never counted as progress either.
const VERIFIERS: &[&str] = &[
    "pytest",
    "py.test",
    "jest",
    "vitest",
    "mocha",
    "ava",
    "nose2",
    "unittest",
    "tox",
    "nox",
    "make",
    "just",
    "task",
    "tsc",
    "mypy",
    "pyright",
    "ruff",
    "pylint",
    "flake8",
    "eslint",
    "prettier",
    "rubocop",
    "golangci-lint",
    "clippy-driver",
    "cargo-clippy",
    "ctest",
    "ctest3",
];

/// Commands that change the world. Recognising these lets the guard reset its
/// counter immediately instead of waiting for the next `post_bash` fingerprint.
const MUTATORS: &[&str] = &[
    "rm",
    "rmdir",
    "mv",
    "cp",
    "mkdir",
    "touch",
    "chmod",
    "chown",
    "chgrp",
    "ln",
    "tee",
    "truncate",
    "dd",
    "patch",
    "install",
    "rsync",
    "scp",
    "ssh",
    "kill",
    "killall",
    "pkill",
    "systemctl",
    "service",
    "apt",
    "apt-get",
    "aptitude",
    "yum",
    "dnf",
    "brew",
    "choco",
    "winget",
    "snap",
    "flatpak",
    "docker-compose",
    "podman-compose",
];

/// Git subcommands that only read.
const GIT_READ: &[&str] = &[
    "status",
    "diff",
    "log",
    "show",
    "blame",
    "ls-files",
    "ls-tree",
    "cat-file",
    "rev-parse",
    "rev-list",
    "describe",
    "shortlog",
    "whatchanged",
    "reflog",
    "config",
    "remote",
    "tag",
    "branch",
    "stash",
    "notes",
    "submodule",
    "grep",
    "diff-tree",
    "merge-base",
    "name-rev",
    "for-each-ref",
    "show-ref",
    "check-ignore",
    "check-attr",
];

/// Git subcommands that always change the world. Subcommands that can also read
/// (`stash`, `branch`, `tag`, `config`, `remote`) are resolved separately.
const GIT_WRITE: &[&str] = &[
    "add",
    "commit",
    "checkout",
    "switch",
    "restore",
    "reset",
    "revert",
    "merge",
    "rebase",
    "cherry-pick",
    "apply",
    "am",
    "push",
    "pull",
    "fetch",
    "clone",
    "init",
    "mv",
    "rm",
    "clean",
    "stash",
    "tag",
    "branch",
    "config",
    "notes",
    "strip",
    "gc",
    "prune",
    "send-email",
    "request-pull",
    "bisect",
    "worktree",
    "submodule",
];

/// Wrappers that can be skipped to find the program that actually runs.
const WRAPPERS: &[&str] = &[
    "sudo", "doas", "env", "time", "nice", "nohup", "command", "builtin", "stdbuf", "xargs",
    "timeout", "watch", "exec",
];

/// Shells whose `-c <script>` argument should be classified recursively.
const SHELLS: &[&str] = &["bash", "sh", "zsh", "dash", "ksh", "fish"];

/// Classify a whole command line, including pipelines and `&&` chains.
pub fn classify(command: &str) -> Verdict {
    classify_depth(command, 0)
}

fn classify_depth(command: &str, depth: usize) -> Verdict {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Verdict::new(Action::Neutral, "", "empty command");
    }
    if touches_agent_runtime(trimmed) {
        return Verdict::new(
            Action::Neutral,
            "",
            "reads or writes the agent's own session/runtime files",
        );
    }

    let (segments, bodies) = split_segments(trimmed);
    let mut programs: Vec<String> = Vec::new();
    let mut saw_inspect = false;
    let mut saw_verify = false;

    for segment in &segments {
        if segment.trim().is_empty() {
            continue;
        }
        let verdict = classify_segment(segment, depth);
        if verdict.action == Action::Mutate {
            return verdict;
        }
        if !verdict.program.is_empty() && !programs.contains(&verdict.program) {
            programs.push(verdict.program.clone());
        }
        match verdict.action {
            Action::Inspect => saw_inspect = true,
            Action::Verify => saw_verify = true,
            _ => {}
        }
    }

    let program = programs.first().cloned().unwrap_or_default();
    let summary = if programs.is_empty() {
        String::from("no recognisable program")
    } else {
        programs.join(", ")
    };

    // The most progressive segment decides. A pipeline is judged as a whole, so
    // `pytest -q | tail -40` is still a test run and `git status && pytest` is
    // still a test run: the trailing `tail` reads the *output*, not the tree.
    // A heredoc that writes is an edit too - `python3 - <<'PY'` is how agents
    // patch files now, and blocking the command that made the change would be
    // the worst possible false positive.
    if bodies.iter().any(|body| heredoc_writes(body)) {
        return Verdict::new(
            Action::Mutate,
            program,
            format!("heredoc body changes files: {}", summary),
        );
    }
    if saw_verify {
        return Verdict::new(
            Action::Verify,
            program,
            format!("verification run: {}", summary),
        );
    }
    if saw_inspect {
        return Verdict::new(
            Action::Inspect,
            program,
            format!("read-only inspection: {}", summary),
        );
    }
    Verdict::new(
        Action::Neutral,
        program,
        format!("unclassified: {}", summary),
    )
}

/// Programs and methods that write through a heredoc body. The body is stdin
/// for the introducer line, so it is usually Python rather than shell.
const BODY_WRITES: &[&str] = &[
    ".write(",
    ".writelines(",
    ".writerow(",
    ".writerows(",
    ".write_text(",
    ".write_bytes(",
    ".touch()",
    ".truncate(",
    "shutil.copy",
    "shutil.move",
    "shutil.rmtree",
    "shutil.make_archive",
    "os.remove(",
    "os.unlink(",
    "os.rename(",
    "os.replace(",
    "os.mkdir(",
    "os.makedirs(",
    "os.rmdir(",
    "os.removedirs(",
    "os.symlink(",
    "os.truncate(",
    "json.dump(",
    "pickle.dump(",
    ".to_csv(",
];

/// Longest run of an `open(...)` argument list that is worth scanning.
const ARGUMENT_SCAN_CHARS: usize = 200;

/// Did a heredoc body change the workspace?
///
/// `python3 - <<'PY'` with a body that writes a file is a mutation, not an
/// inspection: the agent did the work and then asked to see it. Judging the
/// body as shell would be wrong (`open(f, "w")` is not a redirection), so the
/// body is looked for write APIs instead, plus the mutating programs a shell
/// heredoc would run.
fn heredoc_writes(body: &str) -> bool {
    for raw in body.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        if BODY_WRITES.iter().any(|signal| line.contains(signal)) || opens_for_write(line) {
            return true;
        }
        if let Some(first) = tokenize(line).first() {
            if MUTATORS.contains(&basename(first).as_str()) {
                return true;
            }
        }
    }
    false
}

/// True when the line calls `open(...)` with a mode that writes.
fn opens_for_write(line: &str) -> bool {
    let mut rest = line.to_string();
    while let Some(start) = rest.find("open(") {
        let tail: String = rest[start + "open(".len()..]
            .chars()
            .take(ARGUMENT_SCAN_CHARS)
            .collect();
        let arguments = match tail.find(')') {
            Some(end) => tail[..end].to_string(),
            None => tail,
        };
        if opens_with_write_mode(&arguments) {
            return true;
        }
        rest = arguments;
    }
    false
}

fn opens_with_write_mode(arguments: &str) -> bool {
    let parts = split_arguments(arguments);
    // Positional mode: `open(path, "w")`.
    if parts
        .get(1)
        .map(|mode| is_write_mode(mode))
        .unwrap_or(false)
    {
        return true;
    }
    // Keyword mode: `open(path, mode="a")`.
    parts.iter().any(|part| match part.split_once('=') {
        Some((_, value)) => is_write_mode(value),
        None => false,
    })
}

/// Split an argument list on top-level commas, keeping quoted runs together.
fn split_arguments(arguments: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    for c in arguments.chars() {
        if let Some(open) = quote {
            current.push(c);
            if c == open {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                current.push(c);
            }
            '(' | '[' | '{' => {
                depth += 1;
                current.push(c);
            }
            ')' | ']' | '}' => {
                depth = depth.saturating_sub(1);
                current.push(c);
            }
            ',' if depth == 0 => parts.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts.iter().map(|part| part.trim().to_string()).collect()
}

/// True for a mode string that writes: `w`, `a`, `x`, `wb`, `r+`, `a+`.
/// Any write-capable character (`w`, `a`, `x`, `+`) counts, in any position:
/// `r+` and `rb+` are read/write, not read-only. A filename (`"a.txt"`)
/// is not a mode, so the length and character set are restricted.
fn is_write_mode(raw: &str) -> bool {
    let token = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    if token.is_empty() || token.chars().count() > 4 {
        return false;
    }
    if !token
        .chars()
        .all(|c| matches!(c, 'r' | 'w' | 'a' | 'x' | 'b' | 't' | '+'))
    {
        return false;
    }
    token.chars().any(|c| matches!(c, 'w' | 'a' | 'x' | '+'))
}

fn classify_segment(segment: &str, depth: usize) -> Verdict {
    let tokens = tokenize(segment);
    if tokens.is_empty() {
        return Verdict::new(Action::Neutral, "", "no tokens");
    }

    // A redirection to a real file is a write, whatever the program is.
    if let Some(target) = meaningful_redirect(segment) {
        return Verdict::new(
            Action::Mutate,
            leading_program(&tokens).unwrap_or_default(),
            format!("redirects output to `{}`", target),
        );
    }

    let program = match leading_program(&tokens) {
        Some(p) => p,
        None => return Verdict::new(Action::Neutral, "", "only variable assignments"),
    };

    // `bash -c '...'`, `bash -lc '...'`: judge the script inside the quotes.
    if SHELLS.contains(&program.as_str()) {
        if let Some(inner) = shell_script_arg(&tokens) {
            if depth < 4 {
                return classify_depth(&inner, depth + 1);
            }
        }
    }

    // `python -m pytest` style module dispatch.
    if matches!(program.as_str(), "python" | "python3" | "py" | "python2") {
        if let Some(module) = flag_value(&tokens, "-m") {
            let module = module.trim().split('.').next().unwrap_or("").to_string();
            let verb = tokens
                .iter()
                .skip_while(|t| t.as_str() != module.as_str())
                .skip(1)
                .find(|t| !t.starts_with('-'))
                .cloned();
            return classify_module(&module, verb.as_deref());
        }
    }

    if program == "git" || program == "hg" || program == "svn" {
        return classify_vcs(&program, &tokens);
    }

    if program == "cargo" {
        return classify_cargo(&tokens);
    }

    if program == "docker" || program == "podman" || program == "kubectl" || program == "helm" {
        return classify_container_cli(&program, &tokens);
    }

    if program == "npm" || program == "pnpm" || program == "yarn" || program == "bun" {
        return classify_node_pm(&program, &tokens);
    }

    if program == "pip" || program == "pip3" {
        return classify_pip(&tokens);
    }

    if program == "go" {
        return classify_go(&tokens);
    }

    // `sed`/`awk` read by default but can edit in place.
    if program == "sed" {
        if tokens
            .iter()
            .any(|t| t == "-i" || t.starts_with("--in-place"))
        {
            return Verdict::new(Action::Mutate, program, "sed edits in place");
        }
        return Verdict::new(Action::Inspect, program, "sed prints without editing");
    }
    if matches!(program.as_str(), "awk" | "gawk") && segment.contains('>') {
        return Verdict::new(Action::Mutate, program, "awk script writes a file");
    }
    if program == "sort"
        && tokens
            .iter()
            .any(|t| t == "-o" || t.starts_with("--output"))
    {
        return Verdict::new(Action::Mutate, program, "sort writes an output file");
    }

    if VERIFIERS.contains(&program.as_str()) {
        return Verdict::new(Action::Verify, program, "test/lint/check run");
    }
    if MUTATORS.contains(&program.as_str()) {
        return Verdict::new(Action::Mutate, program, "changes files or system state");
    }
    if INSPECTORS.contains(&program.as_str()) {
        return Verdict::new(Action::Inspect, program, "read-only inspection");
    }

    let reason = format!("`{}` is not classified", program);
    Verdict::new(Action::Neutral, program, reason)
}

/// `if grep x; then ...; fi`, `for f in *; do cat $f; done` and friends arrive as
/// one segment starting with a shell keyword. Treat those as neutral rather than
/// guessing from the keyword.
fn is_shell_keyword(token: &str) -> bool {
    matches!(
        token,
        "if" | "then"
            | "else"
            | "elif"
            | "fi"
            | "for"
            | "while"
            | "until"
            | "do"
            | "done"
            | "case"
            | "esac"
            | "function"
            | "{"
            | "}"
            | "!"
            | "time"
    )
}

/// Git subcommands that appear in both lists because they can read *and* write.
const GIT_AMBIGUOUS: &[&str] = &["stash", "branch", "tag", "config", "remote"];

fn classify_vcs(program: &str, tokens: &[String]) -> Verdict {
    let sub = match vcs_subcommand(tokens) {
        Some(sub) => sub,
        None => return Verdict::new(Action::Neutral, program.to_string(), "no subcommand"),
    };
    if program != "git" {
        return Verdict::new(
            Action::Neutral,
            program.to_string(),
            format!("`{} {}` is not classified", program, sub),
        );
    }
    if GIT_WRITE.contains(&sub.as_str()) && !GIT_AMBIGUOUS.contains(&sub.as_str()) {
        return Verdict::new(
            Action::Mutate,
            program,
            format!("git {} changes the repository", sub),
        );
    }
    if GIT_READ.contains(&sub.as_str()) {
        if let Some(action) = ambiguous_vcs_verdict(&sub, tokens) {
            return action;
        }
        return Verdict::new(Action::Inspect, program, format!("git {} only reads", sub));
    }
    Verdict::new(
        Action::Neutral,
        program.to_string(),
        format!("git `{}` is not classified", sub),
    )
}

/// Resolve the git subcommands that both read and write.
fn ambiguous_vcs_verdict(sub: &str, tokens: &[String]) -> Option<Verdict> {
    let verb = vcs_verb(tokens, sub);
    let verdict = match sub {
        "stash" => match verb.as_deref() {
            Some("list") | Some("show") => Verdict::new(Action::Inspect, "git", "git stash list"),
            _ => Verdict::new(Action::Mutate, "git", "git stash changes the repository"),
        },
        "branch" => match verb {
            // `git branch`, `git branch -a`: listing only.
            None => Verdict::new(Action::Inspect, "git", "git branch lists branches"),
            Some(name) => Verdict::new(
                Action::Mutate,
                "git",
                format!("git branch creates or deletes `{}`", name),
            ),
        },
        "tag" => match verb {
            None => Verdict::new(Action::Inspect, "git", "git tag lists tags"),
            Some(name) => {
                Verdict::new(Action::Mutate, "git", format!("git tag creates `{}`", name))
            }
        },
        "config" => {
            let writes = tokens.iter().any(|t| {
                t.starts_with("--unset") || t.starts_with("--add") || t.starts_with("--replace")
            });
            let reads = tokens.iter().any(|t| {
                t.starts_with("--get") || t.starts_with("--list") || t == "-l" || t == "-e"
            });
            if writes {
                Verdict::new(Action::Mutate, "git", "git config writes a setting")
            } else if reads || verb.is_none() {
                Verdict::new(Action::Inspect, "git", "git config only reads")
            } else {
                Verdict::new(Action::Mutate, "git", "git config sets a value")
            }
        }
        "remote" => match verb.as_deref() {
            Some(v)
                if matches!(
                    v,
                    "add" | "remove" | "rm" | "rename" | "set-url" | "set-head" | "prune" | "show"
                ) =>
            {
                if v == "show" {
                    Verdict::new(Action::Inspect, "git", "git remote show only reads")
                } else {
                    Verdict::new(Action::Mutate, "git", format!("git remote {}", v))
                }
            }
            _ => Verdict::new(Action::Inspect, "git", "git remote lists remotes"),
        },
        _ => return None,
    };
    Some(verdict)
}

/// First non-flag token after a git subcommand, if any.
fn vcs_verb(tokens: &[String], sub: &str) -> Option<String> {
    let index = tokens.iter().position(|token| token == sub)?;
    tokens
        .iter()
        .skip(index + 1)
        .find(|token| !token.starts_with('-'))
        .cloned()
}

fn classify_cargo(tokens: &[String]) -> Verdict {
    let sub = tokens
        .iter()
        .skip(1)
        .find(|t| !t.starts_with('-'))
        .cloned()
        .unwrap_or_default();
    match sub.as_str() {
        "test"
        | "check"
        | "clippy"
        | "build"
        | "bench"
        | "doc"
        | "tree"
        | "metadata"
        | "verify-project-licenses" => {
            if sub == "clippy" {
                return Verdict::new(Action::Verify, "cargo", "cargo clippy run");
            }
            if matches!(sub.as_str(), "tree" | "metadata") {
                return Verdict::new(Action::Inspect, "cargo", "cargo reads the dependency graph");
            }
            Verdict::new(Action::Verify, "cargo", format!("cargo {}", sub))
        }
        "fmt" => {
            if tokens
                .iter()
                .any(|t| t == "--check" || t == "--emit=stdout")
            {
                Verdict::new(Action::Verify, "cargo", "cargo fmt --check")
            } else {
                Verdict::new(Action::Mutate, "cargo", "cargo fmt rewrites sources")
            }
        }
        "add" | "new" | "init" | "update" | "upgrade" | "publish" | "yank" | "install"
        | "search" | "owner" | "git" => {
            Verdict::new(Action::Mutate, "cargo", format!("cargo {}", sub))
        }
        "" => Verdict::new(Action::Neutral, "cargo", "no cargo subcommand"),
        other => Verdict::new(
            Action::Neutral,
            "cargo",
            format!("cargo `{}` not classified", other),
        ),
    }
}

fn classify_container_cli(program: &str, tokens: &[String]) -> Verdict {
    let sub = tokens
        .iter()
        .skip(1)
        .find(|t| !t.starts_with('-'))
        .cloned()
        .unwrap_or_default();
    match (program, sub.as_str()) {
        (_, "get" | "describe" | "logs" | "list" | "ps" | "images" | "top" | "status" | "diff") => {
            Verdict::new(
                Action::Inspect,
                program,
                format!("{} {} only reads", program, sub),
            )
        }
        (
            _,
            "apply" | "delete" | "rm" | "run" | "exec" | "create" | "start" | "stop" | "restart"
            | "push" | "pull" | "build" | "compose" | "up" | "down" | "set" | "patch" | "rollout"
            | "scale" | "label" | "annotate" | "expose",
        ) => Verdict::new(
            Action::Mutate,
            program,
            format!("{} {} changes state", program, sub),
        ),
        _ => Verdict::new(
            Action::Neutral,
            program,
            format!("{} `{}` not classified", program, sub),
        ),
    }
}

fn classify_node_pm(program: &str, tokens: &[String]) -> Verdict {
    let sub = tokens
        .iter()
        .skip(1)
        .find(|t| !t.starts_with('-'))
        .cloned()
        .unwrap_or_default();
    match sub.as_str() {
        "test" | "run" | "lint" | "tsc" | "start" => {
            if sub == "run" {
                // `npm run <script>`: the script body is unknown, stay neutral.
                Verdict::new(
                    Action::Neutral,
                    program,
                    "npm run executes an opaque script",
                )
            } else {
                Verdict::new(Action::Verify, program, format!("{} {}", program, sub))
            }
        }
        "ls" | "list" | "outdated" | "why" | "info" | "view" | "config" | "root" | "bin" => {
            Verdict::new(
                Action::Inspect,
                program,
                format!("{} {} only reads", program, sub),
            )
        }
        "install" | "i" | "add" | "ci" | "update" | "upgrade" | "remove" | "uninstall" | "link"
        | "unlink" | "publish" | "init" | "pack" | "dedupe" | "prune" => Verdict::new(
            Action::Mutate,
            program,
            format!("{} {} changes dependencies", program, sub),
        ),
        other => Verdict::new(
            Action::Neutral,
            program,
            format!("{} `{}` not classified", program, other),
        ),
    }
}

fn classify_pip(tokens: &[String]) -> Verdict {
    let sub = tokens
        .iter()
        .skip(1)
        .find(|t| !t.starts_with('-'))
        .cloned()
        .unwrap_or_default();
    match sub.as_str() {
        "list" | "show" | "freeze" | "check" => {
            Verdict::new(Action::Inspect, "pip", "pip only reads")
        }
        "install" | "uninstall" | "download" | "wheel" => {
            Verdict::new(Action::Mutate, "pip", format!("pip {}", sub))
        }
        other => Verdict::new(
            Action::Neutral,
            "pip",
            format!("pip `{}` not classified", other),
        ),
    }
}

fn classify_go(tokens: &[String]) -> Verdict {
    let sub = tokens
        .iter()
        .skip(1)
        .find(|t| !t.starts_with('-'))
        .cloned()
        .unwrap_or_default();
    match sub.as_str() {
        "test" | "vet" => Verdict::new(Action::Verify, "go", format!("go {}", sub)),
        "build" | "install" | "run" | "generate" | "get" | "mod" | "clean" => {
            if sub == "build" || sub == "generate" {
                Verdict::new(Action::Verify, "go", format!("go {}", sub))
            } else {
                Verdict::new(Action::Mutate, "go", format!("go {}", sub))
            }
        }
        "list" | "env" | "version" => Verdict::new(Action::Inspect, "go", "go only reads"),
        other => Verdict::new(
            Action::Neutral,
            "go",
            format!("go `{}` not classified", other),
        ),
    }
}

fn classify_module(module: &str, verb: Option<&str>) -> Verdict {
    match module {
        "pytest" => Verdict::new(Action::Verify, "python", "python -m pytest"),
        "unittest" => Verdict::new(Action::Verify, "python", "python -m unittest"),
        "pip" => match verb {
            Some("list") | Some("show") | Some("freeze") | Some("check") => {
                Verdict::new(Action::Inspect, "python", "python -m pip only reads")
            }
            Some(_) => Verdict::new(
                Action::Mutate,
                "python",
                "python -m pip changes the environment",
            ),
            None => Verdict::new(
                Action::Neutral,
                "python",
                "python -m pip with unknown arguments",
            ),
        },
        other => Verdict::new(
            Action::Neutral,
            "python",
            format!("python -m {} not classified", other),
        ),
    }
}

/// The script passed to `bash -c` / `sh -lc` and friends.
fn shell_script_arg(tokens: &[String]) -> Option<String> {
    let mut iter = tokens.iter().skip(1);
    while let Some(token) = iter.next() {
        if token == "-c" || token == "--command" {
            return iter.next().cloned();
        }
        if token.starts_with('-') && !token.starts_with("--") && token.contains('c') {
            // Bundled short flags such as `-lc` or `-euc`.
            return iter.next().cloned();
        }
    }
    None
}

/// The first real subcommand of a git/hg/svn invocation, skipping global flags.
fn vcs_subcommand(tokens: &[String]) -> Option<String> {
    let mut idx = 1;
    while idx < tokens.len() {
        let token = &tokens[idx];
        if !token.starts_with('-') {
            return Some(token.clone());
        }
        // Global options that consume the next argument.
        if matches!(
            token.as_str(),
            "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
        ) {
            idx += 2;
        } else {
            idx += 1;
        }
    }
    None
}

fn flag_value(tokens: &[String], flag: &str) -> Option<String> {
    let mut iter = tokens.iter().skip(1).peekable();
    while let Some(token) = iter.next() {
        if token == flag {
            if let Some(value) = iter.next() {
                return Some(value.clone());
            }
            return None;
        }
        if let Some(rest) = token.strip_prefix(&format!("{}=", flag)) {
            return Some(rest.to_string());
        }
    }
    None
}

fn leading_program(tokens: &[String]) -> Option<String> {
    let mut idx = 0usize;
    for _ in 0..8 {
        while idx < tokens.len() && is_assignment(&tokens[idx]) {
            idx += 1;
        }
        let raw = tokens.get(idx)?.clone();
        if is_shell_keyword(&raw) {
            idx += 1;
            continue;
        }
        let name = basename(&raw);
        if WRAPPERS.contains(&name.as_str()) {
            idx += 1;
            while idx < tokens.len() && is_wrapper_option(&tokens[idx]) {
                idx += 1;
            }
            continue;
        }
        return Some(name);
    }
    None
}

fn is_wrapper_option(token: &str) -> bool {
    if token.starts_with('-') {
        return true;
    }
    // `timeout 5 cmd`, `nice -n 10 cmd`
    !token.is_empty()
        && token
            .chars()
            .all(|c| c.is_ascii_digit() || c == ':' || c == '.')
}

fn is_assignment(token: &str) -> bool {
    let mut chars = token.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    let mut saw_equals = false;
    for c in chars {
        if c == '=' {
            saw_equals = true;
            break;
        }
        if !(c.is_ascii_alphanumeric() || c == '_') {
            return false;
        }
    }
    saw_equals
}

fn basename(path: &str) -> String {
    let trimmed = path.trim_start_matches("./");
    match trimmed.rfind('/') {
        Some(idx) => trimmed[idx + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

/// Split on unquoted shell separators, keeping quoting state so that
/// `grep 'a|b'` is not torn apart.
///
/// Heredoc bodies come back separately: the lines between `<<MARK` and `MARK`
/// are stdin for the program on the introducer line, not shell commands. Leaving
/// them in the segment stream would judge `open(f, "w")` as a redirection and
/// `print(a > b)` as a write, and it would hide the one question that matters -
/// whether the agent edited something through stdin.
fn split_segments(command: &str) -> (Vec<String>, Vec<String>) {
    let chars: Vec<char> = command.chars().collect();
    let mut segments: Vec<String> = Vec::new();
    let mut bodies: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    // Heredoc markers whose body starts on the next line.
    let mut pending: Vec<String> = Vec::new();
    let mut index = 0usize;

    while index < chars.len() {
        let c = chars[index];
        if escaped {
            current.push(c);
            escaped = false;
            index += 1;
            continue;
        }
        if let Some(open) = quote {
            current.push(c);
            if c == open {
                quote = None;
            } else if c == '\\' && open == '"' {
                escaped = true;
            }
            index += 1;
            continue;
        }
        match c {
            '\\' => {
                current.push(c);
                escaped = true;
                index += 1;
            }
            '\'' | '"' => {
                current.push(c);
                quote = Some(c);
                index += 1;
            }
            '<' if chars.get(index + 1) == Some(&'<') && chars.get(index + 2) == Some(&'<') => {
                // `<<<` is a here-string: one word of stdin, no body to split out.
                current.push_str("<<<");
                index += 3;
            }
            '<' if chars.get(index + 1) == Some(&'<') => match heredoc_marker(&chars, index) {
                Some((marker, next)) => {
                    current.push_str("<<");
                    if !marker.is_empty() {
                        pending.push(marker);
                    }
                    index = next;
                }
                None => {
                    current.push(c);
                    index += 1;
                }
            },
            '(' => {
                current.push(c);
                index += 1;
            }
            ')' => {
                current.push(c);
                index += 1;
            }
            '\n' | '\r' if !pending.is_empty() => {
                // The line that opened the heredocs ends here; the lines below
                // it belong to those heredocs.
                let markers = std::mem::take(&mut pending);
                push_segment(&mut current, &mut segments);
                index += 1;
                for marker in &markers {
                    bodies.push(heredoc_body(&chars, &mut index, marker));
                }
            }
            '|' | '&' | ';' | '\n' | '\r' => {
                push_segment(&mut current, &mut segments);
                index += 1;
            }
            _ => {
                current.push(c);
                index += 1;
            }
        }
    }
    push_segment(&mut current, &mut segments);
    (segments, bodies)
}

fn push_segment(current: &mut String, segments: &mut Vec<String>) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        segments.push(trimmed.to_string());
    }
    current.clear();
}

/// Read a heredoc introducer at `start` and return its marker together with the
/// index to resume from. `None` when what follows is not a marker (`<<<`
/// here-strings are rejected by the caller, `<<` with no word is not a heredoc).
fn heredoc_marker(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut index = start + 2;
    while index < chars.len() && (chars[index] == ' ' || chars[index] == '\t') {
        index += 1;
    }
    // `<<-EOF`: the dash asks the shell to strip leading tabs from the body and
    // the terminator; it is not part of the name.
    if chars.get(index) == Some(&'-') {
        index += 1;
    }
    let quote = match chars.get(index) {
        Some('&') => return None,
        Some(&q) if q == '\'' || q == '"' => Some(q),
        _ => None,
    };
    if quote.is_some() {
        index += 1;
    }
    let mut marker = String::new();
    while index < chars.len() && !chars[index].is_whitespace() {
        marker.push(chars[index]);
        index += 1;
    }
    if marker.is_empty() {
        return None;
    }
    // The closing quote of `<<'EOF'` came off the end of the scanned word.
    if let Some(quote) = quote {
        if marker.ends_with(quote) {
            marker.pop();
        } else if chars.get(index) == Some(&quote) {
            index += 1;
        }
    }
    Some((marker, index))
}

/// Consume the lines that form one heredoc body, starting at `index` (the first
/// character of the line below the introducer). `index` is left pointing at
/// whatever follows the terminator, so a command chained onto the terminator
/// line (`EOF; cat notes.txt`) is still classified as shell.
fn heredoc_body(chars: &[char], index: &mut usize, marker: &str) -> String {
    let mut body = String::new();
    let mut cursor = *index;

    while cursor < chars.len() {
        let line_start = cursor;
        let mut line = String::new();
        while cursor < chars.len() && chars[cursor] != '\n' && chars[cursor] != '\r' {
            line.push(chars[cursor]);
            cursor += 1;
        }
        let trimmed = line.trim();
        if trimmed == marker {
            *index = (cursor + 1).min(chars.len());
            return body;
        }
        if let Some(rest) = trimmed.strip_prefix(marker) {
            // `EOF; cat notes.txt`: the heredoc ends at the marker and the rest
            // of the line is ordinary shell again.
            if rest.is_empty() || rest.starts_with([';', '|', '&', ')', ' ']) {
                let indent = line.chars().count() - line.trim_start().chars().count();
                *index = line_start + indent + marker.chars().count();
                return body;
            }
        }
        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(&line);
        if cursor < chars.len() {
            cursor += 1; // step over the newline
        }
    }
    // Unterminated heredoc: a shell would swallow the rest of the input.
    *index = chars.len();
    body
}

/// Quote-aware whitespace tokenizer. Quoted runs stay together as one token.
fn tokenize(segment: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for c in segment.chars() {
        if escaped {
            current.push(c);
            escaped = false;
            in_token = true;
            continue;
        }
        if let Some(q) = quote {
            current.push(c);
            if c == q {
                quote = None;
            } else if c == '\\' && q == '"' {
                escaped = true;
            }
            continue;
        }
        match c {
            '\\' => {
                current.push(c);
                escaped = true;
                in_token = true;
            }
            '\'' | '"' => {
                quote = Some(c);
                in_token = true;
            }
            c if c.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            _ => {
                current.push(c);
                in_token = true;
            }
        }
    }
    if in_token {
        tokens.push(current);
    }
    tokens
}

/// Return the first redirection target that actually writes somewhere that
/// matters. `/dev/null`, duplicated file descriptors and `/dev/std*` are ignored.
fn meaningful_redirect(segment: &str) -> Option<String> {
    let chars: Vec<char> = segment.chars().collect();
    let mut index = 0usize;
    let mut quote: Option<char> = None;

    while index < chars.len() {
        let c = chars[index];
        if let Some(open) = quote {
            if c == open {
                quote = None;
            }
            index += 1;
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                index += 1;
            }
            '\\' => index += 2,
            '>' => match redirect_target(&chars, index + 1) {
                Some((text, next)) => match normalise_target(&text) {
                    Some(target) => return Some(target),
                    None => index = next,
                },
                None => index += 1,
            },
            _ => index += 1,
        }
    }
    None
}

/// Collect the token right after an unquoted `>`, returning it together with the
/// index to resume scanning from.
fn redirect_target(chars: &[char], start: usize) -> Option<(String, usize)> {
    let mut index = start;
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    let mut text = String::new();
    while index < chars.len() {
        let c = chars[index];
        if c.is_whitespace() || c == '>' || c == '<' || c == ';' {
            break;
        }
        // `>&1`: the descriptor follows immediately after the `>`.
        if c == '&' {
            break;
        }
        text.push(c);
        index += 1;
    }
    if text.is_empty() {
        return None;
    }
    Some((text, index))
}

/// Decide whether a redirection target is a real write.
fn normalise_target(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Quoted targets: `cat f > "out file.txt"`.
    let unquoted: String = trimmed.trim_matches('\'').trim_matches('"').to_string();
    if unquoted.is_empty() {
        return None;
    }
    // Strip a leading descriptor number: `2>file`, `2>>file`.
    let stripped: String = unquoted
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .to_string();
    if stripped.is_empty() {
        return None;
    }
    // `>&1`, `2>&2`: descriptor duplication, nothing on disk changes.
    if stripped.starts_with('&') && stripped.chars().skip(1).all(|c| c.is_ascii_digit()) {
        return None;
    }
    if stripped == "/dev/null"
        || stripped.starts_with("/dev/fd/")
        || stripped.starts_with("/dev/std")
    {
        return None;
    }
    Some(stripped)
}

/// The guard must never police the agent's own bookkeeping files: FreeHand lets
/// the model read and edit its transcript, and blocking that would be a
/// self-inflicted deadlock.
fn touches_agent_runtime(command: &str) -> bool {
    command.contains(".freehand") || command.contains("momentum-guard")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(command: &str) -> Action {
        classify(command).action
    }

    #[test]
    fn recognises_read_only_inspection() {
        for cmd in [
            "cat src/main.rs",
            "rg -n TODO src",
            "ls -la",
            "find . -name '*.rs'",
            "git status --porcelain",
            "git diff HEAD -- src",
            "head -20 README.md",
            "wc -l src/*.rs",
        ] {
            assert_eq!(
                action(cmd),
                Action::Inspect,
                "expected inspect for {:?}",
                cmd
            );
        }
    }

    #[test]
    fn pipelines_are_inspect_when_all_parts_read() {
        assert_eq!(action("cat Cargo.toml | grep version"), Action::Inspect);
        assert_eq!(action("ls | head -5"), Action::Inspect);
        assert_eq!(action("grep -rn foo . && echo done"), Action::Inspect);
    }

    #[test]
    fn a_pipeline_that_runs_the_tests_is_not_an_inspection() {
        // A pipeline is judged as a whole: `tail` reads the *output* of the test
        // run, not the tree, so the run must dominate the trailing read.
        for cmd in [
            "python3 -m unittest discover -s tests -t .",
            "python3 -m unittest discover -s tests -t . 2>&1 | tail -40",
            "python3 -m unittest discover -s tests 2>&1 | tail -60",
            "git status --porcelain && python3 -m unittest discover -s tests | tail -20",
            "pytest -q | tail -30",
            "cargo test 2>&1 | tail -20",
            "cargo test && cat src/main.rs",
        ] {
            assert_eq!(action(cmd), Action::Verify, "expected verify for {:?}", cmd);
        }
        // The tail alone is still just a read.
        assert_eq!(action("tail -40 out.txt"), Action::Inspect);
    }

    #[test]
    fn a_heredoc_that_writes_is_an_edit() {
        // `python3 - <<'PY'` is how agents patch files now: the body is stdin for
        // the introducer, and an agent that edits through it must not be told it
        // has been circling.
        for cmd in [
            "python3 - <<'PY'\nimport pathlib\npathlib.Path('notes.txt').write_text('hi')\nPY",
            "python3 - <<'PY'\ns = open('a.py').read()\nopen('a.py', 'w').write(s)\nPY\ncat a.py",
            "python3 - <<'PY'\nimport shutil\nshutil.copy('a.txt', 'b.txt')\nPY",
            "python3 - <<'PY'\nimport os\nos.remove('build')\nPY",
            "python3 - <<'PY'\nopen('notes.txt', 'a').write('more')\nPY",
            // `r+` / `rb+` are read/write, not read-only: `+` makes the mode
            // write-capable even when it starts with `r`.
            "python3 - <<'PY'\nopen('a.py', 'r+').read()\nPY",
            "python3 - <<'PY'\nopen('a.py', \"rb+\").read()\nPY",
            "python3 - <<'PY'\nopen('a.py', mode='r+').read()\nPY",
            "python3 - <<'PY'\nopen('a.py', mode=\"rb+\").read()\nPY",
            "sh <<'EOF'\nrm -rf build\nmkdir dist\nEOF",
            "cat > notes.txt <<'EOF'\nhello\nEOF\ncat notes.txt",
        ] {
            assert_eq!(action(cmd), Action::Mutate, "expected mutate for {:?}", cmd);
        }
    }

    #[test]
    fn a_heredoc_that_only_reads_is_not_an_edit() {
        for cmd in [
            "python3 - <<'PY'\nprint(open('a.py').read())\nPY",
            // 'a.txt' is a filename, not a write mode.
            "python3 - <<'PY'\nprint(open('a.txt').read())\nPY",
            // Explicit read modes stay read-only; only `+` (or w/a/x) writes.
            "python3 - <<'PY'\nprint(open('a.py', 'r').read())\nPY",
            "python3 - <<'PY'\nprint(open('a.py', 'rb').read())\nPY",
            "python3 - <<'PY'\nprint(open('a.py', 'rt').read())\nPY",
            "python3 - <<'PY'\nprint(open('a.py', mode='r').read())\nPY",
            "python3 - <<'PY'\nprint(open('a.py', mode='rb').read())\nPY",
            "cat <<'EOF'\nhello world\nEOF",
            "grep foo <<'EOF'\nline one\nEOF",
        ] {
            assert_ne!(
                action(cmd),
                Action::Mutate,
                "expected no mutation for {:?}",
                cmd
            );
        }
    }

    #[test]
    fn write_mode_detection_counts_plus_in_any_position() {
        for mode in ["w", "a", "x", "wb", "r+", "rb+", "rt+", "w+", "a+", "x+"] {
            assert!(
                is_write_mode(&format!("'{mode}'")),
                "expected write mode for {mode:?}"
            );
        }
        for mode in ["r", "rb", "rt", "br", "", "a.txt", "w2"] {
            assert!(
                !is_write_mode(&format!("'{mode}'")),
                "expected read-only / non-mode for {mode:?}"
            );
        }
    }

    #[test]
    fn heredoc_bodies_are_not_judged_as_shell() {
        // Inside a heredoc body `open(f, "w")` is a call and `total > 5` is a
        // comparison; reading the body as shell would invent a redirection.
        let cmd = "python3 - <<'PY'\nif total > 5:\n    print(open('f.txt').read())\nPY";
        assert_ne!(action(cmd), Action::Mutate);
    }

    #[test]
    fn heredoc_bodies_are_split_out_of_the_segment_stream() {
        let (segments, bodies) = split_segments("python3 - <<'PY'\nprint(1)\nPY\ncat notes.txt");
        assert_eq!(
            segments,
            vec!["python3 - <<".to_string(), "cat notes.txt".to_string()]
        );
        assert_eq!(bodies, vec!["print(1)".to_string()]);

        // A command chained onto the terminator line is still shell.
        let (segments, _) = split_segments("cat <<'EOF'\nbody\nEOF; cat notes.txt");
        assert_eq!(
            segments,
            vec!["cat <<".to_string(), "cat notes.txt".to_string()]
        );

        // An unterminated heredoc swallows the rest of the input, like a shell.
        let (segments, bodies) = split_segments("cat <<'EOF'\nnever closed");
        assert_eq!(segments, vec!["cat <<".to_string()]);
        assert_eq!(bodies, vec!["never closed".to_string()]);

        // `<<<` is a here-string, not a heredoc.
        let (segments, bodies) = split_segments("sort <<< 'b a'");
        assert_eq!(segments, vec!["sort <<< 'b a'".to_string()]);
        assert!(bodies.is_empty());
    }

    #[test]
    fn mutations_reset_regardless_of_readers() {
        assert_eq!(action("cat a.txt && rm a.txt"), Action::Mutate);
        assert_eq!(action("sed -i 's/a/b/' src/main.rs"), Action::Mutate);
        assert_eq!(action("echo hi > notes.txt"), Action::Mutate);
        assert_eq!(action("cat notes.txt >> notes.txt"), Action::Mutate);
        assert_eq!(action("git commit -m 'wip'"), Action::Mutate);
        assert_eq!(action("git add -A && git commit -m x"), Action::Mutate);
        assert_eq!(action("cargo add serde"), Action::Mutate);
        assert_eq!(action("npm install"), Action::Mutate);
        assert_eq!(action("cargo fmt"), Action::Mutate);
        assert_eq!(action("mkdir -p src/hooks"), Action::Mutate);
    }

    #[test]
    fn redirection_to_dev_null_or_fd_is_not_a_write() {
        assert_eq!(action("rg foo > /dev/null"), Action::Inspect);
        assert_eq!(action("ls 2>&1 | cat"), Action::Inspect);
        assert_eq!(action("cat f 1>&2"), Action::Inspect);
    }

    #[test]
    fn verification_runs_are_never_blocked() {
        assert_eq!(action("cargo test"), Action::Verify);
        assert_eq!(action("cargo check --all-targets"), Action::Verify);
        assert_eq!(action("cargo clippy"), Action::Verify);
        assert_eq!(action("cargo fmt --check"), Action::Verify);
        assert_eq!(action("pytest -q"), Action::Verify);
        assert_eq!(action("python3 -m pytest tests"), Action::Verify);
        assert_eq!(action("npm test"), Action::Verify);
        assert_eq!(action("make test"), Action::Verify);
    }

    #[test]
    fn unknown_commands_are_neutral_and_allowed() {
        assert_eq!(action("node build.js"), Action::Neutral);
        assert_eq!(action("python3 train.py --lr 0.1"), Action::Neutral);
        assert_eq!(action("./deploy.sh"), Action::Neutral);
        assert_eq!(action(""), Action::Neutral);
        assert_eq!(action("   "), Action::Neutral);
    }

    #[test]
    fn wrappers_and_env_assignments_are_seen_through() {
        assert_eq!(action("sudo rg todo"), Action::Inspect);
        assert_eq!(action("FOO=1 cat file"), Action::Inspect);
        assert_eq!(action("/usr/bin/grep -n x y"), Action::Inspect);
        assert_eq!(action("timeout 30 ls"), Action::Inspect);
        assert_eq!(action("bash -c 'git status'"), Action::Inspect);
        assert_eq!(action("bash -c 'rm -rf /tmp/x'"), Action::Mutate);
    }

    #[test]
    fn quoted_separators_do_not_split_segments() {
        assert_eq!(action("grep 'a|b' file"), Action::Inspect);
        assert_eq!(action("grep 'x;y' file"), Action::Inspect);
        // A pipe inside quotes must not hide a later mutation.
        assert_eq!(action("grep 'a|b' file && rm file"), Action::Mutate);
    }

    #[test]
    fn agent_runtime_files_are_never_policed() {
        assert_eq!(
            action("cat /home/agent/.freehand/sessions/x/transcript.json"),
            Action::Neutral
        );
        assert_eq!(action("cat ~/.freehand/config.json"), Action::Neutral);
    }

    #[test]
    fn git_global_options_do_not_confuse_the_subcommand() {
        assert_eq!(action("git -C /repo status"), Action::Inspect);
        assert_eq!(action("git --no-pager log -1"), Action::Inspect);
        assert_eq!(action("git -c core.pager=cat diff"), Action::Inspect);
        assert_eq!(action("git checkout -- src/main.rs"), Action::Mutate);
        assert_eq!(action("git push"), Action::Mutate);
    }

    #[test]
    fn classify_reports_a_reason() {
        let verdict = classify("cat README.md");
        assert_eq!(verdict.program, "cat");
        assert!(verdict.reason.contains("read-only"), "{}", verdict.reason);
    }
}
