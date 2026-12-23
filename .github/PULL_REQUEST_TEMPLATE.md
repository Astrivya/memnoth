## Summary

<!-- One or two sentences: what changed and why. -->

## Checklist

- [ ] The local gate passes (`cargo test --workspace`, `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`).
- [ ] A test fails without this change (or the change is docs-only / release metadata).
- [ ] Command-surface changes update the generated docs, man page, schema, and completion.
- [ ] Errors carry a runnable fix.
- [ ] No secrets, tokens, credentials, or machine-specific paths in code, tests, fixtures, or screenshots.
- [ ] `CHANGELOG.md` has an entry under `Unreleased` when behaviour changed.
- [ ] Every commit is signed off (`git commit -s`; see `DCO.md`).
- [ ] No AI attribution in commits or PR text.

## Verification

<!-- Commands run and what you observed. Red checks are not waived in review: fix the cause or state the limitation. -->

## Release / compatibility notes

<!-- Breaking changes, config or vault migrations, installer or update-path impact, or "none". -->
