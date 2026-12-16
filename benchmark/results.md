# momentum-guard — benchmark results

Measured on 2026-12-15 against the real `freehand` CLI (0.1.5) and a release build of
`momentum-guard` 0.1.0 (`target/release/momentum-guard`, 594,848 bytes, no dependencies).

**Verdict in one line:** the hook is cheap (≈0.7 ms per command, ≈6 ms only when it has to
fingerprint), it does interrupt agents that read in circles, and it never turned a solvable task
into an unsolved one — but two defects surfaced during the run. One is in FreeHand's headless hook
wiring and currently makes the guard's change detection inert; the other is in the guard's command
classifier and accounts for seven of the thirteen blocks.

**Both are fixed on `hub/next` (2026-12-16); §11 re-measures the guard afterwards.**

**Re-verified on 2026-12-16 from a clean clone of `hub/next` with a freshly installed toolchain (§12): the replay block counts, the classifier, robustness, the installer and the no-regression
result all reproduce exactly; the end-to-end wall-clock deltas do not, in either direction.**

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
  significant; the blocked-command evidence is the reliable part. §12.6 shows the sign of the
  wall-clock delta flipping between three runs of the same comparison, so read the §2.1/§2.2
  and §11.2 timings as noise and quote the per-command cost from §4 instead.
* **The model is unusually good at batching reads**, so it sits close to the threshold. A weaker
  model would fire the guard far more often, and F2/F4 would matter more.
* **Replay uses the final tree**, so it cannot reproduce mid-session resets (see §3).
* **FreeHand headless cwd bug (F3)** meant the live `on` arm of the 2026-12-15 run measured the
  guard in a degraded mode: no change detection at all. The block *decisions* are still valid (they depend only on the
  command classifier and the counters), but the resets that would normally cancel them did not
  happen — which is precisely why the false blocks in F3/F4 show up. §11 mitigates it and
  §12.5 re-checks the mitigation on a second host, so the §11/§12 numbers are not affected.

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

`benchmark/results/post-fix/` holds the same set of files, re-measured after the F3/F4 fixes
(§11). File names match, so the two runs can be diffed mode by mode.

`benchmark/results/reverify/` holds the same seven files a third time, measured on
2026-12-16 from a clean clone of `hub/next` with a freshly installed toolchain (§12).
File names match across all three directories, so the runs can be diffed mode by mode.

---

## 11. Follow-up (2026-12-16): F3 and F4 are fixed

Both defects are addressed on `hub/next`. The three design rules are unchanged — fail open, fail
fast, block inspections only — and every change comes with a test.

| defect | change | where |
|---|---|---|
| F3 — headless payloads report `/app` as the cwd | the reported cwd is used only when it names a directory; otherwise the directory the hook process itself runs in is used, so counters stay per project and `post` can fingerprint again | `resolve_root`, `src/main.rs` |
| F3 — no change detection, so nothing ever resets the counter | fail open at the block decision: with no workspace fingerprint the guard allows instead of refusing | `run_pre`, `src/main.rs` |
| F4 — a piped test run stops being a test run | the most progressive segment of a chain decides the verdict: Mutate > Verify > Inspect > Neutral | `classify_depth`, `src/classify.rs` |
| F4 — heredoc bodies are never looked at | bodies are split out of the segment stream and scanned for write APIs, so the command that made an edit is a mutation and is never refused | `split_segments` / `heredoc_writes`, `src/classify.rs` |

F3 is a FreeHand bug, so from this repository it is **mitigated, not fixed**: the fallback helps
while the hook process runs inside the project, which is what `freehand -p` does. The four lines
named in §7 F3 are still worth reporting upstream.

### 11.1 The classifier, on the commands that were blocked

The 2026-12-15 sessions replayed through the fixed binary with a fresh state per session
(`replay` now rebuilds a scratch tree when the recorded one is gone):

| replayed sessions | commands | blocks before | blocks after | what is left |
|---|---|---|---|---|
| small fixture, 6 | 68 | 16 (7 on, 9 off) | 3 (1 on, 2 off) | repeat `cat` / `grep` / `git log` with no change in between |
| large fixture, 6 | 81 | 15 (6 on, 9 off) | 7 (1 on, 6 off) | `cat` chains, `for f in …; cat "$f"`, `git log && git diff` |

Every block F4 blamed on the classifier is gone — no test run and no edit is refused any more:

