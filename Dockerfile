FROM node:22-bookworm-slim AS frontend-builder
WORKDIR /build/frontend
COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

FROM rust:1.93.1-bookworm AS rust-builder
WORKDIR /build
RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake pkg-config \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY crates/ ./crates/
COPY --from=frontend-builder /build/frontend/dist ./frontend/dist
RUN cargo build --release --locked -p pt-flow-web

FROM debian:bookworm-slim AS runtime
LABEL org.opencontainers.image.title="pt-flow" \
      org.opencontainers.image.description="Self-hosted PT torrent automation and disk reclamation service" \
      org.opencontainers.image.licenses="PolyForm-Noncommercial-1.0.0"
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin pt-flow \
    && install -d -o pt-flow -g pt-flow /data \
    && install -d /usr/share/licenses/pt-flow
COPY --from=rust-builder /build/target/release/pt-flow-web /usr/local/bin/pt-flow-web
COPY LICENSE /usr/share/licenses/pt-flow/LICENSE
USER pt-flow
ENV PT_FLOW_DATA_DIR=/data
ENV RUST_LOG=pt_flow=info,pt_flow_web=info
VOLUME ["/data"]
EXPOSE 8087
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD curl --fail --silent http://127.0.0.1:8087/api/v1/health || exit 1
ENTRYPOINT ["/usr/local/bin/pt-flow-web"]
