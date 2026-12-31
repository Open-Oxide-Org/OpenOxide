#!/usr/bin/env bash
# Builds the static `openoxide-host` (host_runner), stages it under
# storage/app/agent/ (where the panel auto-publishes them when server setup finds nothing published),
# and optionally publishes them into the database right away.
#
# Usage: scripts/build-host.sh [x86_64|aarch64] [--publish] [-- <extra cargo args>]
#   --publish   run `host:publish` against the panel database after staging.
#
# Needs `rustup target add <arch>-unknown-linux-musl`.
# Ring and SQLite need a C compiler with musl headers: musl-gcc for this machine's own architecture,
# `<arch>-linux-musl-gcc`, or zig when those are missing (or `cargo zigbuild`).
set -euo pipefail

cd "$(dirname "$0")/.."
arch="x86_64"
publish=0
extra=()
while [ $# -gt 0 ]; do
    case "$1" in
        x86_64|aarch64) arch="$1" ;;
        --publish) publish=1 ;;
        --) shift; extra=("$@"); break ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done

target="${arch}-unknown-linux-musl"
cc_var="CC_${arch}_unknown_linux_musl"
if [ -z "${!cc_var:-}" ] && ! command -v "${arch}-linux-musl-gcc" >/dev/null 2>&1; then
    if [ "$arch" = "$(uname -m)" ] && command -v musl-gcc >/dev/null 2>&1; then
        # The `cc` crate only falls back to musl-gcc by itself for x86_64.
        export "${cc_var}=musl-gcc"
    elif command -v zig >/dev/null 2>&1; then
        export "${cc_var}=$PWD/scripts/musl-cc.sh"
    else
        echo "no C compiler for ${target}: install musl-gcc (musl-tools) or zig" >&2
        exit 1
    fi
fi

# The host's own `cc` cannot link another architecture; Rust's bundled lld can.
linker_var="CARGO_TARGET_${arch^^}_UNKNOWN_LINUX_MUSL_LINKER"
if [ "$arch" != "$(uname -m)" ] && [ -z "${!linker_var:-}" ] && ! command -v cargo-zigbuild >/dev/null 2>&1; then
    export "${linker_var}=rust-lld"
fi

if command -v cargo-zigbuild >/dev/null 2>&1; then build=(cargo zigbuild); else build=(cargo build); fi

# The base version only; the panel and the binary both append the binary's content hash.
version="$(cargo metadata --no-deps --format-version 1 | sed -n 's/.*"name":"host_runner","version":"\([^"]*\)".*/\1/p')"

"${build[@]}" -p host_runner --profile agent --target "$target" ${extra[@]+"${extra[@]}"}

out="storage/app/agent/${arch}"
mkdir -p "$out"
cp "target/${target}/agent/openoxide-host" "$out/openoxide-host"
(cd "$out" && sha256sum openoxide-host | awk '{print $1}' > openoxide-host.sha256)
printf '%s\n' "$version" > "$out/VERSION"

echo "openoxide-host (${arch}) ${version}: $(wc -c < "$out/openoxide-host") bytes, sha256 $(cat "$out/openoxide-host.sha256")"

if [ "$publish" -eq 1 ]; then
    cargo run -q -- host:publish --arch "$arch"
else
    echo "Staged. Publish with: laravel host:publish   (or re-run with --publish; server setup also auto-publishes staged builds)"
fi
