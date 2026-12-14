# syntax=docker/dockerfile:1.7
# container-crane image: Rust binary with the embedded web UI, plus the docker CLI,
# compose plugin and helm used for stacks and charts (ADR 0011, ADR 0012).

ARG RUST_VERSION=1.99
ARG NODE_MAJOR=24

FROM rust:${RUST_VERSION}-bookworm AS builder
ARG NODE_MAJOR
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl gnupg \
 && curl -fsSL https://deb.nodesource.com/setup_${NODE_MAJOR}.x | bash - \
 && apt-get install -y --no-install-recommends nodejs \
 && rm -rf /var/lib/apt/lists/* \
 && corepack enable \
 && rustup target add wasm32-unknown-unknown \
 && curl -fsSL https://rustwasm.github.io/wasm-pack/installer/init.sh | sh
WORKDIR /src
COPY . .
# Web UI (builds the WASM worker module first), then the server embedding it.
RUN --mount=type=cache,target=/root/.local/share/pnpm \
    cd web && pnpm install --frozen-lockfile && pnpm build
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release -p crane-server \
 && cp target/release/container-crane /usr/local/bin/container-crane

FROM docker:cli AS dockercli
FROM docker/compose-bin:v2 AS compose
FROM alpine/helm:3 AS helm

FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates git openssh-client tini \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --uid 1000 --user-group --home-dir /data --no-create-home crane \
 && mkdir -p /data && chown crane:crane /data
COPY --from=dockercli /usr/local/bin/docker /usr/local/bin/docker
COPY --from=compose /docker-compose /usr/local/lib/docker/cli-plugins/docker-compose
COPY --from=helm /usr/bin/helm /usr/local/bin/helm
COPY --from=builder /usr/local/bin/container-crane /usr/local/bin/container-crane
VOLUME /data
EXPOSE 9000 9443 8000
USER crane
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/container-crane"]
CMD ["--data", "/data"]