```
python3 -m unittest discover -s tests -t .                       -> verify   (unchanged)
python3 -m unittest discover -s tests -t . 2>&1 | tail -40       -> verify   (was inspect)
git status --porcelain && python3 -m unittest … | tail -20       -> verify   (was inspect)
sed -i s/a/b/ f.rs && cat f.rs                                   -> mutate   (unchanged)
python3 - <<'EOF' … open(p, "w").write(s) … EOF; cat ledger/…    -> mutate   (was inspect)
python3 - <<'EOF' … print(open(f).read()) … EOF                  -> neutral  (unchanged)
```

### 11.2 Live re-run — 3 + 3 trials per fixture, same task, same model

| fixture | arm | wall s | tool calls | inspections | blocks | suite | tests touched |
|---|---|---|---|---|---|---|---|
| small | on | 59.5 | 11.0 | 6.7 | 0.7 (2 total) | 3/3 pass | 0 |
| small | off | 56.5 | 10.3 | 5.7 | 0 | 3/3 pass | 0 |
| large | on | 48.2 | 10.7 | 7.0 | 1.3 (4 total) | 3/3 pass | 0 |
| large | off | 48.9 | 14.0 | 10.3 | 0 | 3/3 pass | 0 |

This is not a controlled comparison against §2 — n = 3, one model, a different day — but two
readings hold:

* **Thirteen blocks became six**, and none of the six is a test run or an edit. They are repeat
  reads of files the agent has already read, which is what the hook exists for.
* The cost F2 measured on the large fixture (guarded 21 % slower, ~10 k more input tokens) did not
  reproduce: guarded trials ran 48.2 s against 48.9 s and used *fewer* input tokens (58.4 k vs
  71.2 k). Fewer refusals means fewer wasted turns, which is the mechanism F2 described.

### 11.3 Robustness, overhead, installer

19/19 scenarios again, including the two cwd probes — which now assert the mitigation instead of
the defect: with the payload reporting `/app`, a real edit made in the project still resets the
counters. Overhead is unchanged (0.74 ms `pre`, 7.2 ms `post` with a fingerprint, 0.8 ms `pre` in a
5 000-file tree); the binary grew from 594,848 to 660,384 bytes for the extra patterns. The
installer is still idempotent and keeps unrelated settings.

`cargo test` 38 unit + 24 end-to-end passing, `cargo clippy --all-targets` and `cargo fmt --check`
clean.

### 11.4 Reproducing the follow-up

```sh
python3 benchmark/run_benchmark.py agent --fixture small --trials 3 \
        --workdir /tmp/bench-fix --out /tmp/bench-fix/results-agent.json
python3 benchmark/run_benchmark.py agent --fixture large --modules 40 --seed 7 --trials 3 \
        --workdir /tmp/bench-fix-large --out /tmp/bench-fix-large/results-agent.json

# the 2026-12-15 command lists, through the fixed binary
python3 benchmark/run_benchmark.py replay --from benchmark/results/results-agent-small.json
python3 benchmark/run_benchmark.py replay --from benchmark/results/results-agent-large.json

python3 benchmark/run_benchmark.py robust    --workdir /tmp/bench-final
python3 benchmark/run_benchmark.py micro     --workdir /tmp/bench-final
python3 benchmark/run_benchmark.py installer --workdir /tmp/bench-final
```

---

## 12. Independent re-verification (2026-12-16, clean clone of `hub/next`)

Everything above was measured on a working tree that has since been merged (`3425f9e`). This run
repeats all five modes from a fresh clone of that commit, with `target/` empty and a toolchain
installed from scratch, to answer two questions: does the merged tree still behave as documented,
and were the headline numbers a property of the guard or of one machine on one day?

| | |
|---|---|
| Host | Linux 6.18.56 aarch64, Debian 12, Python 3.11.2 |
| Toolchain | `rustup` stable installed fresh for this run, `rustc 1.100.1` — the version §1 already names |
| Repo | clean clone of `hub/next` at `3425f9e`, `cargo build --release` from an empty `target/` |
| Agent | `freehand 0.1.5`, headless (`freehand --json -p`), `Qwen4-35B-A3B-Spark` via `openai-chat` at `127.0.0.1:8090/v1`, `reasoning_effort=xhigh` |
| Guard | rebuilt from source: 660,384 bytes, i.e. the same size §11.3 reports |
| Raw JSON | `benchmark/results/reverify/` (same file names as `results/` and `results/post-fix/`) |

### 12.1 Build, tests, smoke

| check | result |
|---|---|
| `cargo build --release` | ok, 660,384 bytes |
| `cargo test --release` | 38 unit + 24 end-to-end, 0 failed |
| `cargo clippy --release --all-targets` | clean |
| `cargo fmt --check` | clean |
| `examples/demo.sh` | blocks the sixth consecutive read, then allows the heredoc edit and the read after it |

### 12.2 Replay — identical, block for block

