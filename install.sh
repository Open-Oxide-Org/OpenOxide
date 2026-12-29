#!/usr/bin/env bash
# OpenOxide installer.
#   curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | bash                 # Docker Swarm (default)
#   curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | bash -s -- --docker  # plain Docker Compose
#   curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | bash -s -- --binary  # binary + systemd
#   curl -sSL .../install.sh | OPENOXIDE_JOIN_TOKEN=oxj_... bash -s -- --agent https://panel.example.com  # join a panel
#
#   --uninstall [--dry-run] [--yes] [--agent-only] [--purge-data]
#              Removes OpenOxide from this machine through uninstall.sh; apps and databases are left alone.
#   --agent <panel-url>
#              Installs only `openoxide-host` on this machine and enrolls it with a one-time join token from the panel
#              (OPENOXIDE_JOIN_TOKEN). The panel needs no SSH access. Plain http:// is refused except on loopback,
#              because the reply carries this server's private key; OPENOXIDE_ALLOW_INSECURE_ENROLL=1 overrides.
# Modes:
#   (default)  Docker Swarm, same as --swarm. Installs Docker if missing (get.docker.com), initializes Swarm when this
#              host is not in one, creates the `openoxide-swarm` and `openoxide-internal` overlay networks and the
#              Docker secrets, and deploys the `openoxide-panel` stack: one panel service on a manager node,
#              with SQLite (WAL) on the `openoxide-storage` volume and stop-first updates. Also sets up the local "Host": installs sshd, creates an ed25519 key in <dir>/local-ssh,
#              trusts it for root (or for the sudo user when sshd refuses root) and wires OPENOXIDE_CURRENT_HOST*
#              into .env (skip with OPENOXIDE_LOCAL_HOST=0; pick the account with OPENOXIDE_CURRENT_HOST_USER).
#              OPENOXIDE_DOMAIN=panel.example.com routes the panel through Traefik.
#              Existing installs are never switched silently: without an explicit mode flag, a machine that already
#              runs the Compose install or the systemd binary install is upgraded in place in that same mode.
#   --swarm    Explicit form of the default.
#   --sqlite   Accepted for compatibility; Swarm installs always use SQLite.
#   --migrate-from-compose
#              Swarm only: move an existing Compose install to Swarm by copying its SQLite data into the Swarm
#              volume. Without it, an explicit --swarm next to a Compose install refuses to run.
#   --docker   Opt in to plain Docker Compose. Pulls the prebuilt dubeyanand/openoxide image (never builds from
#              source) into ~/openoxide and starts it with `docker compose up -d --no-build --wait`.
#   --binary   Opt in to the release tarball: verifies its sha256, installs to /opt/openoxide and runs it as the
#              `openoxide` systemd service (needs systemd, curl, tar; root or sudo). Sets up the local "Host" the
#              same way, with the key in <dir>/storage/app/local-ssh and the panel on 127.0.0.1.
#   OPENOXIDE_INSTALL_MODE=swarm|docker|binary also selects the mode.
# Options via environment: PORT (8000), TUNNEL_PORT (7443/udp, docker and swarm: hosts dial it), OPENOXIDE_HOST (address the panel is reached on),
#   OPENOXIDE_VERSION (latest), OPENOXIDE_DIR (/opt/openoxide for binary; ~/openoxide, or the running install, for
#   docker outside a checkout), OPENOXIDE_IMAGE. Set ones are saved in .env, so later re-runs keep them.
# With `curl ... | bash` put them after the pipe: `curl ... | PORT=9000 bash`.
# Command output goes to /var/log/openoxide-install.log (or $TMPDIR/openoxide-install.log); NO_COLOR=1 turns off color.
# `a && b || c` is used on purpose throughout.
# shellcheck disable=SC2015
set -Eeuo pipefail
repo="Open-Oxide-Org/openoxide"
raw="https://raw.githubusercontent.com/${repo}/master"
mode="${OPENOXIDE_INSTALL_MODE:-}"
migrate_compose=0
panel_url=""

# Everything but the flag itself belongs to uninstall.sh: the one next to this script, else the published one.
for arg in "$@"; do
    [ "$arg" = --uninstall ] || continue
    rest=()
    for other in "$@"; do [ "$other" = --uninstall ] || rest+=("$other"); done
    if [ -f "${BASH_SOURCE[0]:-}" ]; then
        beside="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/uninstall.sh"
        [ ! -f "$beside" ] || exec bash "$beside" ${rest[@]+"${rest[@]}"}
    fi
    fetched="$(mktemp)"
    trap 'rm -f "$fetched"' EXIT
    curl -fsSL "$raw/uninstall.sh" -o "$fetched" || { echo "could not download uninstall.sh" >&2; exit 1; }
    bash "$fetched" ${rest[@]+"${rest[@]}"}
    exit
done

while [ $# -gt 0 ]; do
    arg="$1"
    shift
    case "$arg" in
        --agent) mode=agent; panel_url="${1:-}"; [ $# -eq 0 ] || shift ;;
        --docker) mode=docker ;;
        --binary) mode=binary ;;
        --swarm) mode=swarm ;;
        --sqlite) ;;
        --migrate-from-compose) migrate_compose=1 ;;
        -h|--help) sed -n '2,39p' "${BASH_SOURCE[0]:-$0}" 2>/dev/null || true; exit 0 ;;
        *) echo "unknown argument: $arg (use --swarm, --docker or --binary)" >&2; exit 2 ;;
    esac
done

# ---- terminal UI -------------------------------------------------------------------------------------------------
# Color and animation only on a real terminal; pipes, CI and NO_COLOR get one plain line per step.
spinning=0 c_ok="" c_fail="" c_warn="" c_dim="" c_bold="" c_link="" c_off=""
if [ -t 1 ] && [ -z "${NO_COLOR+x}" ] && [ "${TERM:-}" != dumb ]; then
    spinning=1
    c_ok=$'\033[32m' c_fail=$'\033[31m' c_warn=$'\033[33m' c_dim=$'\033[2m' c_bold=$'\033[1m' c_link=$'\033[36m' c_off=$'\033[0m'
fi
case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in
    *[Uu][Tt][Ff]8*|*[Uu][Tt][Ff]-8*) frames=(⠋ ⠙ ⠹ ⠸ ⠼ ⠴ ⠦ ⠧ ⠇ ⠏) ;;
    *) frames=('|' '/' '-' "\\") ;;
esac

step_total=0 step_index=0 step_label="" step_started=0 spinner_pid="" install_started=$SECONDS
die_message="" err_line="" err_cmd="" tmp_dir="" log="" notes=()

# /var/log when writable, else the temp directory; never through a symlink or into another user's file.
open_log() {
    local f
    for f in /var/log/openoxide-install.log "${TMPDIR:-/tmp}/openoxide-install.log"; do
        [ ! -L "$f" ] && { [ ! -e "$f" ] || [ -O "$f" ]; } || continue
        if (umask 077; : > "$f") 2>/dev/null; then log="$f"; return 0; fi
    done
    log="$(mktemp "${TMPDIR:-/tmp}/openoxide-install.XXXXXX" 2>/dev/null)" || log=/dev/null
}

duration() {
    local s="$1"
    if [ "$s" -ge 60 ]; then printf '%dm %ds' $((s / 60)) $((s % 60)); else printf '%ds' "$s"; fi
}

spin() {
    local i=0
    # Stops by itself if the installer is killed outright.
    while kill -0 $$ 2>/dev/null; do
        printf '\r  %s[%d/%d]%s %s%s%s %-32s%s%s%s\033[K' "$c_dim" "$step_index" "$step_total" "$c_off" \
            "$c_link" "${frames[i % ${#frames[@]}]}" "$c_off" "$1" "$c_dim" "$(duration $((SECONDS - step_started)))" "$c_off"
        i=$((i + 1))
        sleep 0.1
    done
}

spinner_stop() {
    [ -n "$spinner_pid" ] || return 0
    kill "$spinner_pid" 2>/dev/null || true
    wait "$spinner_pid" 2>/dev/null || true
    spinner_pid=""
    printf '\r\033[K\033[?25h' >&3
}

# Starts step "$1". Until step_done, everything written to stdout or stderr goes to the log. The work itself runs in
# this shell (only the spinner is backgrounded), so it can set variables and `set -e` still applies to it.
step() {
    step_index=$((step_index + 1))
    step_label="$1"
    step_started=$SECONDS
    exec 3>&1 4>&2
    printf '\n==> [%d/%d] %s\n' "$step_index" "$step_total" "$step_label" >> "$log"
    if [ "$spinning" = 1 ]; then
        printf '\033[?25l'
        spin "$step_label" &
        spinner_pid=$!
    fi
    exec >> "$log" 2>&1
}

step_line() {
    local mark="$1" color="$2" detail="$3" took=$((SECONDS - step_started))
    local elapsed=""
    [ "$took" -lt 1 ] || elapsed="  ${c_dim}$(duration "$took")${c_off}"
    printf '  %s[%d/%d]%s %s%s%s %-32s%s%s\n' "$c_dim" "$step_index" "$step_total" "$c_off" \
        "$color" "$mark" "$c_off" "$step_label" "$detail" "$elapsed"
}

