# Working on Heft

Before editing, read [Contributing](CONTRIBUTING.md) and identify the operation, the crate that owns its decision and the callers affected. Follow the same steps when delegating. Include the affected terms and the behavior to verify in the handoff.

- Find the public path, inputs, outcome and private details in the [glossary contracts](tools/source_readers/glossary.toml). Check the [crate roots and permitted dependencies](.github/projections/heft-boundaries/rules.yaml) before adding a dependency or moving code.
- Keep one owner for each decision. Expose a small typed operation. Keep implementation modules private. Return facts and typed outcomes through transports. Put display text in the UI catalog. Avoid new layers or repeated work on hot paths.
- Keep Rust free of comments and lint overrides. Express explanations and constraints in the model that produces the review diagrams. When a contract changes, change its binding and show the effect on callers.
- Reproduce a defect before adding a permanent regression test. Use the lowest layer that can show it. Record the failure, why the check must stay, its owner, where it runs and when it can retire. Prefer a disposable probe for a compiler guarantee or a one-time investigation.

If you have access to Heft's project records, read decisions 0013 through 0015 and the glossary before design or test changes. Keep private records and machine data out of the repository and PR.

While editing, run `cargo clippy --workspace --all-targets --all-features -- -D warnings` and `cargo test -p <changed crate>`. GitHub runs the full tests on macOS and requires them before a merge. Give each copy of the source its own target folder and keep incremental builds on. Two copies that share a folder can run each other's old build.

Run the [architecture checks](CONTRIBUTING.md#architecture) and the checks for the affected behavior. Fill in the [PR template](.github/pull_request_template.md) even through a CLI or API. Show the same input before and after in the body. Refresh the evidence after updates.

- For UI, follow [Show what changes](CONTRIBUTING.md#show-what-changes).
- For CLI, show the command and its output. For architecture, show the changed relationship or signature and the violation it prevents. Link only the affected projections.
