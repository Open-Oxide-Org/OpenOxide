# Security

## Reporting Vulnerabilities

Never open a public issue for security bugs. Report privately via [GitHub Security Advisories](https://github.com/Open-Oxide-Org/openoxide/security/advisories/new). See `SECURITY.md` in the repository root for our full disclosure policy and workflow.

## Security Model Summary

- **Mutual TLS + bearer token** on `openoxide-host` links (`agent-ca/` CA, per-server leaf cert identity verification, constant-time `{server_id}.{secret}` check).
- **17-binary shell-free exec allow-list** inside `crates/host_runner/src/capabilities/exec.rs` with subcommand/flag validation, path prefix & symlink checks, cleared environment, and process-group kill on timeout/cancel.
- **Secrets encryption at rest** via `laravel::crypt::Encrypted<T>` across 17 model columns; API tokens store SHA-256 hashes only.
- **Ed25519-signed release manifests** verified against `deploy/release.pub`.
- **Browser security headers:** CSP (`frame-ancestors 'none'`, `object-src 'none'`), `X-Content-Type-Options: nosniff`, `Cache-Control: no-store, private`, HTTPS-only HSTS and Inertia history encryption.
- **Terminal WebSocket checks:** `Origin == Host` and per-user ticket verification.
- **Rate limiting** on login (`5/min`), webhooks (`120/min/IP`), deployments, server setup, connection tests, backups, and analytics syncs.

## Operator Hardening Recommendations

- Replace fallback `REVERB_APP_KEY` / `REVERB_APP_SECRET` values in `.env`.
- Disable the browser root shell with `OPENOXIDE_AGENT_ALLOW_SHELL=false` when not needed.
- Store S3 service backups with encryption enabled (`encryption_enabled`). Treat panel backup archives as highly sensitive because they contain `app.key` and `agent-ca/`.
- Back up `APP_KEY` and `storage/app/agent-ca/` securely offline.
- Read `docs/security-audit.md` in the repository root for open hardening items and planned fixes.
