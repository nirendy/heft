# Contributing

Bug reports and ideas are welcome as [issues](https://github.com/nirendy/heft/issues). For an idea, tell us what you want to do, what gets in the way, and how you'd know it worked. For a bug, tell us what happened, what you expected, and how to reproduce it. Include your Heft version and system.

You can suggest a solution in either case. If you're implementing a change, weigh other approaches too. Any approach that achieves the reported goal or fixes the bug can succeed.

## Show what changes

Show the same steps before and after in every pull request. Fill in the [template](.github/pull_request_template.md) even when you post through the CLI or API. An issue about the UI needs a picture too. Show what happens today and label any proposed design.

- **On screen:** Show each visible change in the running build. Caption the screenshot or recording with the platform and what to look for. If you can't capture it, explain why and give exact steps to verify it.
- **Elsewhere:** Show the command and its output, or the interface that changed.

Use synthetic data. Check the whole frame for private paths, host names and unrelated windows. Verify that embedded images load on GitHub.

## Set up

You need [Rust](https://rustup.rs) and [uv](https://docs.astral.sh/uv/).

```sh
git config core.hooksPath .githooks   # checks the repository rules on commit
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo run -p heft-window --example window   # the window alone, on any system
```

The [README](README.md#development) says what each program and crate is for.

## Changelog

If people using Heft would notice your change, add a line under **Unreleased** in [CHANGELOG.md](CHANGELOG.md). Say what is different for them, not how the code changed. Otherwise, end a commit message with a reason:

```
No-changelog: moves code between files
```

CI checks that every pull request that changes `apps/` or `crates/` has one or the other.

## Releases

Merging a new version number publishes it. In a pull request:

1. Raise `version` in `Cargo.toml` and run `cargo check` to update `Cargo.lock`. A new feature raises the middle number, a fix the last one.
2. In `CHANGELOG.md`, move the lines under **Unreleased** to `## [X.Y.Z] - YYYY-MM-DD`, and add its link at the bottom.

The Release workflow then builds everything, tags the commit and publishes the downloads with that section as the notes. It also runs on the pull request, without publishing. Hosts replace their helper when the version changes.
