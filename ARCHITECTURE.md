# OpenOxide Architecture

This document describes the **actual implemented architecture** of OpenOxide as of `v0.1.20` (`bbbb182d`). No hypothetical services or unimplemented components are included.

## Component Responsibilities

| Component / Crate | Path | Responsibility |
| --- | --- | --- |
| **Control panel (`openoxide-laravel`)** | `src/` | HTTP server (Axum + Laravel for Rust 0.4), Inertia SSR/CSR responses, auth, RBAC, job queue worker, scheduler, Reverb WebSocket server, internal proxies (`reverb_proxy`, `vite_proxy`, `terminal_proxy`). Runs together via `serve:all`. |
| **Frontend UI** | `resources/js/` | Inertia v3 + React 19 + TypeScript + Tailwind v4 SPA pages (`31` pages), `@xyflow/react` topology canvas, CodeMirror YAML/code editors, xterm.js terminal, Laravel Echo realtime client. |
| **Host agent (`openoxide-host`)** | `crates/host_runner` | Static Linux `musl` daemon managed by `systemd` (`deploy/openoxide-host.service`). Dials the panel over `iroh` (QUIC), enforces shell-free exec allow-list, manages PTY shells, streams metrics/container stats. |
| **Agent protocol (`agent_proto`)** | `crates/agent_proto` | One QUIC stream per call with `serde_json` messages and raw byte frames, Ed25519 identities, and `EXEC_ALLOWED_PROGRAMS` (17 entries). |
| **WASM monitor (`wasm_monitor`)** | `crates/wasm_monitor` | Guest WebAssembly module (`wit/openoxide-host.wit`) compiled for `wasm32-unknown-unknown`. |
| **OS & SSH toolkit (`oxos`)** | `crates/os` | Typed builders for OS, Docker Engine API/CLI, Git, `rclone`, archives, files, systemd, and SSH execution via `russh` `0.45`. |
| **Build planner (`builder`)** | `crates/builder` | Typed build and deployment plan builders (Dockerfile, Nixpacks, Railpack, Heroku, Paketo, static). |
| **DNS clients (`dns`)** | `crates/dns` | HTTP clients for Cloudflare, Route 53, OVH, Porkbun, Hostinger, Infomaniak, and Spaceship. |
| **Platform helpers (`platform`)** | `crates/platform` | Panel PKI / CA certificate signing (`PanelPki`, `sign_agent_leaf`) and S3 backup encryption helpers. |
| **Shell DSL (`sh_macros`)** | `crates/sh_macros` | `sh!` / `ir!()` typed shell-script macro DSL used with `oxos`. |
| **Database & storage** | `storage/` | SQLite database (WAL mode in local env; only compiled DB driver in `Cargo.toml`), file-based logs (`OPENOXIDE_LOG_DIR`), panel agent identity (`storage/app/private/agent-identity/`), staged agent binaries (`storage/app/agent/`), updater journal/backups (`storage/app/updates/`). |
| **Reverse proxy (managed servers)** | Traefik | Per-server HTTP/HTTPS routing managed from the panel (`/infra` editor and typed Traefik config). |

---

## 1. High-Level System Architecture

```mermaid
flowchart LR
    Browser["Browser (Inertia + React 19)"] -- "HTTP / WebSocket (:8000)" --> Web

    subgraph Panel["OpenOxide Control Panel (single serve:all process)"]
        Web["Axum + Laravel for Rust 0.4"]
        Queue["Queue Worker (deploys, default)"]
        Sched["Scheduler (ticks & cron)"]
        Reverb["Reverb WebSocket (127.0.0.1:8080)"]
        TermWS["Terminal WS Server (loopback)"]
        Exec{{"ServerExecutor"}}
        DB[("SQLite + storage/")]

        Web --> DB
        Queue --> DB
        Sched --> DB
        Web --> Reverb
        Web --> TermWS
        Web --- Exec
        Queue --- Exec
        Sched --- Exec
        TermWS --- Exec
    end

    Agent -- "iroh QUIC, host dials :7443/udp" --> Exec
    Exec -. "SSH (oxos + russh) bootstrap / fallback" .-> HostOS

    subgraph Managed["Managed Linux Server"]
        Agent["openoxide-host (systemd, static musl)"]
        Docker["Docker Engine / Swarm"]
        Traefik["Traefik Reverse Proxy"]
        HostOS["Host OS / sshd"]

        Agent --> Docker
        Agent --> Traefik
        Traefik --> Docker
        HostOS --> Docker
    end

    Panel -. "HTTPS API calls" .-> Ext["External Services (Git, DNS, S3, Vault, SMTP, Webhooks)"]
```

