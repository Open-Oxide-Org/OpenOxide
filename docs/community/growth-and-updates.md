# Organic GitHub Growth & Communication Templates

> **Policy:** No fake stars, bots, spam, artificial engagement, unverified benchmarks, or misleading adoption claims.

## Recommended GitHub Repository Metadata

*(Apply manually in GitHub repository settings after maintainer approval.)*

- **Description:** `A lightweight, Rust-powered, open-source self-hosted deployment platform for Docker Swarm, Compose, and databases.`
- **Topics (verified against actual features):**
  `rust`, `devops`, `self-hosted`, `paas`, `docker`, `deployment`, `infrastructure`, `developer-tools`, `open-source`, `server-management`, `container-management`

---

## Templates

### 1. Monthly Development Update Template
```markdown
## OpenOxide Monthly Update — <Month Year>

### Highlights
- <Verified merged PR / shipped feature #1>
- <Verified merged PR / shipped feature #2>

### Releases
- <Tag + link, or "No tagged release this month">

### Security & Testing
- <Audits, CI improvements, test coverage changes>

### Community & Contributors
- Welcome to new contributors: <verified GitHub handles>
- Open `good first issue` highlights: <links>

### Next Month Focus
- <Planned milestone items from ROADMAP.md>

### Feedback
Share questions or feedback in GitHub Discussions: https://github.com/Open-Oxide-Org/openoxide/discussions
```

### 2. Release Announcement Template
```markdown
## OpenOxide vX.Y.Z is released

**Status:** Pre-1.0 (`0.x`) release.

### What's New
- <Feature / fix verified in CHANGELOG.md>

### Upgrade Notes
- Re-run `install.sh` or use the signed in-app updater (see `RELEASE.md`).
- Breaking changes: <None / list explicitly>

### Verification
- Checksum: `openoxide-linux-x86_64.tar.gz.sha256`
- Signed manifest: `openoxide-release.jwt` (verified against `deploy/release.pub`)

### Known Limitations
- SQLite only; prebuilt Docker Hub image is `x86_64`.

### Links
- Release: https://github.com/Open-Oxide-Org/openoxide/releases/tag/vX.Y.Z
- Changelog: https://github.com/Open-Oxide-Org/openoxide/blob/master/CHANGELOG.md
```

### 3. Contributor Spotlight Template
```markdown
### Contributor Spotlight: @<handle>

Thank you to @<handle> for <specific merged PR / documentation / testing contribution>!

- **PR / Issue:** #<number>
- **Impact:** <factual 1-2 sentence description>

Interested in contributing? Check `CONTRIBUTING.md` and `good first issue` labels!
```

### 4. Community Update Template
```markdown
### Community Update — <Topic / Session Title>

- **Date / Time:** <verified date + timezone>
- **Topic:** <agenda>
- **How to join:** <verified link — publish only after active>
- **Notes / Recording:** <add after session>
```

### 5. Sponsor Acknowledgment Template
*(Use **only** after sponsorship is confirmed and the sponsor consents to public listing.)*
```markdown
### Thank You to <Confirmed Sponsor Name>

We're grateful to <Confirmed Sponsor Name> for supporting OpenOxide as a <confirmed tier / in-kind partner>!
Their support helps fund <specific verified use, e.g., Linux test servers / CI capacity / maintenance time>.

Learn more about sponsoring OpenOxide: https://github.com/Open-Oxide-Org/openoxide/blob/master/SPONSORS.md
```

## Public Project Milestones

1. **M1 — Reproducible Foundation:** Active CI/CD, docs site, verified install guides, baseline benchmarks.
2. **M2 — Hardened Operations:** Panel backup encryption, webhook constant-time fix, Compose secret generation, SSH fingerprint confirmation.
3. **M3 — Multi-Arch & Supply Chain:** ARM64 + AMD64 artifacts, SHA-pinned workflows, SBOM generation.
4. **M4 — Community & Contributors:** 10 external contributors (target), 2 community sessions (target), active Discussions.

## Social Media Announcement Drafts (Honest, Zero Hype)

- **Short launch / update post:**
  > OpenOxide (`v0.1.20`) is an open-source (Apache-2.0), Rust-powered self-hosted deployment platform. It runs a single-process control panel with an mTLS gRPC host agent (`openoxide-host`) and SSH fallback for Docker, Swarm, Compose, databases, Traefik, DNS, and S3 backups. Early-stage (`0.x`) — feedback and contributors welcome!
  > https://github.com/Open-Oxide-Org/openoxide

- **Contributor callout:**
  > Interested in Rust + DevOps open source? OpenOxide has Apache-2.0 repos for a control panel (`laravel-rust` + React 19), a static Linux agent (`openoxide-host`), typed SSH/Docker builders (`oxos`), and a WASM monitor. Check out `CONTRIBUTING.md` and `ARCHITECTURE.md` to jump in!
  > https://github.com/Open-Oxide-Org/openoxide
