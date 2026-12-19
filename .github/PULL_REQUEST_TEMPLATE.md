## Change Description

<!-- Summarize what changed and why. Keep PRs focused on one logical change. -->

## Related Issue

<!-- e.g., Closes #123 -->

## Testing Completed

<!-- List exact commands executed and results (or note why a check could not be run, e.g., Windows host for host_runner). -->

- [ ] `cargo fmt --check`
- [ ] `cargo clippy --all-targets`
- [ ] `cargo test` (or `cargo test --workspace` on Linux/WSL)
- [ ] `npm run types:check`
- [ ] `npm run check`
- [ ] `npm run build`
- [ ] Documentation site build (`cd docs-site && npm run build`, if applicable)

## Documentation Updates

- [ ] Updated relevant docs (`README.md`, `ARCHITECTURE.md`, `CHANGELOG.md`, `docs-site/`, etc.)
- [ ] No documentation updates needed

## Security Implications

<!-- Describe any auth, RBAC, secrets, SSH/gRPC, container permission, exec allow-list, or dependency impact. Write "None" if not applicable. -->

## Breaking Changes

<!-- Describe any breaking API, config, migration, or CLI changes and migration steps. Write "None" if not applicable. -->

## Contributor Checklist

- [ ] My branch is based on `master` and targets `master`.
- [ ] I followed [CONTRIBUTING.md](CONTRIBUTING.md) coding standards (resource-oriented handlers, typed builders, portable SQL, no inline `#[cfg(test)]`).
- [ ] I have not included secrets, tokens, private keys, or unredacted infrastructure logs/IPs.
- [ ] I have preserved Apache 2.0 license headers and attribution.
- [ ] All documented commands and features are verified against the repository.
