FROM ubuntu:26.04@sha256:a8417def3fc37c2d8cf513fe69ef871d415a45a27847779fae461c5047710edd AS build
ARG TARGETARCH
ARG RUST_VERSION=1.101.0
ARG RUSTUP_VERSION=1.29.4
ENV PATH="/root/.cargo/bin:$PATH"

RUN --mount=type=bind,source=packaging/ubuntu.txt,target=/tmp/ubuntu.txt \
    apt-get update && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y --no-install-recommends \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        ca-certificates curl gcc libc6-dev make cmake openssl python3 \
    && rm -rf /var/lib/apt/lists/*

RUN set -eu; case "$TARGETARCH" in \
        amd64) host=x86_64; digest=dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13 ;; \
        arm64) host=aarch64; digest=62688ed6e38d7331725d3d7d6029811188350be85d74f07f6edf22929a8a9125 ;; \
        *) exit 1 ;; \
    esac; \
    curl -fsSL --retry 3 "https://static.rust-lang.org/rustup/archive/$RUSTUP_VERSION/$host-unknown-linux-gnu/rustup-init" -o /tmp/rustup-init; \
    echo "$digest  /tmp/rustup-init" | sha256sum -c -; chmod 755 /tmp/rustup-init; \
    /tmp/rustup-init -y --profile minimal --default-toolchain "$RUST_VERSION" --no-modify-path; \
    rm /tmp/rustup-init

WORKDIR /build
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && touch src/main.rs && cargo fetch --locked --target "$(rustc -vV | sed -n 's/^host: //p')"
COPY src ./src
COPY tests/protocol.py ./tests/
COPY VERSION ./
RUN export YUCHA_BUILD_VERSION="$(cat VERSION)" \
    && cargo build --release --frozen \
    && cargo test --release --frozen \
    && python3 tests/protocol.py target/release/yucha-server

FROM ubuntu:26.04@sha256:a8417def3fc37c2d8cf513fe69ef871d415a45a27847779fae461c5047710edd AS runtime
RUN --mount=type=bind,source=packaging/ubuntu.txt,target=/tmp/ubuntu.txt \
    apt-get update && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y --no-install-recommends \
    && rm -rf /var/lib/apt/lists/* \
    && if dpkg-query -W -f='${db:Status-Status}' pebble 2>/dev/null | grep -qx installed; then dpkg --purge pebble; fi \
    && rm -f /usr/bin/pebble \
    && install -d -o 10001 -g 10001 -m 0700 /data
COPY --from=build --chmod=0555 /build/target/release/yucha-server /usr/local/bin/yucha-server
COPY LICENSE /usr/share/doc/yucha-server/LICENSE
LABEL org.opencontainers.image.title="yucha-server" \
      org.opencontainers.image.description="Playback synchronization server for Yucha and Syncplay"
WORKDIR /data
USER 10001:10001
EXPOSE 8999/tcp
ENTRYPOINT ["/usr/local/bin/yucha-server"]
