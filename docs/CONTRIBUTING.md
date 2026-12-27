# Contributing to Kade

Use the [architecture](reference/architecture.md) to find the owner of a change.
Start with one concrete operation. Check its inputs, the state it changes, the output
and the nearest test. For a defect, reproduce it before changing the implementation.
In a scratch copy, restore the fault and check that the regression test fails for the expected reason.
For a refactor, keep a sample of the old behavior for comparison.

## Conventions

Follow the [Rust style guide](https://doc.rust-lang.org/nightly/style-guide)
and the [Rust API guidelines](https://rust-lang.github.io/api-guidelines).
Use the [Google Rust style guide](https://google.github.io/styleguide/rustguide.html) where it applies.

For Lean, follow the Mathlib [naming conventions](https://mathlib.org/contribute/naming.html)
and [style guide](https://mathlib.org/contribute/style.html).

## Prepare a change

Keep unrelated work intact. Commit and push only on request.

- Follow the [code style and review guide](reference/development/code-style.md). For Rust,
  use the [pinned guide](https://github.com/google/styleguide/blob/eba064479e0ad1970746251e118d10f4dbf16895/rustguide.md).
- Change callers with the API. Keep moves, formatting and behavior changes easy to
  review separately. Change the generator before updating its fixtures.
- Keep third-party files separate. For a local dependency patch, record the upstream
  version, reason, affected platforms and tests needed to remove it.

Run these commands from the repository root. The Nix shells select the tools.

```sh
nix develop .#tools --command just fmt
nix develop .#tools --command just check
nix develop .#tools --command just test
nix develop .#tools --command just docs
```

Select additional [behavior tests](reference/development/verification.md) for the paths
you changed. For a UI change, include the intermediate frames. For a protocol
change, test the current host and client together. Check that a mismatched version fails before it changes state.

## Changes to terminal behavior

1. Link the reference implementation at a specific revision. Explain each intentional difference.
2. List the independent events and the expected result for each order.
   Include failure, cancellation, late messages and duplicates. State what must happen for the operation to finish.
3. Reproduce the failure before you edit production code. Keep the smallest test that checks the visible result.
4. For modeled behavior, update the Lean contract first. Replay generated traces against Rust.
   Compare each intermediate state. Use a real pseudoterminal to check operating system behavior.
5. Restore the fault in a scratch copy. Check that the test fails for the expected reason.
   Ask an independent reviewer to challenge both the specification and the implementation.
6. Run `just check`. Record the platform, checks and remaining gaps.
   Report Lean theorems, Rust tests and measurements separately.

For example, a child can exit during a paste. A write error closes input.
The client must still receive the exit status and all output before the end of the stream.
See the [worker model](https://github.com/khuedoan/kade/blob/master/verification/system/Model/Worker.lean),
[trace generator](https://github.com/khuedoan/kade/blob/master/verification/system/Tests/Worker.lean),
[Rust replay](https://github.com/khuedoan/kade/blob/master/crates/server/src/blocks/terminal/simulation/rig.rs)
and [PTY tests](https://github.com/khuedoan/kade/blob/master/crates/cli/tests/workspace/flow.rs).

## Choose a test

Before adding a dependency, check the workspace manifest, the Nix dependency rules and the architecture tests. Trace a change from the input to the visible result. Keep storage and wire conversions at the boundary.

| Change | Check |
| --- | --- |
| Pane control, reconnects, or ordering | `just check-model` and `just simulate` |
| Shell lifecycle or host commands | `just test-processes` |
| Shortcuts, focus, preview, or input | `just test-desktop` |
| Iroh transport or recovery | `just test-network` |
| Service boundaries or multiple machines | `just test-nixos` |

For one crate, run `nix develop .#test --command cargo test --locked -p kade-terminal` with its package name. To choose a desktop test or trace a scheduling failure, see [desktop interaction tests](reference/development/desktop-tests.md).

Check that filtered tests actually ran. For user input, check the bytes and the receiving shell. For a model change, compare the generated traces with Rust. See [verification](reference/development/verification.md) for scope and limits.

## Submit for review

Explain the user-visible effect, where the rule lives, and how to reproduce it.
For a significant change, ask another reader to do the
[independent review](reference/development/code-style.md#independent-review).
Include the tested revision, platforms, results and any gaps. Use a Conventional
Commit subject that names one change.

The Desktop workflow runs on pushes and pull requests. A push can succeed before
a job starts. Only a repository rule can require a successful check before merge.
Keep direct pushes to `master` available.

## Update the book

Run the documentation command from the repository root. Open `docs/book/index.html`. List each chapter in [the contents](https://github.com/khuedoan/kade/blob/master/docs/SUMMARY.md). Use four spaces for each level in Lua examples. Keep screenshots and sample files in `docs/assets/`.
