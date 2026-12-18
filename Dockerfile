# nexus-katana — multi-stage Docker image (SPEC-011-distribution).
#
# Spec contract:
#   build   : rust:1.94 (the workspace MSRV — the one the MSRV job of
#             SPEC-012 checks; the image compiles the whole workspace).
#   runtime : debian:bookworm-slim + git (the git CLI is required by the
#             git oracle, SPEC-002 — the image does not run without it).
#   EXPOSE 8311, ENTRYPOINT `nexus serve --bind 0.0.0.0`.
#
# Non-loopback bind is the SPEC-011 container opt-in: the Dockerfile sets
# NEXUS_CONTAINER=1 (the only value that unlocks 0.0.0.0, see
# crates/api/src/server.rs `parse_bind`) — behind a container network only;
# port publishing remains the only access path.
# The Host guard (anti DNS-rebinding, SPEC-005) stays active: with
# `-p 8311:8311`, the browser talks to `localhost:8311` (already allowlisted).
# For access by IP/container name, the allowlist is configurable:
#   docker run -e NEXUS_EXTRA_HOSTS="198.51.100.10,dashboard.lan" …
#
# UI stage (SPEC-006/016): the dashboard is a Vite SPA served statically by
# the same binary. Since SPEC-016 it is EMBEDDED in the binary at compile
# time: stage [2] copies the dist BEFORE the cargo build (the nexus-api
# build script reads it) — the old runtime copy (COPY --from=ui in stage
# [3]) is gone, the WORKDIR /opt/nexus no longer carries meaning (kept,
# harmless: the ENTRYPOINT already passes --data-dir /data).
#
# Budgets: binary < 20 MB stripped (SPEC-013), image ≤ 300 MB (SPEC-011
# amended — the initial "< 50 MB" was unfeasible with the imposed runtime:
# bookworm-slim ≈ 85 MB + git/perl/libcurl/libdbus ≈ 98 MB, breakdown in
# the spec). The `budgets`/`docker-image` steps of release.yml fail on
# overshoot. Proof limited to amd64: aarch64 Docker not set up (no qemu on
# the proof machine), explicitly deferred.
#
# Run (persistent /data volume, SPEC-011):
#   docker run -p 8311:8311 -v nexus-data:/data ghcr.io/n3xusforge/nexus-katana

# --- [1] UI: dashboard SPA (Vite + Preact, SPEC-006) -----------------------
FROM node:22-bookworm-slim AS ui
WORKDIR /ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY ui/ ./
RUN npm run build

# --- [2] build: full workspace, release profile (rust:1.94) ----------------
# bookworm VARIANT required: the bare `rust:1.94` tag currently points to a
# newer Debian base (glibc 2.38+) — the binary would refuse to start on the
# bookworm-slim runtime (glibc 2.36, GLIBC_2.38/39 symbols not found). The
# -bookworm variant keeps the EXACT tool version of the spec (1.94, MSRV)
# AND build/runtime glibc coherence.
FROM rust:1.94-bookworm AS build
# Workspace link-time dependencies: keyring (SPEC-009, Secret Service via
# libdbus — feature `sync-secret-service`) requires libdbus-1-dev +
# pkg-config at build time; the runtime needs neither.
RUN apt-get update \
    && apt-get install -y --no-install-recommends pkg-config libdbus-1-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
# Manifests first: the dependency layer stays cached as long as only the
# code changes (pinned Cargo.lock, SPEC-001).
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
# SPEC-016: the SPA is copied BEFORE the cargo build — the nexus-api build
# script embeds /src/ui/dist into the binary (path ../../ui/dist relative
# to /src/crates/api). INTER-STAGE copy: it does not go through the build
# context, the `ui/dist` exclusion in .dockerignore has no effect.
COPY --from=ui /ui/dist /src/ui/dist
# `--profile dist` (defined in the root Cargo.toml, SPEC-011): same profile
# as the cargo-dist archives — thin LTO + stripped symbols (SPEC-013
# budget: binary < 20 MB stripped). Output: target/dist/nexus.
RUN cargo build --locked --profile dist -p nexus-cli

# --- [3] runtime: debian:bookworm-slim + git (git oracle, SPEC-002) --------
# libdbus-1-3: the keyring (SPEC-009, Secret Service) links libdbus-1.so.3 —
# the binary does not start without it. git: git oracle (SPEC-002).
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends git libdbus-1-3 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/dist/nexus /usr/local/bin/nexus
# SPEC-016: NO runtime UI copy anymore — it lives in the binary
# (the old line `COPY --from=ui /ui/dist /opt/nexus/ui/dist` is removed).
# Container opt-in (SPEC-011): unlocks `--bind 0.0.0.0` in THIS container;
# the binary stays strict loopback outside containers.
ENV NEXUS_CONTAINER=1
# Kept, harmless (SPEC-016): no UI file expected next to the process
# anymore — the ENTRYPOINT passes --data-dir /data, the WORKDIR carries
# nothing (the old ui/dist copy used to live there).
WORKDIR /opt/nexus
# NB: no VOLUME directive — the spec does not declare one and an implicit
# VOLUME would create an anonymous volume on every `docker run` without -v.
# The volume is explicit at run time (SPEC-011):
#   docker run -p 8311:8311 -v nexus-data:/data ghcr.io/n3xusforge/nexus-katana
EXPOSE 8311
ENTRYPOINT ["nexus", "serve", "--bind", "0.0.0.0", "--data-dir", "/data"]