flush_notes() {
    local n
    for n in ${notes[@]+"${notes[@]}"}; do
        case "$n" in
            warning:*) printf '        %s%s%s\n' "$c_warn" "$n" "$c_off" >&2 ;;
            *) printf '        %s%s%s\n' "$c_dim" "$n" "$c_off" ;;
        esac
    done
    notes=()
}

step_done() {
    spinner_stop
    exec >&3 2>&4 3>&- 4>&-
    step_line "✓" "$c_ok" "${1:-}"
    step_label=""
    flush_notes
}

# Messages the operator must see: held back while a step is running so they don't collide with the spinner.
note() {
    [ -z "$log" ] || printf '%s\n' "$*" >> "$log"
    notes+=("$*")
    [ -n "$step_label" ] || flush_notes
}
warn() { note "warning: $*"; }

die() {
    die_message="$*"
    # Also into the log, which is all that survives when this runs inside a subshell.
    [ -z "$step_label" ] || printf 'error: %s\n' "$*"
    exit 1
}

on_exit() {
    local rc=$?
    trap - EXIT ERR
    set +e
    spinner_stop
    if [ -n "$step_label" ]; then
        exec >&3 2>&4 3>&- 4>&-
        [ "$rc" = 0 ] || step_line "✗" "$c_fail" ""
        flush_notes
    fi
    if [ "$rc" != 0 ]; then
        case "$rc" in
            129|130|143) printf '\n  %sInterrupted.%s Full output: %s\n' "$c_warn" "$c_off" "$log" >&2 ;;
            *)
                printf '\n%serror:%s %s\n' "$c_fail" "$c_off" "${die_message:-install.sh failed}" >&2
                printf '  exit code %s\n' "$rc" >&2
                [ -n "$die_message" ] || [ -z "$err_cmd" ] || printf '  command (line %s): %s\n' "$err_line" "$err_cmd" >&2
                if [ "$step_index" -gt 0 ] && [ -s "$log" ]; then
                    printf '\n  %sLast 30 lines of the log:%s\n' "$c_dim" "$c_off" >&2
                    tail -n 30 "$log" | sed 's/^/    /' >&2
                fi
                [ -z "$log" ] || printf '\n  Full output: %s\n' "$log" >&2 ;;
        esac
    fi
    [ -z "$tmp_dir" ] || rm -rf "$tmp_dir"
    exit "$rc"
}

# A sudo password prompt would be painted over by the spinner, so ask before one starts.
prime_sudo() {
    [ "$spinning" = 1 ] && [ "$(id -u)" -ne 0 ] && command -v sudo >/dev/null 2>&1 || return 0
    sudo -n true 2>/dev/null && return 0
    printf '  %ssudo is needed to continue%s\n' "$c_dim" "$c_off"
    sudo -v || true
    # Without cached credentials every later call prompts again: stay on plain lines then.
    sudo -n true 2>/dev/null || spinning=0
}

# Docker modes only need sudo for a daemon this user cannot reach, or for the local Host's SSH setup.
prime_sudo_for_docker() {
    if docker info >/dev/null 2>&1; then
        { [ "${OPENOXIDE_LOCAL_HOST:-1}" != 0 ] && [ "$(uname -s)" = Linux ]; } || return 0
    fi
    prime_sudo
}

banner() {
    open_log
    printf '\n  %sOpenOxide installer%s\n  %sFull output: %s%s\n\n' "$c_bold" "$c_off" "$c_dim" "$log" "$c_off"
}

system_summary() {
    local name
    name="$(sed -n 's/^PRETTY_NAME=//p' /etc/os-release 2>/dev/null | tr -d "\"'")"
    printf '%s, %s' "${name:-$(uname -s)}" "$(uname -m)"
}

# Display only: what gets installed is still decided by OPENOXIDE_VERSION / OPENOXIDE_IMAGE / "latest".
version=""
resolve_version() {
    local url
    if [ -n "${OPENOXIDE_VERSION:-}" ]; then
        version="$OPENOXIDE_VERSION"; version_detail="$version (pinned)"
        return 0
    fi
    if [ "$mode" != binary ] && [ -n "${OPENOXIDE_IMAGE:-}" ]; then
        version_detail="custom image"
        return 0
    fi
    url="$(curl -fsSLI --max-time 5 -o /dev/null -w '%{url_effective}' "https://github.com/${repo}/releases/latest" || true)"
    case "$url" in
        */releases/tag/*) version="${url##*/}"; version_detail="$version (latest stable)" ;;
        *) version_detail="latest" ;;
    esac
}

# The release images carry their version in the environment.
image_version() {
    local found
    found="$("$@" --format '{{range .Config.Env}}{{println .}}{{end}}' 2>/dev/null | sed -n 's/^OPENOXIDE_VERSION=//p' || true)"
    [ -z "$found" ] || version="$found"
}

installed_banner() {
    case "$version" in [0-9]*) version="v$version" ;; esac
    printf '\n  %s✓ %s is installed%s  %s%stook %s%s\n' "$c_ok" "$1" "$c_off" "$c_dim" "${version:+$version, }" \
        "$(duration $((SECONDS - install_started)))" "$c_off"
}

# Dashboard address "$1", web port "$2", tunnel port "$3".
access_summary() {
    printf '\n    %-21s%s%s%s\n' "Open the dashboard" "$c_link" "$1" "$c_off"
    if [ -n "$lan_ip" ] && [ "$lan_ip" != "$host" ]; then
        printf '    %-21s%s%s%s\n' "On the same network" "$c_link" "$(url_of "$lan_ip" "$2")" "$c_off"
    fi
    printf '\n    %sNot loading? Open TCP %s in the firewall / cloud security group (also UDP %s for remote hosts, TCP 80 and 443 for app domains).%s\n' \
        "$c_dim" "$2" "$3" "$c_off"
}

summary_footer() { printf '\n    %sFull output: %s%s\n\n' "$c_dim" "$log" "$c_off"; }

trap on_exit EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
# The first failure is the interesting one; the trap fires again in every caller.
trap '[ -n "$err_cmd" ] || { err_line=$LINENO; err_cmd=$BASH_COMMAND; }' ERR

need() { command -v "$1" >/dev/null 2>&1 || die "$1 is required: $2"; }
random() { openssl rand -hex "$1" 2>/dev/null || head -c "$1" /dev/urandom | od -An -tx1 | tr -d ' \n'; }

# Run privileged commands directly as root, through sudo otherwise.
as_root() {
    if [ "$(id -u)" -eq 0 ]; then "$@"
    else need sudo "run as root or install sudo"; sudo "$@"; fi
}

in_container() { [ -f /.dockerenv ] || [ -f /run/.containerenv ]; }

os_id() { sed -n 's/^ID=//p' /etc/os-release 2>/dev/null | tr -d "\"'"; }

# get.docker.com rejects several distros the panel otherwise supports.
install_engine() {
    local pm=dnf
    command -v dnf >/dev/null 2>&1 || pm=yum
    case "$(os_id)" in
        rocky|almalinux|ol)
            as_root "$pm" install -y dnf-plugins-core \
                && as_root "$pm" config-manager --add-repo https://download.docker.com/linux/centos/docker-ce.repo \
                && as_root "$pm" install -y docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin ;;
        amzn|opencloudos) as_root "$pm" install -y docker ;;
        alpine) as_root apk add --no-cache docker docker-cli-compose docker-cli-buildx && { as_root rc-update add docker default || true; } ;;
        arch|archarm|manjaro) as_root pacman -S --noconfirm docker docker-compose docker-buildx ;;
        opensuse*|sles) as_root zypper --non-interactive install docker docker-compose docker-buildx ;;
        *) need curl "install curl"; echo "Downloading the Docker install script (get.docker.com)"; curl -fsSL https://get.docker.com | as_root sh ;;
    esac
}

# Amazon Linux and OpenCloudOS package Docker without the Compose plugin.
install_compose_plugin() {
    case "$(os_id)" in amzn|opencloudos) ;; *) return 0 ;; esac
    ! "${docker_cmd[@]}" compose version >/dev/null 2>&1 || return 0
    need curl "install curl"
    local bin=/usr/local/lib/docker/cli-plugins/docker-compose
    echo "Downloading the docker compose plugin"
    as_root mkdir -p "${bin%/*}" \
        && as_root curl -fsSL "https://github.com/docker/compose/releases/latest/download/docker-compose-linux-$(uname -m)" -o "$bin.new" \
        && as_root chmod 755 "$bin.new" && as_root mv "$bin.new" "$bin" \
        || die "could not install the docker compose plugin: https://docs.docker.com/compose/install/linux/"
}

