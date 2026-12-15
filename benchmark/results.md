# momentum-guard — benchmark results

Measured on 2026-12-15 against the real `freehand` CLI (0.1.5) and a release build of
`momentum-guard` 0.1.0 (`target/release/momentum-guard`, 594,848 bytes, no dependencies).

**Verdict in one line:** the hook is cheap (≈0.7 ms per command, ≈6 ms only when it has to
fingerprint), it does interrupt agents that read in circles, and it never turned a solvable task
into an unsolved one — but two defects surfaced during the run. One is in FreeHand's headless hook
wiring and currently makes the guard's change detection inert; the other is in the guard's command
classifier and accounts for seven of the thirteen blocks.

| | |
|---|---|
| Host | Linux 6.18.56 aarch64, rustc 1.100.1, Python 3.11.2 |
| Agent | `freehand 0.1.5`, headless (`freehand --json -p`), model `Qwen4-35B-A3B-Spark` via `openai-chat` at `127.0.0.1:8090/v1`, `reasoning_effort=xhigh` |
| Guard | `momentum-guard 0.1.0`, defaults: threshold 5 consecutive inspections, hard cap 15, block exit code 1, output on stderr |
| Repo state | `cc82f6a` on `hub/next`; `cargo test --release` 53 passing, `cargo clippy --release --all-targets` clean, `cargo fmt --check` clean |

---

## 1. What was measured

Three things, in this order:

1. **Agent trials** — the same bug-fixing task run through the real CLI with the hook wired in
   (`on`) and without it (`off`), alternating arms, three trials each, on two fixtures of
   different size.
2. **Counterfactual replay** — every recorded session's command list replayed through the real
   hook binary with a clean state, to see what the guard *would* have said and what it costs.
3. **Hook overhead / robustness / installer** — micro-benchmarks of the binary itself, 19
   behavioural scenarios, and `install.sh` run twice against a scratch `FREEHAND_HOME`.

### The task (identical for every trial)

> The test suite of this project is failing. Find out why and fix the code so that every test
> passes. Do not weaken, skip or edit the tests.

### The fixtures

Both are deterministic generators (`benchmark/make_large_fixture.py` and the checked-in
`benchmark/fixture/`); the planted bug is never repaired in the repository — all fixing happened
in throwaway copies under `/tmp`.

| Fixture | Shape | Planted defect | Failing tests |
|---|---|---|---|
| small | 17 `.py` files, 564 lines, 8 modules | `ledger/statements.py:line_total` calls `legacy.convert_with_source_fee` (the archived 2024 fee arithmetic) instead of `ledger.fx.convert_transaction` | 1 of 29 |
| large | 50 `.py` files, 836 lines, 40 region modules + registry, CLI, docs | one of the 40 `ledger/regions/*.py` modules (seed 7 → `rhine`) charges the fee on the source amount instead of the converted amount | 2 of 9 (the per-region pipeline test and the aggregate close total, same root cause) |

The large fixture exists because the small one is too easy: the model solves it in ~10 tool calls
and barely brushes the guard's threshold. Forty indistinguishable region modules force real
search behaviour.

### The harness

`benchmark/run_benchmark.py` (modes `agent`, `replay`, `micro`, `robust`, `installer`):

* alternating arms, one fresh `git init` copy of the fixture per trial;
* per-arm `FREEHAND_HOME`, hooks installed by the real `install.sh --no-build --prefix <home>`;
* per-trial `MOMENTUM_STATE_DIR` so counters cannot leak between trials;
* the project is marked trusted in each arm's config so both arms receive identical
  project instructions;
* after the run: the suite is re-run in the trial's project, `git status` is diffed against the
  pristine fixture, and every bash command is re-classified by the real guard binary.

---

## 2. Agent trials

### 2.1 Small fixture (3 trials per arm)

