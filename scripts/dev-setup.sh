#!/usr/bin/env bash
# Prepare a checkout for native development. Safe to run again at any time.
#
#   npm run setup    check the tools, then set up
#   npm run doctor   --check: report problems and change nothing
#
# Never uses sudo, installs system packages or runs containers. Works with bash 3.2 (macOS).
set -euo pipefail

cd "$(dirname "$0")/.."

check_only=0
case "${1:-}" in
    '') ;;
    --check) check_only=1 ;;
    *)
        echo "usage: scripts/dev-setup.sh [--check]" >&2
        exit 2
        ;;
esac

failures=0
ok() { printf '  ok    %s\n' "$1"; }
warn() { printf '  warn  %s\n' "$1"; }
fail() {
    printf '  FAIL  %s\n' "$1"
    failures=$((failures + 1))
}
have() { command -v "$1" >/dev/null 2>&1; }

# The last assignment of $1 in .env, without surrounding quotes.
env_get() {
    [ -f .env ] || return 0
    sed -n "s/^$1=//p" .env | tail -n 1 | tr -d '\r' | sed -e 's/^"\(.*\)"$/\1/' -e "s/^'\(.*\)'\$/\1/"
}

# Replace or append KEY=VALUE, keeping the file's permissions. Values must not contain `|`, `&` or `\`.
env_set() {
    local tmp
    tmp="$(mktemp)"
    if grep -q "^$1=" .env; then
        sed "s|^$1=.*|$1=$2|" .env >"$tmp"
    else
        cat .env >"$tmp"
        printf '%s=%s\n' "$1" "$2" >>"$tmp"
    fi
    cat "$tmp" >.env
    rm -f "$tmp"
}

random_hex() { od -An -N "$1" -tx1 /dev/urandom | tr -d ' \n'; }

port_busy() { (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; }

free_port() {
    local port=$1
    while port_busy "$port" || [ "$port" = "${2:-}" ]; do
        port=$((port + 1))
    done
    echo "$port"
}

check_tools() {
    echo "Tools"

    local version major minor
    if ! have cargo || ! have rustc; then
        fail "Rust is missing: install it from https://rustup.rs"
    else
        version="$(rustc --version 2>/dev/null | awk '{ print $2 }')"
        major="${version%%.*}"
        minor="${version#*.}"
        minor="${minor%%.*}"
        if [ -z "$version" ]; then
            fail "rustc does not run here: try \`rustup default stable\`"
        elif [ "$major" -gt 1 ] || [ "$minor" -ge 99 ]; then
            ok "rustc $version"
        else
            fail "rustc $version is too old, 1.99 or newer is needed: \`rustup update stable && rustup default stable\`"
        fi
    fi

    if ! have node; then
        fail "Node.js is missing: install 22.18+ or 24.11+ from https://nodejs.org"
    elif node -e 'const [a, b] = process.versions.node.split(".").map(Number);
        process.exit((a === 22 && b >= 18) || (a === 24 && b >= 11) || a >= 26 ? 0 : 1)'; then
        ok "node $(node --version)"
    else
        fail "node $(node --version) is not supported: install 22.18+, 24.11+ or 26+"
    fi

    if have npm; then
        ok "npm $(npm --version)"
    else
        fail "npm is missing: it ships with Node.js from https://nodejs.org"
    fi

    if have cc && cc --version >/dev/null 2>&1; then
        ok "C compiler"
    else
        fail "C compiler is missing: \`sudo apt install build-essential\`, \`sudo dnf install gcc\` or \`xcode-select --install\`"
    fi

    have cmake || warn "cmake not found: install it if the Rust build asks for it"
    if have docker && docker info >/dev/null 2>&1; then
        ok "Docker (optional)"
    else
        warn "Docker is not reachable (optional: needed to deploy apps and for the container tests)"
    fi
}

check_ownership() {
    local path foreign=''
    for path in .env node_modules target storage database public; do
        if [ -e "$path" ] && [ ! -w "$path" ]; then
            foreign="$foreign $path"
        fi
    done
    if [ -n "$foreign" ]; then
        fail "not writable by you:$foreign (usually created as root by the Docker dev stack): \`sudo chown -R \"\$(id -u):\$(id -g)\"$foreign\`"
    fi
}

check_env() {
    echo "Configuration"

    if [ ! -s .env ]; then
        fail ".env is missing or empty: run \`npm run setup\`"
        return
    fi

    local driver name
    driver="$(env_get DB_CONNECTION)"
    if [ "$driver" = sqlite ]; then
        ok "DB_CONNECTION=sqlite"
    else
        fail "DB_CONNECTION=${driver:-<unset>} but only SQLite is compiled in: in .env set DB_CONNECTION=sqlite and DATABASE_URL=sqlite://database/database.sqlite?mode=rwc"
    fi

    if [ "$check_only" = 0 ]; then
        return
    fi
    if [ -n "$(env_get APP_KEY)" ]; then
        ok "APP_KEY is set"
    else
        fail "APP_KEY is empty: run \`npm run setup\`"
    fi
    if [ "$(env_get BROADCAST_CONNECTION)" != reverb ]; then
        warn "BROADCAST_CONNECTION is not reverb: live updates are off"
    else
        for name in REVERB_APP_ID REVERB_APP_KEY REVERB_APP_SECRET; do
            [ -n "$(env_get "$name")" ] || fail "$name is empty in .env: run \`npm run setup\`"
        done
    fi
}

check_ports() {
    local name port
    for name in SERVER_PORT REVERB_PORT; do
        port="$(env_get "$name")"
        if [ -n "$port" ] && port_busy "$port"; then
            warn "port $port ($name) is in use: stop whatever holds it (or your own \`npm run dev\`), or change it in .env"
        fi
    done
}

create_env() {
    if [ -s .env ]; then
        echo "  keeping the existing .env"
        return
    fi

    cp .env.example .env
    echo "  created .env from .env.example"

    local web reverb
    web="$(free_port 8000)"
    reverb="$(free_port 8080 "$web")"
    if [ "$web" != 8000 ]; then
        env_set SERVER_PORT "$web"
        env_set APP_URL "http://localhost:$web"
        echo "  port 8000 is busy, using $web for the panel"
    fi
    if [ "$reverb" != 8080 ]; then
        env_set REVERB_PORT "$reverb"
        echo "  port 8080 is busy, using $reverb for Reverb"
    fi
}

create_database() {
    local url path
    url="$(env_get DATABASE_URL)"
    case "$url" in
        sqlite:*) ;;
        *) return ;;
    esac
    path="${url#sqlite:}"
    path="${path#//}"
    path="${path%%\?*}"
    case "$path" in
        '' | :memory:) return ;;
    esac
    mkdir -p "$(dirname "$path")"
    if [ ! -e "$path" ]; then
        : >"$path"
        echo "  created $path"
    fi
}

