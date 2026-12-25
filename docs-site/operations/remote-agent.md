# Remote Agent Setup (`openoxide-host`)

`openoxide-host` is a static Linux `musl` binary built from `crates/host_runner` and managed as a `systemd` unit (`deploy/openoxide-host.service`).

## Automatic Installation

Running **Setup Server** in the panel UI installs Docker (if missing), verifies the SHA-256 checksum of the staged `openoxide-host` binary, uploads CA-signed mTLS certificates to `/etc/openoxide/certs/`, writes `agent.env`, and starts `openoxide-host.service`.

## How Connectivity Works

- **NAT-friendly outbound tunnel (default):** The agent dials `OPENOXIDE_TUNNEL_PUBLIC` (port `7443`), completes mutual TLS, sends `OXIDE-TUNNEL/1 <instance_id> <server_id>.<secret>\n`, waits for `OK\n`, and then flips HTTP/2 roles so the panel is the gRPC client.
- **Direct dial:** If a server specifies `grpc_endpoint`, the panel dials it directly (`https://` uses mTLS when `OPENOXIDE_AGENT_MTLS=true`).
- **SSH fallback:** When the agent is offline (and transport is `Auto`), `ServerExecutor` falls back transparently to SSH (`oxos` + `russh`).

## Allowed Operations (`EXEC_ALLOWED_PROGRAMS`)

`openoxide-host` enforces a shell-free allow-list of 17 binaries:
`docker`, `git`, `mkdir`, `test`, `tee`, `tar`, `unzip`, `rm`, `env`, `nixpacks`, `railpack`, `pack`, `rclone`, `openssl`, `install`, `dd`, `mv`.

Subcommands, flags, writable prefixes (`/opt/openoxide`, `/var/lib/openoxide`), symlinks, and environment variables are validated before execution.

## Building & Rolling Back

```sh
# Build static agent + WASM monitor (needs musl + wasm32 targets)
scripts/build-host.sh x86_64    # or aarch64

# Rotate a server's bearer token
openoxide agent:token <server>

# Roll back an agent binary to *.prev
openoxide agent:rollback <server>
```

## Disabling Browser Root Shell

`openoxide-host` runs as root. The browser PTY terminal is enabled by default; set `OPENOXIDE_AGENT_ALLOW_SHELL=false` on the panel to disable shell access.
