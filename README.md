# momentum-guard-freehand

A FreeHand lifecycle hook that stops an agent from **reading its way in circles**.

Small open-weight models on FreeHand often burn a whole turn on `cat`, `grep`,
`ls` and `rg`: the agent re-reads files it already read, loses the thread, and
never gets to the part where it actually edits something. `momentum-guard` is a
dependency-free Rust binary (about 650 KB, ~1 ms startup) that watches that behaviour and pushes back:

> after N read-only commands without a single file change, further read-only
> commands are refused, and the refusal tells the model exactly what to do
> instead (make an edit, or state the plan).

It is installed as a FreeHand hook, so nothing in the agent's prompt or harness
needs to change.

```
$ momentum-guard pre            # exit 1, message on stderr -> FreeHand refuses the command

MOMENTUM GUARD blocked this command: 6 read-only commands in a row with no file
changes.
Last inspection was `rg -n "fn main" src` (read-only inspection: rg).

Recent inspections, none of which changed the workspace:
  1. cat src/main.rs
  2. sed -n '1,40p' Cargo.toml
  3. rg -n "struct" src
  4. ls src
  5. cat Cargo.toml

Make the change now and read again afterwards: edit or create a file, apply a
patch, or run the tests to confirm what you already believe. Reading more of the
same tree cannot move the task forward.

Limits: 5 consecutive inspections, 15 total since the last change (MOMENTUM_THRESHOLD / MOMENTUM_HARD_CAP).
Bypass if this is a false positive: MOMENTUM_GUARD_DISABLE=1 momentum-guard reset
```

## What it does

Every `bash` call FreeHand makes goes through two hooks:

| Hook | Command | Behaviour |
| --- | --- | --- |
| `pre_bash` | `momentum-guard pre` | classify the command; refuse it if it is a pure inspection and the agent has inspected too much without changing anything |
| `post_bash` | `momentum-guard post` | fingerprint the workspace; if file contents changed, clear the counters |
| `post_turn` | `momentum-guard post-turn` | optional: clear the counters at the end of every turn (`MOMENTUM_GUARD_RESET_ON_TURN=1`) |

Only **inspections** can be blocked. Every other command class always passes:

| Class | Examples | Effect |
| --- | --- | --- |
| `inspect` | `ls`, `cat`, `rg`, `grep`, `head`, `sed -n`, `find`, `wc`, `diff`, `git status/diff/log/show`, `cargo tree` | counted, can be blocked |
| `verify` | `cargo test`, `cargo check`, `cargo clippy`, `pytest`, `go test`, `npm test`, `cargo fmt --check` | always allowed, not counted |
| `mutate` | `sed -i`, `echo > file`, `rm`, `mv`, `mkdir`, `cp`, `touch`, `patch`, `tee`, `git add/commit/push`, `cargo add`, `pip install` | always allowed, **resets the counter immediately** |
| `neutral` | anything the guard does not recognise | always allowed, does not reset the counter |

A command is judged **as a whole**, not segment by segment: the most progressive
part of it wins.

* `python3 -m unittest discover -s tests 2>&1 | tail -40` is a test run - the
  `tail` reads the *output*, not the tree - so it is never counted or blocked.
* `git status --porcelain && pytest -q` is a test run for the same reason.
* `sed -i s/a/b/ f.rs && cat f.rs` is an edit: the counter resets immediately.
* A heredoc body is stdin for the program it is fed to, so it is read as what it
  is rather than as shell. `python3 - <<'PY'` whose body writes a file is an
  edit - which is how agents patch files now - and resets the counter; a body
  that only reads is not progress, but is never blocked either.

Two rules matter for the design:

1. **Fail open.** If the payload cannot be parsed, `git` is missing, the state
   file is corrupt, the workspace cannot be inspected, the guard panics, or a
   timeout is hit, the command is allowed. A guard that wedges an agent is worse
   than no guard.
2. **Only inspections are blocked.** Tests, builds, edits, deletes and
   `git push` are never refused, whatever the counter says.

## Progress is measured by file contents, not by `git status`

The naive version of this hook hashes `git status --porcelain`. That is broken
for the exact case the guard exists for: once `README.md` is modified, its
status line stays ` M README.md` forever, so a second, third, tenth edit looks
identical to the first and the counter never resets.

`momentum-guard` therefore fingerprints the **contents** of the paths git reports
as changed or untracked:

```
git status --porcelain  ->  list of paths  ->  hash of (path, size, mtime, content)
```

* `git status --porcelain` gives the candidate set; a bounded directory walk
  (used when the directory is not a git repository) gives it as a fallback.
* Files are hashed up to a budget: `MOMENTUM_MAX_FILES` files (default 400),
  `MOMENTUM_GUARD_BUDGET_MS` milliseconds (default 700), and files above 1 MiB
  are sampled (head + tail) instead of read in full.
* Generated directories (`target`, `node_modules`, `.git`, `dist`, `build`,
  `__pycache__`, `.venv`, ...) are skipped, and the list is configurable with
  `MOMENTUM_GUARD_SKIP_DIRS`.
* The walk is capped at 20 000 entries, so a monstrous tree cannot make the hook
  slow.
* If fingerprinting is impossible (no `git`, no read permission, budget blown),
  the fingerprint is `unavailable` and **the counters are left alone** - a guard
  hiccup must not look like progress.

### Which directory counts