ensure_docker() {
    [ "$(uname -s)" = Linux ] || command -v docker >/dev/null 2>&1 || die "install Docker Desktop first: https://docs.docker.com/get-docker/"
    if ! command -v docker >/dev/null 2>&1; then
        ! in_container || die "this is a container; run the installer on the host (VM or server) itself"
        echo "Docker not found, installing it..."
        install_engine || die "Docker installation failed: https://docs.docker.com/engine/install/"
    fi
    if ! docker info >/dev/null 2>&1 && ! as_root docker info >/dev/null 2>&1; then
        if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
            as_root systemctl enable --now docker 3>&- 4>&- || true
        else
            as_root service docker start 3>&- 4>&- || true
        fi
        for _ in $(seq 1 15); do as_root docker info >/dev/null 2>&1 && break; sleep 1; done
    fi
    # Without access to the socket (not root, not in the docker group) fall back to sudo for every docker call.
    if docker info >/dev/null 2>&1; then docker_cmd=(docker)
    elif as_root docker info >/dev/null 2>&1; then docker_cmd=(sudo docker)
    else die "cannot reach the Docker daemon (is it running?)"; fi
    if command -v snap >/dev/null 2>&1 && snap list docker >/dev/null 2>&1; then
        warn "Docker from snap is not supported for server setup; replace it with Docker Engine (snap remove docker)."
    fi
    install_compose_plugin
    "${docker_cmd[@]}" compose version || die "the docker compose plugin is missing: https://docs.docker.com/compose/install/linux/"
    # Non-root users: join the docker group for future shells (this run keeps using sudo docker).
    if [ "$(id -u)" -ne 0 ] && [ "${docker_cmd[0]}" = sudo ] && getent group docker >/dev/null 2>&1 && [[ " $(id -nG) " != *" docker "* ]]; then
        as_root usermod -aG docker "${USER:-$(id -un)}" \
            && note "Added ${USER:-$(id -un)} to the docker group (takes effect on next login)." || true
    fi
}

# Keep in step with `HostTool` in crates/platform/src/utils/setup/tools.rs.
nixpacks_version=1.41.0
railpack_version=0.15.4
pack_version=0.39.1

# Unpacks the one binary "$2" of the release archive "$1" into /usr/local/bin.
download_tool() {
    command -v "$2" >/dev/null 2>&1 && return 0
    local archive="$tmp_dir/$2.tgz"
    curl -fsSL "$1" -o "$archive" && $sudo tar -xzf "$archive" -C /usr/local/bin --no-same-owner "$2" \
        || warn "could not install $2; the panel installs it when a command needs it"
}

# The first package manager this machine has.
package_manager() {
    local pm
    for pm in apt-get dnf yum apk zypper pacman; do
        ! command -v "$pm" >/dev/null 2>&1 || { printf '%s\n' "$pm"; return 0; }
    done
    return 1
}

# The package that provides program "$2" under package manager "$1".
package_of() {
    case "$2:$1" in
        ssh:apt-get|ssh:apk) echo openssh-client ;;
        ssh:pacman) echo openssh ;;
        ssh:*) echo openssh-clients ;;
        ss:dnf|ss:yum) echo iproute ;;
        ss:*) echo iproute2 ;;
        *) echo "$2" ;;
    esac
}

pm_install() {
    case "$1" in
        apt-get) $sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y "$2" ;;
        apk) $sudo apk add --no-cache "$2" ;;
        zypper) $sudo zypper --non-interactive install "$2" ;;
        pacman) $sudo pacman -S --noconfirm --needed "$2" ;;
        *) $sudo "$1" install -y "$2" ;;
    esac
}

# Installs whatever the host agent runs that this machine lacks. A failure here does not stop enrollment.
install_host_tools() {
    local tool package pm missing=()
    for tool in curl git ssh openssl tar gzip unzip ss rclone; do
        command -v "$tool" >/dev/null 2>&1 || missing+=("$tool")
    done
    if [ "${#missing[@]}" -gt 0 ]; then
        pm="$(package_manager)" || pm=""
        [ "$pm" != apt-get ] || $sudo apt-get update || true
        for tool in "${missing[@]}"; do
            if [ -z "$pm" ]; then warn "no supported package manager; install $tool yourself"; continue; fi
            package="$(package_of "$pm" "$tool")"
            [ "$tool" != curl ] || pm_install "$pm" ca-certificates || true
            # RHEL and its rebuilds only carry rclone in EPEL.
            pm_install "$pm" "$package" \
                || { [ "$tool" = rclone ] && pm_install "$pm" epel-release && pm_install "$pm" rclone; } \
                || warn "could not install $package"
        done
    fi
    local musl="$arch-unknown-linux-musl" rail="$arch" suffix=""
    if [ "$arch" = aarch64 ]; then rail=arm64; suffix=-arm64; fi
    local github=https://github.com
    download_tool "$github/railwayapp/nixpacks/releases/download/v$nixpacks_version/nixpacks-v$nixpacks_version-$musl.tar.gz" nixpacks
    download_tool "$github/railwayapp/railpack/releases/download/v$railpack_version/railpack-v$railpack_version-$rail-unknown-linux-musl.tar.gz" railpack
    download_tool "$github/buildpacks/pack/releases/download/v$pack_version/pack-v$pack_version-linux$suffix.tgz" pack
}

# Deployments need Docker Engine with the Compose plugin. Run apart, so a failure does not stop enrollment.
install_agent_docker() {
    local docker_cmd=()
    (ensure_docker) || warn "Docker could not be set up; install Docker Engine with the Compose plugin: https://docs.docker.com/engine/install/"
}

# Enrolls this machine as a server of an existing panel. DESTDIR stages the files under another root
# and leaves systemd alone, for packaging and tests.
install_agent() {
    local dest="${DESTDIR:-}" sudo="" arch
    step_total=7
    [ -z "$dest" ] || step_total=4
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
        *) die "usage: install.sh --agent https://panel.example.com" ;;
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
    step_done "$(system_summary)"
    [ -z "$sudo" ] || prime_sudo

    step "Downloading openoxide-host"
    local tmp; tmp="$(mktemp -d)"
    tmp_dir="$tmp"
    umask 077
    # The token travels on stdin so it never shows in the process list.
    printf 'header = "Authorization: Bearer %s"\n' "$OPENOXIDE_JOIN_TOKEN" \
        | curl -fsS -K - "$panel_url/api/v1/agent/binary?arch=$arch" -o "$tmp/openoxide-host" \
        || die "could not download openoxide-host: the join token may be expired or already used; create a new one in the panel"
    $sudo mkdir -p "$dest/usr/local/bin" "$dest/etc/openoxide" "$dest/etc/systemd/system" \
        "$dest/var/lib/openoxide" "$dest/opt/openoxide"
    # Staged beside the old binary, which keeps running until enrollment succeeds; /tmp may be noexec.
    $sudo install -m 755 "$tmp/openoxide-host" "$dest/usr/local/bin/openoxide-host.new"
    step_done

    step "Enrolling with the panel"
    echo "Enrolling with $panel_url"
    # The private key stays on this machine; only its public id is sent.
    local endpoint_id
    endpoint_id="$($sudo env OPENOXIDE_DATA_DIR="$dest/var/lib/openoxide" "$dest/usr/local/bin/openoxide-host.new" identity)" \
        || die "openoxide-host could not create its identity"
    case "$endpoint_id" in ""|*[!A-Za-z0-9]*) die "openoxide-host printed an unexpected identity" ;; esac
    printf '{"token":"%s","arch":"%s","endpoint_id":"%s"}' "$OPENOXIDE_JOIN_TOKEN" "$arch" "$endpoint_id" \
        | curl -fsS -H 'Content-Type: application/json' -H 'Accept: application/json' --data-binary @- \
            "$panel_url/api/v1/agent/enroll" -o "$tmp/bundle" \
        || die "enrollment failed: the token may be expired or already used; create a new one in the panel"
    bundle_value() { sed -n "s/^$1=//p" "$tmp/bundle"; }
    local part
    for part in ENV UNIT; do bundle_value "$part" | base64 -d > "$tmp/$part"; done
    [ -s "$tmp/ENV" ] && [ -s "$tmp/UNIT" ] || die "the panel sent an incomplete reply"
    verified() { echo "$(bundle_value SHA256)  $tmp/openoxide-host" | sha256sum -c - >/dev/null 2>&1; }
    if ! verified; then
        # Enrolling can publish a newer build than the one downloaded before it.
        printf 'header = "Authorization: Bearer %s"\n' "$(bundle_value AGENT_TOKEN)" \
            | curl -fsS -K - "$panel_url/api/v1/agent/binary?arch=$arch" -o "$tmp/openoxide-host" \
            || die "could not download openoxide-host; create a new join token and retry"
        verified || die "sha256 verification failed"
        $sudo install -m 755 "$tmp/openoxide-host" "$dest/usr/local/bin/openoxide-host.new"
    fi
    step_done "$panel_url, sha256 verified"

    if [ -z "$dest" ]; then
        step "Installing Docker"
        install_agent_docker
        step_done
        step "Installing host tools"
        install_host_tools
        step_done
    fi

    step "Installing openoxide-host"
    $sudo install -m 600 "$tmp/ENV" "$dest/etc/openoxide/agent.env"
    # Certificates from installs that used mTLS.
    $sudo rm -rf "$dest/etc/openoxide/certs"
    $sudo install -m 644 "$tmp/UNIT" "$dest/etc/systemd/system/openoxide-host.service"
    $sudo mv -f "$dest/usr/local/bin/openoxide-host.new" "$dest/usr/local/bin/openoxide-host"
    step_done "${dest:+staged under $dest}"
    if [ -z "$dest" ]; then
        step "Starting openoxide-host"
        $sudo systemctl daemon-reload
        $sudo systemctl enable openoxide-host
        $sudo systemctl restart openoxide-host 3>&- 4>&-
        step_done "started"
    fi
    installed_banner openoxide-host
    printf '\n    It shows as connected in the panel shortly.\n'
    summary_footer
}

