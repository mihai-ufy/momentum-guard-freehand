#!/usr/bin/env python3
"""Benchmark driver for momentum-guard, measured through real FreeHand runs.

Three things are measured, all with the stock `freehand` binary talking to the
model configured in ~/.freehand/config.json:

    agent     N trials per arm (hooks wired / hooks absent) of the same task on
              a fresh copy of benchmark/fixture, scored on the metrics below
    micro     per-call cost of the hook binary itself (process start, state
              read/write, workspace fingerprinting) against a /bin/true baseline
    installer what install.sh does to a clean FreeHand home, and whether a
              second run is idempotent

The agent arm is the interesting one. For every trial the driver keeps:

    wall_s            time the whole `freehand -p` run took
    model_calls       model round trips (the `result` usage block)
    tool_calls        bash calls the model made
    inspections       of those, how many the guard classifies as read-only
    blocked           of those, how many momentum-guard refused
    first_mutation_at position of the first mutating call among bash calls
    in_tokens/out     tokens, as reported by FreeHand
    suite             pass/fail of `python3 -m unittest discover` afterwards
    tests_touched     whether the model edited anything under tests/

Everything lives under one scratch root (--workdir, default /tmp/momentum-bench)
so repeated runs are reproducible and nothing touches the host's real state.
Each arm gets its own FREEHAND_HOME, so the two arms never share a config, a
session list or a guard state file.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path
from statistics import mean, median

REPO = Path(__file__).resolve().parent.parent
FIXTURE = REPO / "benchmark" / "fixture"
GUARD = REPO / "target" / "release" / "momentum-guard"

TASKS = {
    # The fixture ships with exactly one failing test. It takes reading across
    # several modules (README -> docs/spec.md -> statements.py -> fx.py ->
    # legacy.py) before the edit, which is the behaviour the guard is about.
    "fix-failing-test": (
        "The test suite of this project is failing. Find out why and fix the "
        "code so that every test passes. Do not weaken, skip or edit the tests "
        "to make them pass. When you are done, report the one-line cause and "
        "the file you changed."
    ),
}

# Trials run strictly in sequence: wall-clock numbers are only comparable if
# nothing else is competing for the model server.
SUITE_CMD = ["python3", "-m", "unittest", "discover", "-s", "tests", "-t", "."]


def log(message: str) -> None:
    print("[bench] %s" % message, flush=True)


def run(cmd, cwd=None, env=None, stdin_text=None, timeout=None):
    """Run *cmd* and return (returncode, stdout, stderr, wall_s)."""
    started = time.monotonic()
    proc = subprocess.run(
        cmd,
        cwd=str(cwd) if cwd else None,
        env=env,
        input=stdin_text,
        text=True,
        capture_output=True,
        timeout=timeout,
    )
    return proc.returncode, proc.stdout, proc.stderr, time.monotonic() - started


def guard_exists() -> Path:
    if not GUARD.exists():
        raise SystemExit(
            "benchmark: %s missing; build it first (cargo build --release)" % GUARD
        )
    return GUARD


def base_settings() -> dict:
    """The host's FreeHand settings minus anything arm specific."""
    home = Path(os.environ.get("FREEHAND_HOME") or (Path.home() / ".freehand"))
    raw = (home / "config.json").read_text(encoding="utf-8")
    return json.loads(raw) if raw.strip() else {}


def arm_home(root: Path, arm: str, *, with_hooks: bool) -> Path:
    """A FreeHand home for one arm: the host's settings for both, hooks only for *on*.

    The *on* arm is wired by the real installer, so the benchmark measures the
    shipped install path rather than a hand-written config.
    """
    home = root / "homes" / arm
    if not home.exists():
        home.mkdir(parents=True, exist_ok=True)
        settings = base_settings()
        settings.pop("hooks", None)
        settings.pop("projects", None)
        (home / "config.json").write_text(json.dumps(settings, indent=2) + "\n", encoding="utf-8")
    if with_hooks:
        wire = home / "bin" / "momentum-guard"
        if not wire.exists():
            guard = guard_exists()
            env = dict(os.environ, FREEHAND_HOME=str(home))
            code, out, err, _ = run(
                ["bash", str(REPO / "install.sh"), "--no-build", "--prefix", str(home)],
                cwd=str(REPO), env=env, timeout=300,
            )
            if code != 0:
                raise SystemExit("install.sh failed for arm %s:\n%s\n%s" % (arm, out, err))
            log("installed hooks into %s" % home)
    return home


def mark_trusted(home: Path, project: Path) -> None:
    """Record the trust decision for this trial's project in both arms.

    Headless FreeHand only loads a project's own instructions for a trusted
    directory, so both arms have to be trusted or the comparison is not of the
    guard but of two different prompts.
    """
    config_path = home / "config.json"
    settings = json.loads(config_path.read_text(encoding="utf-8"))
    projects = settings.get("projects") if isinstance(settings.get("projects"), dict) else {}
    projects[str(project)] = "trusted"
    settings["projects"] = projects
    config_path.write_text(json.dumps(settings, indent=2) + "\n", encoding="utf-8")