The workspace is the `cwd` the payload reports. When that path does not exist
the guard falls back to the directory the hook process itself was started in:
`freehand --json -p` attaches its hooks before the session config is loaded, so
a headless payload can carry the default workdir (`/app`) no matter where the
agent works. Trusting that would collapse every project into one state file and
leave the fingerprint permanently unavailable.

If neither directory can be inspected, the guard has no evidence that the agent
stopped making progress, so it allows the command instead of blocking on an
assumption.

## Installation

```sh
./install.sh                # build release, install the binary, wire the hooks
./install.sh --no-config    # only install the binary
./uninstall.sh              # remove the hook entries and the binary
```

`install.sh`:

1. builds `target/release/momentum-guard` with `cargo` (no crates.io access
   needed: the crate has zero dependencies);
2. copies it to `~/.freehand/bin/momentum-guard`;
3. adds the two hook entries to `~/.freehand/config.json`, backing the file up
   to `~/.freehand/config.json.bak-<timestamp>` first and leaving every other
   key untouched.

`examples/freehand-hooks.json` shows the resulting config shape if you would
rather wire it by hand.

The wiring is idempotent: re-running the installer replaces the momentum-guard
entries without duplicating them, and does not touch hooks belonging to other
tools.

## Configuration

Environment variables (each hook invocation is a fresh process, so these can be
set per-project or per-shell):

| Variable | Default | Meaning |
| --- | --- | --- |
| `MOMENTUM_THRESHOLD` | `5` | consecutive inspections before blocking |
| `MOMENTUM_HARD_CAP` | `15` | total inspections since the last change (blocks even when `neutral` commands are interleaved) |
| `MOMENTUM_STALE_SECS` | `21600` | counters older than this are ignored |
| `MOMENTUM_MAX_FILES` | `400` | file budget per fingerprint |
| `MOMENTUM_GUARD_BUDGET_MS` | `700` | wall-clock budget per fingerprint |
| `MOMENTUM_GUARD_SKIP_DIRS` | built-in list | extra directory names to skip |
| `MOMENTUM_STATE_DIR` | `$XDG_STATE_HOME/momentum-guard` | where counters live |
| `MOMENTUM_GUARD_CONFIG` | `$XDG_CONFIG_HOME/momentum-guard/config.json` | JSON config file |
| `MOMENTUM_GUARD_OUTPUT` | `stderr` | `stdout` also works, for harnesses that only show stdout |
| `MOMENTUM_GUARD_RESET_ON_TURN` | `0` | reset the counter on `post_turn` |
| `MOMENTUM_GUARD_DISABLE` | unset | `1` turns the guard off completely |
| `MOMENTUM_GUARD_DEBUG` | unset | `1` logs every decision to stderr |

A JSON config file works the same way, for machines where env vars are awkward:

```json
{
  "threshold": 4,
  "hard_cap": 12,
  "reset_on_turn": true,
  "verbose": false
}
```

State lives in `~/.local/state/momentum-guard/<project>.state` - one line per
field, keyed by the canonicalised project path plus a session id, so two
projects (or two sessions in the same project) never share counters.

## Debugging without the agent

```sh
momentum-guard classify 'cat src/main.rs | rg "fn main"'   # -> inspect
momentum-guard classify 'sed -i s/a/b/ src/main.rs'        # -> mutate
momentum-guard fingerprint /data/workspace                 # -> hash: 8f21...
momentum-guard state                                       # -> current counters
momentum-guard reset                                       # -> clear the counters
momentum-guard doctor                                      # -> thresholds, state dir, git
```

`examples/demo.sh` replays a whole session against a scratch directory and shows
the guard blocking the sixth read and letting the edit through.

## Why a hook and not a prompt rule

* Prompt rules decay: the model forgets them after a few turns, exactly when
  context pressure is highest.
* A hook is deterministic and free: the binary starts in ~1 ms, has no
  dependencies, and the `pre_bash` path only reads a small state file.
* The refusal is *actionable*: the model gets told what happened and what to do,
  instead of a silent timeout.

## Limitations

* The guard sees `bash` only. It cannot see tool calls that never touch the
  shell, and it cannot see edits made outside the project directory.
* Classification is command-line based, not semantic. A model that hides reads
  inside `python3 -c 'open("f").read()'` is classified `neutral` and is allowed
  (fail open). Adding patterns to `INSPECTORS` / `MUTATORS` in `src/classify.rs`
  is a one-line change.
* Heredoc bodies are matched against a list of write APIs (`open(..., "w")`,
  `Path.write_text`, `shutil.move`, ...) and mutating programs, never executed.
  A body that writes in a way the list does not know is `neutral`: allowed, and
  not counted as progress.
* Fingerprints are content-based but path-based: renaming a file changes the
  fingerprint, which is what we want (the agent did something).

## Development

```sh
cargo test          # 38 unit tests + 24 end-to-end tests, no network needed
cargo clippy --all-targets
cargo build --release
```

Layout:

```
src/payload.rs      dependency-free JSON parser + "find this key anywhere" search
src/classify.rs     command-line -> Action (inspect / verify / mutate / neutral)
src/fingerprint.rs  content-aware workspace fingerprint with budgets and fallbacks
src/state.rs        per-project counters, atomic writes, stale-state handling
src/policy.rs       thresholds from JSON config and environment
src/main.rs         hook CLI, block messages, fail-open wrapper
tests/end_to_end.rs drives the real binary the way FreeHand does
```
