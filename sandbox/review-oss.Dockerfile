# The image Whooper's reviews of Matt's public Rust repos (mattliu-mygit/whooper, Golem,
# prompting-time, and rust-eevee) run in on an execution provider: the environment files' `image`
# (README.md, "Reviews on a provider"). Debian bookworm with Node 22, which brings a full perl,
# python3, and a C toolchain; a newer git, Go, and zsh, which Whooper's tests need; zstd, which
# eevee-env compresses a store's folders with (without it, single-core gzip: a store's unpack took
# twice as long, its re-archive four times); the CLIs of Devin, Claude Code, and Codex, at the
# versions Prompting Time's cloud image pins, and GitHub's gh;
# Rust stable, and 1.98.1 for Prompting Time's rust-toolchain.toml, each with clippy and rustfmt;
# pnpm for Prompting Time; and the GTK and WebKitGTK libraries Prompting Time's Tauri crate builds
# against on Linux.
#
# A provider's commands may not get the image's own environment, PATH included, so every tool is
# in /usr/local/bin, and the Rust tools there set what the image's ENV sets when it is missing:
# rustup's toolchains in /usr/local/rustup, and Cargo's home, its registry and git caches, in
# /workspace/.cargo, since a review's snapshot keeps only /workspace. npm's cache is
# /workspace/.npm by the global npmrc. Commands run as root. No login is baked in: each comes from
# a secret of the provider's, Devin's from DEVIN_CREDS, which eevee writes under the run's own home,
# Claude Code's from CLAUDE_CODE_OAUTH_TOKEN, Codex's from CODEX_AUTH_JSON, and gh's from GH_TOKEN.
#
# Build and push it for the provider's architecture, with a new tag for each build:
#
#   docker buildx build --platform linux/amd64 -f sandbox/review-oss.Dockerfile \
#     -t ghcr.io/mattliu-mygit/whooper-review-oss:<tag> --push sandbox
#
# Behind a proxy that inspects TLS, add `--secret id=extra_ca,src=<its CA certificates, PEM>`: the
# gh and npm downloads trust them too, and the image doesn't keep them.
FROM rust:1-bookworm AS rust

RUN rustup component add clippy rustfmt \
 && rustup toolchain install 1.98.1 --profile minimal --component clippy,rustfmt \
 && rm -rf /usr/local/rustup/downloads /usr/local/rustup/tmp

# Git 2.56.0, built from source: Whooper needs 2.48 or later (git rev-list --missing=print-info, git
# backfill), and bookworm's is 2.39. Its build needs Rust, so it starts from the Rust image.
FROM rust:1-bookworm AS git

ARG GIT_VERSION=2.56.0
ARG GIT_SHA256=26c56c296b38c0695b26fa95f475f1d01704d2d38e73465ca30b0b2f5dc789d3

RUN apt-get update \
 && apt-get install -y --no-install-recommends libcurl4-openssl-dev libexpat1-dev zlib1g-dev libssl-dev \
 && curl -fsSL -o /tmp/git.tar.xz "https://www.kernel.org/pub/software/scm/git/git-${GIT_VERSION}.tar.xz" \
 && echo "${GIT_SHA256}  /tmp/git.tar.xz" | sha256sum -c - \
 && mkdir /tmp/git && tar -xJf /tmp/git.tar.xz -C /tmp/git --strip-components=1 \
 && make -C /tmp/git -j"$(nproc)" prefix=/usr/local NO_TCLTK=1 NO_GETTEXT=1 all \
 && make -C /tmp/git prefix=/usr/local NO_TCLTK=1 NO_GETTEXT=1 DESTDIR=/out install

FROM node:22-bookworm

