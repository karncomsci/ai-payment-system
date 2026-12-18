FROM rust:1.94.0-bookworm AS build
WORKDIR /build/backend
COPY backend/Cargo.toml backend/Cargo.lock backend/rust-toolchain.toml ./
COPY backend/crates ./crates
COPY backend/migrations ./migrations
COPY backend/seeds ./seeds
COPY prompts /build/prompts
RUN cargo build --release --locked --bin api --bin worker --bin mcp-server

FROM debian:bookworm-slim
ARG CODEX_VERSION=0.178.0
ARG TARGETARCH
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates curl \
  && rm -rf /var/lib/apt/lists/*
RUN set -eu; \
  case "${TARGETARCH:-amd64}" in \
    amd64) triple=x86_64-unknown-linux-musl; sha=0509630fd2a65c6dd96b3bb6fdd7e3922c78899b324be86748f6fc3535b8705f ;; \
    arm64) triple=aarch64-unknown-linux-musl; sha=bb12c2b70cfbdddf9a3026799980a02657e91bf295a94a1490b54f760b869dea ;; \
    *) echo "Unsupported architecture: ${TARGETARCH}" >&2; exit 1 ;; \
  esac; \
  curl -fsSL "https://github.com/openai/codex/releases/download/rust-v${CODEX_VERSION}/codex-${triple}.tar.gz" -o /tmp/codex.tar.gz; \
  echo "${sha}  /tmp/codex.tar.gz" | sha256sum -c -; \
  tar -xzf /tmp/codex.tar.gz -C /usr/local/bin; \
  if [ -f "/usr/local/bin/codex-${triple}" ]; then mv "/usr/local/bin/codex-${triple}" /usr/local/bin/codex; fi; \
  chmod 0755 /usr/local/bin/codex; \
  rm -f /tmp/codex.tar.gz; \
  /usr/local/bin/codex --version
COPY --from=build /build/backend/target/release/api /build/backend/target/release/worker /build/backend/target/release/mcp-server /usr/local/bin/
COPY backend/docker-entrypoint.sh /usr/local/bin/docker-entrypoint.sh
RUN mkdir -p /home/app/.codex \
  && chown -R 10001:10001 /home/app \
  && chmod 0700 /home/app/.codex \
  && chmod 0755 /usr/local/bin/docker-entrypoint.sh
ENV HOME=/home/app \
    CODEX_HOME=/home/app/.codex \
    CODEX_BIN=/usr/local/bin/codex \
    API_BIND_ADDR=0.0.0.0:8080
EXPOSE 8080
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/docker-entrypoint.sh"]
CMD ["api"]