if [ "$mode" = agent ]; then
    banner
    install_agent
    exit 0
fi

# A checkout means this script sits next to compose.yml (never true when piped into bash).
src_dir=""
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    d="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
    [ -f "$d/compose.yml" ] && [ -f "$d/Dockerfile" ] && src_dir="$d"
fi

# Swarm is the default, but an existing Compose or systemd install keeps its mode unless a mode was asked for.
detect_existing_install() {
    local d=()
    if command -v docker >/dev/null 2>&1; then
        if docker info >/dev/null 2>&1; then d=(docker)
        elif command -v sudo >/dev/null 2>&1 && sudo -n docker info >/dev/null 2>&1; then d=(sudo docker); fi
    fi
    if [ "${#d[@]}" -gt 0 ] && [ -n "$("${d[@]}" ps -aq --filter label=com.docker.compose.project=openoxide --filter label=com.docker.compose.service=panel 2>/dev/null | head -n1)" ]; then
        echo docker; return
    fi
    if command -v systemctl >/dev/null 2>&1 && systemctl list-unit-files openoxide.service 2>/dev/null | grep '^openoxide\.service' >/dev/null; then
        echo binary
    fi
}
found_existing=""
if [ -z "$mode" ]; then
    mode="$(detect_existing_install)"
    if [ -n "$mode" ]; then
        found_existing="$mode"
    else
        mode=swarm
    fi
fi
case "$mode" in docker|binary|swarm) ;; *) die "unknown mode '$mode' (swarm, docker or binary)";; esac
banner
[ -z "$found_existing" ] \
    || note "Found an existing $found_existing install; upgrading it in place (pass --swarm to switch; see --migrate-from-compose)."

# Address the panel is reached on (APP_URL, sslip.io domains, remote hosts dialing back).
# Prefer the public IP (cloud VMs behind 1:1 NAT only expose a private IP locally), then LAN IP, then localhost.
is_ip() { grep -Eq '^([0-9]{1,3}\.){3}[0-9]{1,3}$' <<<"$1"; }
is_ipv6() { case "$1" in *[!0-9a-fA-F:.]*) return 1 ;; *:*:*) return 0 ;; *) return 1 ;; esac; }
is_public_ipv4() {
    is_ip "$1" && ! grep -Eq '^(0\.|10\.|127\.|169\.254\.|172\.(1[6-9]|2[0-9]|3[01])\.|192\.168\.|100\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\.|2(2[4-9]|[3-5][0-9])\.)' <<<"$1"
}
# IPv6 literals need brackets inside a URL.
url_of() { if is_ipv6 "$1"; then printf 'http://[%s]:%s' "$1" "$2"; else printf 'http://%s:%s' "$1" "$2"; fi; }

# First answer of the right family from the lookup services.
lookup_ip() {
    local flag="$1" check="$2" svc cand
    shift 2
    for svc in "$@"; do
        cand="$(curl "$flag" -fsS --max-time 3 "$svc" 2>/dev/null | tr -d '[:space:]' || true)"
        if "$check" "$cand"; then printf '%s' "$cand"; return 0; fi
    done
}

