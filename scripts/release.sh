#!/usr/bin/env bash
# Local release: builds, packages dist/openoxide-linux-<arch>.tar.gz (+ .sha256), publishes it to GitHub
# Releases with `gh`, and pushes dubeyanand/openoxide:<version> + :latest. No CI/CD involved.
# Pre-release tags (-alpha/-beta/-rc) are marked as GitHub pre-releases, never move Docker :latest, and
# are signed when the key is set so panels on the Beta channel can offer them.
# The panel is built for this machine's <arch>; the tarball carries openoxide-host for x86_64 and aarch64.
#
# Usage: scripts/release.sh <version-tag> [--no-docker] [--no-gh]     e.g. scripts/release.sh v0.1.0
#   --no-docker   skip the docker build + Docker Hub push
#   --no-gh       skip the GitHub Release upload (the tarball is still built in dist/)
# Dashboard updates need a signed manifest: set OPENOXIDE_RELEASE_SIGNING_KEY to the Ed25519 private key.
# OPENOXIDE_RELEASE_NOTES (file) becomes the changelog; OPENOXIDE_RELEASE_MIN_VERSION bounds upgrades.
# Needs: node/npm, rust with both <arch>-unknown-linux-musl targets, musl-gcc, zig (for the other
# architecture's openoxide-host), `gh auth login` (GitHub), `docker login` (Docker Hub).
set -euo pipefail

cd "$(dirname "$0")/.."
# Parallelism defaults to the core count minus two (min 4) so the desktop stays usable; override: OPENOXIDE_BUILD_JOBS=8.
# Throttling with nice is opt-in: OPENOXIDE_NICE=10.
cores="$(nproc 2>/dev/null || echo 4)"
default_jobs=$(( cores > 6 ? cores - 2 : 4 ))
export CARGO_BUILD_JOBS="${OPENOXIDE_BUILD_JOBS:-$default_jobs}"
# BuildKit cache mounts in the Dockerfile keep cargo registry/target warm across releases.
export DOCKER_BUILDKIT=1
niceness="${OPENOXIDE_NICE:-0}"
throttle() { if [ "$niceness" -gt 0 ]; then nice -n "$niceness" "$@"; else "$@"; fi; }
signing_key="${OPENOXIDE_RELEASE_SIGNING_KEY:-}"
repo="Open-Oxide-Org/openoxide"
image="dubeyanand/openoxide"

version=""
docker_push=1
gh_upload=1
while [ $# -gt 0 ]; do
    case "$1" in
        --no-docker) docker_push=0 ;;
        --no-gh) gh_upload=0 ;;
        -h|--help) sed -n '2,14p' "$0"; exit 0 ;;
        -*) echo "unknown option: $1" >&2; exit 2 ;;
        *) [ -z "$version" ] || { echo "only one version tag allowed" >&2; exit 2; }; version="$1" ;;
    esac
    shift
done
[[ "$version" =~ ^v[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.]+)?$ ]] || { echo "usage: $0 <version-tag, e.g. v0.1.0> [--no-docker] [--no-gh]" >&2; exit 2; }
prerelease=0
[[ "$version" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || prerelease=1

case "$(uname -m)" in
    x86_64|amd64) arch="x86_64" ;;
    aarch64|arm64) arch="aarch64" ;;
    *) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac
# Hosts of either architecture enroll with any panel, so every tarball ships both agents.
agent_arches=(x86_64 aarch64)
if command -v rustup >/dev/null 2>&1; then
    installed_targets="$(rustup target list --installed)"
    for agent_arch in "${agent_arches[@]}"; do
        grep -qx "${agent_arch}-unknown-linux-musl" <<<"$installed_targets" \
            || { echo "run: rustup target add ${agent_arch}-unknown-linux-musl" >&2; exit 1; }
    done
fi

# Panels verify with the key compiled into them, so a mismatch must stop the release before anything is published.
# OPENOXIDE_UPDATE_PUBLIC_KEY (base64 body) names the key panels trust today, for the one release that rotates it.
if (( ! prerelease )) && (( gh_upload || docker_push )) && [ -z "$signing_key" ]; then
    echo "Set OPENOXIDE_RELEASE_SIGNING_KEY to publish a signed stable release." >&2
    exit 1
fi
if [ -n "$signing_key" ]; then
    public_key="$(openssl pkey -in "$signing_key" -pubout | sed -n 2p)"
    trusted="${OPENOXIDE_UPDATE_PUBLIC_KEY:-$(sed -e '/^#/d' -e '/^-----/d' deploy/release.pub | tr -d '[:space:]')}"
    [ -n "$public_key" ] && [ "$public_key" = "$trusted" ] || {
        echo "OPENOXIDE_RELEASE_SIGNING_KEY does not match deploy/release.pub (it must hold exactly that one public key)" >&2
        exit 1
    }
fi

if [ "$gh_upload" -eq 1 ]; then
    command -v gh >/dev/null 2>&1 || { echo "gh CLI not found (or pass --no-gh)" >&2; exit 1; }
    gh auth status >/dev/null 2>&1 || { echo "run 'gh auth login' first (or pass --no-gh)" >&2; exit 1; }
