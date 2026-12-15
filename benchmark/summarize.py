#!/usr/bin/env python3
"""Turn benchmark result JSON into the tables that go into results.md.

    python3 benchmark/summarize.py /tmp/momentum-bench/results-*.json
"""

from __future__ import annotations

import json
import sys
from pathlib import Path
from statistics import mean, median


def fmt(values, digits=1):
    if not values:
        return "-"
    if len(values) == 1:
        return "%.*f" % (digits, values[0])
    return "%.*f (%s)" % (digits, mean(values), ", ".join("%.*f" % (digits, v) for v in values))


def agent_table(data: dict) -> str:
    trials = data.get("agent", {}).get("trials", [])
    if not trials:
        return "_no agent trials_"
    arms = sorted({t["arm"] for t in trials})
    lines = ["| arm | solved | wall s | model calls | tool calls | reads | edits |",
             "| --- | --- | --- | --- | --- | --- | --- |"]
    for arm in arms:
        chosen = [t for t in trials if t["arm"] == arm]
        solved = sum(1 for t in chosen if t.get("suite") == "pass")
        lines.append("| %s | %d/%d | %s | %s | %s | %s | %s |" % (
            arm, solved, len(chosen),
            fmt([t["wall_s"] for t in chosen]),
            fmt([t["model_calls"] for t in chosen], 0),
            fmt([t["tool_calls"] for t in chosen], 0),
            fmt([t["inspections"] for t in chosen], 0),
            fmt([t["mutations"] for t in chosen], 0)))
    lines.append("")
    lines.append("| arm | blocked calls | first edit at call | input tokens | output tokens |")
    lines.append("| --- | --- | --- | --- | --- |")
    for arm in arms:
        chosen = [t for t in trials if t["arm"] == arm]
        lines.append("| %s | %s | %s | %s | %s |" % (
            arm,
            fmt([len(t["blocked_calls"]) for t in chosen], 1),
            fmt([t["first_mutation_at"] or 0 for t in chosen], 0),
            fmt([t["usage"]["input_tokens"] for t in chosen], 0),
            fmt([t["usage"]["output_tokens"] for t in chosen], 0)))
    return "\n".join(lines)


def per_trial_table(data: dict) -> str:
    trials = data.get("agent", {}).get("trials", [])
    lines = ["| trial | arm | suite | wall s | calls | reads | edits | blocked | first edit | output tokens |",
             "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |"]
    for trial in trials:
        lines.append("| %s#%d | %s | %s | %s | %d | %d | %d | %d | %s | %d |" % (
            trial["arm"], trial["trial"], trial["arm"],
            "pass" if trial.get("suite") == "pass" else "fail",
            trial["wall_s"], trial["tool_calls"], trial["inspections"], trial["mutations"],
            len(trial["blocked_calls"]),
            trial["first_mutation_at"] or "-", trial["usage"]["output_tokens"]))
    return "\n".join(lines)


def micro_table(data: dict) -> str:
    micro = data.get("micro", {})
    rows = [value for value in micro.values() if isinstance(value, dict)]
    if not rows:
        return "_no micro samples_"
    lines = ["| what | n | mean ms | p50 | p90 | p99 | max |",
             "| --- | --- | --- | --- | --- | --- | --- |"]
    for row in rows:
        lines.append("| %s | %d | %s | %s | %s | %s | %s |" % (
            row["label"], row["samples"], row["mean_ms"], row["p50_ms"],
            row["p90_ms"], row["p99_ms"], row["max_ms"]))
    if isinstance(micro.get("binary_bytes"), int):
        lines.append("")
        lines.append("Binary: %d bytes (%.1f KiB), statically linked, no dependencies."
                     % (micro["binary_bytes"], micro["binary_bytes"] / 1024))
    return "\n".join(lines)


def robust_table(data: dict) -> str:
    rows = data.get("robustness", {}).get("scenarios", [])
    if not rows:
        return "_no robustness rows_"
    lines = ["| scenario | expected | exit | |", "| --- | --- | --- | --- |"]
    for row in rows:
        lines.append("| %s | %s | %d | %s |" % (
            row["scenario"], row["expectation"], row["exit"], "ok" if row.get("ok") else "MISMATCH"))
    return "\n".join(lines)


def replay_table(data: dict) -> str:
    rows = data.get("replay", {}).get("sessions", [])
    if not rows:
        return "_no replay rows_"
    lines = ["| session | commands | allowed | blocked | ms/command | refusal bytes |",
             "| --- | --- | --- | --- | --- | --- |"]
    for row in rows:
        lines.append("| %s | %d | %d | %d | %s | %d |" % (
            row["label"], row["commands"], row["allowed"], row["blocked"],
            row["ms_per_command"], row["refusal_bytes"]))
    return "\n".join(lines)


def main() -> int:
    for path in sys.argv[1:]:
        data = json.loads(Path(path).read_text(encoding="utf-8"))
        print("\n## %s\n" % Path(path).name)
        if "agent" in data:
            print("### arms\n\n%s\n\n### per trial\n\n%s" % (agent_table(data), per_trial_table(data)))
        if "micro" in data:
            print("### micro\n\n%s" % micro_table(data))
        if "robustness" in data:
            print("\n### robustness\n\n%s" % robust_table(data))
        if "replay" in data:
            print("\n### replay\n\n%s" % replay_table(data))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