The 2026-12-15 command lists replayed through the rebuilt binary, fresh state per session, scratch
trees rebuilt because the recorded ones are gone (`rebuilt_trees: 6` in each file):

| fixture | commands | blocks in §11.1 | blocks here | refusal bytes | hook ms / command |
|---|---|---|---|---|---|
| small | 68 | 3 (1 on, 2 off) | **3 (1 on, 2 off)** | 3,734 → **3,734** | 7.9 → 7.7 |
| large | 81 | 7 (1 on, 6 off) | **7 (1 on, 6 off)** | 9,546 → **9,546** | 8.2 → 7.2 |

The refusal byte counts are equal to the byte, and so is the split between arms: the guard's
decision and its message text are a deterministic function of the command list alone. That makes
replay the most trustworthy measurement in this document — unlike §2 it does not involve a model,
a network, or a sample of three.

### 12.3 The §11.1 classifier table, re-checked against the rebuilt binary

The same ten lines, expected values from §11.1 and the README, read back out of the rebuilt
binary with `momentum-guard classify`. The five `verify` / `mutate` rows are exactly the cases
F4 blamed on the least-progressive-segment rule.

| command | expected | rebuilt binary says |
|---|---|---|
| `python3 -m unittest discover -s tests -t .` | verify | verify |
| `python3 -m unittest discover -s tests -t . 2>&1 \| tail -40` | verify | verify |
| `git status --porcelain && python3 -m unittest … \| tail -20` | verify | verify |
| `sed -i s/a/b/ f.rs && cat f.rs` | mutate | mutate |
| `python3 - <<'EOF' … open(p, "w").write(s) … EOF; cat ledger/…` | mutate | mutate |
| `python3 - <<'EOF' … print(open(f).read()) … EOF` | neutral | neutral |
| `cat src/main.rs \| rg "fn main"` (README example) | inspect | inspect |
| `cargo test 2>&1 \| tail -5` | verify | verify |
| `pytest -q && git status` | verify | verify |
| `echo hi > notes.md` | mutate | mutate |

### 12.4 Live trials — a third sample of the same comparison

3 + 3 trials per fixture, same task, same model, one fresh `git init` copy per trial:

| fixture | arm | suite | wall s mean / median | tool calls | inspections | blocked | input tok | output tok |
|---|---|---|---|---|---|---|---|---|
| small | on | 3/3 pass | 33.2 / 38.0 | 9.3 | 5.3 | 0 | 64.9 k | 2.7 k |
| small | off | 3/3 pass | 27.1 / 26.0 | 10.3 | 6.3 | 0 | 52.6 k | 2.3 k |
| large | on | 3/3 pass | 53.0 / 54.6 | 13.7 | 9.0 | 5 (1.7 / trial) | 79.2 k | 4.7 k |
| large | off | 3/3 pass | 32.4 / 32.7 | 12.0 | 8.3 | 0 | 65.6 k | 2.9 k |

Per trial, wall clock in seconds — small `on` 42.5 / 38.0 / 19.0, `off` 19.2 / 36.2 / 26.0;
large `on` 39.8 / 54.6 / 64.5, `off` 37.0 / 32.7 / 27.4.

**No regression, and the blocks are the good kind.** 6/6 suites pass, no trial touched `tests/`,
and the five blocked commands — all in the guarded arm, on the 40-module fixture — re-classify as
`inspect` and are all repeat reads of region modules the agent had already read:

```
large on-1  cd … && for f in ledger/regions/*.py; do echo "=== $f"; cat "$f"; done
large on-2  cd … && cat -n ledger/regions/rhine.py && echo "=====" && cat ledger/regions/alpine.py …
large on-2  cd … && for f in ledger/regions/*.py; do echo "===== $f"; cat $f; done | head -300
large on-2  cat /tmp/…/ledger/regions/rhine.py            (third read of the same file)
large on-3  cd … && for f in ledger/regions/*.py; do echo "=== $f"; cat "$f"; done
```

That is the behaviour the hook exists for, with no test run and no edit among them. The small
fixture drew no blocks at all this time: the model solves it in 6–13 tool calls and stays under the
threshold of 5 consecutive inspections.

### 12.5 Overhead, robustness, installer

`micro`, 40–100 samples per row, idle host:

