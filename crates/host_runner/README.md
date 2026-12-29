# host_runner (`openoxide-host`)

The static daemon on each managed host. It dials the panel over `iroh` (QUIC) and serves the calls
in `crates/agent_proto`: allow-listed commands, terminals, uploads, container stats, database studio
and metrics history. It runs no plugins, so a new capability means a new host build.

## Calls

One QUIC stream per call, `serde_json` control messages and raw byte frames.

| Call | Purpose |
| --- | --- |
| `ExecTask` / `RunScript` / `AttachExec` / `CancelExec` | Allow-listed programs, no shell; the process group is killed on timeout or cancel. |
| `Shell` | A host or container PTY with resize. Closing it kills the whole session. |
| `UploadFile` | Checksummed, atomic, confined to the upload roots. |
| `GetServerMetrics` / `StreamServerMetrics` / `GetMetricsHistory` | Host usage, read natively. |
| `GetContainerStates` / `WatchContainerStates` / `StreamContainerStats` | Docker Engine readings over its Unix socket. |
| `DbStudio` / `DbInsights` | Queries and statistics for the databases on the host. |
| `ApplyUpdate` | Replaces the binary and rolls back unless the new build connects. |

The command allow-list guards against mistakes; it is not a security boundary, because `docker run`
already equals root. The boundary is the paired keys.

The `agent` profile builds with `panic = "abort"`: a panic ends the daemon and systemd restarts it.

## Host tools

Every program runs directly on the host, looked up in the standard `bin` and `sbin` directories.
Server setup installs `git`, `curl`, `ssh`, `openssl`, `tar`, `unzip`, `rclone`, `nixpacks`,
`railpack` and `pack`; when the host reports one of them missing, the panel installs it again and
repeats the command. That needs `OPENOXIDE_ALLOW_SHELL=1` or SSH access to the server.

## Metrics history

The host records its own CPU, memory, disk, network and per-container usage once a minute in
`$OPENOXIDE_DATA_DIR/metrics.sqlite` (default `/var/lib/openoxide`), connected to a panel or not:
1-minute samples for 3 hours, 10-minute for 12 hours, 20-minute for 24 hours, 2-hour for 7 days.
The panel reads it with `GetMetricsHistory` and stores none of it.

## Release build

`scripts/build-host.sh` builds the static musl binary with the size-optimised `agent` profile and
stages it for `host:publish`.

## Connectivity

The host listens on nothing: it dials the panel.

* `openoxide-host identity` creates `$OPENOXIDE_DATA_DIR/identity.key` (`0600`) if needed and prints
  its `EndpointId`, which the panel pins. The private key never leaves the host.
* `OPENOXIDE_PANEL_ID` is the panel's `EndpointId`, `OPENOXIDE_PANEL_ADDRS` its comma-separated
  `host:port` UDP addresses and `OPENOXIDE_PANEL_RELAY` its relay URL. The panel writes them on
  install.
* `OPENOXIDE_IROH_RELAY`: `default`, `disabled` or an `https://` relay.
* Redial uses exponential backoff (1 s to 30 s) with ±25 % jitter.
* The panel keeps SSH as the fallback whenever no host link is live.
