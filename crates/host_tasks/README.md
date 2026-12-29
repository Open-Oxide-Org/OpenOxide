# host_tasks

Multi-step tasks written once. `openoxide-host` runs them on its own machine, and the panel runs
the same code over SSH or the mailbox when no agent can.

## Layout

- `src/tasks/` — the contract: each domain's tasks in a `#[host_service]` block, with the types they
  are asked and answer with. `tasks/deploy/` is split by subject.
- `src/services/` — the helpers and long workflows the tasks call.
- `src/runtime/` — what every task runs on.
- `src/client.rs` — the domains a caller can reach.

A few builder calls belong in the task's body. A body past about 30 lines moves to
`src/services/<domain>.rs`.

## Add a task

**1. Write it** in its domain's block:

```rust
#[host_service]
impl Server {
    /// Stops a systemd unit.
    #[task(StopUnit)]
    async fn stop_unit(unit: String) -> Result<(), String> {
        emit::step(format!("Stopping {unit}"));
        ctx::os().cli().service_api().service(unit.as_str()).stop().run().await.map(drop).host_err()
    }
}
```

That is the only place the signature is written. It becomes the request struct `StopUnit { unit }`,
its `Handler`, and `host.server().stop_unit(unit)`. `ctx` reaches the machine and `emit` reports;
neither follows into a spawned Tokio task.

**2. Add the name** to the `host_tasks!` table in `src/lib.rs`. In `tasks/deploy/`, also add it to
the `pub use` list in `deploy/mod.rs`.

**3. Call it** from the panel:

```rust
use crate::services::server::host::Host;

Host::on(&server).server().stop_unit(unit).await?;
Host::over(Some(&link), executor).server().stop_unit(unit).on_event(|event| ..).await?;
```

Optional before `.await`: `.on_event(..)`, `.command_id(..)`, `.timeout(..)`, and `.allow_mailbox()`.
The mailbox is stored, so a request reaches it only with `.allow_mailbox()`; never add that to one
holding secrets. A failure is a `HostCallError`, which turns into the `String` the user reads.

A request built elsewhere runs the same way: `use ..::tasks::HostCall; request.on(&server).await?`.

## Wire format

A task travels as `{"task": "<struct name in snake_case>", ..fields}`, so renaming a request or a
parameter breaks panels and hosts of different releases. `tests/wire_names.rs` checks every task
against `tests/fixtures/tasks.jsonl`; add a line there for a new one.