fi
if [ "$docker_push" -eq 1 ]; then
    command -v docker >/dev/null 2>&1 || { echo "docker not found (or pass --no-docker)" >&2; exit 1; }
    docker info >/dev/null 2>&1 || { echo "cannot reach the Docker daemon (or pass --no-docker)" >&2; exit 1; }
    if ! docker info 2>/dev/null | grep -q '^ *Username:'; then
        echo "not logged in to Docker Hub. Run: docker login" >&2
        echo "(or pass --no-docker)" >&2
        exit 1
    fi
fi

echo "==> frontend"
lock_hash="$(sha256sum package-lock.json | awk '{print $1}')"
if [ -d node_modules ] && [ "$(cat node_modules/.package-lock.sha256 2>/dev/null)" = "$lock_hash" ]; then
    echo "node_modules is current, skipping npm ci"
else
    throttle npm ci
    printf '%s\n' "$lock_hash" > node_modules/.package-lock.sha256
fi
throttle npm run build

echo "==> openoxide-host agents (${agent_arches[*]})"
for agent_arch in "${agent_arches[@]}"; do
    scripts/build-host.sh "$agent_arch"
done

echo "==> panel binary"
OPENOXIDE_VERSION="$version" throttle cargo build --release --locked
bin="target/release/openoxide-laravel"
[ -x "$bin" ] || { echo "missing $bin" >&2; exit 1; }

echo "==> package"
name="openoxide-linux-${arch}"
stage="dist/${name}"
rm -rf "$stage" "dist/${name}.tar.gz" "dist/${name}.tar.gz.sha256"
mkdir -p "$stage/storage/app/agent" "$stage/storage/logs"
install -m 0755 "$bin" "$stage/openoxide-laravel"
install -m 0755 deploy/openoxide-panel "$stage/openoxide"
cp -r public resources database "$stage/"
for agent_arch in "${agent_arches[@]}"; do
    cp -r "storage/app/agent/${agent_arch}" "$stage/storage/app/agent/"
done
cp .env.example "$stage/.env.example"
printf '%s\n' "$version" > "$stage/VERSION"
# Never ship local state or secrets.
find "$stage" \( -name '.env' -o -name '.env.*' ! -name '.env.example' -o -name '*.sqlite' -o -name '*.sqlite3' -o -name '*.sqlite-*' \
    -o -name '*.db' -o -name '*.pem' -o -name '*.key' -o -name 'id_ed25519*' -o -name 'id_rsa*' -o -name 'hot' \) -type f -delete
rm -rf "$stage/storage/app/agent-ca" "$stage/storage/app/private"
tar -C dist -czf "dist/${name}.tar.gz" "$name"
(cd dist && sha256sum "${name}.tar.gz" > "${name}.tar.gz.sha256")
rm -rf "$stage"
echo "built dist/${name}.tar.gz ($(wc -c < "dist/${name}.tar.gz") bytes)"

manifest=""
# A dotted fourth part (v1.2.3.4) is not SemVer, so no panel could read its manifest.
if [ -n "$signing_key" ] && [[ "$version" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]; then
    echo "==> signed release manifest"
    args=(--version "$version" --key "$signing_key" --artifact "${arch}=dist/${name}.tar.gz")
    [ -z "${OPENOXIDE_RELEASE_NOTES:-}" ] || args+=(--notes "$OPENOXIDE_RELEASE_NOTES")
    [ -z "${OPENOXIDE_RELEASE_MIN_VERSION:-}" ] || args+=(--min-version "$OPENOXIDE_RELEASE_MIN_VERSION")
    "$bin" release:manifest "${args[@]}"
    manifest="dist/openoxide-release.jwt"
else
    echo "==> no signed manifest (non-SemVer tag or no OPENOXIDE_RELEASE_SIGNING_KEY): panels will not offer this release"
fi

if [ "$docker_push" -eq 1 ]; then
    echo "==> docker ${image}:${version}"
    tags=(-t "${image}:${version}")
    (( prerelease )) || tags+=(-t "${image}:latest")
    throttle docker build --build-arg "CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}" --build-arg "OPENOXIDE_VERSION=${version}" "${tags[@]}" .
    docker push "${image}:${version}"
    if [ -n "$manifest" ]; then
        "$bin" release:manifest "${args[@]}" --image "$(docker image inspect --format '{{index .RepoDigests 0}}' "${image}:${version}")"
    fi
fi

if [ "$gh_upload" -eq 1 ]; then
    echo "==> GitHub Release ${version}"
    assets=("dist/${name}.tar.gz" "dist/${name}.tar.gz.sha256")
    [ -z "$manifest" ] || assets+=("$manifest")
    if gh release view "$version" --repo "$repo" >/dev/null 2>&1; then
        gh release upload "$version" "${assets[@]}" --repo "$repo" --clobber
        (( ! prerelease )) || gh release edit "$version" --repo "$repo" --prerelease
    else
        flags=()
        (( ! prerelease )) || flags+=(--prerelease)
        gh release create "$version" "${assets[@]}" --repo "$repo" --target "$(git rev-parse HEAD)" --title "OpenOxide ${version}" --generate-notes "${flags[@]}"
    fi
fi

if [ "$docker_push" -eq 1 ] && (( ! prerelease )); then
    docker push "${image}:latest"
fi

echo "Released ${version}."
