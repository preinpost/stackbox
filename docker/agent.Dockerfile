FROM rust:1.99.1-bookworm AS build
ARG CARGO_PORTABLE_VERSION=0.11.5
RUN set -eu; \
    apt-get update && apt-get install -y --no-install-recommends xz-utils && rm -rf /var/lib/apt/lists/*; \
    case "$(uname -m)" in \
        x86_64|amd64) \
            host_triple=x86_64-unknown-linux-gnu; \
            sha256=5da20b0acbe892ddef31865701dd2729b5e32a81b90df3c2c3a9e43ae2fbca0b ;; \
        aarch64|arm64) \
            host_triple=aarch64-unknown-linux-gnu; \
            sha256=e3a51ba30aa5d825a72a1b411f974b5dd952bea2d5a5a435af1ca8eb86b9d7d3 ;; \
        *) echo "unsupported build host architecture: $(uname -m)" >&2; exit 1 ;; \
    esac; \
    tmp=$(mktemp -d); \
    archive="$tmp/cargo-portable.tar.xz"; \
    url="https://github.com/messense/cargo-portable/releases/download/v${CARGO_PORTABLE_VERSION}/cargo-portable-${host_triple}.tar.xz"; \
    curl -fsSL "$url" -o "$archive"; \
    echo "${sha256}  ${archive}" | sha256sum -c -; \
    tar -xJf "$archive" -C "$tmp"; \
    install -m 0755 "$tmp/cargo-portable-${host_triple}/cargo-portable" /usr/local/bin/cargo-portable; \
    rm -rf "$tmp"; \
    rustup target add x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu aarch64-apple-darwin x86_64-pc-windows-gnu
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
COPY docker ./docker
COPY guest ./guest
ARG TARGET
RUN --mount=type=cache,id=stackbox-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=stackbox-cargo-git,target=/usr/local/cargo/git \
    --mount=type=cache,id=stackbox-agent-target,target=/src/target \
    --mount=type=cache,id=stackbox-cargo-portable-cache,target=/root/.cache/cargo-portable \
    set -eu; \
    case "${TARGET:-}" in \
        x86_64) portable_target=x86_64-unknown-linux-gnu.2.28; triple=x86_64-unknown-linux-gnu; ext="" ;; \
        aarch64) portable_target=aarch64-unknown-linux-gnu.2.28; triple=aarch64-unknown-linux-gnu; ext="" ;; \
        macos-aarch64) portable_target=aarch64-apple-darwin; triple=aarch64-apple-darwin; ext="" ;; \
        windows-x86_64) portable_target=x86_64-pc-windows-gnu; triple=x86_64-pc-windows-gnu; ext=".exe" ;; \
        *) echo "unknown TARGET: ${TARGET:-<empty>}" >&2; exit 1 ;; \
    esac; \
    cargo portable build --locked --release --bin stackbox-agent --target "$portable_target"; \
    mkdir -p /out; \
    cp "target/${triple}/release/stackbox-agent${ext}" "/out/stackbox-agent${ext}"; \
    if [ "$TARGET" = windows-x86_64 ]; then \
        cargo portable strip "/out/stackbox-agent${ext}"; \
    fi; \
    cargo portable audit "/out/stackbox-agent${ext}"

FROM scratch AS artifact
COPY --from=build /out/ /
