---
layout: home
hero:
  name: OpenOxide
  text: Rust-powered self-hosted deployment platform
  tagline: Open-source (Apache 2.0) control panel for Docker Swarm, Compose, apps, databases, Traefik, DNS, secrets, and backups.
  actions:
    - theme: brand
      text: Getting Started
      link: /guide/getting-started
    - theme: alt
      text: Installation
      link: /guide/installation
    - theme: alt
      text: View on GitHub
      link: https://github.com/Open-Oxide-Org/openoxide

features:
  - title: Single-process Rust panel
    details: Web server, queue worker, scheduler, and Reverb WebSocket server run together via serve:all on Laravel for Rust 0.4 + Axum + SQLite.
  - title: mTLS gRPC agent + SSH fallback
    details: Static Linux agent (openoxide-host) with outbound tunnel support (:7443), WASM monitoring, and a 17-binary shell-free exec allow-list.
  - title: Typed builders, portable SQL
    details: OS, Docker, Git, and deploy operations use typed builders in crates/os and crates/builder rather than hand-assembled shell strings.
  - title: Early-stage transparency
    details: Pre-1.0 (0.x, currently v0.1.20). Only verified features are documented here with no fabricated benchmarks or sponsors.
---
