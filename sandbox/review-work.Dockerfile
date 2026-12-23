# The image Whooper's reviews of example-org/example-monorepo and example-org/example-app run in on an execution provider: the
# environment files' `image` (README.md, "Reviews on a provider"). It holds public tools only, at
# the versions those repos pin, and none of their code or settings; each repo's environment file
# fetches its dependencies, and starts and fills its databases.
#
# - Node 24.22.1 on Debian bookworm, with perl, python3, a C toolchain (cgo and `go test -race`),
#   git, zsh, the CLIs of Devin, Claude Code, and Codex, at the versions Prompting Time's cloud
#   image pins, and GitHub's gh; and zstd, which eevee-env compresses a store's folders with
#   (without it, single-core gzip: a store's unpack took twice as long, its re-archive four times).
# - Go 1.26.2, 1.26.10, and 1.27.0, and Bun 1.3.13 and 1.4.4: example-org/example-monorepo's `.go-version` on main,
#   the one its commits from May to October 2026 pin, and example-org/example-app's. `go`, `gofmt`,
#   `golangci-lint`, `bun`, and `bunx` are one wrapper that runs the version the nearest
#   `.go-version` or `.bun-version` above the current folder names, else the newest here, so a repo
#   that bumps its pin needs a new build to match it exactly: Whooper's test-gaps step measures
#   nothing with a Go other than the pinned one. A Go tool given GOROOT, as a `go` gives the tools
#   and commands it starts, such as `go test -cover`'s `go tool covdata` in a build folder, runs that
#   Go's, and one run in a folder of a Go here runs that Go's: a `go` of one Go with another's
#   GOROOT compiles nothing ("compile: version ... does not match go tool version ..."). It also defaults Go's and Bun's caches to
#   /workspace, which a review's snapshot keeps alone, and Go to the toolchain here
#   (GOTOOLCHAIN=local), since a review's environment reaches no download host. Each line
#   `NAME=value` of /workspace/.whooper-setup-env, which an environment file's setup may write, is
#   set for a Go or Bun command that doesn't already have NAME, so a setup can hand later steps the
#   variables their tests read, such as where their databases listen.
# - gopls and gremlins, for Whooper's connections and mutation steps, and golangci-lint 2.12.2, the
#   version example-org/example-monorepo's CI pins, built from source by each Go here: golangci-lint crashes on code
#   for a Go newer than the one that built it, as its release (built by Go 1.26.2) does on Go 1.27.
# - uv, with Python 3.11.11 as python3; uv fetches other Pythons a project pins into /workspace.
# - MySQL 8.4.0 and ClickHouse 26.4 servers and clients, with no data or users: a setup makes them
#   under /workspace and an environment file's `start` runs them.
# - `flox`: not Flox, but a stand-in for `flox activate [-d DIR] -- COMMAND...`, which runs COMMAND
#   with the tools here, so a repo's notes that run commands through Flox work as written.
# - No Docker: a review's environment can't run containers, so tests that need testcontainers skip
#   or fail there.
#
# A provider's commands may not get the image's PATH, so every tool is in /usr/local/bin. Commands
# run as root. No login is baked in: each comes from a secret of the provider's, Devin's from
# DEVIN_CREDS, Claude Code's from CLAUDE_CODE_OAUTH_TOKEN, Codex's from CODEX_AUTH_JSON, and gh's
# from GH_TOKEN.
#
# Build and push it for the provider's architecture, with a new tag for each build:
#
#   docker buildx build --platform linux/amd64 -f sandbox/review-work.Dockerfile \
#     -t ghcr.io/mattliu-mygit/whooper-review-work:<tag> --push sandbox
#
# Behind a proxy that inspects TLS, add `--secret id=extra_ca,src=<its CA certificates, PEM>`: the
# build's downloads trust them too, and the image doesn't keep them.
FROM clickhouse/clickhouse-server:26.4@sha256:c7796a1335d14385c052f10061cf719f4a368a908432ec25980860b1333e9ccd AS clickhouse

FROM node:24.22.1-bookworm