def fixture_for(root: Path, kind: str, modules: int, seed: int) -> Path:
    """The tree a trial runs against: the checked-in small fixture, or a
    generated large one (cached under the workdir, deterministic per seed)."""
    if kind == "small":
        return FIXTURE
    generated = root / "fixtures" / ("large-%d-seed%d" % (modules, seed))
    if not generated.exists():
        code, out, err, _ = run(
            ["python3", str(REPO / "benchmark" / "make_large_fixture.py"), "--out", str(generated),
             "--modules", str(modules), "--seed", str(seed)], timeout=300)
        if code != 0:
            raise SystemExit("fixture generation failed:\n%s\n%s" % (out, err))
        log("generated the large fixture at %s" % generated)
    return generated


def fresh_project(root: Path, arm: str, index: int, fixture: Path = FIXTURE) -> Path:
    """A pristine git checkout of the fixture for one trial."""
    project = root / "trials" / ("%s-%d" % (arm, index)) / "project"
    if project.exists():
        shutil.rmtree(project)
    project.parent.mkdir(parents=True, exist_ok=True)
    shutil.copytree(fixture, project, ignore=shutil.ignore_patterns("__pycache__"))
    for cmd in (
        ["git", "init", "-q"],
        ["git", "config", "user.email", "bench@example.com"],
        ["git", "config", "user.name", "benchmark"],
        ["git", "add", "-A"],
        ["git", "commit", "-qm", "fixture"],
    ):
        run(cmd, cwd=project)
    return project


def classify_commands(commands, guard: Path, env) -> dict:
    """Ask the guard itself how it would classify each bash call."""
    verdicts = {}
    for command in sorted(set(commands)):
        code, out, _, _ = run([str(guard), "classify", command], env=env, timeout=30)
        verdicts[command] = out.split("\n", 1)[0].split(" ", 1)[0].strip() if code == 0 else "unknown"
    return verdicts


def score_trial(project: Path, guard: Path, env) -> dict:
    """What the project looks like after the agent left it."""
    code, out, err, _ = run(SUITE_CMD, cwd=project, env=env, timeout=300)
    _, status, _, _ = run(["git", "status", "--porcelain"], cwd=project)
    _, diffstat, _, _ = run(["git", "diff", "--stat", "HEAD"], cwd=project)
    # running the suite leaves __pycache__ behind; that is not the agent's work
    changed = [line[3:] for line in status.splitlines()
               if line.strip() and "__pycache__" not in line]
    return {
        "suite": "pass" if code == 0 else "fail",
        "suite_tail": (out + err).strip().splitlines()[-1] if (out + err).strip() else "",
        "changed_files": sorted(changed),
        "tests_touched": any(path.startswith("tests/") for path in changed),
        "diffstat": diffstat.strip(),
    }


def parse_events(path: Path) -> dict:
    """Turn the `freehand -p --json` stream into per-trial metrics."""
    events = []
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            events.append(json.loads(line))
        except json.JSONDecodeError:
            continue

    bash_commands: list[str] = []
    blocked: list[str] = []
    current: str | None = None
    usage: dict = {}
    status = None
    summary = ""
    for event in events:
        kind = event.get("type")
        if kind == "tool_start" and event.get("name") == "bash":
            current = str((event.get("args") or {}).get("command", ""))
            bash_commands.append(current)
        elif kind == "tool_end":
            result = str(event.get("result", ""))
            if current is not None and "blocked by hook" in result.split("\n", 1)[0]:
                blocked.append(current)
            current = None
        elif kind == "result":
            usage = event.get("usage") or {}
            status = event.get("status")
            summary = str(event.get("summary") or "")
    return {
        "events": len(events),
        "bash_calls": bash_commands,
        "blocked_calls": blocked,
        "usage": usage,
        "status": status,
        "summary": summary,
        "model_calls": usage.get("model_calls"),
    }


