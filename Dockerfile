# Multi-arch: CI builds each architecture on a native runner (no QEMU for the Rust compile).

# --- web UI: architecture-independent output, so build once on the build platform
FROM --platform=$BUILDPLATFORM node:24-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY web/ ./
RUN npm run build

# --- server: the SPA is embedded at compile time (rust-embed), so dist must exist first
FROM rust:1.100-slim-trixie AS server
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates/ crates/
COPY --from=web /src/web/dist web/dist
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p homeops-server \
 && cp target/release/homeops /homeops

# --- runtime: no shell, no package manager, non-root
FROM gcr.io/distroless/cc-debian13:nonroot
COPY --from=server /homeops /usr/local/bin/homeops
# Numeric (distroless "nonroot") so Kubernetes can verify runAsNonRoot.
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/homeops"]
CMD ["serve"]
