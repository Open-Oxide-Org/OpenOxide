#!/usr/bin/env bash
# OpenOxide host agent installer: joins this machine to an existing panel as a server. The panel needs no SSH access.
#   curl -fsSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/agent-install.sh \
#     | OPENOXIDE_JOIN_TOKEN=oxj_... bash -s -- https://panel.example.com
#
# It only connects the machine: downloads `openoxide-host`, checks its sha256, enrolls with the one-time join token
# from the panel and starts the `openoxide-host` systemd service. Run as root or with sudo.
# Docker, host tools and Traefik are not installed here. Setup on the server in the panel installs them over SSH,
# so it needs an SSH key on the server and SSH reachable from the panel.
# Plain http:// is refused except on loopback; OPENOXIDE_ALLOW_INSECURE_ENROLL=1 overrides.
# DESTDIR=<dir> stages the files there and leaves systemd alone (packaging and tests).
set -Eeuo pipefail

step() { printf '\n==> %s\n' "$*"; }
note() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "$1 is required: $2"; }

# ---- enrollment --------------------------------------------------------------------------------------------------

tmp_dir=""
cleanup() { [ -z "$tmp_dir" ] || rm -rf "$tmp_dir"; }

bundle_value() { sed -n "s/^$1=//p" "$tmp_dir/bundle"; }

# Downloads the agent binary, authorized by token "$1". The token travels on stdin, never in the process list.
download_agent() {
    printf 'header = "Authorization: Bearer %s"\n' "$1" \
        | curl -fsS -K - "$panel_url/api/v1/agent/binary?arch=$arch" -o "$tmp_dir/openoxide-host"
}

# Staged beside the old binary, which keeps running until enrollment succeeds; /tmp may be noexec.
stage_agent() { $sudo install -m 755 "$tmp_dir/openoxide-host" "$dest/usr/local/bin/openoxide-host.new"; }

verified() { echo "$(bundle_value SHA256)  $tmp_dir/openoxide-host" | sha256sum -c - >/dev/null 2>&1; }

main() {
    local panel_url="${1:-}" dest="${DESTDIR:-}" sudo="" arch endpoint_id part
    trap cleanup EXIT

    step "Checking system requirements"
    [ "$(uname -s)" = Linux ] || die "the host agent supports Linux only"
    need curl "install curl"; need base64 "install coreutils"; need sha256sum "install coreutils"
    [ -n "${OPENOXIDE_JOIN_TOKEN:-}" ] || die "set OPENOXIDE_JOIN_TOKEN to a join token from the panel"
    case "$OPENOXIDE_JOIN_TOKEN" in *[!A-Za-z0-9_]*) die "the join token has unexpected characters" ;; esac
    panel_url="${panel_url%/}"
    case "$panel_url" in
        https://*|http://127.0.0.1:*|http://localhost:*) ;;
        http://*) [ "${OPENOXIDE_ALLOW_INSECURE_ENROLL:-0}" = 1 ] \
            || die "refusing to enroll over plain http (the join token and the panel identity could be swapped in transit); use https or set OPENOXIDE_ALLOW_INSECURE_ENROLL=1" ;;
        *) die "usage: agent-install.sh https://panel.example.com" ;;
    esac
    case "$(uname -m)" in
        x86_64|amd64) arch=x86_64 ;;
        aarch64|arm64) arch=aarch64 ;;
        *) die "unsupported architecture: $(uname -m)" ;;
    esac
    if [ -z "$dest" ]; then
        command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ] || die "the host agent needs systemd"
        if [ "$(id -u)" -ne 0 ]; then need sudo "run as root or install sudo"; sudo="sudo"; fi
    fi

    step "Downloading openoxide-host"
    tmp_dir="$(mktemp -d)"
    umask 077
    download_agent "$OPENOXIDE_JOIN_TOKEN" \
        || die "could not download openoxide-host: the join token may be expired or already used; create a new one in the panel"
    $sudo mkdir -p "$dest/usr/local/bin" "$dest/etc/openoxide" "$dest/etc/systemd/system" \
        "$dest/var/lib/openoxide" "$dest/opt/openoxide"
    stage_agent

    step "Enrolling with $panel_url"
    # The private key stays on this machine; only its public id is sent.
    endpoint_id="$($sudo env OPENOXIDE_DATA_DIR="$dest/var/lib/openoxide" "$dest/usr/local/bin/openoxide-host.new" identity)" \
        || die "openoxide-host could not create its identity"
    case "$endpoint_id" in ""|*[!A-Za-z0-9]*) die "openoxide-host printed an unexpected identity" ;; esac
    printf '{"token":"%s","arch":"%s","endpoint_id":"%s"}' "$OPENOXIDE_JOIN_TOKEN" "$arch" "$endpoint_id" \
        | curl -fsS -H 'Content-Type: application/json' -H 'Accept: application/json' --data-binary @- \
            "$panel_url/api/v1/agent/enroll" -o "$tmp_dir/bundle" \
        || die "enrollment failed: the token may be expired or already used; create a new one in the panel"
    for part in ENV UNIT; do bundle_value "$part" | base64 -d > "$tmp_dir/$part"; done
    [ -s "$tmp_dir/ENV" ] && [ -s "$tmp_dir/UNIT" ] || die "the panel sent an incomplete reply"
    if ! verified; then
        # Enrolling can publish a newer build than the one downloaded before it.
        download_agent "$(bundle_value AGENT_TOKEN)" \
            || die "could not download openoxide-host; create a new join token and retry"
        verified || die "sha256 verification failed"
        stage_agent
    fi
    note "sha256 verified"

    step "Installing openoxide-host"
    $sudo install -m 600 "$tmp_dir/ENV" "$dest/etc/openoxide/agent.env"
    # Certificates from installs that used mTLS.
    $sudo rm -rf "$dest/etc/openoxide/certs"
    $sudo install -m 644 "$tmp_dir/UNIT" "$dest/etc/systemd/system/openoxide-host.service"
    $sudo mv -f "$dest/usr/local/bin/openoxide-host.new" "$dest/usr/local/bin/openoxide-host"
    if [ -n "$dest" ]; then
        note "staged under $dest"
    else
        step "Starting openoxide-host"
        $sudo systemctl daemon-reload
        $sudo systemctl enable openoxide-host
        $sudo systemctl restart openoxide-host
    fi
    printf '\nopenoxide-host is installed. It shows as connected in the panel shortly.\n'
    printf 'Docker, host tools and Traefik come from Setup on the server in the panel, which needs SSH access.\n'
}

# Nothing runs until the whole script has arrived, and no command can read the rest of it from stdin.
main "$@" </dev/null
