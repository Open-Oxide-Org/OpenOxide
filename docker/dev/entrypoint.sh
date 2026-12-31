#!/bin/sh
set -eu

if [ "$(id -u)" = 0 ]; then
    source_uid=$(stat -c %u /app)
    source_gid=$(stat -c %g /app)
    if [ "$source_uid" = 0 ]; then
        source_uid=$(id -u openoxide)
        source_gid=$(id -g openoxide)
    fi

    if [ "$(id -g openoxide)" != "$source_gid" ]; then
        groupmod --non-unique --gid "$source_gid" openoxide
    fi
    if [ "$(id -u openoxide)" != "$source_uid" ]; then
        usermod --non-unique --uid "$source_uid" --gid "$source_gid" openoxide
    fi

    # Existing Docker volumes may still be owned by the previous container UID.
    for directory in storage target node_modules public /usr/local/cargo; do
        if [ "$(stat -c %u:%g "$directory")" != "$source_uid:$source_gid" ]; then
            chown -R "$source_uid:$source_gid" "$directory"
        fi
    done
    export HOME=/home/openoxide
    exec setpriv --reuid=openoxide --regid=openoxide --init-groups "$0" "$@"
fi

dependency_stamp=node_modules/.openoxide-package-lock
dependency_checksum=$(sha256sum package.json package-lock.json)
if [ ! -x node_modules/.bin/concurrently ] ||
    [ "$(cat "$dependency_stamp" 2>/dev/null || true)" != "$dependency_checksum" ]; then
    npm ci
    printf '%s\n' "$dependency_checksum" > "$dependency_stamp"
fi

umask 077
key_file=storage/dev-app-key
if [ ! -s "$key_file" ]; then
    cargo run --locked --features devtools -- key:generate --show > "$key_file.tmp"
    mv "$key_file.tmp" "$key_file"
fi
APP_KEY=$(cat "$key_file")
export APP_KEY
umask 022

touch storage/database.sqlite
cargo run --locked --features devtools -- migrate --force

# `serve:all` is what production runs: the panel holds the host links in the same process as the queue
# workers, so jobs reach hosts over them. It starts Reverb itself; only Vite runs beside it.
exec node_modules/.bin/concurrently --kill-others --names app,vite \
    "npm run dev:app" \
    "npm run dev:vite -- --config docker/dev/vite.config.ts"
