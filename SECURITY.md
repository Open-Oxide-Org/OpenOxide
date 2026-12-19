# Security Policy

Thank you for helping keep OpenOxide and its users safe. Because OpenOxide manages remote servers, containers, credentials, and deployment pipelines, we take security reports seriously.

## Supported Versions

OpenOxide is currently pre-1.0 (`0.x`). Security fixes are applied to the latest tagged release on the `master` branch only.

| Version | Supported |
| --- | --- |
| Latest `0.1.x` release (`v0.1.20`+) | Yes |
| Older `0.1.x` releases | No — please upgrade to the latest release |
| Unreleased `master` branch | Best effort (not recommended for production use) |

## Reporting a Vulnerability Privately

**Please do not report security vulnerabilities through public GitHub issues, pull requests, or discussions.**

Use GitHub's private vulnerability reporting feature:

- <https://github.com/ananddub/openoxide/security/advisories/new>

### Official Security Contact

- **Primary security contact:** Anand Kumar Dubey (Primary Maintainer) — via [GitHub Private Vulnerability Reporting](https://github.com/ananddub/openoxide/security/advisories/new) or GitHub profile <https://github.com/ananddub>.
- No dedicated `security@` email alias is currently verified/active. This document will be updated once one is provisioned.

### What to Include in a Report

To help us investigate safely and efficiently, please include:

- OpenOxide version (panel and `openoxide-host` agent, if applicable)
- Affected component or file path (e.g., panel HTTP route, `crates/host_runner`, `crates/os`, installer)
- Deployment mode (Docker Swarm, Docker Compose, or binary/systemd)
- Clear description of the vulnerability and potential impact
- Minimal reproduction steps or a proof of concept (against a local test environment only)
- Suggested remediation, if you have one

> **Important:** Do **not** include live passwords, API tokens, SSH private keys, `APP_KEY` values, agent CA private keys, or unredacted customer/infrastructure details.

## Responsible Disclosure Policy

We ask security researchers to:

- Give the maintainers a reasonable opportunity to investigate and prepare a fix before publicly disclosing details.
- Avoid accessing, modifying, or disrupting systems or data that you do not own or have explicit permission to test.
- Act in good faith to avoid privacy violations and service degradation.

We commit to crediting reporters who wish to be acknowledged in release notes and security advisories once a fix is published.

## Expected Response Process

OpenOxide is maintained by a small volunteer/early-stage team. We do not promise guaranteed SLA response times that we cannot reliably sustain. On a best-effort basis:

1. **Acknowledgment:** The maintainer will review new private advisories as soon as availability permits.
2. **Triage:** We confirm whether the issue is reproducible, identify affected components and versions, and assess severity.
3. **Coordination:** We communicate privately inside the GitHub Security Advisory thread regarding status, remediation plans, and disclosure timing.
4. **Fix & Release:** Fixes are developed privately (using a temporary private fork when available), verified with tests, and shipped as a new tagged release.
5. **Advisory Publication:** Once a patched release is available, we publish a GitHub Security Advisory summarizing the issue, affected versions, fixed version, and mitigation guidance.

## Vulnerability Handling Workflow

```text
Private Advisory Submitted
        │
        ▼
  Triage & Reproduce ──► (Not valid / out of scope) ──► Explain & close privately
        │
        ▼ (Confirmed)
  Assess Severity & Affected Versions
        │
        ▼
  Develop Patch Privately + Add Regression Test
        │
        ▼
  Prepare Release (signed manifest & checksums)
        │
        ▼
  Publish Patched Release + GitHub Security Advisory + Reporter Credit
```

## Security Architecture Notes

For an overview of OpenOxide's trust boundaries, mTLS agent authentication, exec allow-list, and known hardening items, see [ARCHITECTURE.md](ARCHITECTURE.md) and [SECURITY_AUDIT.md](docs/security-audit.md).