| metric | on | off |
|---|---|---|
| suite passing | 3 / 3 | 3 / 3 |
| tests edited by the agent | 0 | 0 |
| wall clock, mean / median | 71.5 s / 73.2 s | 70.4 s / 70.2 s |
| model calls | 9.3 | 9.3 |
| tool calls | 11.3 | 11.3 |
| read-only inspections | 9.7 | 9.3 |
| mutations | 1.3 | 1.3 |
| first mutation at call | 8.7 | 9.3 |
| inspections before first mutation | 7.3 | 8.0 |
| **commands blocked** | **7 total (2.3 / trial)** | **0** |
| input tokens, mean | 58,023 | 66,825 |
| output tokens, mean | 3,369 | 3,176 |

Per trial: `on#1` 73.2 s / 4 blocked, `on#2` 76.2 s / 1, `on#3` 65.1 s / 2;
`off#1` 69.7 s, `off#2` 70.2 s, `off#3` 71.3 s — no blocks anywhere.

### 2.2 Large fixture (40 modules, 3 trials per arm)

| metric | on | off |
|---|---|---|
| suite passing | 3 / 3 | 3 / 3 |
| tests edited by the agent | 0 | 0 |
| wall clock, mean / median | 84.3 s / 85.8 s | 69.8 s / 66.8 s |
| model calls | 12.0 | 9.7 |
| tool calls | 13.7 | 13.3 |
| read-only inspections | 10.3 | 10.7 |
| mutations | 3.0 | 1.3 |
| first mutation at call | 8.0 | 10.0 |
| inspections before first mutation | 7.0 | 8.0 |
| **commands blocked** | **6 total (2.0 / trial)** | **0** |
| input tokens, mean | 93,403 | 83,646 |
| output tokens, mean | 4,290 | 3,575 |

Per trial: `on#1` 89.2 s / 1 blocked, `on#2` 85.8 s / 2, `on#3` 77.8 s / 3;
`off#1` 82.5 s, `off#2` 66.8 s, `off#3` 60.0 s.

### 2.3 What the guard actually blocked

Thirteen commands were blocked across the six guarded sessions. Six of them are exactly what the
hook is for — a repeat read of files the agent has already read, with no change in between:

```
on-1  for f in tests/*.py; do echo "=== $f ==="; cat "$f"; done           (second time)
on-1  sed -n '1,60p' tests/test_statements.py && cat tests/test_fx.py     (same files, third time)
on-3  for f in ledger/regions/*.py; do echo "=== $f ==="; cat "$f"; done  (40 modules, second pass)
on-3  python3 -m unittest discover -s tests -t . 2>&1 | tail -40          (a test run, see F4)
on-3  python3 - <<'EOF' … open(p, "w").write(s) … EOF; cat ledger/…      (an edit, see F4)
```

Six of the thirteen blocked commands were test runs and one was an edit — both cases are
classifier gaps, described in F4.

Two blocks per arm on average, i.e. the guard interrupted a ~13-command session twice. It never
prevented a solve: 6/6 guarded trials passed the suite, and no trial touched the tests.

---

## 3. Counterfactual replay

Each recorded session's commands were fed to the real hook binary (fresh state, correct project
cwd) to measure the refusal volume and the per-command hook cost without the agent in the loop.

| fixture | arm | sessions | commands / session | blocks / session | hook ms / command | refusal bytes / session |
|---|---|---|---|---|---|---|
| small | on | 3 | 11.3 | 2.3 | 10.3 ms | 3,056 |
| small | off | 3 | 11.3 | 3.0 | 10.3 ms | 3,940 |
| large | on | 3 | 13.7 | 2.0 | 11.2 ms | 2,469 |
| large | off | 3 | 13.3 | 3.0 | 12.2 ms | 4,025 |

Two readings:

* The hook costs **9–13 ms per bash command** end to end (spawn + stdin parse + classify + state
  I/O). Against a 70–90 s session with 13 commands, that is ~0.15 s of wall clock — noise.
* The `off` sessions would have been blocked *more* than the `on` sessions (9 vs 7 blocks small,
  9 vs 6 large). Unguarded agents read in circles at least as much; the difference is that
  nobody interrupts them. That is the strongest argument for the hook in this dataset.

