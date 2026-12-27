## Summary

<!-- What does this change, and why? Link related issues, for example "Fixes #123". -->

## Testing

<!-- How did you test it? Note any platforms or runtimes you could not test. -->

## Checklist

- [ ] The pull request title follows [Conventional Commits](https://www.conventionalcommits.org/), for example `fix(il): ...`.
- [ ] `cargo fmt --all`, `cargo clippy --workspace --all-targets --locked -- -D warnings` and `cargo test --workspace --locked` pass.
- [ ] Bug fixes include a regression test; runtime behavior changes were checked with `cargo xtask test-clr`.
- [ ] New public items have rustdoc, and new `unsafe` code has `// SAFETY:` comments and `# Safety` sections.
- [ ] Generated files were regenerated with `cargo xtask`, not edited by hand.
- [ ] New source files start with the SPDX license header (`cargo xtask check-headers`).