lan_ip="" host=""
detect_address() {
    lan_ip="$(ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n1 || true)"
    host="${OPENOXIDE_HOST:-}"
    host="${host#[}"; host="${host%]}"
    case "$host" in */*|*" "*) die "OPENOXIDE_HOST is a bare IP or domain, without http:// or a path" ;; esac
    ! grep -Eq '^[^:]+:[0-9]+$' <<<"$host" || die "OPENOXIDE_HOST must not include a port; use PORT=..."
    if [ -z "$host" ] && command -v curl >/dev/null 2>&1; then
        host="$(lookup_ip -4 is_ip https://api.ipify.org https://checkip.amazonaws.com https://ifconfig.me)"
        [ -n "$host" ] || host="$(lookup_ip -6 is_ipv6 https://api6.ipify.org https://icanhazip.com)"
    fi
    [ -n "$host" ] || host="$lan_ip"
    [ -n "$host" ] || host="$(hostname -I 2>/dev/null | awk '{print $1}' || true)"
    host="${host:-localhost}"
}

wait_http() {
    for _ in $(seq 1 60); do
        curl -fsS -o /dev/null "$1" 2>/dev/null && return 0
        sleep 1
    done
    return 1
}

# Existing values win, so re-running upgrades without changing config.
env_get() { [ -f "$1" ] && sed -n "s/^$2=//p" "$1" | tail -n1 || true; }

# Sets KEY=VALUE, or removes KEY when no value is given. Rewrites in place to keep the file's owner and mode.
env_set() {
    local rest
    rest="$(grep -v "^$2=" "$1" || true)"
    { [ -z "$rest" ] || printf '%s\n' "$rest"; [ -z "${3:-}" ] || printf '%s=%s\n' "$2" "$3"; } > "$1"
}

# The directory of the Compose install already on this machine, whoever ran it.
installed_dir() {
    local id
    id="$("$@" ps -aq --filter label=com.docker.compose.project=openoxide --filter label=com.docker.compose.service=panel | head -n1)"
    [ -z "$id" ] || "$@" inspect --format '{{index .Config.Labels "com.docker.compose.project.working_dir"}}' "$id"
}

# An explicit PORT or OPENOXIDE_HOST on a re-run changes the saved address too; a custom APP_URL (domain, HTTPS)
# is left alone unless OPENOXIDE_HOST is given.
apply_address() {
    local file="$1" port="$2" url old
    [ -n "${PORT:-}${OPENOXIDE_HOST:-}" ] || return 0
    url="$(env_get "$file" APP_URL)"
    old="$(env_get "$file" PORT)"
    if [ -n "${OPENOXIDE_HOST:-}" ]; then
        env_set "$file" APP_URL "$(url_of "$host" "$port")"
        env_set "$file" REVERB_HOST "$host"
    elif [ "${url%":${old:-8000}"}" != "$url" ] && [ "${url#http://}" != "$url" ]; then
        env_set "$file" APP_URL "${url%:*}:${port}"
    fi
    env_set "$file" PORT "$port"
}

docker_step() {
    local found=" already installed"
    command -v docker >/dev/null 2>&1 || found=" installed"
    step "Installing Docker"
    ensure_docker
    step_done "$("${docker_cmd[@]}" version --format '{{.Server.Version}}' 2>/dev/null || true)$found"
}

port_in_use() {
    # No `grep -q`: with pipefail its early exit can turn a match into a failed pipeline.
    if command -v ss >/dev/null 2>&1; then ss -tln 2>/dev/null | awk '{print $4}' | grep -E "[:.]$1\$" >/dev/null
    else return 1; fi
}

udp_port_in_use() {
    if command -v ss >/dev/null 2>&1; then ss -uln 2>/dev/null | awk '{print $4}' | grep -E "[:.]$1\$" >/dev/null
    else return 1; fi
}

valid_port() {
    case "$2" in ""|*[!0-9]*|??????*) die "$1 must be a port number, not '$2'" ;; esac
    [ "$2" -ge 1 ] && [ "$2" -le 65535 ] || die "$1 must be between 1 and 65535, not $2"
}

# The file holding the panel's settings, and the address its SSH logins come from: a container on the docker
# bridge by default. Binary mode overrides both.
envfile=.env
ssh_client=172.17.0.2

install_ssh_server() {
    { command -v sshd >/dev/null 2>&1 || [ -x /usr/sbin/sshd ]; } && return 0
    echo "Installing the OpenSSH server..."
    if command -v apt-get >/dev/null 2>&1; then
        as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y openssh-server openssh-client || { as_root apt-get update && as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y openssh-server openssh-client; }
    elif command -v dnf >/dev/null 2>&1; then as_root dnf install -y openssh-server openssh-clients
    elif command -v yum >/dev/null 2>&1; then as_root yum install -y openssh-server openssh-clients
    elif command -v apk >/dev/null 2>&1; then as_root apk add --no-cache openssh
    elif command -v pacman >/dev/null 2>&1; then as_root pacman -S --noconfirm openssh
    else return 1; fi
}

sshd_bin() { command -v sshd 2>/dev/null || { [ -x /usr/sbin/sshd ] && echo /usr/sbin/sshd; }; }

# Values of one `sshd -T` setting, one per line.
sshd_values() { printf '%s\n' "$1" | awk -v key="$2" '$1 == key { for (i = 2; i <= NF; i++) print $i }'; }

# True when $1 matches one of the sshd patterns on stdin; `user@host` entries must also match the panel's address.
name_matches() {
    local pattern
    while read -r pattern; do
        [ -n "$pattern" ] || continue
        case "$pattern" in
            *@*)
                # shellcheck disable=SC2053  # sshd patterns are globs
                [[ $ssh_client == ${pattern#*@} ]] || continue
                pattern="${pattern%@*}" ;;
        esac
        # shellcheck disable=SC2053
        [[ $1 == $pattern ]] && return 0
    done
    return 1
}

# Whether sshd lets this user log in with a key from the panel (PermitRootLogin, Allow/Deny Users/Groups).
ssh_can_login() {
    local user="$1" sshd="$2" conf list group allowed=""
    getent passwd "$user" >/dev/null 2>&1 || return 1
    conf="$(as_root "$sshd" -T -C "user=$user,host=localhost,addr=$ssh_client" 2>/dev/null || true)"
    [ -n "$conf" ] || return 1
    if [ "$user" = root ]; then
        case "$(sshd_values "$conf" permitrootlogin)" in no|forced-commands-only) return 1 ;; esac
    fi
    ! name_matches "$user" <<<"$(sshd_values "$conf" denyusers)" || return 1
    list="$(sshd_values "$conf" allowusers)"
    [ -z "$list" ] || name_matches "$user" <<<"$list" || return 1
    list="$(sshd_values "$conf" allowgroups)"
    for group in $(id -nG "$user"); do
        ! name_matches "$group" <<<"$(sshd_values "$conf" denygroups)" || return 1
        ! name_matches "$group" <<<"$list" || allowed=1
    done
    [ -z "$list" ] || [ -n "$allowed" ]
}

# The account the panel logs in as: the saved one while it still works, else root, else the sudo user.
detect_ssh_user() {
    local user
    for user in "${OPENOXIDE_CURRENT_HOST_USER:-$(env_get "$envfile" OPENOXIDE_CURRENT_HOST_USER)}" root "${SUDO_USER:-}" "$(id -un)"; do
        if [ -n "$user" ] && ssh_can_login "$user" "$1"; then printf '%s\n' "$user"; return 0; fi
        # An explicitly requested user is never swapped for another one.
        [ -z "${OPENOXIDE_CURRENT_HOST_USER:-}" ] || return 1
    done
    return 1
}

authorize_key() {
    local user="$1" pub="$2" home group authorized
    home="$(getent passwd "$user" | cut -d: -f6)"
    [ -n "$home" ] && [ -d "$home" ] || return 1
    group="$(id -gn "$user")"
    authorized="$home/.ssh/authorized_keys"
    as_root install -d -m 700 -o "$user" -g "$group" "$home/.ssh" && as_root touch "$authorized" || return 1
    if ! as_root grep -qF "$(printf '%s' "$pub" | awk '{print $2}')" "$authorized"; then
        # Never glue the key onto an unterminated last line.
        [ -z "$(as_root tail -c1 "$authorized")" ] || printf '\n' | as_root tee -a "$authorized" >/dev/null
        printf '%s openoxide-local\n' "$pub" | as_root tee -a "$authorized" >/dev/null || return 1
    fi
    as_root chown "$user:$group" "$authorized" && as_root chmod 600 "$authorized" || return 1
    ! command -v restorecon >/dev/null 2>&1 || as_root restorecon -R "$home/.ssh" || true
}

# Terminals and the Docker socket forward run as the SSH user itself, without sudo.
join_docker_group() {
    local user="$1"
    [ "$user" != root ] && getent group docker >/dev/null 2>&1 || return 0
    case " $(id -nG "$user") " in *" docker "*) return 0 ;; esac
    if command -v usermod >/dev/null 2>&1; then as_root usermod -aG docker "$user"
    else as_root addgroup "$user" docker; fi
}

# The address a Swarm task reaches this machine on: the docker_gwbridge gateway, else docker0's.
swarm_host_gateway() {
    local net ip
    for net in docker_gwbridge bridge; do
        ip="$("${docker_cmd[@]}" network inspect "$net" --format '{{range .IPAM.Config}}{{.Gateway}} {{end}}' 2>/dev/null | awk '{print $1}')" || true
        [ -z "$ip" ] || { printf '%s\n' "$ip"; return 0; }
    done
    printf '172.17.0.1\n'
}

# Lets the panel manage this machine as the local "Host" over SSH: from its container via host.docker.internal, or
# directly over loopback in binary mode. Idempotent: reuses the key, never duplicates the authorized_keys entry,
# only fills in missing settings. Skip with OPENOXIDE_LOCAL_HOST=0.
provision_local_host() {
    local keydir="$1" address=host.docker.internal key_path=/run/openoxide/local-ssh/id_ed25519
    [ "$mode" != binary ] || { address=127.0.0.1; key_path="$keydir/id_ed25519"; }
    # Swarm's stack deploy ignores extra_hosts, so containers reach sshd through the docker_gwbridge gateway instead.
    [ "$mode" != swarm ] || address="$(swarm_host_gateway)"
    local_ssh_detail=skipped
    [ "${OPENOXIDE_LOCAL_HOST:-1}" != 0 ] || return 0
    [ "$(uname -s)" = Linux ] || { note "Skipping local Host SSH setup (Linux only); add this machine under Servers."; return 0; }
    if in_container && [ "${OPENOXIDE_LOCAL_HOST:-}" != 1 ]; then
        note "Skipping local Host SSH setup inside a container (force with OPENOXIDE_LOCAL_HOST=1)."
        return 0
    fi
    # as_root would exit the whole install, and this step is optional.
    if [ "$(id -u)" -ne 0 ] && ! { command -v sudo >/dev/null 2>&1 && { sudo -n true 2>/dev/null || sudo -v; }; }; then
        warn "no root or sudo access; skipping local Host SSH setup."
        return 0
    fi

    install_ssh_server || { warn "could not install openssh-server; add the local Host manually under Servers."; return 0; }
    command -v ssh-keygen >/dev/null 2>&1 || { warn "ssh-keygen missing; skipping local Host SSH setup."; return 0; }
    local sshd; sshd="$(sshd_bin)" || true
    [ -n "$sshd" ] || { warn "sshd not found; skipping local Host SSH setup."; return 0; }

    as_root mkdir -p /run/sshd
    if command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ]; then
        as_root systemctl enable --now ssh 3>&- 4>&- || as_root systemctl enable --now sshd 3>&- 4>&- || true
    else
        as_root service ssh start 3>&- 4>&- || as_root service sshd start 3>&- 4>&- || true
    fi
    # Read sshd -T fully before filtering: `| awk '...; exit'` makes sshd die of SIGPIPE, which pipefail turns into a silent exit.
    local sshd_conf; sshd_conf="$(as_root "$sshd" -T || true)"

    local user
    user="$(detect_ssh_user "$sshd")" || {
        warn "sshd accepts neither root nor your user (PermitRootLogin, AllowUsers); re-run with sudo from a sudo account or set OPENOXIDE_CURRENT_HOST_USER."
        return 0
    }

    # Keypair owned by root; Docker mode mounts it read-only into the container.
    as_root mkdir -p "$keydir"
    as_root chmod 700 "$keydir"
    as_root test -s "$keydir/id_ed25519" || {
        as_root rm -f "$keydir/id_ed25519" "$keydir/id_ed25519.pub"
        as_root ssh-keygen -t ed25519 -N '' -C openoxide-local -f "$keydir/id_ed25519"
    } || { warn "could not create the local Host SSH key."; return 0; }
    as_root chmod 600 "$keydir/id_ed25519"

    local pub
    pub="$(as_root ssh-keygen -y -f "$keydir/id_ed25519")" \
        || { warn "could not read the local Host SSH key."; return 0; }
    authorize_key "$user" "$pub" || { warn "could not authorize the panel's SSH key for $user."; return 0; }
    join_docker_group "$user" || warn "could not add $user to the docker group."

    # Containers reach sshd through the docker bridge; ufw drops that unless allowed (loopback always passes).
    local ssh_port
    ssh_port="$(printf '%s\n' "$sshd_conf" | awk '$1 == "port" { print $2; exit }')"; ssh_port="${ssh_port:-22}"
    if [ "$mode" != binary ] && command -v ufw >/dev/null 2>&1 && as_root ufw status | grep '^Status: active' >/dev/null; then
        as_root ufw allow from 172.16.0.0/12 to any port "$ssh_port" proto tcp comment openoxide-local || true
    fi

    # Values the operator set win; blank ones (copied from .env.example) are filled in.
    set_env() { [ -n "$(env_get "$envfile" "$1")" ] || env_set "$envfile" "$1" "$2"; }
    # A host.docker.internal left by an earlier Compose-style setup does not resolve inside Swarm.
    [ "$mode" != swarm ] || [ "$(env_get "$envfile" OPENOXIDE_CURRENT_HOST)" != host.docker.internal ] \
        || env_set "$envfile" OPENOXIDE_CURRENT_HOST "$address"
    set_env OPENOXIDE_CURRENT_HOST "$address"
    set_env OPENOXIDE_CURRENT_HOST_PORT "$ssh_port"
    set_env OPENOXIDE_CURRENT_HOST_USER "$user"
    set_env OPENOXIDE_CURRENT_HOST_OWNER_ID 1
    set_env OPENOXIDE_CURRENT_HOST_KEY "$key_path"
    [ "$mode" = binary ] || set_env OPENOXIDE_LOCAL_SSH_DIR "$keydir"
    # sshd may have moved to another port, or stopped accepting the saved user, since the last run.
    if [ "$(env_get "$envfile" OPENOXIDE_CURRENT_HOST)" = "$address" ]; then
        env_set "$envfile" OPENOXIDE_CURRENT_HOST_PORT "$ssh_port"
        env_set "$envfile" OPENOXIDE_CURRENT_HOST_USER "$user"
    fi
    echo "Local Host SSH ready (key login as $user on port $ssh_port)."
    local_ssh_detail="key login as $user on port $ssh_port"
}

local_host_configured() {
    [ "${OPENOXIDE_LOCAL_HOST:-1}" != 0 ] && [ -n "$(env_get "$envfile" OPENOXIDE_CURRENT_HOST)" ]
}

# Runs the installed binary the way the service does: from its directory, with .env loaded.
run_panel() {
    # shellcheck disable=SC2016  # $1 and $@ expand in the inner shell
    as_root bash -c 'cd "$1" && shift && set -a && . ./.env && set +a && exec ./openoxide-laravel "$@"' _ "$@"
}

verify_local_host() {
    local_host_configured || return 0
    local address port user from="the panel" check=(true) ssh key
    address="$(env_get "$envfile" OPENOXIDE_CURRENT_HOST)"
    port="$(env_get "$envfile" OPENOXIDE_CURRENT_HOST_PORT)"
    user="$(env_get "$envfile" OPENOXIDE_CURRENT_HOST_USER)"; user="${user:-root}"
    [ "$user" = root ] || check=(sudo -n true)
    if [ "$mode" = binary ]; then
        ssh=(as_root ssh)
        key="$(env_get "$envfile" OPENOXIDE_CURRENT_HOST_KEY)"
    else
        ssh=("${docker_cmd[@]}" compose -f compose.yml exec -T panel ssh)
        key=/run/openoxide/local-ssh/id_ed25519
        from="the panel container"
    fi
    if "${ssh[@]}" -i "$key" -o IdentitiesOnly=yes \
        -o BatchMode=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5 -o LogLevel=ERROR \
        -p "${port:-22}" "$user@$address" "${check[@]}" </dev/null; then
        echo "Local Host reachable from $from as $user."
    elif [ "$user" = root ]; then
        warn "$from could not SSH to the host (port ${port:-22}); check sshd and the firewall."
    else
        warn "$from could not SSH to the host and run sudo as $user (port ${port:-22})."
        warn "the panel needs passwordless sudo: echo '$user ALL=(ALL) NOPASSWD:ALL' | sudo tee /etc/sudoers.d/openoxide"
    fi
}

# Sets the local Host up (Docker, agent, Traefik) and waits for it, so it is already online when the first account
# registers. On re-runs this retries a local host agent that never connected. Takes the command that runs `host:local`.
setup_local_agent() {
    local_agent_detail=skipped
    local_host_configured || return 0
    local_agent_detail=ready
    "$@" host:local </dev/null || {
        local_agent_detail="not completed"
        warn "the local Host setup did not complete; after registering, open Servers and run Setup Server."
    }
}

# Installs `openoxide-panel` from the release, given a command that prints it, and keeps `openoxide` pointing at the
# same script for old habits unless something else (the remote CLI) owns that name. Optional: never fails an install.
install_cli() {
    cli_hint=""
    local target script as=()
    script="$(mktemp)" || return 0
    if ! "$@" > "$script" 2>/dev/null || [ ! -s "$script" ]; then
        note "This release has no panel command; panel commands still run inside the panel."
        rm -f "$script"
        return 0
    fi
    [ "$(id -u)" -eq 0 ] || as=(sudo -n)
    for target in /usr/local/bin/openoxide-panel /usr/local/bin/openoxide; do
        if [ -e "$target" ] && ! grep -q '^# OpenOxide command line' < <(head -n2 "$target"); then
            warn "$target already exists and is not the panel command; left it alone."
        elif ${as[@]+"${as[@]}"} install -m 0755 "$script" "$target"; then
            [ -n "$cli_hint" ] || cli_hint=$'\n    password: '"${target##*/} reset-password"
        else
            warn "could not write $target; run the installer as root to add the panel command."
        fi
    done
    rm -f "$script"
}