# The npm package carries Devin's Linux binaries; it is the version Whooper's other images pin.
ARG DEVIN_VERSION=3000.11.234
# Claude Code's, Codex's, and gh's versions are the ones Prompting Time's cloud image pins
# (deploy/Dockerfile), so a task there and a review here run the same CLIs.
ARG CLAUDE_VERSION=2.1.314
ARG CODEX_VERSION=0.162.1
ARG GH_VERSION=2.102.0
ARG GH_SHA256=bb766f710eef8ede859c18578c72c327597cd4c8a85b06001b1f3843c6019386
# version:sha256 of each linux-amd64 archive; the last is the default.
ARG GO_VERSIONS="1.26.2:990e6b4bbba816dc3ee129eaeaf4b42f17c2800b88a2166c265ac1a200262282 1.26.10:ccfe7ae822d2c2f41f4fe7c956199967a4dac22d0ee0d2b2bfdb440aab3b20c5 1.27.0:675c26c449cbb18fc24b74650de1eabbae6e16f64326fd85a283fb3b58280685"
ARG BUN_VERSIONS="1.3.13:79c0771fa8b92c33aae41e15a0e0d307ea99d0e2f00317c71c6c53237a78e25a 1.4.4:bf8ccbfb2b0b80159e0f9a6d15c55317add8077534dbc6130a3edb52fccb395c"
ARG GOPLS_VERSION=v0.25.0
ARG GREMLINS_VERSION=v0.6.0
ARG GOLANGCI_LINT_VERSION=2.12.2
ARG UV_VERSION=0.13.4
ARG UV_SHA256=2b428396f12572d4429cf210ca234dd599a33b3af0958a4d5ed569d63e3f344f
ARG PYTHON_VERSION=3.11.11
ARG MYSQL_VERSION=8.4.0
ARG MYSQL_SHA256=d466dd5cf4aea59965b9514b8eecda24cc550a765d43f8c9410868d53bf4aa93

RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      ca-certificates curl git perl python3 zsh jq ripgrep procps file xz-utils zstd unzip less \
      build-essential pkg-config libaio1 libnuma1 libncurses5 libtinfo5 tzdata \
 && rm -rf /var/lib/apt/lists/*

ENV HOME=/root \
    GOPATH=/workspace/.go \
    GOMODCACHE=/workspace/.go/mod \
    GOCACHE=/workspace/.cache/go-build \
    GOTOOLCHAIN=local \
    BUN_INSTALL_CACHE_DIR=/workspace/.bun/install/cache \
    npm_config_cache=/workspace/.npm \
    UV_CACHE_DIR=/workspace/.cache/uv \
    UV_PYTHON_INSTALL_DIR=/workspace/.uv/python \
    PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 \
    PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

# Sourced by each step that downloads: trusts the build's extra_ca secret, when given, besides the
# system's certificates. The last step deletes it.
COPY <<'SH' /usr/local/libexec/build-ca
if [ -s /run/secrets/extra_ca ]; then
  cat /etc/ssl/certs/ca-certificates.crt /run/secrets/extra_ca > /run/build-ca/ca.crt
  export CURL_CA_BUNDLE=/run/build-ca/ca.crt SSL_CERT_FILE=/run/build-ca/ca.crt NODE_EXTRA_CA_CERTS=/run/build-ca/ca.crt
fi
SH

COPY <<'SH' /usr/local/libexec/versioned-tool
#!/bin/sh
# go, gofmt, golangci-lint, bun, and bunx: runs the version the nearest .go-version or .bun-version
# above the current folder names, else /usr/local/<go|bun>-default, with the caches under /workspace
# and the variables of /workspace/.whooper-setup-env a command doesn't already have. A Go tool given
# a GOROOT that has it, as a go gives what it starts, runs that GOROOT's, and a tool run inside
# /usr/local/<go|bun>-<version> runs that version's.
: "${HOME:=/root}"
: "${PATH:=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin}"
: "${GOPATH:=/workspace/.go}"
: "${GOMODCACHE:=/workspace/.go/mod}"
: "${GOCACHE:=/workspace/.cache/go-build}"
: "${GOTOOLCHAIN:=local}"
: "${BUN_INSTALL_CACHE_DIR:=/workspace/.bun/install/cache}"
export HOME PATH GOPATH GOMODCACHE GOCACHE GOTOOLCHAIN BUN_INSTALL_CACHE_DIR
if [ -r /workspace/.whooper-setup-env ]; then
  while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in [A-Za-z_]*=*) ;; *) continue ;; esac
    name=${line%%=*}
    case "$name" in *[!A-Za-z0-9_]*) continue ;; esac
    eval "given=\${$name+x}"
    [ -n "$given" ] || export "$line"
  done < /workspace/.whooper-setup-env
fi
tool=${0##*/}
case "$tool" in
  go|gofmt|golangci-lint) kind=go ;;
  bun|bunx) kind=bun ;;
  *) echo "versioned-tool: no tool named $tool" >&2; exit 127 ;;