# The npm package carries Devin's Linux binaries; it is the version Golem's images pin.
ARG DEVIN_VERSION=3000.11.234
# Claude Code's, Codex's, and gh's versions are the ones Prompting Time's cloud image pins
# (deploy/Dockerfile), so a task there and a review here run the same CLIs.
ARG CLAUDE_VERSION=2.1.314
ARG CODEX_VERSION=0.162.1
ARG GH_VERSION=2.102.0
ARG GH_SHA256=bb766f710eef8ede859c18578c72c327597cd4c8a85b06001b1f3843c6019386
ARG PNPM_VERSION=11.19.0
# Go, which Whooper's tests run (its test-gaps and examples steps test Go code).
ARG GO_VERSION=1.27.5
ARG GO_SHA256=174b28eaedab04ef98bf14ee72d24122d14f66fcde618c76028b61d9f88fff91

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates curl git perl python3 zsh jq ripgrep procps sqlite3 file xz-utils zstd \
      build-essential pkg-config libssl-dev \
      libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev \
      libayatana-appindicator3-dev librsvg2-dev libxdo-dev \
 && rm -rf /var/lib/apt/lists/*

ENV HOME=/root \
    RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/workspace/.cargo \
    npm_config_cache=/workspace/.npm \
    pnpm_config_store_dir=/workspace/.pnpm-store \
    PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 \
    GOTOOLCHAIN=local \
    PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

COPY --from=git /out/usr/local /usr/local

RUN curl -fsSL -o /tmp/go.tar.gz "https://go.dev/dl/go${GO_VERSION}.linux-amd64.tar.gz" \
 && echo "${GO_SHA256}  /tmp/go.tar.gz" | sha256sum -c - \
 && tar -xzf /tmp/go.tar.gz -C /usr/local && rm /tmp/go.tar.gz \
 && ln -s /usr/local/go/bin/go /usr/local/go/bin/gofmt /usr/local/bin/

COPY --from=rust /usr/local/rustup /usr/local/rustup
COPY --from=rust /usr/local/cargo/bin /usr/local/cargo/bin

# The Rust tools a person or an agent runs (cargo, its clippy and fmt subcommands, rustfmt, and
# rustup) are wrappers in /usr/local/bin that run rustup's proxy with rustup's home, Cargo's home,
# and a PATH set when they are missing, so they work with or without the image's ENV. The tools
# cargo itself runs (rustc, rustdoc, and clippy-driver) are links to rustup's proxies instead: cargo
# gives them variables such as CARGO_BIN_EXE_<bin>, which an integration test reads with env!, and
# a shell drops a variable whose name holds a hyphen, as whooper-fake-provider's does.
RUN for tool in cargo cargo-clippy cargo-fmt rustfmt rustup; do \
      printf '%s\n' '#!/bin/sh' \
        ': "${RUSTUP_HOME:=/usr/local/rustup}"' \
        ': "${CARGO_HOME:=/workspace/.cargo}"' \
        ': "${PATH:=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin}"' \
        'export RUSTUP_HOME CARGO_HOME PATH' \
        "exec /usr/local/cargo/bin/$tool \"\$@\"" > "/usr/local/bin/$tool"; \
      chmod 755 "/usr/local/bin/$tool"; \
    done \
 && for tool in rustc rustdoc clippy-driver; do ln -s "/usr/local/cargo/bin/$tool" "/usr/local/bin/$tool"; done

# Sourced by each step that downloads gh or npm packages: trusts the build's extra_ca secret, when
# given, besides the system's certificates. The last step deletes it.
COPY <<'SH' /usr/local/libexec/build-ca
if [ -s /run/secrets/extra_ca ]; then
  cat /etc/ssl/certs/ca-certificates.crt /run/secrets/extra_ca > /run/build-ca/ca.crt
  export CURL_CA_BUNDLE=/run/build-ca/ca.crt SSL_CERT_FILE=/run/build-ca/ca.crt NODE_EXTRA_CA_CERTS=/run/build-ca/ca.crt
fi
SH

RUN --mount=type=secret,id=extra_ca --mount=type=tmpfs,target=/run/build-ca . /usr/local/libexec/build-ca \
 && curl -fsSL -o /tmp/gh.tar.gz "https://github.com/cli/cli/releases/download/v${GH_VERSION}/gh_${GH_VERSION}_linux_amd64.tar.gz" \
 && echo "${GH_SHA256}  /tmp/gh.tar.gz" | sha256sum -c - \
 && tar -xzf /tmp/gh.tar.gz -C /usr/local/bin --strip-components=2 "gh_${GH_VERSION}_linux_amd64/bin/gh" \
 && rm /tmp/gh.tar.gz

RUN --mount=type=secret,id=extra_ca --mount=type=tmpfs,target=/run/build-ca . /usr/local/libexec/build-ca \
 && npm install -g --no-audit --no-fund "devin@${DEVIN_VERSION}" "pnpm@${PNPM_VERSION}" \
      "@anthropic-ai/claude-code@${CLAUDE_VERSION}" "@openai/codex@${CODEX_VERSION}" \
 && npm cache clean --force \
 && printf 'cache=/workspace/.npm\nupdate-notifier=false\n' > /usr/local/etc/npmrc \
 && git config --system --add safe.directory '*' \
 && mkdir -p /workspace \
 && for tool in devin claude codex gh node npm npx pnpm git go perl sh python3 zsh zstd cargo rustc rustfmt cargo-clippy; do \
      found="$(env -i /bin/sh -c "command -v $tool")"; \
      case "$found" in /usr/local/bin/*|/usr/bin/*|/bin/*) ;; *) echo "no $tool on the default PATH" >&2; exit 1 ;; esac; \
    done \
 && env -i /bin/sh -c 'cargo --version && cargo clippy --version && cargo fmt --version && rustup toolchain list' \
 && env -i /bin/sh -c 'cd /tmp && printf "[toolchain]\nchannel = \"1.98.1\"\n" > rust-toolchain.toml && cargo --version && cargo clippy --version && rm rust-toolchain.toml' \
 && env -i /bin/sh -c 'cd /tmp && cargo new -q --vcs none hyphen-check' \
 && mkdir /tmp/hyphen-check/tests \
 && printf '%s\n' '#[test]' 'fn bin() { assert!(env!("CARGO_BIN_EXE_hyphen-check").ends_with("hyphen-check")); }' \
      > /tmp/hyphen-check/tests/bin.rs \
 && env -i /bin/sh -c 'cd /tmp/hyphen-check && cargo test -q --offline && cargo clippy -q --offline --all-targets' \
 && rm -rf /tmp/hyphen-check \
 && env -i /bin/sh -c 'git --version && go version && zstd --version' \
 && env -i /bin/sh -c 'export PATH; devin --version && pnpm --version && node --version && npm config get cache' \
 && mkdir /tmp/cli-home \
 && env -i HOME=/tmp/cli-home /bin/sh -c 'export PATH; claude --version && codex --version && gh --version' \
 && rm -rf /tmp/cli-home \
 && perl -MFcntl -MFile::Temp -MPOSIX -e 1 \
 && rm -rf /workspace/.cargo /workspace/.npm /usr/local/libexec/build-ca

WORKDIR /workspace
