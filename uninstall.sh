#!/usr/bin/env bash
# Remove the momentum-guard hook entries from ~/.freehand/config.json and delete
# the installed binary. The config file is backed up first.
set -euo pipefail

PREFIX="${FREEHAND_HOME:-$HOME/.freehand}"
KEEP_BINARY=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --keep-binary) KEEP_BINARY=1 ;;
    --prefix) PREFIX="$2"; shift ;;
    -h|--help) echo "usage: uninstall.sh [--keep-binary] [--prefix DIR]"; exit 0 ;;
    *) echo "uninstall.sh: unknown option $1" >&2; exit 2 ;;
  esac
  shift
done

# Derived after option parsing: `--prefix` has to move the config file and the
# installed binary along with it, otherwise uninstalling touches the wrong
# FreeHand home.
CONFIG="$PREFIX/config.json"
BIN_PATH="$PREFIX/bin/momentum-guard"

if [[ -f "$CONFIG" ]]; then
  backup="$CONFIG.bak-$(date +%Y%m%d-%H%M%S)"
  cp "$CONFIG" "$backup"
  CONFIG_PATH="$CONFIG" python3 - <<'PY'
import json, os

config_path = os.environ["CONFIG_PATH"]
with open(config_path, "r", encoding="utf-8") as handle:
    raw = handle.read().strip()
config = json.loads(raw) if raw else {}
hooks = config.get("hooks")
changed = False

def is_ours(entry):
    if isinstance(entry, str):
        return "momentum-guard" in entry
    if isinstance(entry, dict):
        return "momentum-guard" in str(entry.get("command") or entry.get("cmd") or "")
    return False

if isinstance(hooks, dict):
    for event in list(hooks):
        entries = hooks[event]
        if not isinstance(entries, list):
            continue
        kept = [entry for entry in entries if not is_ours(entry)]
        if len(kept) != len(entries):
            changed = True
        if kept:
            hooks[event] = kept
        else:
            del hooks[event]
    if not hooks:
        config.pop("hooks", None)

if changed:
    with open(config_path, "w", encoding="utf-8") as handle:
        json.dump(config, handle, indent=2, ensure_ascii=False)
        handle.write("\n")
    print("==> removed momentum-guard hooks from", config_path)
else:
    print("==> no momentum-guard hooks found in", config_path)
PY
  echo "==> backup at $backup"
else
  echo "==> $CONFIG not found, nothing to unhook"
fi

if [[ $KEEP_BINARY -eq 0 && -e "$BIN_PATH" ]]; then
  rm -f "$BIN_PATH"
  echo "==> removed $BIN_PATH"
fi

STATE_DIR="${MOMENTUM_STATE_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}/momentum-guard}"
if [[ -d "$STATE_DIR" ]]; then
  rm -rf "$STATE_DIR"
  echo "==> removed $STATE_DIR"
fi
echo "done."