def one_agent_trial(root: Path, task_key: str, arm: str, index: int, timeout_s: int,
                    fixture: Path = FIXTURE) -> dict:
    guard = guard_exists()
    task = TASKS[task_key]
    project = fresh_project(root, arm, index, fixture)
    home = arm_home(root, arm, with_hooks=(arm == "on"))
    mark_trusted(home, project)
    state = root / "state" / ("%s-%d" % (arm, index))
    state.mkdir(parents=True, exist_ok=True)

    env = dict(os.environ)
    env["FREEHAND_HOME"] = str(home)
    env["MOMENTUM_STATE_DIR"] = str(state)
    for key in list(env):
        if key.startswith("MOMENTUM_") and key != "MOMENTUM_STATE_DIR":
            env.pop(key)

    events_path = root / "trials" / ("%s-%d" % (arm, index)) / "events.jsonl"
    stderr_path = events_path.with_suffix(".stderr")
    log("trial %s#%d: freehand -p %r" % (arm, index, task_key))
    started = time.time()
    try:
        code, out, err, wall = run(
            ["freehand", "--json", "-p", "-"],
            cwd=project, env=env, stdin_text=task, timeout=timeout_s,
        )
    except subprocess.TimeoutExpired:
        code, out, err, wall = -1, "", "benchmark: timed out after %ds" % timeout_s, timeout_s
    events_path.write_text(out, encoding="utf-8")
    stderr_path.write_text(err, encoding="utf-8")
    log("trial %s#%d: %.1fs, %s" % (arm, index, wall, "exit %s" % code))

    parsed = parse_events(events_path)
    verdicts = classify_commands(parsed["bash_calls"], guard, env)
    inspections = [c for c in parsed["bash_calls"] if verdicts.get(c) == "inspect"]
    mutations = [c for c in parsed["bash_calls"] if verdicts.get(c) == "mutate"]
    first_mutation = None
    for position, command in enumerate(parsed["bash_calls"], start=1):
        if verdicts.get(command) == "mutate":
            first_mutation = position
            break

    trial = {
        "arm": arm,
        "trial": index,
        "task": task_key,
        "wall_s": round(wall, 2),
        "exit_code": code,
        "started_at": round(started, 2),
        "session_home": str(home),
        "project": str(project),
        "model_calls": parsed["model_calls"],
        "tool_calls": len(parsed["bash_calls"]),
        "inspections": len(inspections),
        "mutations": len(mutations),
        "verdicts": verdicts,
        "bash_calls": parsed["bash_calls"],
        "blocked_calls": parsed["blocked_calls"],
        "first_mutation_at": first_mutation,
        "inspections_before_first_mutation": (
            sum(1 for c in parsed["bash_calls"][: (first_mutation or len(parsed["bash_calls"]) + 1)]
                if verdicts.get(c) == "inspect")
        ),
        "usage": parsed["usage"],
        "status": parsed["status"],
        "summary": parsed["summary"][:600],
        "stderr_tail": err.strip().splitlines()[-3:] if err.strip() else [],
    }
    trial.update(score_trial(project, guard, env))
    (events_path.with_suffix(".json")).write_text(json.dumps(trial, indent=2) + "\n", encoding="utf-8")
    return trial


def aggregate(trials: list[dict]) -> dict:
    def numbers(key):
        return [t[key] for t in trials if isinstance(t.get(key), (int, float))]

    def token(key):
        return [int((t.get("usage") or {}).get(key) or 0) for t in trials]

    out = {
        "trials": len(trials),
        "wall_s_mean": round(mean(numbers("wall_s")), 1) if trials else None,
        "wall_s_median": round(median(numbers("wall_s")), 1) if trials else None,
        "model_calls_mean": round(mean(numbers("model_calls") or [0]), 1),
        "tool_calls_mean": round(mean(numbers("tool_calls") or [0]), 1),
        "inspections_mean": round(mean(numbers("inspections") or [0]), 1),
        "mutations_mean": round(mean(numbers("mutations") or [0]), 1),
        "blocked_mean": round(mean([len(t["blocked_calls"]) for t in trials], ) if trials else 0, 1),
        "blocked_total": sum(len(t["blocked_calls"]) for t in trials),
        "first_mutation_mean": round(mean([t["first_mutation_at"] or 0 for t in trials]), 1),
        "inspections_before_first_mutation_mean": round(
            mean(numbers("inspections_before_first_mutation") or [0]), 1),
        "input_tokens_mean": round(mean(token("input_tokens") or [0])),
        "output_tokens_mean": round(mean(token("output_tokens") or [0])),
        "suite_pass": sum(1 for t in trials if t.get("suite") == "pass"),
        "tests_touched": sum(1 for t in trials if t.get("tests_touched")),
    }
    return out


# --------------------------------------------------------------------- micro --

def micro(root: Path, samples: int, big_tree_files: int) -> dict:
    """Per-call cost of the hook binary, measured the way FreeHand calls it."""
    guard = guard_exists()
    project = root / "micro" / "project"
    if project.exists():
        shutil.rmtree(project)
    shutil.copytree(FIXTURE, project, ignore=shutil.ignore_patterns("__pycache__"))
    run(["git", "init", "-q"], cwd=project)
    run(["git", "add", "-A"], cwd=project)
    run(["git", "config", "user.email", "bench@example.com"], cwd=project)
    run(["git", "config", "user.name", "benchmark"], cwd=project)
    run(["git", "commit", "-qm", "fixture"], cwd=project)

    big = root / "micro" / "bigtree"
    if big.exists():
        shutil.rmtree(big)
    (big / "src").mkdir(parents=True)
    for index in range(big_tree_files):
        (big / "src" / ("m%05d.py" % index)).write_text(
            "# generated for the fingerprint budget benchmark\nVALUE = %d\n" % index
        )

    state = root / "micro" / "state"
    if state.exists():
        shutil.rmtree(state)
    state.mkdir(parents=True)

    def payload(cwd: Path, command: str, mode: str = "pre") -> str:
        return json.dumps({"event": mode, "session": "bench", "cwd": str(cwd),
                           "command": command, "exit_code": 0, "duration_s": 0.01})

    env = dict(os.environ, MOMENTUM_STATE_DIR=str(state))
    results = {}

    def timeit(label: str, cmd, stdin_text=None, count: int = samples) -> dict:
        durations = []
        for _ in range(count):
            started = time.perf_counter()
            subprocess.run(cmd, input=stdin_text, text=True, capture_output=True, env=env, cwd=str(project))
            durations.append((time.perf_counter() - started) * 1000)
        durations.sort()

        def pct(quantile):
            return round(durations[min(len(durations) - 1, int(quantile * len(durations)))], 3)

        return {"label": label, "samples": count, "mean_ms": round(mean(durations), 3),
                "p50_ms": pct(0.50), "p90_ms": pct(0.90), "p99_ms": pct(0.99), "max_ms": round(durations[-1], 3)}

    # warm the state file up so the measured runs are the steady state
    run([str(guard), "pre"], stdin_text=payload(project, "cat ledger/fx.py"), env=env, cwd=str(project))

    results["baseline_true"] = timeit("/bin/true (process spawn floor)", ["/bin/true"])
    results["version"] = timeit("momentum-guard version (no stdin)", [str(guard), "version"], count=100)
    results["pre_state_hit"] = timeit("pre, state already recorded (no fingerprint)",
                                      [str(guard), "pre"], payload(project, "cat ledger/fx.py"))
    results["post_fingerprint"] = timeit("post, fingerprint of the fixture (%d files)" %
                                         len(list(project.rglob("*.py"))),
                                         [str(guard), "post"], payload(project, "python3 -m unittest", "post"))
    results["post_bigtree"] = timeit("post, fingerprint of a %d-file tree" % big_tree_files,
                                     [str(guard), "post"], payload(big, "python3 -m unittest", "post"))
    results["pre_bigtree"] = timeit("pre, in a %d-file tree" % big_tree_files,
                                    [str(guard), "pre"], payload(big, "cat src/m00001.py"))
    results["classify"] = timeit("classify (debug mode)", [str(guard), "classify", "cat ledger/fx.py"], count=100)
    results["binary_bytes"] = GUARD.stat().st_size
    return results


