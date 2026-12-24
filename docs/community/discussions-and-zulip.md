# GitHub Discussions & Community Plan

> **Status:** Draft categories and initial posts for manual setup once the maintainer enables GitHub Discussions on `Open-Oxide-Org/openoxide`.

## Recommended Categories

| Category | Format | Purpose |
| --- | --- | --- |
| **Announcements** | Announcement (maintainer-only) | Releases, grant milestones, security advisories, major updates |
| **General** | Open discussion | Project chat, architecture discussions, general topics |
| **Questions and Answers** | Q&A | Setup, deployment, Docker/Swarm, and agent help |
| **Ideas** | Open discussion | Early-stage brainstorming before opening an issue |
| **Feature Requests** | Upvote / Open discussion | Community-prioritized feature proposals |
| **Show and Tell** | Open discussion | Self-hosted setups, templates, and deployment stories |
| **Contributor Introductions** | Open discussion | Welcoming first-time and returning contributors |
| **Community Feedback** | Open discussion | UX, docs, onboarding, and roadmap feedback |

---

## Initial Discussion Post Drafts

### 1. Welcome to OpenOxide *(Announcements)*
**Title:** Welcome to OpenOxide Discussions!
**Body:**
Welcome! OpenOxide is an Apache 2.0–licensed, Rust-powered, self-hosted deployment platform. Use Discussions to ask questions, share deployment experiences, propose ideas, and meet fellow contributors.

- Start here: `README.md`, `ARCHITECTURE.md`, and `ROADMAP.md`
- Report bugs or submit PRs: Issues & `CONTRIBUTING.md`
- Report security issues privately: <https://github.com/Open-Oxide-Org/openoxide/security/advisories/new>
- Be kind and follow our `CODE_OF_CONDUCT.md`.

### 2. Introduce Yourself *(Contributor Introductions)*
**Title:** Introduce Yourself to the OpenOxide Community
**Body:**
New to OpenOxide? Say hello below! Feel free to share:
- What you're building or self-hosting
- What brought you to OpenOxide (Rust, Docker Swarm, self-hosting, docs, UI, etc.)
- What kind of contribution or guide you'd love to see next

### 3. OpenOxide Development Roadmap *(Announcements)*
**Title:** OpenOxide Six-Month Development Roadmap (`v0.1.20` baseline)
**Body:**
We've published our six-month roadmap in `ROADMAP.md`, covering reproducibility, CI/CD, security hardening, multi-server operations, documentation, and a documented release. Note that targets listed there are **goals**, not achieved metrics. Share your thoughts on priorities in the replies!

### 4. Share Your Deployment Experience *(Show and Tell)*
**Title:** Share Your OpenOxide Deployment Experience
**Body:**
Trying OpenOxide on a VPS, homelab, or Docker Swarm cluster? Share what worked, what felt rough, and what apps you deployed! **Reminder:** please redact private IP addresses, domains you prefer to keep private, tokens, and credentials.

### 5. Feature Requests and Feedback *(Feature Requests)*
**Title:** What Should We Improve Next?
**Body:**
Tell us about the biggest friction points in your self-hosting workflow — installation, builds, Traefik routing, Swarm scaling, backups, DNS, or monitoring. Upvote existing suggestions so we can factor community needs into `ROADMAP.md`.

### 6. How to Contribute *(General)*
**Title:** How to Contribute to OpenOxide (Code, Docs, Testing, Reviews)
**Body:**
You don't need to be a Rust expert to contribute! Helpful ways to start:
- Test `install.sh` modes (`swarm`, `docker`, `binary`) and report issues with sanitized logs
- Improve guides in `docs-site/` or fix documentation drift
- Pick up a `good first issue` (see `CONTRIBUTING.md` for setup and coding standards)
- Review PRs and help answer questions in Q&A

### 7. Monthly Development Updates *(Announcements)*
**Title:** Monthly Development Update — `<Month Year>`
**Body:**
*(Template post; see [growth-and-updates.md](growth-and-updates.md) for the fill-in structure.)*

---

## Zulip Community Integration (Gated)

**Status:** **Not yet active — do not publish a chat URL until confirmed.**

Once sponsorship/hosting and the official Zulip URL are confirmed and approved by the primary maintainer:
1. Create recommended streams: `#announcements`, `#general`, `#help`, `#development`, `#security-public`, `#docs`, `#contributors`.
2. Add the verified Zulip URL to `README.md`, `SUPPORT.md`, `docs-site/`, and GitHub Discussions welcome post.
3. Configure optional GitHub → Zulip webhook notifications for public releases/issues (no secrets or private advisory feeds).