---

## 2. Frontend and Backend Communication

```mermaid
sequenceDiagram
    participant U as Browser (React 19 + Echo + xterm.js)
    participant P as Panel HTTP (:8000)
    participant H as HandleInertiaRequests
    participant R as Reverb WS (127.0.0.1:8080)
    participant T as Terminal WS (loopback)

    U->>P: GET /projects (session cookie)
    P->>H: Resolve user, active workspace, unread count, version
    H-->>P: Shared Inertia props
    P-->>U: HTML (initial) or Inertia JSON response

    U->>P: POST /services/{id}/deploy (CSRF protected)
    P-->>U: 302 redirect + queued job ID

    U->>P: WebSocket upgrade (proxied by reverb_proxy)
    P->>R: Proxy WS frames (private/presence channel auth via routes/channels.rs)
    R-->>U: Deployment logs, dashboard updates, swarm ops, live metrics

    U->>P: GET /ws/terminal?ticket=... (Origin == Host check)
    P->>T: Proxy WS frames (validates per-user ticket)
    T-->>U: Interactive PTY bytes (agent Shell or SSH PTY)
```

---

## 3. Remote Agent Communication & Transport Selection

`ServerExecutor` (`src/services/server_executor.rs`) selects the transport for every remote operation (`exec`, `exec_stream`, `upload`, `shell`, `container_shell`).

```mermaid
flowchart TD
    Call["Remote operation via ServerExecutor"] --> Pin{"server.transport"}
    Pin -- "Ssh" --> SshRoute["Route::Ssh (oxos + russh)"]
    Pin -- "Agent" --> LiveA{"agent::is_live(server)?"}
    LiveA -- "Yes" --> AgentRoute["Route::Agent"]
    LiveA -- "No" --> ErrA["Error: Agent is not connected"]
    Pin -- "Auto" --> LiveAuto{"agent::is_live(server)?"}
    LiveAuto -- "Yes" --> AgentRoute
    LiveAuto -- "No" --> SshRoute

    AgentRoute --> Hold{"Current process holds the link?"}
    Hold -- "Yes (web/serve:all)" --> Direct["Direct agent call (ExecTask / UploadFile / Shell)"]
    Hold -- "No (separate queue worker)" --> Mailbox["Insert row in agent_commands table"]
    Mailbox --> Poll["Owning process polls & dispatches Pending rows"]
    Poll --> Direct
    Direct --> Host["openoxide-host (paired keys + exec allow-list)"]

    SshRoute --> KeyCheck["Load encrypted SshKey + pinned/TOFU host_fingerprint"]
    KeyCheck --> Russh["russh session (sudo -n when required)"]
```

**Link setup (`:7443/udp`):** `openoxide-host` dials the panel's `EndpointId`; the QUIC handshake proves both keys, the panel looks up the server paired with the host's id, and then opens one stream per call towards the host.

---

## 4. Application Deployment Workflow

```mermaid
sequenceDiagram
    participant T as Trigger (UI / API / Git Webhook)
    participant H as Handler / Webhook Verification
    participant A as actions::deployments::start
    participant Q as Queue (deploys)
    participant J as jobs::deploy_service
    participant E as ServerExecutor
    participant D as Docker / Swarm on Server
    participant R as Reverb + Logs

    T->>H: Deploy request (CSRF, API bearer token, or HMAC/token)
    H->>A: Create Deployment record (Pending)
    A->>Q: Dispatch DeployService job
    Q->>J: Pick up job (concurrency 4 in dev)
    J->>J: Build typed DeployPlan (crates/builder + options.rs)
    J->>E: Clone/extract source & stream build/deploy commands
    E->>D: docker build / nixpacks / railpack / pack / compose / stack deploy
    D-->>E: Streaming stdout/stderr chunks
    E-->>R: Persist log file (OPENOXIDE_LOG_DIR) & broadcast live output
    J->>A: Update Deployment status & emit DeploymentFinished event
    A-->>R: Notify channels + write audit log
```

