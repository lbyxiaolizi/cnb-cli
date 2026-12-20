FROM rustlang/rust:nightly-bookworm AS builder

WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY .cargo/config.toml .cargo/config.toml
COPY src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        git \
        openssh-client \
        rsync \
    && rm -rf /var/lib/apt/lists/*

COPY --from=builder /src/target/release/cnb /usr/local/bin/cnb
WORKDIR /workspace
ENTRYPOINT ["cnb"]
