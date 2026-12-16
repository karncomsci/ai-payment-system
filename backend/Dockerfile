FROM rust:1.94.0-bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY crates ./crates
RUN cargo build --release --locked --bin api --bin worker --bin mcp-server

FROM debian:bookworm-slim
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates curl \
  && rm -rf /var/lib/apt/lists/*
COPY --from=build /build/target/release/api /build/target/release/worker /build/target/release/mcp-server /usr/local/bin/
USER 10001:10001
CMD ["api"]