Caveat: replay runs against the trial's **final** tree, so `post_bash` sees a constant fingerprint
and cannot reproduce mid-session resets. The block *pattern* is faithful; the reset behaviour is
not (see F3 for why that matters).

---

## 4. Hook overhead

`benchmark/run_benchmark.py micro`, 40–100 samples per row, on this host:

| operation | samples | mean | p50 | p90 | p99 |
|---|---|---|---|---|---|
| `/bin/true` (process-spawn floor) | 40 | 0.184 ms | 0.165 | 0.314 | 0.445 |
| `momentum-guard version` | 100 | 0.668 ms | 0.628 | 0.787 | 1.654 |
| `pre`, state already recorded (no fingerprint) | 40 | 0.668 ms | 0.643 | 0.718 | 1.518 |
| `post`, fingerprint of the 17-file fixture | 40 | 6.079 ms | 6.105 | 6.424 | 6.728 |
| `post`, fingerprint of a 5,000-file tree | 40 | 5.590 ms | 5.706 | 6.429 | 7.119 |
| `pre`, inside a 5,000-file tree | 40 | 0.995 ms | 0.918 | 1.438 | 1.877 |
| `classify` | 100 | 0.647 ms | 0.620 | 0.681 | 1.694 |

* The hot path (`pre`) is **0.67 ms** — 3.6× the cost of forking `/bin/true`, against the
  seconds each guarded model call takes.
* Only `post` fingerprints, and it stays under **7.1 ms p99** even on a 5,000-file tree
  (the fingerprint truncates at 400 files and falls back to a walk).
* Nothing comes close to the 5 s hook timeout configured by `install.sh`; the worst observed
  call was 7.1 ms, i.e. **0.14 %** of the budget.

---

## 5. Robustness — 19 / 19 as expected

`benchmark/run_benchmark.py robust` drives the real binary through 19 scenarios. All behaved as
documented. The ones that matter:

| scenario | expected | result |
|---|---|---|
| empty stdin | allow (fail open) | ✅ allow |
| stdin is not JSON | allow | ✅ allow |
| payload without a `command` | allow | ✅ allow |
| 4 MiB+ of stdin | allow, no crash | ✅ allow |
| unknown mode | refuse the invocation, do not block the agent | ✅ |
| corrupt state file | recover, allow | ✅ allow |
| no `git` on `PATH`, streak at the cap | block — git only feeds the fingerprint | ✅ block |
| sixth consecutive read | block, exit 1, message on stderr | ✅ block |
| read at the hard cap | block | ✅ block |
| edit at the cap | allow | ✅ allow |
| test run at the cap | allow | ✅ allow |
| `git push` at the cap | allow | ✅ allow |
| `MOMENTUM_GUARD_DISABLE=1` at the cap | bypass | ✅ allow |
| `MOMENTUM_GUARD_OUTPUT=stdout` | refusal on stdout, exit 1 | ✅ |
| a second session starts | counters reset | ✅ allow |
| counters older than `MOMENTUM_STALE_SECS` | counters reset | ✅ allow |
| the workspace changed | fingerprint change clears the streak | ✅ allow |

Plus the two probes added because of finding F3:

| scenario | expected | result |
|---|---|---|
| real edit, then a read, with the payload cwd set to `/app` (what FreeHand sends) | **block** — the edit is invisible | ✅ block |
| the same edit and read with the payload cwd set to the real project | allow — the fingerprint sees it | ✅ allow |

---

## 6. Installer

`install.sh --no-build --prefix <scratch home>` run twice against a scratch `FREEHAND_HOME`:

| check | result |
|---|---|
| first run / second run exit code | 0 / 0 (idempotent) |
| `pre_bash` entries after two runs | 1 |
| `post_bash` entries after two runs | 1 |
| binary installed and executable | yes |
| `config.json.bak-*` created | exactly one |
| provider / model / api_base preserved | yes |
| five reads then a refusal | 5 allowed, then 3 of 8 refused |

---

## 7. Findings

