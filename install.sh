#!/usr/bin/env bash
# Build momentum-guard, install the binary under ~/.freehand/bin and wire the
# lifecycle hooks into ~/.freehand/config.json. Idempotent, no dependencies
# beyond cargo + python3 (used only for the JSON edit).
set -euo pipefail

PREFIX="${FREEHAND_HOME:-$HOME/.freehand}"
NO_CONFIG=0
SKIP_BUILD=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --no-config) NO_CONFIG=1 ;;
    --no-build) SKIP_BUILD=1 ;;
    --prefix) PREFIX="$2"; shift ;;
    -h|--help)
      sed -n '2,6p' "$0"
      echo "usage: install.sh [--no-config] [--no-build] [--prefix DIR]"
      exit 0
      ;;
    *) echo "install.sh: unknown option $1" >&2; exit 2 ;;
  esac
  shift
done

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="$PREFIX/bin"
BIN_PATH="$BIN_DIR/momentum-guard"
CONFIG="$PREFIX/config.json"

# cargo is only needed to build. With --no-build a prebuilt
# target/release/momentum-guard is used as-is, so a machine without a Rust
# toolchain (or without cargo on PATH) can still install it; the missing-binary
# check below is the only failure --no-build can hit.
if [[ $SKIP_BUILD -eq 0 ]]; then
  if command -v cargo >/dev/null 2>&1; then
    CARGO=cargo
  elif [[ -x "$HOME/.cargo/bin/cargo" ]]; then
    export PATH="$HOME/.cargo/bin:$PATH"
    CARGO="$HOME/.cargo/bin/cargo"
  else
    echo "install.sh: cargo not found; install Rust or pass --no-build" >&2
    exit 1
  fi

  echo "==> building release binary"
  (cd "$ROOT" && "$CARGO" build --release --quiet)
fi

if [[ ! -x "$ROOT/target/release/momentum-guard" ]]; then
  echo "install.sh: target/release/momentum-guard missing (use --no-build after building)" >&2
  exit 1
fi

mkdir -p "$BIN_DIR"
install -m 0755 "$ROOT/target/release/momentum-guard" "$BIN_PATH"
echo "==> installed $BIN_PATH ($("$BIN_PATH" version))"

if [[ $NO_CONFIG -eq 1 ]]; then
  echo "==> skipping config wiring (--no-config)"
  exit 0
fi

mkdir -p "$PREFIX"
if [[ ! -f "$CONFIG" ]]; then
  echo "==> creating $CONFIG"
  printf '{\n}\n' > "$CONFIG"
else
  backup="$CONFIG.bak-$(date +%Y%m%d-%H%M%S)"
  cp "$CONFIG" "$backup"
  echo "==> backed up $CONFIG to $backup"
fi

BIN_PATH="$BIN_PATH" CONFIG_PATH="$CONFIG" python3 - <<'PY'
import json, os

config_path = os.environ["CONFIG_PATH"]
bin_path = os.environ["BIN_PATH"]

with open(config_path, "r", encoding="utf-8") as handle:
    raw = handle.read().strip()
config = json.loads(raw) if raw else {}
if not isinstance(config, dict):
    raise SystemExit("config.json must contain a JSON object")

hooks = config.get("hooks")
if not isinstance(hooks, dict):
    hooks = {}
    config["hooks"] = hooks

wanted = [
    ("pre_bash", "pre", 5),
    ("post_bash", "post", 5),
    ("post_turn", "post-turn", 5),
]

def is_ours(entry):
    if isinstance(entry, str):
        return "momentum-guard" in entry
    if isinstance(entry, dict):
        command = entry.get("command") or entry.get("cmd") or ""
        return "momentum-guard" in str(command)
    return False

for event, mode, timeout in wanted:
    entries = hooks.get(event)
    if entries is None:
        entries = []
    elif not isinstance(entries, list):
        raise SystemExit("hooks.%s must be a list" % event)
    kept = [entry for entry in entries if not is_ours(entry)]
    kept.append({"command": "%s %s" % (bin_path, mode), "timeout_s": timeout})
    hooks[event] = kept

with open(config_path, "w", encoding="utf-8") as handle:
    json.dump(config, handle, indent=2, ensure_ascii=False)
    handle.write("\n")

print("==> wired hooks.pre_bash, hooks.post_bash and hooks.post_turn in", config_path)
PY

echo "==> verifying"
"$BIN_PATH" doctor | sed 's/^/    /'
echo "done. Start a new FreeHand session (or restart it) to pick up the hooks."
