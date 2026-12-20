FROM rustlang/rust:nightly-bookworm

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        git \
        jq \
        musl-tools \
        openssh-server \
        rsync \
        zip \
    && rm -rf /var/lib/apt/lists/*

RUN rustup component add rustfmt clippy rust-analyzer

ENV LANG=C.UTF-8
ENV LANGUAGE=C.UTF-8