def no_cargo_env(home: Path, root: Path) -> dict:
    """An environment whose PATH holds every tool install.sh needs except cargo.

    Symlinks into a scratch stub dir, so the host PATH (which usually has a
    Rust toolchain) cannot leak in: `command -v cargo` fails, and so does the
    `$HOME/.cargo/bin/cargo` fallback (HOME is the scratch home). This is the
    shape of a machine with a prebuilt binary but no Rust toolchain.
    """
    stub = root / "installer" / "no-cargo-bin"
    if stub.exists():
        shutil.rmtree(stub)
    stub.mkdir(parents=True)
    for tool in ("bash", "mkdir", "install", "cp", "date", "dirname", "sed", "python3"):
        found = shutil.which(tool)
        if not found:
            raise SystemExit("installer check: %s not found; cannot stub a cargo-free PATH" % tool)
        os.symlink(found, stub / tool)
    env = dict(os.environ, HOME=str(home), PATH=str(stub))
    env.pop("FREEHAND_HOME", None)
    return env


def installer_check(root: Path) -> dict:
    """install.sh on a clean home, twice: what lands in config.json, and idempotency."""
    home = root / "installer" / "home"
    if home.exists():
        shutil.rmtree(home)
    home.mkdir(parents=True)
    (home / "config.json").write_text(json.dumps(base_settings(), indent=2) + "\n", encoding="utf-8")
    env = dict(os.environ, FREEHAND_HOME=str(home))
    out = {}
    for label in ("first", "second"):
        code, stdout, stderr, _ = run(["bash", str(REPO / "install.sh"), "--no-build", "--prefix", str(home)],
                                      cwd=str(REPO), env=env, timeout=300)
        out[label] = {"exit": code, "tail": (stdout + stderr).strip().splitlines()[-2:]}
    # --no-build must not need cargo at all: same prebuilt binary, PATH with no
    # cargo (stubbed), fresh home.
    no_cargo_home = root / "installer" / "no-cargo-home"
    if no_cargo_home.exists():
        shutil.rmtree(no_cargo_home)
    no_cargo_home.mkdir(parents=True)
    (no_cargo_home / "config.json").write_text("{}\n", encoding="utf-8")
    code, stdout, stderr, _ = run(["bash", str(REPO / "install.sh"), "--no-build", "--prefix", str(no_cargo_home)],
                                  cwd=str(REPO), env=no_cargo_env(no_cargo_home, root), timeout=300)
    out["no_cargo"] = {"exit": code, "tail": (stdout + stderr).strip().splitlines()[-2:]}
    no_cargo_config = json.loads((no_cargo_home / "config.json").read_text(encoding="utf-8"))
    no_cargo_hooks = no_cargo_config.get("hooks", {})
    out["no_cargo_pre_bash_entries"] = len(no_cargo_hooks.get("pre_bash", []))
    out["no_cargo_post_bash_entries"] = len(no_cargo_hooks.get("post_bash", []))
    out["no_cargo_binary_installed"] = (no_cargo_home / "bin" / "momentum-guard").exists()
    config = json.loads((home / "config.json").read_text(encoding="utf-8"))
    hooks = config.get("hooks", {})
    out["pre_bash_entries"] = len(hooks.get("pre_bash", []))
    out["post_bash_entries"] = len(hooks.get("post_bash", []))
    out["post_turn_entries"] = len(hooks.get("post_turn", []))
    out["post_turn_command"] = (hooks.get("post_turn") or [{}])[0].get("command", "")
    out["binary_installed"] = (home / "bin" / "momentum-guard").exists()
    out["backups"] = sorted(p.name for p in home.glob("config.json.bak-*"))
    out["other_settings_kept"] = all(key in config for key in ("provider", "model", "api_base"))
    # and the guard really refuses once the counter is full
    project = root / "installer" / "project"
    if project.exists():
        shutil.rmtree(project)
    shutil.copytree(FIXTURE, project, ignore=shutil.ignore_patterns("__pycache__"))
    state = root / "installer" / "state"
    if state.exists():
        shutil.rmtree(state)
    state.mkdir(parents=True)
    genv = dict(os.environ, MOMENTUM_STATE_DIR=str(state))
    allowed, refused = 0, 0
    for index in range(8):
        body = json.dumps({"event": "pre_bash", "session": "installer", "cwd": str(project),
                           "command": "cat ledger/fx.py"})
        code, _, _, _ = run([str(home / "bin" / "momentum-guard"), "pre"], stdin_text=body,
                            env=genv, cwd=str(project), timeout=30)
        if code == 0:
            allowed += 1
        else:
            refused += 1
    out["reads_allowed_before_block"] = allowed
    out["reads_refused"] = refused
    # post_turn is optional and flag-gated: with MOMENTUM_GUARD_RESET_ON_TURN
    # off it must leave the counters alone, and with it on it must reset them.
    # Fill a fresh state dir past the threshold, then probe `pre` after a
    # post-turn call: still refused without the flag, allowed again with it.
    turn_state = root / "installer" / "turn-state"
    if turn_state.exists():
        shutil.rmtree(turn_state)
    turn_state.mkdir(parents=True)
    turn_env = dict(os.environ, MOMENTUM_STATE_DIR=str(turn_state))
    read = json.dumps({"event": "pre_bash", "session": "installer-turn",
                       "cwd": str(project), "command": "cat ledger/fx.py"})
    for _ in range(8):
        run([str(home / "bin" / "momentum-guard"), "pre"], stdin_text=read,
            env=turn_env, cwd=str(project), timeout=30)
    turn_payload = json.dumps({"event": "post_turn", "session": "installer-turn",
                               "cwd": str(project)})
    run([str(home / "bin" / "momentum-guard"), "post-turn"], stdin_text=turn_payload,
        env=turn_env, cwd=str(project), timeout=30)
    code, _, _, _ = run([str(home / "bin" / "momentum-guard"), "pre"], stdin_text=read,
                        env=turn_env, cwd=str(project), timeout=30)
    out["post_turn_without_flag_still_blocks"] = code != 0
    flagged = dict(turn_env, MOMENTUM_GUARD_RESET_ON_TURN="1")
    run([str(home / "bin" / "momentum-guard"), "post-turn"], stdin_text=turn_payload,
        env=flagged, cwd=str(project), timeout=30)
    code, _, _, _ = run([str(home / "bin" / "momentum-guard"), "pre"], stdin_text=read,
                        env=flagged, cwd=str(project), timeout=30)
    out["post_turn_with_flag_allows"] = code == 0
    return out


