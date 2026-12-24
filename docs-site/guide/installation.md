# Installation

OpenOxide provides three installation modes via `install.sh`. Re-running the installer upgrades an existing installation in place while keeping `.env` and existing data.

## Docker Swarm (Default)

Initializes Docker Swarm if needed, creates the `openoxide-swarm` and `openoxide-internal` overlay networks, deploys the `openoxide-panel` stack with SQLite in WAL mode on the `openoxide-storage` volume, and configures the local host SSH key (skip with `OPENOXIDE_LOCAL_HOST=0`):

```sh
curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | bash
```

## Docker Compose

Pulls the prebuilt image (`dubeyanand/openoxide:latest`, never builds from source) and starts it with `docker compose up -d --no-build --wait`:

```sh
curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | bash -s -- --docker
```

From a local checkout:

```sh
git clone https://github.com/Open-Oxide-Org/openoxide.git
cd openoxide
./install.sh --docker
# or directly:
docker compose up -d
```

## Binary + systemd

Downloads the release tarball, verifies its SHA-256 checksum, installs to `/opt/openoxide`, and registers the `openoxide` systemd unit (requires `systemd`, `curl`, `tar`, and root/`sudo`):

```sh
curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | bash -s -- --binary
```

## Common Installer Environment Variables

Pass environment variables **after** the pipe when using `curl ... | bash`:

```sh
curl -sSL https://raw.githubusercontent.com/Open-Oxide-Org/openoxide/master/install.sh | PORT=9000 OPENOXIDE_VERSION=v0.1.20 bash
```

| Variable | Default | Purpose |
| --- | --- | --- |
| `PORT` | `8000` | Panel HTTP port |
| `TUNNEL_PORT` | `7443` | Outbound mTLS gRPC tunnel listener port (`docker` mode) |
| `OPENOXIDE_INSTALL_MODE` | `swarm` | `swarm`, `docker`, or `binary` |
| `OPENOXIDE_VERSION` | `latest` | Pin a specific release tag |
| `OPENOXIDE_HOST` | Auto-detected | Bare IP or hostname for `APP_URL` |
| `OPENOXIDE_DIR` | `/opt/openoxide` / `~/openoxide` | Install directory |
| `OPENOXIDE_IMAGE` | `dubeyanand/openoxide:latest` | Override panel container image |
| `OPENOXIDE_LOCAL_HOST` | `1` | Set `0` to skip local SSH host onboarding |

## Architecture Note

The prebuilt Docker Hub panel image is currently built for `x86_64` only. Binary mode supports `x86_64` and `aarch64` when the corresponding release tarball is published.