install_docker() {
    step_total=8
    step "Resolving OpenOxide version"
    resolve_version
    step_done "$version_detail"
    step "Checking system requirements"
    detect_address
    step_done "$(system_summary)"
    prime_sudo_for_docker

    docker_cmd=(docker)
    docker_step
    local d=("${docker_cmd[@]}")

    step "Writing configuration"

    local dir
    if [ -n "$src_dir" ]; then
        dir="$src_dir"
    else
        need curl "install curl"
        # A second install directory would replace the running one's settings (same Compose project).
        dir="${OPENOXIDE_DIR:-$(installed_dir "${d[@]}")}"
        dir="${dir:-$HOME/openoxide}"
        mkdir -p "$dir" 2>/dev/null && [ -w "$dir" ] \
            || die "cannot write to $dir (OpenOxide was installed there by another user; re-run as that user or with sudo)"
        # A source checkout's compose.yml is the operator's; never overwrite it.
        if [ ! -f "$dir/Dockerfile" ]; then
            echo "Downloading compose.yml"
            curl -fsSL "$raw/compose.yml" -o "$dir/compose.yml.new"
            mv "$dir/compose.yml.new" "$dir/compose.yml"
        fi
    fi
    cd "$dir"
    dir="$PWD"
    [ ! -f .env ] || [ -w .env ] || die "cannot write to $dir/.env; re-run as its owner or with sudo"

    # The dashboard updater pins the image it installed; re-running the installer means "upgrade".
    [ -n "${OPENOXIDE_IMAGE:-}" ] || [ -z "${OPENOXIDE_VERSION:-}" ] || OPENOXIDE_IMAGE="dubeyanand/openoxide:${OPENOXIDE_VERSION}"
    case "$(env_get .env OPENOXIDE_IMAGE)" in
        openoxide-managed:*) env_set .env OPENOXIDE_IMAGE ;;
    esac

    # The dashboard updater pins the image it installed; re-running the installer means "upgrade".
    [ ! -f .env ] || [ -n "${OPENOXIDE_IMAGE:-}" ] || sed -i '/^OPENOXIDE_IMAGE=openoxide-managed:/d' .env

    local port="${PORT:-$(env_get .env PORT)}"
    port="${port:-8000}"
    local tunnel="${TUNNEL_PORT:-$(env_get .env TUNNEL_PORT)}"
    tunnel="${tunnel:-7443}"
    valid_port PORT "$port"
    valid_port TUNNEL_PORT "$tunnel"
    [ "$port" != "$tunnel" ] || die "PORT and TUNNEL_PORT are both $port"
    # Checked before anything is saved; a port our own panel already publishes is fine.
    local p
    for p in "$port" "$tunnel"; do
        local in_use=port_in_use
        [ "$p" != "$tunnel" ] || in_use=udp_port_in_use
        if "$in_use" "$p" && [ -z "$("${d[@]}" ps -q --filter label=com.docker.compose.project=openoxide --filter "publish=$p")" ]; then
            die "port $p is already in use; free it or set PORT=... (web) / TUNNEL_PORT=... (host tunnel)"
        fi
    done
    # The local Host's server setup runs Traefik (80, 443) here.
    if [ "${OPENOXIDE_LOCAL_HOST:-1}" != 0 ]; then
        for p in "$port" "$tunnel"; do
            case "$p" in 80|443) warn "port $p is needed by the local Host (Traefik); choose another one." ;; esac
        done
        if [ -z "$("${d[@]}" ps -q --filter name=openoxide-traefik)" ]; then
            for p in 80 443; do
                ! port_in_use "$p" \
                    || warn "port $p is taken (nginx, apache, another proxy?); Traefik cannot start until it is free."
            done
        fi
    fi

    if [ ! -f .env ]; then
        # APP_KEY stays empty on purpose: the container generates one and keeps it on its volume.
        (umask 077; cat > .env <<ENV
PORT=${port}
APP_URL=$(url_of "$host" "$port")
REVERB_HOST=${host}
REVERB_APP_KEY=$(random 8)
REVERB_APP_SECRET=$(random 16)
ENV
        )
        echo "Created $dir/.env (APP_URL=$(url_of "$host" "$port"))."
    else
        apply_address .env "$port"
    fi
    [ -z "${TUNNEL_PORT:-}" ] || env_set .env TUNNEL_PORT "$TUNNEL_PORT"
    if [ -n "${OPENOXIDE_IMAGE:-}" ]; then
        env_set .env OPENOXIDE_IMAGE "$OPENOXIDE_IMAGE"
        export OPENOXIDE_IMAGE
    fi
    # The panel needs the real public IPv4 for sslip.io domains even when APP_URL is a custom domain.
    if is_public_ipv4 "$host" && { [ -n "${OPENOXIDE_HOST:-}" ] || [ -z "$(env_get .env OPENOXIDE_PUBLIC_IP)" ]; }; then
        env_set .env OPENOXIDE_PUBLIC_IP "$host"
        echo "Recorded OPENOXIDE_PUBLIC_IP=$host in $dir/.env."
    fi
    step_done "$dir/.env"

    step "Setting up local Host SSH"
    # Optional extra: a failure here must never stop the panel from starting.
    provision_local_host "$dir/local-ssh" || warn "local Host SSH setup did not complete; add this machine manually under Servers."
    step_done "$local_ssh_detail"

    step "Pulling the OpenOxide image"
    local image
    image="${OPENOXIDE_IMAGE:-$(env_get .env OPENOXIDE_IMAGE)}"
    image="${image:-dubeyanand/openoxide:latest}"
    if ! "${d[@]}" compose -f compose.yml pull panel; then
        # A locally available image (OPENOXIDE_IMAGE, or loaded earlier) is enough.
        "${d[@]}" image inspect "$image" >/dev/null 2>&1 \
            || die "could not pull $image: it may not be published or public yet (try --binary, or set OPENOXIDE_IMAGE)"
    fi
    local arch
    arch="$("${d[@]}" image inspect --format '{{.Architecture}}' "$image" 2>/dev/null || true)"
    case "$(uname -m):$arch" in
        aarch64:amd64|arm64:amd64) warn "$image is built for x86_64 only and may not start on this ARM machine (set OPENOXIDE_IMAGE to an arm64 build)." ;;
    esac
    image_version "${d[@]}" image inspect "$image"
    step_done "$image"

    step "Starting OpenOxide"
    if ! "${d[@]}" compose -f compose.yml up -d --no-build --wait; then
        "${d[@]}" compose -f compose.yml logs --tail 40 panel >&2 || true
        die "the panel did not start or become healthy (see the log), then re-run this installer"
    fi
    verify_local_host
    install_cli "${d[@]}" run --rm --entrypoint cat "$image" /usr/local/share/openoxide/openoxide
    step_done ready

    step "Setting up the local Host"
    setup_local_agent "${d[@]}" compose -f compose.yml exec -T panel openoxide-entrypoint
    step_done "$local_agent_detail"

    local url
    url="$(env_get .env APP_URL)"
    installed_banner OpenOxide
    access_summary "${url:-http://localhost:${port}}" "$port" "$tunnel"
    cat <<MSG

    Open it and register the first account.

    logs:    docker compose -f $dir/compose.yml logs -f
    stop:    docker compose -f $dir/compose.yml stop
    remove:  docker compose -f $dir/compose.yml down        (add -v to delete all data)
    update:  re-run this installer${cli_hint}