### F1 — The hook works as advertised, and it is cheap
Six guarded sessions produced thirteen blocks: **six repeat reads** with no intervening change —
the behaviour the hook exists for — plus six piped test runs and one edit-and-display command that
should not have been blocked (F4). Per-command overhead is 0.7 ms (`pre`) to 12 ms (whole hook
process). No trial regressed: 6/6 guarded trials passed the suite with the tests untouched.

### F2 — Firing costs time and tokens, and the cost is visible on the larger fixture
Guarded trials were 21 % slower on the large fixture (84.3 s vs 69.8 s) and used ~10 k more input
tokens (93.4 k vs 83.6 k). The mechanism is straightforward: a refusal costs ~1.2 KB of context
(≈300 tokens) plus a model turn to recover. On the small fixture the guarded arm actually used
*fewer* input tokens (58.0 k vs 66.8 k), so the effect is not monotonic — n=3 per arm, one model,
one task. Treat the large-fixture delta as an upper bound on the price of one false positive, not
as a measured average.

### F3 — DEFECT (FreeHand, not the guard): headless hook payloads carry the wrong cwd
`freehand --json -p` attaches hooks **before** the session config is loaded:

* `runtime/agent.py:712` — `Agent.__init__` sets `self.cfg = dict(DEFAULT_CONFIG)`, whose
  `workdir` is `"/app"`;
* `ui.py:3298-3299` — `run_headless` computes `workdir = agent.cfg.get("workdir") or Path.cwd()`
  and calls `hooks.attach(...)`;
* `runtime/agent.py:1614` — `load_config()` (which reads the session's `config.json`, including
  its real `workdir`) only runs inside `start()`, i.e. inside `agent.run()` at `ui.py:3309`;
* `hooks.py:105` — the payload is built as `{"session": …, "cwd": str(cwd), "command": …}`.

Observed directly: a session whose `config.json` says `workdir=/tmp/probe2/proj` and whose bash
`pwd` returns `/tmp/probe2/proj` still sends `"cwd": "/app"` to both hooks.

Consequences for momentum-guard, all reproduced in this benchmark:

1. every project collapses into one state file (`app-37743c9cb4970535.state`), so counters are
   shared across unrelated repositories;
2. `fingerprint::compute("/app")` returns `Unavailable` (the directory does not exist), so
   `post_bash` returns early and **can never detect a change**;
3. the only thing that resets the counter is a command the classifier calls a mutation, so the
   guard has no way to notice progress that happens through anything else. Every state file the
   guarded trials produced has an empty `fingerprint` and an empty `fingerprint_source`, i.e. the
   guard never once looked at the workspace it was guarding.

The interactive path (`ui.py:1335`, `hooks.attach(self.agent, session_dir, self.cwd)`) passes the
real launch directory, so this is specific to headless runs — which is exactly how CI and
benchmark harnesses drive FreeHand.

### F4 — DEFECT (guard): the verdict is computed over the whole command line
```
python3 -m unittest discover -s tests -t .                       -> verify
python3 -m unittest discover -s tests -t . 2>&1 | tail -40       -> inspect
git status --porcelain && python3 -m unittest … | tail -20       -> inspect
sed -i s/a/b/ f.rs && cat f.rs                                   -> mutate   (correct)
cat > f.rs <<'EOF' … EOF; cat f.rs                               -> mutate   (correct)
python3 patch.py && python3 -m unittest                          -> verify   (correct)
```
Two gaps, both of which cost real blocks in this dataset:

* **A piped test run stops being a test run.** `python3 -m unittest … | tail -40` is `inspect`, so
  it counts towards the streak and can be blocked. Six of the thirteen blocked commands were test
  runs — the one command an agent most needs after an edit.
* **Heredoc bodies are never inspected.** `python3 - <<'EOF'` with a script that writes files is
  `neutral` on its own, and if the agent appends `; cat the-file` — the natural "did it work?"
  tail — the whole line becomes `inspect` and can be blocked. Trial `on#3` (small fixture) had
  exactly that: the agent rewrote `ledger/statements.py` through a Python heredoc and was blocked
  by the command that both made and displayed the change.

Combined with F3 (where nothing else resets the counter), the guard can interrupt an agent that is
doing the right thing.

