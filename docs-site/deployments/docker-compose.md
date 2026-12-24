# Docker Compose

OpenOxide supports deploying multi-service **Docker Compose** stacks as first-class services (`ServiceKind::Compose`).

## Deploying a Compose Stack

1. Create a service and select the Compose source type.
2. Provide the Compose file from a Git repository or directly in the YAML editor (powered by CodeMirror).
3. Attach any required config files (file mounts are validated by `is_file_name()` so names stay inside the stack directory).
4. Set encrypted environment variables and deploy.

Note: Compose stacks declare their own ports and volumes in the Compose YAML; OpenOxide only writes attached config files alongside the stack definition.

## Local Development with Compose

OpenOxide itself provides two Compose files:
- `compose.yml` — Production panel container (`dubeyanand/openoxide:latest`, SQLite on `storage` volume, ports `8000` and `7443`)
- `compose.dev.yml` — Live-reload dev stack (panel on `127.0.0.1:18000`, local registry, MinIO, HashiCorp Vault dev mode, Mailpit)

```sh
# Production panel
docker compose up -d

# Development stack
docker compose -f compose.dev.yml up
```

See `docker/dev/README.md` for full local development notes.
