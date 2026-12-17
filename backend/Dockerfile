FROM rust:1.94.0-bookworm AS build
WORKDIR /build/backend
COPY backend/Cargo.toml backend/Cargo.lock backend/rust-toolchain.toml ./
COPY backend/crates ./crates
COPY backend/migrations ./migrations
COPY backend/seeds ./seeds
COPY prompts /build/prompts
RUN cargo build --release --locked --bin api --bin worker --bin mcp-server

FROM debian:bookworm-slim
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates curl \
  && rm -rf /var/lib/apt/lists/*
COPY --from=build /build/backend/target/release/api /build/backend/target/release/worker /build/backend/target/release/mcp-server /usr/local/bin/
ENV API_BIND_ADDR=0.0.0.0:8080
EXPOSE 8080
USER 10001:10001
CMD ["api"]