MSG
    summary_footer
}

# Creates the Docker secret `$1` from stdin unless it exists; an existing secret is never replaced.
ensure_secret() {
    local name="$1"
    "${docker_cmd[@]}" secret inspect "$name" >/dev/null 2>&1 \
        || "${docker_cmd[@]}" secret create "$name" - >/dev/null
}

# Creates the overlay network `$1` (extra docker flags after it), or checks that an existing one is a Swarm overlay.
ensure_overlay() {
    local name="$1" found
    shift
    if found="$("${docker_cmd[@]}" network inspect --format '{{.Driver}}/{{.Scope}}' "$name" 2>/dev/null)"; then
        [ "$found" = overlay/swarm ] || die "network $name already exists as $found, not a Swarm overlay; remove or rename it"
    else
        "${docker_cmd[@]}" network create --driver overlay "$@" "$name" >/dev/null
    fi
}

install_swarm() {
    step_total=10
    step "Resolving OpenOxide version"
    resolve_version
    step_done "$version_detail"
    step "Checking system requirements"
    detect_address
    need curl "install curl"
    step_done "$(system_summary)"
    prime_sudo_for_docker

    docker_cmd=(docker)
    docker_step
    local d=("${docker_cmd[@]}")

    step "Initializing Docker Swarm"

    local compose_panel
    compose_panel="$("${d[@]}" ps -aq --filter label=com.docker.compose.project=openoxide --filter label=com.docker.compose.service=panel | head -n1)"
    if [ -n "$compose_panel" ] && [ "$migrate_compose" != 1 ]; then
        die "a Compose-based OpenOxide is installed on this machine; re-run with --migrate-from-compose to move it to Swarm, or remove it first"
    fi

    local dir="${OPENOXIDE_DIR:-$HOME/openoxide}"
    mkdir -p "$dir/local-ssh" 2>/dev/null && [ -w "$dir" ] || die "cannot write to $dir"
    cd "$dir"
    dir="$PWD"
    [ ! -f .env ] || [ -w .env ] || die "cannot write to $dir/.env; re-run as its owner or with sudo"

    local port="${PORT:-$(env_get .env PORT)}" tunnel="${TUNNEL_PORT:-$(env_get .env TUNNEL_PORT)}"
    port="${port:-8000}"; tunnel="${tunnel:-7443}"
    valid_port PORT "$port"
    valid_port TUNNEL_PORT "$tunnel"
    [ "$port" != "$tunnel" ] || die "PORT and TUNNEL_PORT are both $port"

    if [ "$("${d[@]}" info --format '{{.Swarm.LocalNodeState}}')" != active ]; then
        echo "Initializing Docker Swarm"
        local advertise=()
        is_ip "$host" && advertise=(--advertise-addr "$host")
        "${d[@]}" swarm init ${advertise[@]+"${advertise[@]}"} >/dev/null
    fi
    [ "$("${d[@]}" info --format '{{.Swarm.ControlAvailable}}')" = true ] \
        || die "this node is a Swarm worker; run the installer on a manager"

    echo "Creating the overlay networks (the legacy openoxide bridge is left alone)"
    ensure_overlay openoxide-swarm --attachable
    ensure_overlay openoxide-internal --opt encrypted
    step_done "manager, overlay networks ready"

    step "Pulling the OpenOxide image"

    local image="${OPENOXIDE_IMAGE:-dubeyanand/openoxide:${OPENOXIDE_VERSION:-latest}}"
    "${d[@]}" pull "$image" >/dev/null || "${d[@]}" image inspect "$image" >/dev/null 2>&1 \
        || die "could not pull $image"
    image_version "${d[@]}" image inspect "$image"
    step_done "$image"

    step "Writing secrets and config"
    echo "Creating the Docker secrets"
    ensure_secret openoxide_reverb_secret < <(random 16)
    if ! "${d[@]}" secret inspect openoxide_app_key >/dev/null 2>&1; then
        "${d[@]}" run --rm "$image" key:generate --show | tr -d '\n' | "${d[@]}" secret create openoxide_app_key - >/dev/null
    fi

    if [ ! -f .env ]; then
        (umask 077; cat > .env <<ENV
PORT=${port}
TUNNEL_PORT=${tunnel}
APP_URL=$(url_of "$host" "$port")
REVERB_HOST=${host}
REVERB_APP_KEY=$(random 8)
ENV
        )
    else
        apply_address .env "$port"
    fi
    is_public_ipv4 "$host" && [ -z "$(env_get .env OPENOXIDE_PUBLIC_IP)" ] && env_set .env OPENOXIDE_PUBLIC_IP "$host"
    step_done "$dir/.env"

    step "Setting up local Host SSH"
    provision_local_host "$dir/local-ssh" || warn "local Host SSH setup did not complete; add this machine manually under Servers."
    step_done "$local_ssh_detail"

    step "Deploying the stack"

    if [ -n "$compose_panel" ]; then
        note "Copying the Compose install's SQLite storage into the Swarm volume."
        local source_volume
        source_volume="$("${d[@]}" inspect --format '{{range .Mounts}}{{if eq .Destination "/app/storage"}}{{.Name}}{{end}}{{end}}' "$compose_panel")"
        [ -n "$source_volume" ] || die "the Compose panel has no storage volume"
        "${d[@]}" stop "$compose_panel" >/dev/null
        "${d[@]}" volume create openoxide-storage >/dev/null
        "${d[@]}" run --rm -v "$source_volume":/from:ro -v openoxide-storage:/to "$image" sh -c 'cp -a /from/. /to/'
    fi

    local flags=(--image "$image")
    [ -z "${OPENOXIDE_DOMAIN:-}" ] || flags+=(--domain "$OPENOXIDE_DOMAIN" --https)
    "${d[@]}" run --rm "$image" swarm:stack "${flags[@]}" > swarm-stack.yml.new
    mv swarm-stack.yml.new swarm-stack.yml

    echo "Deploying the openoxide-panel stack"
    # `sudo docker` resets the environment, so hand the .env values over as env arguments instead of sourcing them.
    local env_args=() line key value
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in [A-Za-z_]*=*) ;; *) continue ;; esac
        key="${line%%=*}"; value="${line#*=}"
        case "$key" in *[!A-Za-z0-9_]*) continue ;; esac
        case "$value" in
            \"*\") value="${value#\"}"; value="${value%\"}" ;;
            \'*\') value="${value#\'}"; value="${value%\'}" ;;
        esac
        env_args+=("$key=$value")
    done < .env
    local deploy=("${d[@]}")
    if [ "${d[0]}" = sudo ]; then deploy=(sudo env "${env_args[@]}" "${d[@]:1}"); else deploy=(env "${env_args[@]}" "${d[@]}"); fi
    "${deploy[@]}" stack deploy -c swarm-stack.yml --with-registry-auth openoxide-panel
    step_done openoxide-panel

    step "Starting OpenOxide"
    wait_http "$(url_of 127.0.0.1 "$port")/up" \
        || { "${d[@]}" service logs --tail 40 openoxide-panel_panel >&2 || true; die "the panel did not become healthy (see the log)"; }
    install_cli "${d[@]}" run --rm --entrypoint cat "$image" /usr/local/share/openoxide/openoxide

    step_done ready

    step "Setting up the local Host"
    # The stack runs on this manager, so its task container is local; `host:local` moves the saved Host to the configured address.
    local panel_task
    panel_task="$("${d[@]}" ps -q --filter name=openoxide-panel_panel | head -n1)"
    local_agent_detail=skipped
    [ -z "$panel_task" ] || setup_local_agent "${d[@]}" exec "$panel_task" openoxide-entrypoint
    step_done "$local_agent_detail"

    installed_banner OpenOxide
    access_summary "$(env_get .env APP_URL)" "$port" "$tunnel"
    cat <<MSG

    Open it and register the first account, then add this machine under Servers.

    status:  docker stack ps openoxide-panel
    logs:    docker service logs -f openoxide-panel_panel
    remove:  docker stack rm openoxide-panel        (volumes and secrets are kept)
    update:  Settings > Updates, or re-run this installer${cli_hint}
MSG
    summary_footer
}

