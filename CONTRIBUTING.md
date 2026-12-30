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

If people using Heft would notice your change, include a [release](#releases) in the same pull request. Say what is different for them, not how the code changed. For internal changes, end each commit that touches `apps/` or `crates/` with a reason:

```
No-changelog: moves code between files
```

CI checks that every pull request that changes `apps/` or `crates/` includes a newer version with dated notes or explains why no release is due.

## Releases

Merging a new version number publishes it. The author, including an agent, chooses the version from the latest base branch. Use a patch for fixes and a minor for new capabilities. For a mix, choose minor. Only the maintainer can decide on a major release. State the choice and reason in the pull request.

1. Raise `version` in `Cargo.toml` and run `cargo check` to update `Cargo.lock`. For example, a fix takes 0.8.0 to 0.8.1 and a feature takes it to 0.9.0.
2. In `CHANGELOG.md`, include the change and any pending notes under `## [X.Y.Z] - YYYY-MM-DD`, and add its link at the bottom.

The Release workflow then builds everything, tags the commit and publishes the downloads with that section as the notes. It also runs on the pull request, without publishing. Hosts replace their helper when its content changes, with or without a new version.

## Architecture

Start with the [agent guide](AGENTS.md). The [crate table](.github/projections/heft-boundaries/rules.yaml) names the directory and allowed imports for each workspace member. The boundary diagram shows the actual dependencies. Select a crate to inspect what it may import.

The [glossary](tools/source_readers/glossary.toml) describes the terms exposed by native Heft. Each term binds public Rust types, internal declarations or operations. Use exact Rust paths. `contains` names required type references. Operation signatures use the bound types and fully qualified paths for other types. For example, both local and remote execution accept an `Action` and return an `ActionOutcome`. The two operations link Action to Outcome in the language diagram.

Run these checks from the repository root with your changes staged.

```sh
.githooks/pre-commit
python3 -B -m tools.repository_rules.glossary_signatures
```

The hook checks the staged tree. The second command compiles an external caller against the working tree using Cargo's workspace test build. To check a separate project glossary, run `uv run --with-requirements tools/repository_rules/requirements.txt python -B -m tools.repository_rules --glossary PATH`. Only terms bound here need a definition there.

With Projections installed, run `projections enforce --trust --strict` on a trusted checkout. Inspect changes with `projections compare BASE..HEAD --definition-revision HEAD --trust -p heft-language` or `-p heft-boundaries`. Put the relevant before and after example in the [PR body](.github/pull_request_template.md).