---

## 5. Container & Docker Swarm Management Workflow

```mermaid
flowchart LR
    UI["Swarm / Service / Infra UI"] --> Handlers["Handlers (swarm_overview, service_swarm, service_scalings, infra)"]
    Handlers --> Jobs["Jobs (sync_swarm, swarm_operation, sync_routes)"]
    Jobs --> Snap["swarm_snapshots cache table"]
    Jobs --> Exec["ServerExecutor (builders / docker)"]
    Exec --> Agent["openoxide-host (exec allow-list or Engine socket)"]
    Exec -. "SSH fallback" .-> DockerSock["/var/run/docker.sock (forwarded via SSH)"]
    Agent --> Swarm["Docker Swarm / Engine (service, stack, node, secret, config)"]
    Swarm --> Traefik["Traefik Proxy (dynamic config in /infra)"]
    Snap --> UI
    Jobs --> Events["events::swarm -> Reverb"] --> UI
```

---

## 6. Authentication & Authorization Flow

```mermaid
flowchart TD
    Req["Incoming Request"] --> Type{"Route group"}

    Type -- "Web (routes/web.rs)" --> Session["Session Cookie Auth (Authenticate middleware)"]
    Session --> CSRF["PreventRequestForgery (CSRF)"]
    CSRF --> User["Authenticated&lt;User&gt;"]

    Type -- "API /api/v1 (routes/api.rs)" --> Bearer["ApiGuard (Bearer token)"]
    Bearer --> Hash["SHA-256 hash lookup in api_tokens"]
    Hash --> User

    Type -- "Webhooks (/webhooks/*)" --> Rate["Throttle 120/min per IP"]
    Rate --> Sig["HMAC-SHA256 / token verification (webhooks.rs)"]
    Sig --> Owner["Load project owner User"]

    Type -- "Terminal WS (/ws/terminal)" --> Orig["Origin == Host check + per-user ticket"]
    Orig --> Session

    Type -- "Agent link (:7443/udp)" --> Keys["Ed25519 key proven by the QUIC handshake"]
    Keys --> Tok["EndpointId paired with one server"]

    User --> Policy["Model Policy Checks (#[policy], can_use workspace RBAC)"]
    Policy --> Allow["Execute Handler / Return Inertia or JSON"]
    Policy -- "Denied" --> Deny["403 Forbidden"]
```

---

## 7. Database Interactions & Storage Model

SQLite is the only compiled database driver in current builds (`features = ["database-sqlite", "s3", "reverb"]`). All 92 migrations in `database/migrations/` use the portable Laravel for Rust schema builder.

```mermaid
erDiagram
    USERS ||--o{ WORKSPACE_MEMBERS : belongs_to
    WORKSPACES ||--o{ WORKSPACE_MEMBERS : has
    WORKSPACES ||--o{ PROJECTS : scopes
    WORKSPACES ||--o{ SERVERS : scopes
    WORKSPACES ||--o{ SSH_KEYS : scopes
    WORKSPACES ||--o{ DESTINATIONS : scopes
    PROJECTS ||--o{ ENVIRONMENTS : contains
    PROJECTS ||--o{ SERVICES : contains
    SERVERS ||--o{ SERVICES : hosts
    SERVERS ||--o{ AGENT_COMMANDS : mailbox
    SERVERS ||--o{ SERVER_METRICS : records
    SERVERS ||--o{ SWARM_SNAPSHOTS : caches
    SERVICES ||--o{ DEPLOYMENTS : tracks
    SERVICES ||--o{ SERVICE_BACKUPS : configures
    SERVICES ||--o{ SCHEDULES : schedules
    USERS ||--o{ API_TOKENS : owns
    USERS ||--o{ AUDIT_LOGS : triggers
```

**Off-database storage (`storage/`):**
- `storage/database.sqlite` (+ `-wal` / `-shm`)
- `storage/app/logs/` — deployment, setup, agent command, schedule, and backup log files (DB stores `log_path` only)
- `storage/app/private/agent-identity/` — panel Ed25519 key hosts are paired with (sensitive; excluded from Git)
- `storage/app/agent/` — staged `openoxide-host` and `wasm_monitor` binaries
- `storage/app/updates/` — updater journal, pre-update SQLite backups, and staged releases
- `storage/app-key` — auto-generated `APP_KEY` persisted by `docker/prod/entrypoint.sh` when unset