install_binary() {
    step_total=8
    step "Resolving OpenOxide version"
    resolve_version
    step_done "$version_detail"
    step "Checking system requirements"
    detect_address
    [ "$(uname -s)" = Linux ] || die "binary mode supports Linux only; use --docker"
    command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ] || die "binary mode needs systemd; use --docker"
    need curl "install curl"; need tar "install tar"; need sha256sum "install coreutils"
    case "$(uname -m)" in
        x86_64|amd64) arch=x86_64 ;;
        aarch64|arm64) arch=aarch64 ;;
        *) die "unsupported architecture: $(uname -m)" ;;
    esac

    local sudo=""
    if [ "$(id -u)" -ne 0 ]; then
        need sudo "run as root or install sudo"
        sudo="sudo"
    fi

    local dir="${OPENOXIDE_DIR:-/opt/openoxide}" name="openoxide-linux-${arch}" requested="${OPENOXIDE_VERSION:-}"
    case "$dir" in /*) ;; *) die "OPENOXIDE_DIR must be an absolute path" ;; esac
    [ -z "${PORT:-}" ] || valid_port PORT "$PORT"
    local base
    if [ -n "$requested" ]; then base="https://github.com/${repo}/releases/download/${requested}"
    else base="https://github.com/${repo}/releases/latest/download"; fi

    step_done "$(system_summary)"
    prime_sudo

    step "Downloading the release"
    local tmp; tmp="$(mktemp -d)"
    tmp_dir="$tmp"
    echo "Downloading ${name} (${requested:-latest})..."
    curl -fsSL "$base/${name}.tar.gz" -o "$tmp/${name}.tar.gz" || die "download failed (no such release for ${requested:-latest}?); try --docker"
    echo "Verifying checksum"; curl -fsSL "$base/${name}.tar.gz.sha256" -o "$tmp/${name}.tar.gz.sha256" || die "checksum download failed"
    (cd "$tmp" && sha256sum -c "${name}.tar.gz.sha256") || die "sha256 verification failed"
    tar -C "$tmp" -xzf "$tmp/${name}.tar.gz"
    local pkg="$tmp/$name"
    [ -x "$pkg/openoxide-laravel" ] || die "release tarball has no openoxide-laravel binary"
    [ ! -s "$pkg/VERSION" ] || version="$(head -n1 "$pkg/VERSION")"
    step_done "sha256 verified"

    step "Installing files"

    # .env is root's: read and edit a private copy, then write it back.
    envfile="$tmp/env"
    ssh_client=127.0.0.1
    : > "$envfile"
    ! $sudo test -f "$dir/.env" || $sudo cat "$dir/.env" > "$envfile"

    local port="${PORT:-$(env_get "$envfile" PORT)}"
    port="${port:-8000}"
    local listen
    listen="$(env_get "$envfile" OPENOXIDE_IROH_BIND)"
    # Installs from the gRPC tunnel keep their port, now over UDP.
    [ -n "$listen" ] || listen="$(env_get "$envfile" OPENOXIDE_TUNNEL_LISTEN)"
    local existing=1
    $sudo test -f "$dir/.env" || { existing=0; listen=0.0.0.0:7443; }

    $sudo systemctl stop openoxide 2>/dev/null || true
    # With our service stopped, any listener left belongs to something else.
    local p
    if port_in_use "$port" || { [ -n "$listen" ] && udp_port_in_use "${listen##*:}"; }; then
        $sudo systemctl start openoxide 2>/dev/null || true
        die "port $port or UDP ${listen##*:} is already in use (a Docker install, or another service); free it or set PORT=..."
    fi
    $sudo mkdir -p "$dir"
    # Replace code and assets; keep .env and storage/ (database, certificate authority, keys).
    for item in openoxide-laravel public resources database VERSION .env.example; do
        $sudo rm -rf "${dir:?}/$item"
        $sudo cp -r "$pkg/$item" "$dir/$item"
    done
    $sudo mkdir -p "$dir/storage/logs"
    $sudo rm -rf "$dir/storage/app/agent"
    $sudo mkdir -p "$dir/storage/app"
    $sudo cp -r "$pkg/storage/app/agent" "$dir/storage/app/agent"
    step_done "$dir"

    step "Writing configuration"

    if [ "$existing" = 0 ]; then
        local key
        key="$("$pkg/openoxide-laravel" key:generate --show)"
        $sudo install -m 600 /dev/null "$dir/.env"
        $sudo tee "$dir/.env" >/dev/null <<ENV
APP_NAME=OpenOxide
APP_ENV=production
APP_DEBUG=false
APP_KEY=${key}
APP_URL=$(url_of "$host" "$port")
PORT=${port}
SERVER_HOST=0.0.0.0
SERVER_PORT=${port}
DB_CONNECTION=sqlite
DATABASE_URL=sqlite://${dir}/storage/database.sqlite
SESSION_DRIVER=database
CACHE_STORE=database
QUEUE_CONNECTION=database
BROADCAST_CONNECTION=reverb
REVERB_APP_ID=openoxide
REVERB_APP_KEY=$(random 8)
REVERB_APP_SECRET=$(random 16)
REVERB_HOST=${host}
REVERB_PORT=8080
REVERB_SCHEME=http
REVERB_SERVER_HOST=127.0.0.1
REVERB_SERVER_PORT=8080
REVERB_INTERNAL_URL=http://127.0.0.1:8080
OPENOXIDE_IROH_BIND=0.0.0.0:7443
ENV
        echo "Created $dir/.env (APP_URL=$(url_of "$host" "$port"))."
    fi
    $sudo cat "$dir/.env" > "$envfile"
    if [ "$existing" = 1 ]; then
        [ -z "$listen" ] || env_set "$envfile" OPENOXIDE_IROH_BIND "$listen"
        local legacy
        for legacy in LISTEN PORT PUBLIC WS; do env_set "$envfile" "OPENOXIDE_TUNNEL_$legacy"; done
    fi
    if [ "$existing" = 1 ] && [ -n "${PORT:-}${OPENOXIDE_HOST:-}" ]; then
        apply_address "$envfile" "$port"
        env_set "$envfile" SERVER_PORT "$port"
    fi
    if is_public_ipv4 "$host" && { [ -n "${OPENOXIDE_HOST:-}" ] || [ -z "$(env_get "$envfile" OPENOXIDE_PUBLIC_IP)" ]; }; then
        env_set "$envfile" OPENOXIDE_PUBLIC_IP "$host"
        echo "Recorded OPENOXIDE_PUBLIC_IP=$host in $dir/.env."
    fi
    step_done "$dir/.env"

    step "Setting up local Host SSH"
    provision_local_host "$dir/storage/app/local-ssh" || warn "local Host SSH setup did not complete; add this machine manually under Servers."
    $sudo tee "$dir/.env" < "$envfile" >/dev/null
    $sudo touch "$dir/storage/database.sqlite"
    step_done "$local_ssh_detail"

    step "Starting OpenOxide"

    $sudo tee /etc/systemd/system/openoxide.service >/dev/null <<UNIT
[Unit]
Description=OpenOxide panel
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
WorkingDirectory=${dir}
EnvironmentFile=${dir}/.env
Environment=TOKIO_WORKER_THREADS=2 DB_MAX_CONNECTIONS=4
ExecStartPre=${dir}/openoxide-laravel migrate --force
ExecStart=${dir}/openoxide-laravel serve:all
Restart=on-failure
RestartSec=3
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
UNIT
    echo "Running migrations..."
    run_panel "$dir" migrate --force || die "migrate failed"
    $sudo systemctl daemon-reload
    $sudo systemctl enable --now openoxide 3>&- 4>&-

    local url
    url="$(env_get "$envfile" APP_URL)"
    echo "Waiting for the panel..."
    wait_http "http://127.0.0.1:${port}/up" || die "the panel did not become healthy; see: journalctl -u openoxide -n 50"
    verify_local_host
    install_cli cat "$pkg/openoxide"
    step_done ready

    step "Setting up the local Host"
    setup_local_agent run_panel "$dir"
    step_done "$local_agent_detail"

    installed_banner OpenOxide
    access_summary "${url:-$(url_of "$host" "$port")}" "$port" "${listen##*:}"
    cat <<MSG

    Open it and register the first account.

    status:  systemctl status openoxide
    logs:    journalctl -u openoxide -f
    stop:    sudo systemctl stop openoxide
    update:  re-run this installer (keeps $dir/.env and $dir/storage)${cli_hint}
MSG
    summary_footer
}

case "$mode" in
    docker) install_docker ;;
    swarm) install_swarm ;;
    binary) install_binary ;;
esac
