# Security Policy

OpenOxide manages servers, SSH keys, certificates and secrets, so security reports are taken seriously.

## Supported versions

OpenOxide is pre-1.0 and ships frequently. Only the latest stable release receives security fixes.

| Version | Supported |
| --- | --- |
| [Latest release](https://github.com/open-Oxide-Org/OpenOxide/releases/latest) | Yes |
| Older `0.1.x` releases | No. Upgrade to the latest release. |

## Reporting a vulnerability

Please do **not** open a public issue, discussion or pull request for a vulnerability.

Report it privately through GitHub: <https://github.com/open-Oxide-Org/OpenOxide/security/advisories/new> (the repository's **Security** tab, then **Report a vulnerability**).

Please include:

- the affected version and install mode (Swarm, Docker Compose or binary)
- a description of the issue and its impact
- steps or a proof of concept to reproduce it
- any suggested fix

You can expect an acknowledgement of your report, and updates as it is investigated. This is a volunteer-maintained project, so no fixed response times are promised. Fixes are published as a new release and credited in the advisory unless you ask to stay anonymous.

## Scope

In scope: the panel, the `openoxide-host` agent (including its gRPC/mTLS channel, exec allow-list policy and WASM monitor guest sandbox), the installer and update mechanism (including release signature verification), authentication and API tokens, and secret handling.

Out of scope: vulnerabilities in third-party software OpenOxide manages or depends on (Docker, Traefik, upstream crates) that should be reported upstream, and issues that require an already-compromised panel admin account or host.
