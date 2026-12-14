#!/bin/sh
# Installs the Helm chart on a throwaway k3s cluster running in local Docker and checks
# that the server comes up, manages its own cluster in-cluster, keeps its data across a
# pod restart, survives an upgrade to minimal RBAC and uninstalls cleanly.
#
# Needs: docker (context $DOCKER_CONTEXT, default "default"), helm, python3, curl, the
# images rancher/k3s:v1.33.6-k3s1 and debian:trixie-slim, and a built server binary with
# the web UI embedded (`cd web && pnpm build`, then `cargo build --release -p
# crane-server`; CRANE_BIN overrides the path). The test image is that binary on
# debian:trixie-slim with the host's CA bundle (no download), imported into k3s with pullPolicy Never. Everything
# it creates is labelled crane.test=1 and removed on exit.
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CHART="$ROOT/charts/container-crane"
BIN="${CRANE_BIN:-$ROOT/target/release/container-crane}"
D="docker --context ${DOCKER_CONTEXT:-default}"
NAME=crane-chart-k3s
IMAGE=container-crane:chart-test
API_PORT="${API_PORT:-16450}"
HTTP_PORT="${HTTP_PORT:-17777}"
PASSWORD=chart-test-password-1
BASE="http://127.0.0.1:$HTTP_PORT"
WORK="$(mktemp -d)"

cleanup() {
	$D rm -f "$NAME" >/dev/null 2>&1 || true
	$D rmi "$IMAGE" >/dev/null 2>&1 || true
	rm -rf "$WORK"
}
trap cleanup EXIT
step() { printf '== %s\n' "$*"; }
fail() {
	printf 'FAIL: %s\n' "$*" >&2
	$D exec "$NAME" kubectl -n crane get all,pvc >&2 2>/dev/null || true
	$D exec "$NAME" kubectl -n crane logs -l app.kubernetes.io/name=container-crane --tail=50 >&2 2>/dev/null || true
	exit 1
}
k() { $D exec "$NAME" kubectl "$@"; }
json() { python3 -c "import json,sys; d=json.load(sys.stdin); print($1)"; }
login() {
	curl -fsS "$BASE/api/auth" -H 'Content-Type: application/json' \
		-d "{\"Username\":\"admin\",\"Password\":\"$PASSWORD\"}" | json 'd["jwt"]'
}
get() { curl -fsS "$BASE$1" -H "Authorization: Bearer $TOKEN"; }
post() { curl -fsS "$BASE$1" -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' -d "$2"; }
wait_http() {
	i=0
	until curl -fsS -o /dev/null "$BASE/api/system/status" 2>/dev/null; do
		i=$((i + 1))
		[ "$i" -lt 90 ] || fail "server not reachable on $BASE"
		sleep 2
	done
}

[ -x "$BIN" ] || fail "no server binary at $BIN (build it first or set CRANE_BIN)"

step "building $IMAGE from $BIN"
cp "$BIN" "$WORK/container-crane"
# The official image installs ca-certificates; this one takes the host's bundle.
cp -L /etc/ssl/certs/ca-certificates.crt "$WORK/ca-certificates.crt"
cat >"$WORK/Dockerfile" <<'EOF'
FROM debian:trixie-slim
RUN useradd --uid 1000 --user-group --home-dir /data --no-create-home crane \
 && mkdir -p /data && chown crane:crane /data
COPY ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY container-crane /usr/local/bin/container-crane
USER crane
ENTRYPOINT ["/usr/local/bin/container-crane"]
CMD ["--data", "/data"]
EOF
$D build -q --label crane.test=1 -t "$IMAGE" "$WORK" >/dev/null

step "starting k3s ($NAME)"
$D rm -f "$NAME" >/dev/null 2>&1 || true
$D run -d --name "$NAME" --label crane.test=1 --privileged \
	-p "127.0.0.1:$API_PORT:6443" -p "127.0.0.1:$HTTP_PORT:30777" \
	rancher/k3s:v1.33.6-k3s1 server --disable=traefik,metrics-server --tls-san 127.0.0.1 >/dev/null
i=0
until k get nodes 2>/dev/null | grep -q ' Ready'; do
	i=$((i + 1))
	[ "$i" -lt 90 ] || fail "k3s node not ready"
	sleep 2
done
$D save "$IMAGE" | $D exec -i "$NAME" ctr images import - >/dev/null
$D exec "$NAME" cat /etc/rancher/k3s/k3s.yaml | sed "s/127.0.0.1:6443/127.0.0.1:$API_PORT/" >"$WORK/kubeconfig"
export KUBECONFIG="$WORK/kubeconfig"

step "helm install"
k create namespace crane >/dev/null
k -n crane create secret generic crane-admin --from-literal=password="$PASSWORD" >/dev/null
helm install crane "$CHART" -n crane \
	--set image.repository=container-crane --set image.tag=chart-test --set image.pullPolicy=Never \
	--set service.type=NodePort --set ingress.enabled=false --set admin.existingSecret=crane-admin \
	--wait --timeout 5m >/dev/null || fail "helm install"
wait_http
TOKEN="$(login)" || fail "admin login with the chart's secret"

step "in-cluster environment"
ENV_ID="$(post /api/crane/environments '{"name":"local","kind":"kubernetes_local","url":""}' | json 'd["id"]')" ||
	fail "creating the in-cluster environment"
get "/api/kubernetes/$ENV_ID/namespaces" | grep -q '"crane"' || fail "namespaces through the service account"
post /api/tags '{"Name":"chart-test"}' >/dev/null || fail "creating a tag"

step "data survives a pod restart"
k -n crane delete pod -l app.kubernetes.io/name=container-crane --wait=true >/dev/null
k -n crane rollout status deployment --timeout=180s >/dev/null || fail "rollout after the restart"
wait_http
TOKEN="$(login)" || fail "login after the restart"
get /api/tags | grep -q '"chart-test"' || fail "the tag is gone after the restart"

step "upgrade to minimal RBAC"
helm upgrade crane "$CHART" -n crane --reuse-values --set rbac.minimal=true --wait --timeout 5m >/dev/null ||
	fail "helm upgrade"
wait_http
TOKEN="$(login)"
get "/api/kubernetes/$ENV_ID/namespaces" | grep -q '"crane"' || fail "namespaces with minimal RBAC"

step "helm uninstall"
helm uninstall crane -n crane --wait --timeout 3m >/dev/null || fail "helm uninstall"
[ -z "$(k -n crane get deployment,service -o name 2>/dev/null)" ] || fail "objects left after uninstall"
k get clusterrolebinding -o name | grep -q crane && fail "cluster role binding left after uninstall"

echo "chart install OK"