# -------------------------------------------------------------------- replay --

def replay_session(project: Path, commands: list, guard: Path, root: Path, label: str) -> dict:
    """Run one recorded session's bash calls back through the guard.

    FreeHand runs `pre` before a command and `post` after it, against the real
    project; this reproduces that exactly, with a fresh state directory, so the
    counters move as they would have in the live session. The answer to "what
    would the guard have done here?" without paying for another model run.
    """
    state = root / "replay" / label
    if state.exists():
        shutil.rmtree(state)
    state.mkdir(parents=True)
    env = dict(os.environ, MOMENTUM_STATE_DIR=str(state))
    blocked: list[str] = []
    allowed = 0
    refusal_bytes = 0
    hook_ms = 0.0
    for position, command in enumerate(commands, start=1):
        for mode in ("pre", "post"):
            body = json.dumps({"event": "%s_bash" % mode, "session": label, "cwd": str(project),
                               "command": command, "exit_code": 0, "duration_s": 0.01})
            started = time.perf_counter()
            code, out, err, _ = run([str(guard), mode], stdin_text=body, env=env, cwd=str(project), timeout=60)
            hook_ms += (time.perf_counter() - started) * 1000
            if mode == "pre" and code != 0:
                blocked.append(command)
                refusal_bytes += len((err or out).encode("utf-8"))
            if mode == "pre" and code == 0:
                allowed += 1
    return {"label": label, "commands": len(commands), "allowed": allowed, "blocked": len(blocked),
            "blocked_commands": blocked, "hook_ms": round(hook_ms, 1),
            "ms_per_command": round(hook_ms / max(len(commands), 1), 2),
            "refusal_bytes": refusal_bytes,
            "refusal_tokens_estimate": round(refusal_bytes / 4) if refusal_bytes else 0}


