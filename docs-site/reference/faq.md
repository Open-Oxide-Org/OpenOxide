# Frequently Asked Questions

## Is OpenOxide production-ready?
No. OpenOxide is currently pre-1.0 (`0.x`, `v0.1.20`). Test carefully before relying on it for critical workloads.

## Which database does the OpenOxide panel use?
SQLite only in current compiled builds (`features = ["database-sqlite", "s3", "reverb"]`). Migrations are written portably for SQLite and PostgreSQL. Managed application databases deployed *by* OpenOxide include PostgreSQL, MySQL, MariaDB, MongoDB, Redis, and libSQL.

## Can I manage servers behind NAT?
Yes. `openoxide-host` initiates an outbound mTLS connection to the panel's tunnel port (`7443`), so managed servers do not need an inbound port open once bootstrapped.

## What happens if `openoxide-host` goes offline?
When a server's transport mode is `Auto`, `ServerExecutor` falls back transparently to SSH (`oxos` + `russh`) if an SSH key is attached.

## Is OpenOxide faster or lighter than Coolify or Dokploy?
We do **not** make performance or resource claims without reproducible benchmark evidence. Baseline benchmarks are planned in Month 1 of [Roadmap](/project/roadmap).

## Does OpenOxide have a public community chat?
Not yet. A Zulip URL will be published only after hosting and community setup are confirmed. Use [GitHub Issues](https://github.com/Open-Oxide-Org/openoxide/issues) and GitHub Discussions (once enabled) in the meantime.

## What license is OpenOxide released under?
Apache License 2.0 (`LICENSE.md` and `NOTICE`).
