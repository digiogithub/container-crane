#!/bin/sh
# Lint and render the Helm chart with representative value combinations.
set -eu
CHART="$(dirname "$0")/../charts/container-crane"
helm lint "$CHART"
render() { helm template t "$CHART" "$@" >/dev/null; }
render
render --set rbac.minimal=true
render --set service.type=NodePort --set edge.enabled=true
render --set ingress.enabled=false --set persistence.enabled=false
render --set admin.existingSecret=crane-admin --set sso.existingSecret=crane-sso
render --set ingress.host=crane.example.com --set 'ingress.tls[0].secretName=crane-tls' --set 'ingress.tls[0].hosts[0]=crane.example.com'
render --set importPortainer.enabled=true --set importPortainer.existingClaim=old --set importPortainer.secretName=pk
helm template t "$CHART" --set importPortainer.enabled=true --set importPortainer.existingClaim=old | grep -q -- "--import-portainer=/import"
helm template t "$CHART" | grep -q -- "--trusted-proxies=10.42.0.0/16"
render --set agent.enabled=true --set agent.secretName=crane-agent
render --set server.enabled=false --set agent.enabled=true --set agent.service.type=ClusterIP
helm template t "$CHART" --set agent.enabled=true --set agent.secretName=s | grep -q "name: AGENT_SECRET"
helm template t "$CHART" --set agent.enabled=true | grep -q "nodePort: 30778"
# Agent only: no server objects.
! helm template t "$CHART" --set server.enabled=false --set agent.enabled=true | grep -q "name: container-crane$"
# NodePort values must appear when requested.
helm template t "$CHART" --set service.type=NodePort | grep -q 'nodePort: 30777'
# Toggling rbac.minimal must not reuse the binding name (roleRef is immutable).
helm template t "$CHART" --set rbac.minimal=true | grep -q "name: t-container-crane-minimal"
echo "chart OK"