esac
if [ "$kind" = go ] && [ -n "${GOROOT-}" ] && [ -x "$GOROOT/bin/$tool" ]; then
  exec "$GOROOT/bin/$tool" "$@"
fi
version=
dir=$(pwd -P 2>/dev/null) || dir=/
case "$dir/" in
  /usr/local/$kind-*/*)
    version=${dir#/usr/local/$kind-}
    version=${version%%/*}
    ;;
  *)
    while :; do
      if [ -r "$dir/.$kind-version" ]; then
        version=$(tr -d ' \t\r\n' < "$dir/.$kind-version")
        version=${version#v}
        break
      fi
      [ "$dir" = / ] && break
      dir=$(dirname "$dir")
    done
    ;;
esac
home=/usr/local/$kind-$version
if [ -z "$version" ] || [ ! -d "$home" ]; then home=/usr/local/$kind-default; fi
case "$tool" in
  go|gofmt|golangci-lint) exec "$home/bin/$tool" "$@" ;;
  bun) exec "$home/bun" "$@" ;;
  bunx) exec "$home/bun" x "$@" ;;
esac
SH

COPY <<'SH' /usr/local/bin/flox
#!/bin/sh
# Not Flox: this image has none. Runs `flox activate [-d DIR] [--] COMMAND...` as COMMAND, with the
# image's tools, so a repo's notes that run commands through Flox work as written.
if [ "${1-}" != activate ]; then
  echo "flox: this image has no Flox; only 'flox activate [-d DIR] -- COMMAND...' runs, as COMMAND with the image's tools" >&2
  exit 1
fi
shift
while [ $# -gt 0 ]; do
  case "$1" in
    -d|--dir|-r|--reference|-m|--mode) shift 2 ;;
    --) shift; break ;;
    -*) shift ;;
    *) break ;;
  esac
done
if [ $# -eq 0 ]; then
  echo "flox: give the command to run: flox activate [-d DIR] -- COMMAND..." >&2
  exit 1
fi
exec "$@"
SH

RUN --mount=type=secret,id=extra_ca --mount=type=tmpfs,target=/run/build-ca . /usr/local/libexec/build-ca \
 && chmod 755 /usr/local/libexec/versioned-tool /usr/local/bin/flox \
 && for pair in $GO_VERSIONS; do \
      version="${pair%%:*}"; sha="${pair#*:}"; \
      curl -fsSL -o /tmp/go.tar.gz "https://go.dev/dl/go${version}.linux-amd64.tar.gz" \
      && echo "${sha}  /tmp/go.tar.gz" | sha256sum -c - \
      && mkdir "/usr/local/go-${version}" \
      && tar -xzf /tmp/go.tar.gz -C "/usr/local/go-${version}" --strip-components=1 \
      && rm /tmp/go.tar.gz \
      && GOBIN="/usr/local/go-${version}/bin" GOMODCACHE=/tmp/gomod GOCACHE=/tmp/gocache \
         "/usr/local/go-${version}/bin/go" install \
         "github.com/golangci/golangci-lint/v2/cmd/golangci-lint@v${GOLANGCI_LINT_VERSION}" \
      && ln -sfn "/usr/local/go-${version}" /usr/local/go-default || exit 1; \
    done \
 && for pair in $BUN_VERSIONS; do \
      version="${pair%%:*}"; sha="${pair#*:}"; \
      curl -fsSL -o /tmp/bun.zip "https://github.com/oven-sh/bun/releases/download/bun-v${version}/bun-linux-x64.zip" \
      && echo "${sha}  /tmp/bun.zip" | sha256sum -c - \
      && unzip -q /tmp/bun.zip -d /tmp/bun \
      && mkdir "/usr/local/bun-${version}" \
      && mv /tmp/bun/bun-linux-x64/bun "/usr/local/bun-${version}/bun" \
      && rm -rf /tmp/bun /tmp/bun.zip \
      && ln -sfn "/usr/local/bun-${version}" /usr/local/bun-default || exit 1; \
    done \
 && for tool in go gofmt golangci-lint bun bunx; do ln -s /usr/local/libexec/versioned-tool "/usr/local/bin/$tool"; done \
 && for module in "golang.org/x/tools/gopls@${GOPLS_VERSION}" "github.com/go-gremlins/gremlins/cmd/gremlins@${GREMLINS_VERSION}"; do \
      GOBIN=/usr/local/bin GOMODCACHE=/tmp/gomod GOCACHE=/tmp/gocache /usr/local/go-default/bin/go install "$module" || exit 1; \
    done \
 && rm -rf /tmp/gomod /tmp/gocache

# uv, and Python 3.11.11 from uv's builds as python3, python3.11, and python, ahead of Debian's
# 3.11.2 on PATH, for uv to find.
RUN --mount=type=secret,id=extra_ca --mount=type=tmpfs,target=/run/build-ca . /usr/local/libexec/build-ca \
 && curl -fsSL -o /tmp/uv.tar.gz "https://github.com/astral-sh/uv/releases/download/${UV_VERSION}/uv-x86_64-unknown-linux-gnu.tar.gz" \
 && echo "${UV_SHA256}  /tmp/uv.tar.gz" | sha256sum -c - \
 && tar -xzf /tmp/uv.tar.gz -C /usr/local/bin --strip-components=1 \
      uv-x86_64-unknown-linux-gnu/uv uv-x86_64-unknown-linux-gnu/uvx \
 && rm /tmp/uv.tar.gz \
 && UV_PYTHON_INSTALL_DIR=/usr/local/share/uv-python UV_CACHE_DIR=/tmp/uv-cache uv python install "${PYTHON_VERSION}" \
 && rm -rf /tmp/uv-cache \
 && python="$(UV_PYTHON_INSTALL_DIR=/usr/local/share/uv-python uv python find --no-python-downloads "${PYTHON_VERSION}")" \
 && for name in python3.11 python3 python; do ln -s "$python" "/usr/local/bin/$name"; done

# MySQL's minimal build carries its own OpenSSL and ICU under lib/private, which mysqld finds by its
# real path, so links to it work.
RUN --mount=type=secret,id=extra_ca --mount=type=tmpfs,target=/run/build-ca . /usr/local/libexec/build-ca \
 && curl -fsSL -o /tmp/mysql.tar.xz \
      "https://cdn.mysql.com/archives/mysql-8.4/mysql-${MYSQL_VERSION}-linux-glibc2.17-x86_64-minimal.tar.xz" \
 && echo "${MYSQL_SHA256}  /tmp/mysql.tar.xz" | sha256sum -c - \
 && mkdir /usr/local/mysql \
 && tar -xJf /tmp/mysql.tar.xz -C /usr/local/mysql --strip-components=1 \
 && rm /tmp/mysql.tar.xz \
 && for tool in mysqld mysql mysqladmin mysqldump; do ln -s "/usr/local/mysql/bin/$tool" "/usr/local/bin/$tool"; done

COPY --from=clickhouse /usr/bin/clickhouse /usr/local/bin/clickhouse
RUN ln -s clickhouse /usr/local/bin/clickhouse-server && ln -s clickhouse /usr/local/bin/clickhouse-client

RUN --mount=type=secret,id=extra_ca --mount=type=tmpfs,target=/run/build-ca . /usr/local/libexec/build-ca \
 && curl -fsSL -o /tmp/gh.tar.gz "https://github.com/cli/cli/releases/download/v${GH_VERSION}/gh_${GH_VERSION}_linux_amd64.tar.gz" \
 && echo "${GH_SHA256}  /tmp/gh.tar.gz" | sha256sum -c - \
 && tar -xzf /tmp/gh.tar.gz -C /usr/local/bin --strip-components=2 "gh_${GH_VERSION}_linux_amd64/bin/gh" \
 && rm /tmp/gh.tar.gz

RUN --mount=type=secret,id=extra_ca --mount=type=tmpfs,target=/run/build-ca . /usr/local/libexec/build-ca \
 && npm install -g --no-audit --no-fund "devin@${DEVIN_VERSION}" \
      "@anthropic-ai/claude-code@${CLAUDE_VERSION}" "@openai/codex@${CODEX_VERSION}" \
 && npm cache clean --force \
 && printf 'cache=/workspace/.npm\nupdate-notifier=false\n' > /usr/local/etc/npmrc \
 && git config --system --add safe.directory '*' \
 && mkdir -p /workspace \
 && for tool in devin claude codex gh node npm npx git go gofmt gopls gremlins golangci-lint bun bunx uv uvx python3 perl sh zsh zstd make gcc mysqld mysql mysqladmin clickhouse flox; do \
      found="$(env -i /bin/sh -c "command -v $tool")"; \
      case "$found" in /usr/local/bin/*|/usr/bin/*|/bin/*) ;; *) echo "no $tool on the default PATH" >&2; exit 1 ;; esac; \
    done \
 && mkdir -p /tmp/pick/a/b && printf '1.26.10\n' > /tmp/pick/.go-version && printf '1.3.13\n' > /tmp/pick/.bun-version \
 && env -i /bin/sh -c 'cd /tmp/pick/a/b && go version | grep -q "go1.26.10 " && bun --version | grep -qx 1.3.13' \
 && env -i /bin/sh -c 'cd /tmp/pick/a/b && golangci-lint version | grep -q "built with go1.26.10 "' \
 && env -i /bin/sh -c 'cd / && go version | grep -q "go1.27.0 " && bun --version | grep -qx 1.4.4 && [ "$(go env GOMODCACHE)" = /workspace/.go/mod ]' \
 && env -i /bin/sh -c 'cd / && golangci-lint version | grep -q "built with go1.27.0 "' \
 && printf 'PICK_CHECK=from-file\n' > /workspace/.whooper-setup-env \
 && printf 'package main\n\nimport (\n\t"fmt"\n\t"os"\n)\n\nfunc main() { fmt.Print(os.Getenv("PICK_CHECK")) }\n' > /tmp/pick/main.go \
 && printf 'module pick\n\ngo 1.26.10\n' > /tmp/pick/go.mod \
 && [ "$(env -i /bin/sh -c 'cd /tmp/pick && go run .')" = from-file ] \
 && env -i /bin/sh -c 'cd /tmp/pick && flox activate -d /tmp/pick -- go version | grep -q go1.26.10' \
 && env -i GOROOT=/usr/local/go-1.26.2 /bin/sh -c 'cd /tmp/pick && go version | grep -q "go1.26.2 "' \
 && env -i /bin/sh -c 'cd /usr/local/go-1.26.2/src && go version | grep -q "go1.26.2 "' \
 && mkdir /tmp/pick/untested && printf 'package untested\n\nfunc One() int { return 1 }\n' > /tmp/pick/untested/untested.go \
 && env -i /bin/sh -c 'cd /tmp/pick && go test -cover -coverpkg=./... ./...' \
 && rm -rf /tmp/pick /workspace/.whooper-setup-env /workspace/.go /workspace/.cache \
 && env -i /bin/sh -c 'gopls version && gremlins --version && golangci-lint --version && uv --version' \
 && env -i /bin/sh -c 'export PATH; python3 --version | grep -qx "Python 3.11.11" && uv python find --no-python-downloads 3.11.11' \
 && env -i /bin/sh -c 'mysqld --version && mysql --version && clickhouse --version && zstd --version' \
 && env -i /bin/sh -c 'export PATH; devin --version && node --version && npm config get cache' \
 && mkdir /tmp/cli-home \
 && env -i HOME=/tmp/cli-home /bin/sh -c 'export PATH; claude --version && codex --version && gh --version' \
 && rm -rf /tmp/cli-home \
 && perl -MFcntl -MFile::Temp -MPOSIX -e 1 \
 && rm -rf /workspace/.npm /workspace/.cache /workspace/.go /usr/local/libexec/build-ca

WORKDIR /workspace
