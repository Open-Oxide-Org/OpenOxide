#!/usr/bin/env bash
# OpenOxide uninstaller. Removes the panel and/or the host agent from this machine; your apps keep running.
# `a && b || c` is used on purpose throughout.
# shellcheck disable=SC2015
set -Eeuo pipefail

usage() {
    cat <<'TXT'
OpenOxide uninstaller

Usage: uninstall.sh [options]
       install.sh --uninstall [options]
       curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/uninstall.sh | bash -s -- --yes

Detects and removes whatever is installed here: the Swarm panel (openoxide-panel stack), the Docker Compose
panel (openoxide project), the systemd binary panel (openoxide.service) and the openoxide-host agent.

  --dry-run      Print every action without running it.
  --yes, -y      Do not ask for confirmation (required when stdin is not a terminal).
  --agent-only   Remove only the openoxide-host agent; leave the panel alone.
  --purge-data   Also delete the panel's database, keys, Docker secrets and settings. Cannot be undone.
                 Without it they stay on this machine and their locations are printed.
  -h, --help     Show this help.

Never touched: your apps, databases, their Docker volumes and files, openoxide-traefik, the Docker networks,
Swarm itself and Docker.

Environment: OPENOXIDE_DIR (the install directory, if you changed it), NO_COLOR=1.
TXT
}

dry_run=0 assume_yes=0 agent_only=0 purge=0
while [ $# -gt 0 ]; do
    case "$1" in
        --dry-run) dry_run=1 ;;
        -y|--yes) assume_yes=1 ;;
        --agent-only) agent_only=1 ;;
        --purge-data) purge=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown argument: $1 (see --help)" >&2; exit 2 ;;
    esac
    shift
done

c_ok="" c_fail="" c_warn="" c_dim="" c_bold="" c_off=""
if [ -t 1 ] && [ -z "${NO_COLOR+x}" ] && [ "${TERM:-}" != dumb ]; then
    c_ok=$'\033[32m' c_fail=$'\033[31m' c_warn=$'\033[33m' c_dim=$'\033[2m' c_bold=$'\033[1m' c_off=$'\033[0m'
fi

say() { printf '  %s\n' "$*"; }
done_() { [ "$dry_run" = 1 ] || printf '  %s✓%s %s\n' "$c_ok" "$c_off" "$*"; }
warn() { printf '  %swarning:%s %s\n' "$c_warn" "$c_off" "$*" >&2; }
die() { printf '%serror:%s %s\n' "$c_fail" "$c_off" "$*" >&2; exit 1; }

failed=0
fail() { warn "$*"; failed=1; }

[ "$assume_yes" = 1 ] || [ "$dry_run" = 1 ] || [ -t 0 ] \
    || die "stdin is not a terminal, so nothing can be confirmed; re-run with --yes (or preview with --dry-run)"

# Prefixes every file path, so tests can run against a throwaway tree.
root="${OPENOXIDE_UNINSTALL_ROOT:-}"

as_root() {
    if [ "$(id -u)" -eq 0 ]; then "$@"
    else command -v sudo >/dev/null 2>&1 || die "run as root or install sudo"; sudo "$@"; fi
}

# Prints a mutating command in a dry run, runs it otherwise.
run() {
    if [ "$dry_run" = 1 ]; then printf '  %swould run:%s %s\n' "$c_dim" "$c_off" "$*"; else "$@"; fi
}

# True when the path exists, including inside directories only root can enter.
has() {
    [ -e "$1" ] || [ -L "$1" ] \
        || { [ "$(id -u)" -ne 0 ] && command -v sudo >/dev/null 2>&1 && sudo -n test -e "$1" 2>/dev/null; }
}

# Contents of a root-only file, or nothing.
read_file() {
    if [ -r "$1" ]; then cat "$1"
    elif [ "$(id -u)" -ne 0 ] && command -v sudo >/dev/null 2>&1; then sudo -n cat "$1" 2>/dev/null || true
    fi
}

env_get() { read_file "$1" | sed -n "s/^$2=//p" | tail -n1; }

