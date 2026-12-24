#!/usr/bin/env bash
# Builds host_runner's tests and agent binary, then runs them inside a bwrap sandbox with no
# network, no real Docker socket and no view of the live daemon. Never run chaos tests any other way.
#   scripts/host-chaos.sh suite            the normal host_runner tests (arguments filter by binary name)
#   scripts/host-chaos.sh chaos [filter]   the ignored chaos scenarios
set -euo pipefail
cd "$(dirname "$0")/.."
mode=${1:-chaos}
shift || true

target=$HOME/.cache/openoxide-chaos/target
CARGO_TARGET_DIR=$target CC_x86_64_unknown_linux_musl=$PWD/scripts/musl-cc.sh \
    cargo build -q -p host_runner --features tls --profile agent --target x86_64-unknown-linux-musl
bin=$target/x86_64-unknown-linux-musl/agent/openoxide-host

work=$(mktemp -d /tmp/oxchaos.XXXXXX)
trap 'rm -rf "$work"' EXIT
mkdir "$work/data" "$work/bin" "$work/out" "$work/tests"
cargo test -q -p host_runner --no-run --message-format=json 2>/dev/null |
    jq -r 'select(.reason=="compiler-artifact" and .executable!=null and .profile.test) | "\(.target.name) \(.executable)"' |
    while read -r name exe; do cp "$exe" "$work/tests/$name"; done

# The fake `docker` CLI. The daemon clears the environment, so the mode comes from the arguments.
cat >"$work/bin/docker" <<'SH'
#!/bin/sh
case "$1 $2" in
  "ps "*) [ -e /tmp/work/ps.hang ] && exec sleep 600; cat /tmp/work/ps.json 2>/dev/null; exit 0 ;;
  "run flood") head -c "$(($3 * 1048576))" /dev/zero; head -c "$(($3 * 1048576))" /dev/zero >&2 ;;
  "run garbage") head -c 1048576 /dev/urandom ;;
  "run group-hold") sleep 60 & exit 0 ;;
  "run escape-hold") setsid sleep 60 & exit 0 ;;
  "run deaf") exec sleep 600 ;;
  "run mark") mkdir -p /tmp/work/pids; echo $$ >"/tmp/work/pids/$3"; exec sleep 600 ;;
  *) exit 0 ;;
esac
SH
chmod +x "$work/bin/docker"

live() { systemctl show openoxide-host -p MainPID -p NRestarts; docker ps -aq | sha256sum; }
before=$(live)

status=0
systemd-run --user --scope -q -p MemoryMax=6G -p MemorySwapMax=0 -p TasksMax=4000 \
    bwrap --unshare-user --unshare-pid --unshare-net --unshare-ipc --unshare-uts --die-with-parent \
    --ro-bind / / --dev /dev --proc /proc \
    --tmpfs /run --tmpfs /home --tmpfs /etc/openoxide --tmpfs /opt --tmpfs /var/lib --tmpfs /tmp --size 8388608 --tmpfs /tmp/small \
    --ro-bind "$work/bin" /usr/local/bin \
    --bind "$work/data" /var/lib/openoxide --bind "$work/out" /tmp/out \
    --ro-bind "$bin" /tmp/openoxide-host --ro-bind "$work/tests" /tmp/tests \
    --ro-bind "$PWD/scripts/host-chaos-inside.sh" /tmp/inside.sh \
    --clearenv --setenv PATH /usr/local/bin:/usr/bin:/bin --setenv HOME /tmp --setenv OXIDE_CHAOS 1 \
    --setenv CHAOS_SOAK_SECS "${CHAOS_SOAK_SECS:-120}" \
    --chdir /tmp \
    /tmp/inside.sh "$mode" "$@" || status=$?

[ -e "$work/out/report.jsonl" ] && cp "$work/out/report.jsonl" "${CHAOS_REPORT:-/tmp/oxchaos-report.jsonl}"
after=$(live)
if [ "$before" != "$after" ]; then
    printf 'LIVE IMPACT CHECK CHANGED\nbefore:\n%s\nafter:\n%s\n' "$before" "$after" >&2
    exit 99
fi
echo "live unit and container list unchanged"
exit "$status"
