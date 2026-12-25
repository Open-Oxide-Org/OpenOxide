# host_runner (`openoxide-host`)

The static daemon on each managed host. It serves `openoxide.agent.v1.AgentService`: allow-listed
commands, terminals, uploads, container stats, database studio and metrics history. It runs no
plugins, so a new capability means a new host build.

## gRPC surface

| RPC | Purpose |
| --- | --- |
| `ExecTask` | Allow-listed programs, no shell; the process group is killed on timeout or cancel. |
| `Shell` | A host or container PTY with resize. Closing it kills the whole session. |
| `UploadFile` | Checksummed, atomic, confined to the upload roots. |
| `GetServerMetrics` / `StreamServerMetrics` / `GetMetricsHistory` | Host usage, read natively. |
| `StreamContainerStats` | Docker Engine readings over its Unix socket, up to eight at once. |
| `DbStudio` / `DbInsights` | Queries and statistics for the databases on the host. |
| `RunModule`, `PushModule`, `RollbackModule`, `ModuleSync`, `Invoke` | Answer `UNIMPLEMENTED`; kept for wire compatibility. |

The command allow-list guards against mistakes; it is not a security boundary, because `docker run`
already equals root. The boundary is mTLS plus the token.

The `agent` profile builds with `panic = "abort"`: a panic ends the daemon and systemd restarts it.

## Toolbox mode

Runs the allow-listed programs (`ExecTask`) inside a long-lived container
through the Docker Engine API, so the host needs only Docker. Off unless one of these is set;
flags win over variables.

| Variable | Flag | Default |
| --- | --- | --- |
| `OPENOXIDE_TOOLBOX_IMAGE` | `--toolbox-image` | `dubeyanand/openoxide-toolbox:latest` |
| `OPENOXIDE_TOOLBOX_CONTAINER` | `--toolbox-container` | `openoxide-toolbox` |

The image is pulled automatically from Docker Hub on first use if not present locally, or you can build it locally:

```sh
docker build -t dubeyanand/openoxide-toolbox docker/toolbox
```

The container is created and started on first use with host networking, the Docker socket and
every `fs_roots` entry mounted at its host path. After changing the image or roots, remove it
(`docker rm -f openoxide-toolbox`) so it is recreated.

* Only `fs_roots` are shared: host `~/.ssh`, `~/.docker/config.json` and other paths are not visible.
* `Shell` (PTY) and upload services still run on the host.
* Timeout and cancellation kill the process tree found through the host's `/proc`, so the host
  must share a PID view with the Docker daemon.

## Metrics history

The host records its own CPU, memory, disk, network and per-container usage once a minute in
`$OPENOXIDE_DATA_DIR/metrics.sqlite` (default `/var/lib/openoxide`), connected to a panel or not:
1-minute samples for 3 hours, 10-minute for 12 hours, 20-minute for 24 hours, 2-hour for 7 days.
The panel reads it with `GetMetricsHistory` and stores none of it.

## Release build

`scripts/build-host.sh` builds the static musl binary with the size-optimised `agent` profile and
stages it for `host:publish`.

## Connectivity

* Direct listener (off by default, the panel never dials it): `OPENOXIDE_GRPC_LISTEN=127.0.0.1:50051` turns it on, with `OPENOXIDE_TOKEN` bearer, optional TLS via `OPENOXIDE_TLS_CERT`/`OPENOXIDE_TLS_KEY`; add `OPENOXIDE_TLS_CLIENT_CA` to require a client certificate signed by that CA (mTLS). A partial TLS set is a startup error, never a silent downgrade. Any address other than loopback needs the token or a client CA, or the host refuses to start.
* Dial-out (NAT, Vagrant): `OPENOXIDE_TUNNEL_URL=panel:port` (+ `OPENOXIDE_TUNNEL_TLS=1`). For mTLS also set `OPENOXIDE_TUNNEL_CA` (the only root trusted for the panel's certificate), `OPENOXIDE_TUNNEL_CLIENT_CERT`/`OPENOXIDE_TUNNEL_CLIENT_KEY` and optionally `OPENOXIDE_TUNNEL_SERVER_NAME`. The panel provisions all of these under `/etc/openoxide/certs/` on install. The host dials the panel's `OPENOXIDE_TUNNEL_LISTEN`, authenticates with one hello line, then serves gRPC on that socket while the panel is the HTTP/2 client. Redial uses exponential backoff (1 s to 30 s) with ±25 % jitter.
* WebSocket fallback: `OPENOXIDE_TUNNEL_FALLBACK_URL=wss://panel/agent-tunnel` (comma-separated, tried in order after `OPENOXIDE_TUNNEL_URL`, which also accepts such a URL). The same mTLS and hello run inside the WebSocket, and the host refuses to dial it without them. `ws://` is accepted for loopback only. The panel serves the route when `OPENOXIDE_TUNNEL_WS=on`.
* The panel keeps SSH as the default fallback whenever no host link is live.
