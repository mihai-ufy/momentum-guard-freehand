#!/usr/bin/env bash
# Replay a "reading in circles" session against a scratch project so the
# behaviour of the guard is visible without touching a real agent.
#
#   ./examples/demo.sh [path-to-binary]
set -euo pipefail

BIN="${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/target/release/momentum-guard}"
if [[ ! -x "$BIN" ]]; then
  BIN="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/target/debug/momentum-guard"
fi
if [[ ! -x "$BIN" ]]; then
  echo "demo: build the binary first (cargo build)" >&2
  exit 1
fi

WORK="$(mktemp -d)"
STATE="$(mktemp -d)"
trap 'rm -rf "$WORK" "$STATE"' EXIT

cd "$WORK"
git init -q
git config user.email demo@example.com
git config user.name demo
printf 'fn main() {\n    println!("hello");\n}\n' > main.rs
printf '[package]\nname = "demo"\n' > Cargo.toml
git add -A
git commit -qm initial

export MOMENTUM_STATE_DIR="$STATE"
export MOMENTUM_THRESHOLD=5

hook() {
  local mode="$1" command="$2" code
  local payload
  payload=$(printf '{"session":"demo","cwd":"%s","command":%s}' "$WORK" \
    "$(python3 -c 'import json,sys; print(json.dumps(sys.argv[1]))' "$command")")
  set +e
  printf '%s' "$payload" | MOMENTUM_STATE_DIR="$STATE" "$BIN" "$mode" 2>&1 | sed 's/^/    /'
  code=${PIPESTATUS[1]}
  set -e
  printf '    [exit %s] %s\n' "$code" "$command"
}

echo "== five inspections: allowed, counter climbs =="
for i in 1 2 3 4 5; do
  hook pre "cat main.rs"
done

echo
echo "== the sixth inspection: refused =="
hook pre "cat main.rs"

echo
echo "== verification and edits are never refused =="
hook pre "cargo test"
hook pre "sed -i 's/hello/hi/' main.rs"

echo
echo "== after the edit the post hook resets the counter =="
hook post "sed -i 's/hello/hi/' main.rs"
hook pre "cat main.rs"
hook pre "cat main.rs"

echo
echo "== state =="
"$BIN" state
