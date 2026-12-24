# Architecture

OpenOxide's control panel runs as a single `serve:all` Rust process (Axum HTTP, queue worker, scheduler, and Reverb WebSocket server) backed by SQLite and file-based logs. Remote operations flow through `ServerExecutor` (`src/services/server_executor.rs`) over mTLS gRPC to `openoxide-host` (direct or dial-out tunnel `:7443`), with SSH (`oxos` + `russh`) bootstrap and fallback.

```mermaid
flowchart LR
    B["Browser (React 19)"] -- "HTTP / WS (:8000)" --> P["Panel (serve:all)"]
    P --- X{{"ServerExecutor"}}
    X -- "mTLS gRPC / tunnel :7443" --> H["openoxide-host (systemd)"]
    X -. "SSH fallback (russh)" .-> H
    H --> D["Docker / Swarm & Traefik"]
```

For the full set of **9 Mermaid diagrams** (frontend/backend, agent tunnel, deployment workflow, container/Swarm management, auth & RBAC, database ER diagram, backups/restore, and security trust boundaries), see **[ARCHITECTURE.md](https://github.com/Open-Oxide-Org/openoxide/blob/master/ARCHITECTURE.md)** in the repository root.
