## Summary

<!-- What does this change and why? Link issues, e.g. Fixes #123 -->

## Changes

-

## Checks

- [ ] `cargo fmt --check`
- [ ] `cargo check --all-targets`
- [ ] `RUST_MIN_STACK=16777216 cargo test --workspace`
- [ ] `npm run types:check`, `npm run check` and `npm run build` (if the frontend changed)
- [ ] Tests live in separate test files (no inline `#[cfg(test)]` in production code)
- [ ] Remote/OS operations use the typed builders in `crates/os` / `crates/builder`
- [ ] Docs / `CHANGELOG.md` updated if user-visible behavior changed

## Screenshots

<!-- For UI changes -->