install_node_modules() {
    # npm writes node_modules/.package-lock.json after each install.
    if [ ! -e node_modules/.bin/vp ] || [ ! -e node_modules/.bin/nodemon ] ||
        [ package-lock.json -nt node_modules/.package-lock.json ]; then
        echo "  installing npm packages"
        npm ci
    else
        echo "  npm packages are up to date"
    fi
}

fill_secrets() {
    if [ "$(env_get BROADCAST_CONNECTION)" = reverb ]; then
        [ -n "$(env_get REVERB_APP_ID)" ] || env_set REVERB_APP_ID openoxide
        [ -n "$(env_get REVERB_APP_KEY)" ] || env_set REVERB_APP_KEY "$(random_hex 16)"
        [ -n "$(env_get REVERB_APP_SECRET)" ] || env_set REVERB_APP_SECRET "$(random_hex 32)"
    fi

    # Only when empty: replacing a key makes already encrypted values unreadable.
    if [ -z "$(env_get APP_KEY)" ]; then
        echo "  generating APP_KEY (the first compile takes several minutes)"
        cargo run -- key:generate
        if [ -z "$(env_get APP_KEY)" ]; then
            echo "APP_KEY is still empty in .env: add an \`APP_KEY=\` line and run setup again." >&2
            exit 1
        fi
    fi
}

stop_on_failures() {
    if [ "$failures" -gt 0 ]; then
        echo
        echo "$failures problem(s) to fix, then run this again."
        exit 1
    fi
}

check_tools
check_ownership

if [ "$check_only" = 1 ]; then
    check_env
    check_ports
    stop_on_failures
    echo
    echo "All required checks passed."
    exit 0
fi

stop_on_failures

echo "Setup"
create_env
check_env
stop_on_failures
create_database
install_node_modules
fill_secrets
echo "  running migrations"
cargo run -- migrate
check_ports

echo
echo "Setup complete. Start the app with:"
echo
echo "    npm run dev"
echo
echo "then open $(env_get APP_URL) and register: the first account becomes the admin."
