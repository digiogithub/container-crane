---
type: comment
item: CRANE-US-0072
author: jose-f-rives-lirola
author_name: Jose F. Rives Lirola
author_email: jose@digio.es
created: 2026-12-14T20:04:20Z
kind: comment
---

Done 2026-12-14. Public repo github.com/digiogithub/container-crane; .github/workflows/release.yml on tags vX.Y.Z: version check (tag = Cargo.toml = Chart version/appVersion; Dockerfile wasm-bindgen = Cargo.lock), native amd64/arm64 image builds joined in one manifest (X.Y.Z, X.Y, latest), chart lint + OCI push, GitHub release with the chart. First run failed on arm64 (prebuilt wasm-bindgen needs glibc 2.38; fixed by building wasm-bindgen-cli in the builder, 24f3617); v0.1.0 was re-pointed to that commit before anything but the identical chart had been published. Verified: anonymous pull of ghcr.io/digiogithub/container-crane:0.1.0 (amd64+arm64) and oci://ghcr.io/digiogithub/charts/container-crane 0.1.0, image runs, release has container-crane-0.1.0.tgz.