remove_files() {
    local path
    for path in "$@"; do
        has "$path" || continue
        run as_root rm -f "$path" && done_ "removed $path" || fail "could not remove $path"
    done
}

remove_trees() {
    local path
    for path in "$@"; do
        has "$path" || continue
        run as_root rm -rf "$path" && done_ "removed $path" || fail "could not remove $path"
    done
}

# Only ever removes a directory that is already empty.
remove_if_empty() {
    [ -d "$1" ] || return 0
    if [ "$dry_run" = 1 ]; then say "would remove $1 if empty"
    elif as_root rmdir "$1" 2>/dev/null; then done_ "removed $1"
    fi
}

# ---- detection ---------------------------------------------------------------------------------------------------
docker_cmd=() docker_broken=0
find_docker() {
    command -v docker >/dev/null 2>&1 || return 0
    if docker info >/dev/null 2>&1; then docker_cmd=(docker); return 0; fi
    if [ "$(id -u)" -ne 0 ] && command -v sudo >/dev/null 2>&1; then
        # Only a run a person is watching may stop for a sudo password.
        [ "$dry_run" = 1 ] || [ "$assume_yes" = 1 ] || sudo -v || true
        if sudo -n docker info >/dev/null 2>&1; then docker_cmd=(sudo docker); return 0; fi
    fi
    docker_broken=1
    warn "cannot reach the Docker daemon; a Swarm or Compose panel cannot be detected or removed"
}

compose_filter=(--filter label=com.docker.compose.project=openoxide --filter label=com.docker.compose.service=panel)

swarm_stack=0 swarm_worker=0 swarm_volume=0 swarm_secrets=()
detect_swarm() {
    [ "${#docker_cmd[@]}" -gt 0 ] || return 0
    local secret
    if "${docker_cmd[@]}" stack ls --format '{{.Name}}' 2>/dev/null | grep -x openoxide-panel >/dev/null; then
        swarm_stack=1
    elif [ -n "$("${docker_cmd[@]}" ps -q --filter label=com.docker.swarm.service.name=openoxide-panel_panel 2>/dev/null)" ] \
        && [ "$("${docker_cmd[@]}" info --format '{{.Swarm.ControlAvailable}}' 2>/dev/null)" != true ]; then
        swarm_worker=1
    fi
    ! "${docker_cmd[@]}" volume inspect openoxide-storage >/dev/null 2>&1 || swarm_volume=1
    for secret in openoxide_app_key openoxide_reverb_secret; do
        ! "${docker_cmd[@]}" secret inspect "$secret" >/dev/null 2>&1 || swarm_secrets+=("$secret")
    done
}

compose_containers="" compose_volumes="" compose_dir=""
detect_compose() {
    [ "${#docker_cmd[@]}" -gt 0 ] || return 0
    compose_containers="$("${docker_cmd[@]}" ps -aq "${compose_filter[@]}" 2>/dev/null || true)"
    compose_volumes="$("${docker_cmd[@]}" volume ls -q --filter label=com.docker.compose.project=openoxide \
        --filter label=com.docker.compose.volume=storage 2>/dev/null || true)"
    local first="${compose_containers%%$'\n'*}"
    [ -z "$first" ] || compose_dir="$("${docker_cmd[@]}" inspect --format \
        '{{index .Config.Labels "com.docker.compose.project.working_dir"}}' "$first" 2>/dev/null || true)"
}