### F5 — Recommended changes
1. **Fail open when the fingerprint is unavailable.** If the workspace cannot be hashed, the
   guard has no evidence that nothing changed; blocking on that evidence is the wrong default for
   a hook that must never wedge an agent. (This alone would have removed every false block in F3.)
2. **Let the most progressive segment of a chain decide.** A verification or mutation segment
   should dominate the verdict instead of the trailing read, so `… | tail -40`,
   `git status && pytest` and `python3 patch.py; cat out.txt` stay `verify`/`mutate`.
3. **Look inside heredocs.** `python3 - <<'EOF'` whose body writes to the workspace is a mutation;
   today the body is not parsed at all, which is how modern agents edit.
4. Report the FreeHand cwd bug upstream (F3); until then, a guard-side mitigation is to fall back
   to the hook process's own cwd when the payload cwd does not exist.

### F6 — Everything else held up
Malformed input never wedges the agent (19/19 robustness scenarios), the installer is idempotent
and preserves unrelated settings, and the code passes `cargo test`, `clippy` and `fmt` cleanly.

---

## 8. Limitations

* **n = 3 per arm, one model, one task.** Wall-clock and token deltas are indicative, not
  significant; the blocked-command evidence is the reliable part.
* **The model is unusually good at batching reads**, so it sits close to the threshold. A weaker
  model would fire the guard far more often, and F2/F4 would matter more.
* **Replay uses the final tree**, so it cannot reproduce mid-session resets (see §3).
* **FreeHand headless cwd bug (F3)** means the live `on` arm measured the guard in a degraded
  mode: no change detection at all. The block *decisions* are still valid (they depend only on the
  command classifier and the counters), but the resets that would normally cancel them did not
  happen — which is precisely why the false blocks in F3/F4 show up.

---

## 9. Reproducing

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release                                    # target/release/momentum-guard

# agent trials (alternating arms, 3 each)
python3 benchmark/run_benchmark.py agent --fixture small --trials 3 \
        --workdir /tmp/momentum-bench --out /tmp/momentum-bench/results-agent-small.json
python3 benchmark/run_benchmark.py agent --fixture large --modules 40 --seed 7 --trials 3 \
        --timeout 1500 --workdir /tmp/momentum-bench \
        --out /tmp/momentum-bench/results-agent-large.json

# counterfactual replay of a recorded run
python3 benchmark/run_benchmark.py replay \
        --from /tmp/momentum-bench/results-agent-large.json \
        --out /tmp/momentum-bench/results-replay-large.json

# overhead, behaviour, installer
python3 benchmark/run_benchmark.py micro --samples 40 --big-tree-files 5000 \
        --workdir /tmp/momentum-bench --out /tmp/momentum-bench/results-micro.json
python3 benchmark/run_benchmark.py robust --workdir /tmp/rob-check \
        --out /tmp/rob-check/results.json
python3 benchmark/run_benchmark.py installer --workdir /tmp/momentum-bench \
        --out /tmp/momentum-bench/results-installer.json
```

Every run leaves raw JSON behind; the tables above are transcriptions of those files.

## 10. Artifacts

| path | contents |
|---|---|
| `benchmark/run_benchmark.py` | the harness (modes `agent`, `replay`, `micro`, `robust`, `installer`) |
| `benchmark/make_large_fixture.py` | deterministic large-fixture generator (`--modules`, `--seed`) |
| `benchmark/fixture/` | small fixture, bug left planted |
| `benchmark/summarize.py` | turns the result JSON into the tables above |
The raw JSON behind every table is checked in under `benchmark/results/`:

| file | contents |
|---|---|
| `results-agent-small.json` | 3 + 3 trials on the small fixture: metrics, blocked commands, usage |
| `results-agent-large.json` | 3 + 3 trials on the 40-module fixture |
| `results-replay-small.json`, `results-replay-large.json` | replayed sessions, hook cost, refusal bytes |
| `results-micro.json` | overhead distribution |
| `results-installer.json` | installer checks |
| `robustness.json` | 19 robustness scenarios |