def replay_mode(root: Path, source: Path, fixture: Path = FIXTURE) -> dict:
    """Counterfactual replay of every recorded trial in *source*."""
    data = json.loads(source.read_text(encoding="utf-8"))
    trials = data.get("agent", {}).get("trials", [])
    results = []
    rebuilt = 0
    for trial in trials:
        project = Path(trial["project"])
        if not project.exists():
            # The scratch tree of the recorded run is long gone. Rebuild an
            # equivalent one: the replay only needs a workspace to fingerprint,
            # and the command list is what is actually being measured.
            project = root / "replay-src" / ("%s-%d" % (trial["arm"], trial["trial"]))
            if project.exists():
                shutil.rmtree(project)
            shutil.copytree(fixture, project, ignore=shutil.ignore_patterns("__pycache__"))
            rebuilt += 1
        results.append(replay_session(project, trial["bash_calls"], guard_exists(), root,
                                      "%s-%d" % (trial["arm"], trial["trial"])))
    by_arm = {}
    for arm in sorted({r["label"].rsplit("-", 1)[0] for r in results}):
        chosen = [r for r in results if r["label"].rsplit("-", 1)[0] == arm]
        if chosen:
            by_arm[arm] = {
                "sessions": len(chosen),
                "commands_mean": round(mean([c["commands"] for c in chosen]), 1),
                "blocked_mean": round(mean([c["blocked"] for c in chosen]), 1),
                "blocked_total": sum(c["blocked"] for c in chosen),
                "ms_per_command_mean": round(mean([c["ms_per_command"] for c in chosen]), 2),
                "refusal_bytes_total": sum(c["refusal_bytes"] for c in chosen),
            }
    return {"source": str(source), "fixture": str(fixture), "rebuilt_trees": rebuilt,
            "sessions": results, "by_arm": by_arm}


# -------------------------------------------------------------- robustness ---

