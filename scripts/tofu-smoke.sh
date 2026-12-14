#!/usr/bin/env bash
# OpenTofu smoke suite for the reference product's Terraform provider (CRANE-US-0033):
# starts a throwaway container-crane on 127.0.0.1, then runs init, apply, a plan that
# must show no changes, and destroy with scripts/tofu-smoke/main.tf.
#
#   CRANE_BIN=target/debug/container-crane scripts/tofu-smoke.sh          # core resources
#   CRANE_BIN=... SMOKE_DOCKER=1 scripts/tofu-smoke.sh                    # + local Docker
#
# Needs `tofu` on PATH (the provider is downloaded once into ~/.cache/crane-tofu-plugins),
# and for SMOKE_DOCKER=1 the local Docker daemon on /var/run/docker.sock with compose
# and alpine:latest. Local throwaway targets only.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
bin="${CRANE_BIN:-$here/../target/debug/container-crane}"
command -v tofu >/dev/null || { echo "tofu not found on PATH" >&2; exit 2; }
[ -x "$bin" ] || { echo "no server binary at $bin (set CRANE_BIN or cargo build -p crane-server)" >&2; exit 2; }

work="$(mktemp -d)"
port="$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"
base="http://127.0.0.1:$port"
pid=""
cleanup() {
  if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
  rm -rf "$work"
}
trap cleanup EXIT

printf 'smoke-admin-password' > "$work/pw"
"$bin" --data "$work/data" --bind "127.0.0.1:$port" --https-disabled --tunnel-disabled \
  --admin-password-file "$work/pw" --snapshot-interval 0 >"$work/server.log" 2>&1 &
pid=$!
for _ in $(seq 1 100); do
  curl -fsS "$base/api/system/status" >/dev/null 2>&1 && break
  sleep 0.2
done
curl -fsS "$base/api/system/status" >/dev/null || { cat "$work/server.log" >&2; exit 1; }

jwt="$(curl -fsS "$base/api/auth" -H 'content-type: application/json' \
  -d '{"Username":"admin","Password":"smoke-admin-password"}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["jwt"])')"
key="$(curl -fsS "$base/api/users/1/tokens" -H "Authorization: Bearer $jwt" -H 'content-type: application/json' \
  -d '{"description":"tofu-smoke","password":"smoke-admin-password"}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["rawAPIKey"])')"

mkdir -p "$work/tf" "${TF_PLUGIN_CACHE_DIR:=$HOME/.cache/crane-tofu-plugins}"
export TF_PLUGIN_CACHE_DIR
cp "$here/tofu-smoke/main.tf" "$work/tf/"
cd "$work/tf"
export TF_VAR_endpoint="$base" TF_VAR_api_key="$key" TF_VAR_docker="$([ "${SMOKE_DOCKER:-0}" = 1 ] && echo true || echo false)"
export TF_IN_AUTOMATION=1
fail() { echo "FAILED: $1" >&2; tail -n 40 "$work/server.log" >&2; exit 1; }
tofu init -input=false -no-color >/dev/null || fail "init"
tofu apply -input=false -auto-approve -no-color || fail "apply"
set +e
tofu plan -input=false -detailed-exitcode -no-color >"$work/plan.txt"
code=$?
set -e
if [ "$code" -ne 0 ]; then cat "$work/plan.txt"; fail "plan after apply is not empty (exit $code)"; fi
tofu destroy -input=false -auto-approve -no-color || fail "destroy"
echo "tofu smoke suite passed (docker=$TF_VAR_docker)"