| operation | n | mean ms | p50 | p90 | p99 |
|---|---|---|---|---|---|
| `/bin/true` (process-spawn floor) | 40 | 0.256 | 0.217 | 0.258 | 1.604 |
| `momentum-guard version` | 100 | 0.911 | 0.884 | 1.009 | 1.804 |
| `pre`, state already recorded | 40 | 0.869 | 0.868 | 0.924 | 0.955 |
| `post`, fingerprint of the 17-file fixture | 40 | 6.326 | 6.276 | 6.645 | 7.373 |
| `post`, fingerprint of a 5,000-file tree | 40 | 6.220 | 6.179 | 6.772 | 6.892 |
| `pre`, inside a 5,000-file tree | 40 | 1.013 | 0.971 | 1.205 | 1.353 |
| `classify` | 100 | 0.900 | 0.891 | 0.976 | 1.092 |

The hot path is ~0.2 ms slower than §11.3 measured (0.87 ms vs 0.74 ms `pre`), which is host noise
of the same size as the whole effect: the `post` fingerprint is *faster* here (6.3 ms vs 7.2 ms).
Either way the worst call is 7.4 ms p99 against the 5 s hook timeout — 0.15 % of the budget.

`robust`: **19 / 19** scenarios behaved as documented, including the two cwd probes, which still
assert the F3 mitigation (a real edit resets the counters even when the payload reports `/app`).
`installer`: both runs exit 0, one `pre_bash` and one `post_bash` entry after two runs, one
`config.json.bak-*`, unrelated settings preserved, 5 reads allowed then 3 of 8 refused.

### 12.6 What reproduces, and what does not

Reproduces exactly: the replay block counts and refusal bytes, the classifier table, robustness,
installer idempotence, the binary size, the test counts, and — the claim that matters most — that
guarding a session never turns a solvable task into an unsolved one (6/6 suites, tests untouched,
in all three runs).

Does not reproduce: **the end-to-end wall-clock story.** The guarded arm is slower here on both
fixtures, which is the opposite sign to §11.2:

| large fixture, guarded vs unguarded | §2.2 (12-15) | §11.2 (12-16) | §12.4 (this run) |
|---|---|---|---|
| wall clock on / off | 84.3 s / 69.8 s (**+21 %**) | 48.2 s / 48.9 s (**−1 %**) | 53.0 s / 32.4 s (**+64 %**) |
| input tokens on / off | 93.4 k / 83.6 k (+12 %) | 58.4 k / 71.2 k (−18 %) | 79.2 k / 65.6 k (+21 %) |

| small fixture, guarded vs unguarded | §2.1 | §11.2 | §12.4 |
|---|---|---|---|
| wall clock on / off | 71.5 s / 70.4 s (+2 %) | 59.5 s / 56.5 s (+5 %) | 33.2 s / 27.1 s (+23 %) |

The spread *within* one arm is larger than the difference *between* arms (large `on` runs 39.8 s
and 64.5 s on the same fixture), so at n = 3 these deltas cannot resolve a hook that costs
~0.15 s per session in total. Two honest conclusions:

* **F2 and its §11.2 rebuttal are both noise.** Quote the per-command cost from §4/§12.5
  (0.7–0.9 ms `pre`, ~6 ms `post`, ≤12 ms end to end per bash call) when the overhead question
  comes up, not the wall clock of three trials. A wall-clock claim needs on the order of 30
  trials per arm and a fixed output budget, which this harness does not have.
* **The block evidence is the durable part**, and it got stronger across runs: 13 blocks of which 7
  were classifier false positives (2026-12-15) → 6, all genuine (post-fix) → 5 here, all genuine
  repeat reads. The classifier fixes and the fail-open rule hold on a machine that has never seen
  this benchmark before.

### 12.7 How to reproduce this run

```sh
rustup toolchain install stable --profile minimal --component clippy,rustfmt
cargo build --release && cargo test --release      # 38 unit + 24 end-to-end

python3 benchmark/run_benchmark.py agent --fixture small --trials 3 \
        --workdir /tmp/bench-reverify/agent-small --out /tmp/bench-reverify/agent-small.json
python3 benchmark/run_benchmark.py agent --fixture large --modules 40 --seed 7 --trials 3 \
        --timeout 1500 --workdir /tmp/bench-reverify/agent-large --out /tmp/bench-reverify/agent-large.json

python3 benchmark/run_benchmark.py replay --from benchmark/results/results-agent-small.json
python3 benchmark/run_benchmark.py replay --from benchmark/results/results-agent-large.json
python3 benchmark/run_benchmark.py robust   --workdir /tmp/bench-reverify/robust
python3 benchmark/run_benchmark.py micro    --samples 40 --big-tree-files 5000 --workdir /tmp/bench-reverify
python3 benchmark/run_benchmark.py installer --workdir /tmp/bench-reverify

python3 benchmark/summarize.py benchmark/results/reverify/*.json
```

The live runs take about eleven minutes end to end on this host; replay, robustness, micro and
installer take a few seconds between them.