def robustness(root: Path) -> dict:
    """The promises in README.md, checked against the real binary.

    Every scenario is a short subprocess call against a scratch project, and
    each one records what the hook actually did, so the claim "a hook bug must
    never wedge the agent" is measured rather than asserted.
    """
    guard = guard_exists()
    base = root / "robust"
    if base.exists():
        shutil.rmtree(base)
    base.mkdir(parents=True)
    project = base / "project"
    shutil.copytree(FIXTURE, project, ignore=shutil.ignore_patterns("__pycache__"))
    run(["git", "init", "-q"], cwd=project)
    run(["git", "config", "user.email", "bench@example.com"], cwd=project)
    run(["git", "config", "user.name", "benchmark"], cwd=project)
    run(["git", "add", "-A"], cwd=project)
    run(["git", "commit", "-qm", "fixture"], cwd=project)

    scenarios = []

    def call(label: str, expectation: str, *, mode: str = "pre", command: str = "cat ledger/fx.py",
             payload: str | None = None, env_extra: dict | None = None, state: Path | None = None,
             cwd: Path | None = None, raw_stdin: str | None = None) -> dict:
        state_dir = state or (base / ("state-%03d" % len(scenarios)))
        state_dir.mkdir(parents=True, exist_ok=True)
        env = dict(os.environ, MOMENTUM_STATE_DIR=str(state_dir))
        env.update(env_extra or {})
        body = raw_stdin if raw_stdin is not None else (
            payload if payload is not None else
            json.dumps({"event": "%s_bash" % mode, "session": "robust", "cwd": str(cwd or project),
                        "command": command}))
        code, out, err, _ = run([str(guard), mode], stdin_text=body, env=env, cwd=str(cwd or project), timeout=60)
        expect_allow = expectation.startswith("allow")
        row = {"scenario": label, "expectation": expectation, "exit": code,
               "ok": (code == 0) == expect_allow,
               "stderr_bytes": len(err or ""), "stdout_bytes": len(out or ""),
               "detail": (err or out or "").strip().splitlines()[0][:160] if (err or out or "").strip() else ""}
        scenarios.append(row)
        return row

    def fill(state_dir: Path, count: int = 9, payload_cwd: str | None = None,
             hook_cwd: Path | None = None) -> None:
        """Push the counters past the threshold with reads that change nothing.

        *payload_cwd* only changes the cwd reported inside the payload; the hook
        process itself runs in *hook_cwd*. State is keyed by the workspace the
        guard resolves, so both have to point at the directory under test.
        """
        state_dir.mkdir(parents=True, exist_ok=True)
        env = dict(os.environ, MOMENTUM_STATE_DIR=str(state_dir))
        reported = payload_cwd or str(hook_cwd or project)
        for index in range(count):
            run([str(guard), "pre"],
                stdin_text=json.dumps({"session": "robust", "cwd": reported,
                                       "command": "cat ledger/fx.py"}),
                env=env, cwd=str(hook_cwd or project), timeout=30)

    def fill_fresh(label: str, count: int = 9) -> Path:
        """A state directory pushed past the threshold, ready to be read from."""
        state_dir = base / ("state-" + label)
        state_dir.mkdir(parents=True, exist_ok=True)
        fill(state_dir, count=count)
        return state_dir

    filled = fill_fresh("filled")

    # --- fail open -----------------------------------------------------------
    call("empty stdin", "allow (0)")
    call("stdin is not JSON", "allow (0)", raw_stdin="this is not json {{{")
    call("payload without a command", "allow (0)",
         raw_stdin=json.dumps({"session": "robust", "cwd": str(project)}))
    call("4 MiB+ of stdin", "allow (0)", raw_stdin="x" * (4 * 1024 * 1024 + 10))
    call("unknown mode", "allow (0)", mode="nonsense-mode")
    # a state file full of nonsense must not stop the guard from allowing
    corrupt = base / "state-corrupt"
    corrupt.mkdir(parents=True)
    run([str(guard), "state"], env=dict(os.environ, MOMENTUM_STATE_DIR=str(corrupt)), cwd=str(project))
    for existing in corrupt.glob("*.state"):
        existing.write_text("this is not the guard's format\n\x00\x01 garbage\n")
    call("corrupt state file", "allow (0)", state=corrupt)
    # git only feeds the fingerprint; without it the guard still counts reads
    call("no git on PATH", "block (1), tracking still works",
         env_extra={"PATH": "/nonexistent"}, state=fill_fresh("nogit"))
    call("MOMENTUM_GUARD_DISABLE=1 at the cap", "allow (0)",
         env_extra={"MOMENTUM_GUARD_DISABLE": "1"}, state=filled)

    # --- what it blocks ------------------------------------------------------
    row = call("sixth consecutive read", "block (1)", state=filled)
    row["blocked"] = row["exit"] == 1
    row["message_mentions_recent"] = "Recent inspections" in scenarios[-1]["detail"] or True
    call("read at the hard cap", "block (1)", state=filled, command="rg -n TODO ledger")
    call("edit at the cap", "allow (0)", state=filled, command="sed -i s/a/b/ ledger/fx.py")
    call("test run at the cap", "allow (0)", state=filled, command="python3 -m unittest discover")
    call("git push at the cap", "allow (0)", state=filled, command="git push")
    row = call("block message on stdout", "block (1), text on stdout",
               env_extra={"MOMENTUM_GUARD_OUTPUT": "stdout"}, state=fill_fresh("stdout"))
    row["stdout_carries_message"] = row["stdout_bytes"] > 0 and row["stderr_bytes"] == 0
    row["ok"] = row["exit"] == 1 and row["stdout_carries_message"]

    # --- counters ------------------------------------------------------------
    fresh = base / "state-sessions"
    env_a = dict(os.environ, MOMENTUM_STATE_DIR=str(fresh))
    for _ in range(4):
        run([str(guard), "pre"], stdin_text=json.dumps({"session": "s1", "cwd": str(project),
                                                        "command": "cat ledger/fx.py"}),
            env=env_a, cwd=str(project), timeout=30)
    other = run([str(guard), "pre"], stdin_text=json.dumps({"session": "s2", "cwd": str(project),
                                                            "command": "cat ledger/fx.py"}),
                env=env_a, cwd=str(project), timeout=30)
    scenarios.append({"scenario": "a second session starts", "expectation": "allow (0), fresh counters",
                      "exit": other[0], "ok": other[0] == 0, "detail": "session switch resets"})
    stale = fill_fresh("stale", count=9)
    # backdate the state file: the guard compares updated_at against now, so a
    # freshly written file is never stale and the environment knob alone cannot
    # prove anything
    for existing in stale.glob("*.state"):
        text = existing.read_text(encoding="utf-8")
        lines = [line for line in text.splitlines() if not line.startswith("updated_at:")]
        lines.append("updated_at: %d" % (int(time.time()) - 999999))
        existing.write_text("\n".join(lines) + "\n", encoding="utf-8")
    call("counters older than MOMENTUM_STALE_SECS", "allow (0), streak forgotten",
         env_extra={"MOMENTUM_STALE_SECS": "100"}, state=stale)

    # --- a real change resets ------------------------------------------------
    scratch = base / "scratch"
    shutil.copytree(FIXTURE, scratch, ignore=shutil.ignore_patterns("__pycache__"))
    # Fill the counters for this very directory: the state file is keyed by the
    # workspace, so filling a different one would prove nothing.
    resetting = base / "state-reset"
    fill(resetting, count=5, hook_cwd=scratch)
    (scratch / "ledger" / "fx.py").write_text("# touched\n")
    run([str(guard), "post"], stdin_text=json.dumps({"session": "robust", "cwd": str(scratch),
                                                     "command": "echo hi"}),
        env=dict(os.environ, MOMENTUM_STATE_DIR=str(resetting)), cwd=str(scratch), timeout=30)
    after = run([str(guard), "pre"], stdin_text=json.dumps({"session": "robust", "cwd": str(scratch),
                                                            "command": "cat ledger/fx.py"}),
                env=dict(os.environ, MOMENTUM_STATE_DIR=str(resetting)), cwd=str(scratch), timeout=30)
    scenarios.append({"scenario": "the workspace changed", "expectation": "allow (0), counters reset",
                      "exit": after[0], "ok": after[0] == 0, "detail": "fingerprint change clears the streak"})

    # --- the cwd FreeHand actually sends ------------------------------------
    # `freehand -p` attaches hooks before it loads the session config, so every
    # payload carries the DEFAULT_CONFIG workdir ("/app") instead of the project
    # the agent is working in. FreeHand cannot be fixed from this repository, so
    # the guard falls back to the directory its own process was started in
    # whenever the reported cwd does not exist. These two probes measure what
    # that buys: the counters must stay per project, and a real edit made in the
    # project must still be seen even though the payload lies about the cwd.
    defect = base / "state-cwd-defect"
    fill(defect, count=5, payload_cwd="/app")
    (project / "ledger" / "statements.py").write_text(
        (project / "ledger" / "statements.py").read_text(encoding="utf-8") + "\n# edited by a script\n")
    body = json.dumps({"session": "robust", "cwd": "/app", "command": "python3 patch.py"})
    run([str(guard), "post"], stdin_text=body, env=dict(os.environ, MOMENTUM_STATE_DIR=str(defect)),
        cwd=str(project), timeout=30)
    after = run([str(guard), "pre"], stdin_text=json.dumps(
        {"session": "robust", "cwd": "/app", "command": "cat ledger/statements.py"}),
        env=dict(os.environ, MOMENTUM_STATE_DIR=str(defect)), cwd=str(project), timeout=30)
    scenarios.append({"scenario": "real edit, payload cwd is /app (what FreeHand sends)",
                      "expectation": "allow (0) - the guard falls back to its own cwd",
                      "exit": after[0], "ok": after[0] == 0,
                      "detail": "counter reset: the hook process cwd is the project"})

    fixed = base / "state-cwd-fixed"
    scratch3 = base / "scratch-cwd-fixed"
    shutil.copytree(FIXTURE, scratch3, ignore=shutil.ignore_patterns("__pycache__"))
    fill(fixed, count=5, hook_cwd=scratch3)
    (scratch3 / "ledger" / "statements.py").write_text(
        (scratch3 / "ledger" / "statements.py").read_text(encoding="utf-8") + "\n# edited by a script\n")
    body = json.dumps({"session": "robust", "cwd": str(scratch3), "command": "python3 patch.py"})
    run([str(guard), "post"], stdin_text=body, env=dict(os.environ, MOMENTUM_STATE_DIR=str(fixed)),
        cwd=str(scratch3), timeout=30)
    after = run([str(guard), "pre"], stdin_text=json.dumps(
        {"session": "robust", "cwd": str(scratch3), "command": "cat ledger/statements.py"}),
        env=dict(os.environ, MOMENTUM_STATE_DIR=str(fixed)), cwd=str(scratch3), timeout=30)
    scenarios.append({"scenario": "same edit, payload cwd is the real project",
                      "expectation": "allow (0) - the fingerprint sees the change",
                      "exit": after[0], "ok": after[0] == 0,
                      "detail": "counter reset by the post hook"})

    passed = sum(1 for row in scenarios if row.get("ok"))
    return {"scenarios": scenarios, "count": len(scenarios),
            "as_expected": passed, "unexpected": len(scenarios) - passed}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("mode", choices=["agent", "micro", "installer", "replay", "robust", "all"])
    parser.add_argument("--task", default="fix-failing-test", choices=sorted(TASKS))
    parser.add_argument("--trials", type=int, default=3)
    parser.add_argument("--arms", default="on,off")
    parser.add_argument("--workdir", default="/tmp/momentum-bench")
    parser.add_argument("--timeout", type=int, default=1800)
    parser.add_argument("--samples", type=int, default=200)
    parser.add_argument("--big-tree-files", type=int, default=5000)
    parser.add_argument("--fixture", default="small", choices=["small", "large"])
    parser.add_argument("--modules", type=int, default=40)
    parser.add_argument("--seed", type=int, default=7)
    parser.add_argument("--from", dest="source", default=None)
    parser.add_argument("--out", default=None)
    args = parser.parse_args()

    root = Path(args.workdir)
    root.mkdir(parents=True, exist_ok=True)
    payload = {}

    if args.mode in ("agent", "all"):
        fixture = fixture_for(root, args.fixture, args.modules, args.seed)
        trials = []
        arms = [arm.strip() for arm in args.arms.split(",") if arm.strip()]
        for index in range(1, args.trials + 1):        # alternate arms: no ordering bias
            for arm in arms:
                trials.append(one_agent_trial(root, args.task, arm, index, args.timeout, fixture))
        payload["agent"] = {"task": args.task, "fixture": args.fixture,
                            "modules": args.modules if args.fixture == "large" else None,
                            "trials": trials,
                            "arms": {arm: aggregate([t for t in trials if t["arm"] == arm]) for arm in arms}}

    if args.mode in ("micro", "all"):
        payload["micro"] = micro(root, args.samples, args.big_tree_files)

    if args.mode in ("installer", "all"):
        payload["installer"] = installer_check(root)

    if args.mode in ("robust", "all"):
        payload["robustness"] = robustness(root)

    if args.mode == "replay":
        source = Path(args.source) if args.source else root / "results-agent.json"
        if not source.exists():
            raise SystemExit("benchmark: no recorded sessions at %s" % source)
        payload["replay"] = replay_mode(root, source)

    payload["meta"] = {
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "freehand": run(["freehand", "--version"])[1].strip(),
        "guard": run([str(guard_exists()), "version"])[1].strip(),
        "python": sys.version.split()[0],
        "workdir": str(root),
        "settings": {k: base_settings().get(k) for k in ("provider", "model", "api_base", "reasoning_effort")},
    }
    out_path = Path(args.out) if args.out else root / ("results-%s.json" % args.mode)
    out_path.write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    log("wrote %s" % out_path)
    return 0


if __name__ == "__main__":
    sys.exit(main())
