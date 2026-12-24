#!/usr/bin/env bash
# `zig cc` as the C compiler for musl targets: it brings musl's own headers, which SQLite needs.
# The `cc` crate passes Rust's target triple, which zig cannot parse, so it is translated here.
set -euo pipefail

target="$(uname -m)-linux-musl"
args=()
for arg in "$@"; do
    case "$arg" in
        --target=*) target="${arg#--target=}"; target="${target%%-*}-linux-musl" ;;
        *) args+=("$arg") ;;
    esac
done
exec zig cc -target "$target" -fno-sanitize=all ${args[@]+"${args[@]}"}