# The settings directory of a Swarm or Compose install (.env, local-ssh and the generated files).
panel_dirs=()
add_panel_dir() {
    local dir="${1%/}" explicit="$2" known
    case "$dir" in /*) ;; *) return 0 ;; esac
    for known in ${panel_dirs[@]+"${panel_dirs[@]}"}; do [ "$known" != "$dir" ] || return 0; done
    # A source checkout at a guessed path holds a developer's .env, not an installer's.
    [ "$explicit" = 1 ] || [ ! -f "$dir/Dockerfile" ] || return 0
    has "$dir/swarm-stack.yml" || has "$dir/local-ssh" \
        || read_file "$dir/.env" | grep '^REVERB_APP_KEY=' >/dev/null || return 0
    panel_dirs+=("$dir")
}

detect_panel_dirs() {
    local home=""
    [ -z "${OPENOXIDE_DIR:-}" ] || add_panel_dir "$OPENOXIDE_DIR" 1
    [ -z "$compose_dir" ] || add_panel_dir "$compose_dir" 1
    add_panel_dir "$HOME/openoxide" 0
    [ -z "${SUDO_USER:-}" ] || home="$(getent passwd "$SUDO_USER" | cut -d: -f6 || true)"
    [ -z "$home" ] || add_panel_dir "$home/openoxide" 0
}

unit="$root/etc/systemd/system/openoxide.service"
binary_unit=0 binary_program=0 binary_data=0 binary_dir=""
detect_binary() {
    local dir=""
    if has "$unit"; then
        if read_file "$unit" | grep -E '^ExecStart=.*/openoxide-laravel( |$)' >/dev/null; then
            binary_unit=1
            dir="$(env_get "$unit" WorkingDirectory)"
        else
            warn "$unit does not start OpenOxide; leaving it alone"
        fi
    fi
    dir="${dir:-${OPENOXIDE_DIR:-/opt/openoxide}}"
    case "$dir" in /|"") return 0 ;; /*) ;; *) return 0 ;; esac
    binary_dir="$root${dir%/}"
    # public/, resources/ and database/ in a source checkout are not ours to delete.
    [ ! -f "$binary_dir/Cargo.toml" ] || return 0
    ! has "$binary_dir/openoxide-laravel" || binary_program=1
    if has "$binary_dir/storage/database.sqlite" || read_file "$binary_dir/.env" | grep '^APP_KEY=' >/dev/null; then
        binary_data=1
    fi
}

agent_unit="$root/etc/systemd/system/openoxide-host.service"
agent_files=(
    "$agent_unit" "$agent_unit.prev"
    "$root/usr/local/bin/openoxide-host" "$root/usr/local/bin/openoxide-host.prev" "$root/usr/local/bin/openoxide-host.new"
    "$root/etc/openoxide/agent.env"
    "$root/etc/openoxide/certs/agent.key" "$root/etc/openoxide/certs/agent.crt" "$root/etc/openoxide/certs/ca.crt"
    "$root/var/lib/openoxide/bin/openoxide-host"
)
# Named one by one: /var/lib/openoxide also holds Traefik's certificates and routes, which your domains need.
agent_data=(
    "$root/var/lib/openoxide/metrics.sqlite" "$root/var/lib/openoxide/metrics.sqlite-wal"
    "$root/var/lib/openoxide/metrics.sqlite-shm" "$root/var/lib/openoxide/update.confirmed"
)
agent=0 agent_leftovers=0
detect_agent() {
    local path
    for path in "${agent_files[@]}"; do ! has "$path" || agent=1; done
    for path in "${agent_data[@]}"; do ! has "$path" || agent_leftovers=1; done
}

detect_agent
if [ "$agent_only" = 0 ]; then
    find_docker
    detect_swarm
    detect_compose
    detect_panel_dirs
    detect_binary
fi

has_swarm=0 has_compose=0 has_binary=0 has_agent=0
[ "$swarm_stack" = 0 ] || has_swarm=1
[ -z "$compose_containers" ] || has_compose=1
[ "$binary_unit$binary_program" = 00 ] || has_binary=1
[ "$agent" = 0 ] || has_agent=1
if [ "$purge" = 1 ]; then
    [ "$swarm_volume${#swarm_secrets[@]}" = 00 ] || has_swarm=1
    [ -z "$compose_volumes" ] || has_compose=1
    [ "$binary_data" = 0 ] || has_binary=1
    [ "$agent_leftovers" = 0 ] || has_agent=1
fi
# A panel this run cannot remove keeps its settings, secrets and command.
panel_stays=0
[ "$docker_broken$swarm_worker" = 00 ] || panel_stays=1
[ "$swarm_worker" = 0 ] \
    || warn "the Swarm panel runs on this worker node; run the uninstaller on a manager to remove it"

wrappers=()
if [ "$agent_only$panel_stays" = 00 ]; then
    for wrapper in "$root/usr/local/bin/openoxide-panel" "$root/usr/local/bin/openoxide"; do
        # The header check leaves the remote `openoxide` CLI alone.
        if [ -f "$wrapper" ] && grep '^# OpenOxide command line' < <(head -n2 "$wrapper") >/dev/null; then
            wrappers+=("$wrapper")
        fi
    done
fi
has_wrapper=0
[ "${#wrappers[@]}" = 0 ] || has_wrapper=1
has_dirs=0
[ "$purge" = 0 ] || [ "$panel_stays" = 1 ] || [ "${#panel_dirs[@]}" = 0 ] || has_dirs=1

# ---- plan and confirmation ---------------------------------------------------------------------------------------
printf '\n  %sOpenOxide uninstaller%s%s\n\n' "$c_bold" "$c_off" "$([ "$dry_run" = 0 ] || printf ' (dry run, nothing changes)')"

kept_note() {
    printf '\n  %sLeft untouched:%s your apps, databases, Docker volumes and files, openoxide-traefik (your domains keep\n' "$c_bold" "$c_off"
    printf '  working), the Docker networks, Swarm and Docker itself.\n'
}

# Where panel data remains after a run without --purge-data.
data_locations() {
    local dir
    [ "$agent_only" = 0 ] || return 0
    [ "$swarm_volume" = 0 ] || say "database and storage: Docker volume openoxide-storage"
    [ "${#swarm_secrets[@]}" = 0 ] || say "Docker secrets: ${swarm_secrets[*]} (openoxide_app_key decrypts the database)"
    [ -z "$compose_volumes" ] || say "database and storage: Docker volume ${compose_volumes//$'\n'/ }"
    for dir in ${panel_dirs[@]+"${panel_dirs[@]}"}; do say "settings and local SSH key: $dir"; done
    [ "$binary_data" = 0 ] || say "database, keys and settings: $binary_dir/storage and $binary_dir/.env"
}

if [ "$has_swarm$has_compose$has_binary$has_agent$has_wrapper$has_dirs" = 000000 ]; then
    if [ "$agent_only" = 1 ]; then say "No openoxide-host agent found on this machine."
    else say "Nothing to uninstall on this machine."; fi
    if [ "$purge" = 0 ] && [ -n "$(data_locations)" ]; then
        printf '\n  %sData from an earlier install is still here%s (--purge-data deletes it):\n' "$c_bold" "$c_off"
        data_locations
    fi
    [ "$panel_stays" = 0 ] || exit 1
    exit 0
fi

say "Will remove:"
[ "$has_swarm" = 0 ] || say "  - Swarm panel (openoxide-panel stack)"
[ "$has_compose" = 0 ] || say "  - Docker Compose panel (openoxide project)"
[ "$has_binary" = 0 ] || say "  - systemd binary panel ($binary_dir)"
[ "$has_wrapper" = 0 ] || say "  - the panel command (${wrappers[*]})"
[ "$has_agent" = 0 ] || say "  - openoxide-host agent"
if [ "$purge" = 1 ] && [ "$agent_only" = 0 ]; then
    printf '\n  %s--purge-data also deletes, with no way back:%s\n' "$c_fail" "$c_off"
    data_locations
fi
kept_note
printf '\n'

if [ "$dry_run" = 0 ]; then
    if [ "$assume_yes" = 0 ]; then
        printf '  Continue? [y/N] '
        read -r answer || answer=""
        case "$answer" in [yY]|[yY][eE][sS]) ;; *) die "cancelled; nothing was changed" ;; esac
    fi
    # Ask for a sudo password before the first removal, not halfway through.
    [ "$(id -u)" -eq 0 ] || as_root true || die "root or sudo access is required"
fi

# ---- removal -----------------------------------------------------------------------------------------------------
# Accounts the installer may have trusted the panel's SSH key for.
ssh_accounts=(root)
collect_ssh_accounts() {
    local file user
    [ -z "${SUDO_USER:-}" ] || ssh_accounts+=("$SUDO_USER")
    ssh_accounts+=("$(id -un)")
    for file in ${panel_dirs[@]+"${panel_dirs[@]/%//.env}"} ${binary_dir:+"$binary_dir/.env"}; do
        user="$(env_get "$file" OPENOXIDE_CURRENT_HOST_USER)"
        [ -z "$user" ] || ssh_accounts+=("$user")
    done
}

revoke_local_keys() {
    local user home file seen=" " rest
    for user in "${ssh_accounts[@]}"; do
        case "$seen" in *" $user "*) continue ;; esac
        seen="$seen$user "
        home="$(getent passwd "$user" | cut -d: -f6 || true)"
        [ -n "$home" ] || continue
        file="$root$home/.ssh/authorized_keys"
        read_file "$file" | grep ' openoxide-local$' >/dev/null || continue
        if [ "$dry_run" = 1 ]; then say "would remove the openoxide-local key from $file"; continue; fi
        # Rewritten in place so the file keeps its owner, mode and SELinux label.
        rest="$(read_file "$file" | grep -v ' openoxide-local$' || true)"
        { [ -z "$rest" ] || printf '%s\n' "$rest"; } | as_root tee "$file" >/dev/null \
            && done_ "removed the panel's SSH key from $file" || fail "could not edit $file"
    done
}

remove_swarm() {
    [ "$swarm_stack" = 1 ] || [ "$purge" = 1 ] || return 0
    if [ "$swarm_stack" = 1 ]; then
        run "${docker_cmd[@]}" stack rm openoxide-panel && done_ "removed the openoxide-panel stack" \
            || { fail "could not remove the openoxide-panel stack"; panel_stays=1; return 0; }
    fi
    [ "$purge" = 1 ] || return 0
    if [ "$swarm_stack" = 1 ] && [ "$dry_run" = 0 ]; then
        # The volume and secrets stay in use until the task's container is gone.
        for _ in $(seq 1 60); do
            [ -n "$("${docker_cmd[@]}" ps -aq --filter label=com.docker.stack.namespace=openoxide-panel)" ] || break
            sleep 1
        done
    fi
    local secret
    [ "$swarm_volume" = 0 ] || { run "${docker_cmd[@]}" volume rm openoxide-storage \
        && done_ "removed the openoxide-storage volume" || fail "could not remove the openoxide-storage volume"; }
    for secret in ${swarm_secrets[@]+"${swarm_secrets[@]}"}; do
        run "${docker_cmd[@]}" secret rm "$secret" && done_ "removed secret $secret" || fail "could not remove secret $secret"
    done
}

remove_compose() {
    local id volume
    # Containers one by one, not `compose down`: that would also remove the network apps may be attached to.
    for id in $compose_containers; do
        run "${docker_cmd[@]}" rm -f "$id" && done_ "removed panel container $id" \
            || { fail "could not remove panel container $id"; panel_stays=1; }
    done
    [ "$purge" = 1 ] || return 0
    for volume in $compose_volumes; do
        run "${docker_cmd[@]}" volume rm "$volume" && done_ "removed volume $volume" || fail "could not remove volume $volume"
    done
}

remove_binary() {
    [ "$has_binary" = 1 ] || return 0
    if [ "$binary_unit" = 1 ]; then
        run as_root systemctl disable --now openoxide && done_ "stopped openoxide.service" \
            || { fail "could not stop openoxide.service; its files were left in place"; panel_stays=1; return 0; }
        remove_files "$unit"
        run as_root systemctl daemon-reload || fail "systemctl daemon-reload failed"
    fi
    # Only the release's own files: deployed apps and databases live next to them in the same directory.
    if [ "$binary_program" = 1 ]; then
        remove_trees "$binary_dir/openoxide-laravel" "$binary_dir/public" "$binary_dir/resources" \
            "$binary_dir/database" "$binary_dir/VERSION" "$binary_dir/.env.example" "$binary_dir/storage/app/agent"
    fi
    [ "$purge" = 0 ] || [ "$binary_data" = 0 ] || remove_trees "$binary_dir/storage" "$binary_dir/.env"
    remove_if_empty "$binary_dir"
}

remove_panel_dirs() {
    [ "$has_dirs" = 1 ] && [ "$panel_stays" = 0 ] || return 0
    local dir
    for dir in "${panel_dirs[@]}"; do
        remove_trees "$dir/local-ssh" "$dir/.env" "$dir/swarm-stack.yml" "$dir/swarm-stack.yml.new"
        # A checkout's compose.yml is source code.
        [ -f "$dir/Dockerfile" ] || remove_files "$dir/compose.yml"
        remove_if_empty "$dir"
    done
}

remove_agent() {
    [ "$has_agent" = 1 ] || return 0
    if has "$agent_unit"; then
        run as_root systemctl disable --now openoxide-host && done_ "stopped openoxide-host.service" \
            || { fail "could not stop openoxide-host.service; its files were left in place"; return 0; }
    fi
    local reload=0
    ! has "$agent_unit" || reload=1
    remove_files "${agent_files[@]}"
    [ "$reload" = 0 ] || run as_root systemctl daemon-reload || fail "systemctl daemon-reload failed"
    # The container older panels ran the agent in.
    if command -v docker >/dev/null 2>&1; then
        [ "${#docker_cmd[@]}" -gt 0 ] || find_docker
        if [ "${#docker_cmd[@]}" -gt 0 ] && "${docker_cmd[@]}" container inspect openoxide-agent >/dev/null 2>&1; then
            run "${docker_cmd[@]}" rm -f openoxide-agent || fail "could not remove the openoxide-agent container"
        fi
        # The helper container older panels ran host tools in.
        if [ "${#docker_cmd[@]}" -gt 0 ] && "${docker_cmd[@]}" container inspect openoxide-toolbox >/dev/null 2>&1; then
            run "${docker_cmd[@]}" rm -f openoxide-toolbox || fail "could not remove the openoxide-toolbox container"
        fi
    fi
    [ "$purge" = 0 ] || remove_files "${agent_data[@]}"
    remove_if_empty "$root/etc/openoxide/certs"
    remove_if_empty "$root/etc/openoxide"
    remove_if_empty "$root/var/lib/openoxide"
}

[ "$purge" = 0 ] || [ "$agent_only" = 1 ] || collect_ssh_accounts
if [ "$agent_only" = 0 ]; then
    remove_swarm
    remove_compose
    remove_binary
    [ "$purge" = 0 ] || [ "$panel_stays" = 1 ] || revoke_local_keys
    remove_panel_dirs
    [ "$has_wrapper" = 0 ] || [ "$panel_stays" = 1 ] || remove_files "${wrappers[@]}"
fi
remove_agent

# ---- summary -----------------------------------------------------------------------------------------------------
kept_note
if [ "$purge" = 0 ] && [ -n "$(data_locations)" ]; then
    printf '\n  %sPanel data was kept:%s\n' "$c_bold" "$c_off"
    data_locations
    say "Re-installing picks it up again; 'uninstall.sh --purge-data' deletes it."
    [ -z "$compose_dir" ] || [ ! -f "$compose_dir/Dockerfile" ] \
        || say "(installed from a checkout: purge it later with OPENOXIDE_DIR=$compose_dir)"
    [ "$swarm_volume" = 0 ] || say "On a multi-node Swarm the volume is on the node that ran the panel."
elif [ "$purge" = 1 ] && [ "$agent_only" = 0 ]; then
    printf '\n'
    say "If you added them for the panel, also remove /etc/sudoers.d/openoxide and the 'openoxide-local' ufw rule."
fi
printf '\n'
if [ "$failed" = 1 ] || [ "$panel_stays" = 1 ]; then die "some parts were not removed; see the warnings above"; fi
if [ "$dry_run" = 1 ]; then say "Dry run: nothing was changed."; else printf '  %s✓ OpenOxide was uninstalled%s\n' "$c_ok" "$c_off"; fi
printf '\n'
