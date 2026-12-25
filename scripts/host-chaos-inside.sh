#!/bin/sh
# Entry point inside the sandbox of host-chaos.sh. Refuses to run anywhere else.
[ "$OXIDE_CHAOS" = 1 ] && [ ! -e /run/docker.sock ] && [ "$(grep -c ':' /proc/net/dev)" = 1 ] ||
    { echo "not inside the chaos sandbox" >&2; exit 98; }
ip link set lo up 2>/dev/null
mode=$1
shift
case $mode in
chaos)
    # One process per scenario, so that a hang or a crash hides nothing after it.
    all=$(/tmp/tests/chaos --list --ignored 2>/dev/null | sed -n 's/: test$//p' | grep -v -e child_writer)
    for name in $all; do
        if [ $# -gt 0 ]; then
            wanted=0
            for filter in "$@"; do case $name in *"$filter"*) wanted=1 ;; esac; done
            [ $wanted = 1 ] || continue
        else
            case $name in soak::*) continue ;; esac
        fi
        limit=420
        case $name in soak::*) limit=$((CHAOS_SOAK_SECS + 180)) ;; esac
        taskset -c 2-7 timeout "$limit" /tmp/tests/chaos --exact "$name" --ignored --test-threads=1 --nocapture >/tmp/out/last 2>&1
        status=$?
        sed 's/^test [a-z0-9_:]* \.\.\. //' /tmp/out/last | grep -E '^\[|panicked|^\[[A-Z]|assertion|left:|right:' | grep -v ' vitals ' | cut -c1-400
        if [ $status = 0 ]; then echo "PASS $name"; else
            echo "FAIL($status) $name"
            grep -A6 'panicked at' /tmp/out/last | head -12 | cut -c1-600
        fi
        rm -rf /tmp/work /tmp/sock
    done
    ;;
suite)
    failed=0
    for test in /tmp/tests/*; do
        name=${test##*/}
        [ "$name" = chaos ] && continue
        [ $# -gt 0 ] && case " $* " in *" $name "*) ;; *) continue ;; esac
        echo "=== $name"
        (cd /tmp && timeout 600 taskset -c 0,1 "$test" 2>&1 | grep -E '^test result|FAILED|panicked|^    ') || true
    done
    ;;
esac