---

## 8. Backup and Restoration Workflow

OpenOxide supports **two** distinct backup mechanisms:

```mermaid
flowchart LR
    subgraph ServiceBackup["Service / Database Backups (S3 via rclone)"]
        Sched1["Manual run or Schedule"] --> Job1["jobs::service_backup"]
        Job1 --> Dest1["Destination (optional encryption_enabled + encryption_key)"]
        Dest1 --> Rclone1["rclone copyto/rcat (exec allow-list; env-scoped remotes)"]
        Rclone1 --> S3A["S3-Compatible Bucket"]
        S3A --> Restore["backup_restores handler -> verify readable() -> rclone cat -> restore"]
    end

    subgraph PanelBackup["Panel Backup (panel_backup.rs)"]
        Sched2["Manual run (settings/panel-backup/runs)"] --> Job2["jobs::panel_backup"]
        Job2 --> Lock["Snapshot database.sqlite (+ -wal) under write lock"]
        Lock --> Tar["Create panel.tar.gz (excludes logs, updates, agent, panel-backups; includes app.key and the agent identity)"]
        Tar --> S3B["Configured Destination"]
    end
```

> **Security note:** Service backups support client-side encryption via `Destination.encryption_enabled` and `encryption_key` plus secret redaction. Panel backups bundle `app.key` and include the agent identity key — always send panel backups only to an encrypted, strictly access-controlled destination. See [docs/security-audit.md](docs/security-audit.md).

---

## 9. Trust Boundaries and Security Architecture

```mermaid
flowchart TB
    subgraph Untrusted["Zone 1: Untrusted Public Network"]
        Internet["Users / Git Webhooks / API Clients"]
    end

    subgraph PanelZone["Zone 2: Control Panel Host"]
        Edge["HTTP(:8000): CSP, nosniff, no-store, HSTS(HTTPS), Throttle"]
        App["Panel Process (serve:all): Auth, CSRF, #[policy], ApiGuard"]
        Secrets["Encrypted DB Columns (APP_KEY) + agent identity key"]
        Updater["External Updater: Verifies Ed25519 JWT (deploy/release.pub) + SHA-256"]
    end

    subgraph Transport["Zone 3: Authenticated Transport"]
        MTLSTunnel["iroh QUIC (:7443/udp), paired Ed25519 keys"]
        SSHTrans["SSH (russh) + host_fingerprint pinning"]
    end

    subgraph HostZone["Zone 4: Managed Server (Root Privilege Boundary)"]
        Agent["openoxide-host (root systemd unit)"]
        AllowList["Exec Allow-list (17 binaries, subcommand/flag/path checks, env_clear)"]
        PTY["Interactive PTY (toggle: OPENOXIDE_AGENT_ALLOW_SHELL)"]
        Docker["Docker Socket / Containers / Traefik"]
    end

    Internet --> Edge --> App
    App --- Secrets
    Updater -. "verifies signed release" .-> App
    App --> MTLSTunnel --> Agent
    App -. "fallback" .-> SSHTrans --> Docker
    Agent --> AllowList --> Docker
    Agent --> PTY --> Docker
```

---

## Major Architectural Decisions

1. **Single-process production panel (`serve:all`):** Co-locates HTTP, queue workers, scheduler, and Reverb in one container/process to simplify deployment and reduce memory pools around SQLite.
2. **Dual transport (`iroh` agent + SSH fallback):** Gives NAT-friendly outbound connectivity, streaming metrics/logs, and allow-listed execution via `openoxide-host`, while keeping SSH (`oxos` + `russh`) available for bootstrap and recovery.
3. **Typed command builders (`crates/os`, `crates/builder`, `sh_macros`):** Prevents ad-hoc shell string interpolation across the backend.
4. **Portable database layer:** Schema and model queries avoid database-specific syntax so the project remains SQLite-first today while keeping Postgres compatibility feasible.
5. **Ed25519-signed release manifests:** Decouples release integrity verification from transport mirrors and SHA-256 sidecar files.
