# Code style and review

A reader should be able to find a feature, follow one change and run its test
without learning the rest of Kade. Start with the [architecture](../architecture.md)
and the [verification guide](verification.md).

## Write for the next change

Give a rule one owner. Put the data it protects and the operations that change
that data together. Keep fields private inside the feature. In Rust, children
can access their parent's private fields. A method on `Desktop` can reach every
feature from any file. Put it on the
[feature type](../architecture.md#who-owns-state-in-the-desktop) and pass the
other state that it needs.

Use a parent module for composition. Put decisions in a leaf with small inputs
and behavior tests. Keep rendering, callbacks and I/O at the edge. Remove forwarding
functions that add no policy. Preserve the actual ordering rule when selecting a
collection. Compare the candidate implementations on the same inputs before
adding an index or cache.

Use an enum for mutually exclusive states. Name units, directions and roles at
the call site. Use separate options when absence is independent. Keep protocol
order explicit in codecs. Follow the
[pinned Rust style guide](https://github.com/google/styleguide/blob/eba064479e0ad1970746251e118d10f4dbf16895/rustguide.md)
including its exceptions.

Keep one format for each protocol or saved record. When the format changes,
update its writers, readers and tests together. Reject obsolete versions.

If a comment explains a special case, check which rule requires it. Put that
rule in the type, operation or test that controls the behavior. Keep a comment
when it explains a safety condition or an external constraint that the code
cannot show.

## Read the shape of the code

Format the file first. Do the squint test by zooming out until individual words
are hard to read. Locate the main operation, its phases and its supporting code.
Read it again at normal size and check that each boundary matches a real decision.

- **Visual hierarchy.** Put the main path where a reader expects to start.
- **Vertical rhythm.** Use one blank line between ideas. Keep related lines together.
- **Density.** Give a complicated condition or expression a meaningful intermediate name.
- **Symmetry.** Use the same order for related declarations, initializers and cases.
- **Nesting.** Handle exceptional cases early. Keep the main sequence easy to follow.
- **Alignment.** Let the formatter line up repeated patterns. Avoid manual padding.
- **Intent.** Keep each group, line break and name only if it explains a relationship.

### Rust blank lines

Use one blank line between steps with different purposes. Keep related bindings
and calls together. Leave no blank line just inside a block.

- Finish a guard or a group of guards before starting the main operation.
- Usually separate a loop that is a step of its own. Keep a short accumulation
  loop next to the value it builds.
- Separate independent decisions. Keep each condition with the work it controls.
- Separate the final expression after a substantial operation. Keep a short
  calculation next to its result.
- Put the gap before a comment that introduces a step. Keep the comment with that step.
- Separate functions and types by one blank line. Keep documentation and attributes
  with their definition.

In [upload_batch](https://github.com/khuedoan/kade/blob/master/crates/desktop/src/blocks/preview/upload.rs),
validate the full selection, prepare progress reporting, upload each file, then
return the paths. A gap marks each change of purpose. In
[signature](https://github.com/khuedoan/kade/blob/master/crates/server/src/programs/resume.rs),
the short loop writes the digest into the string created on the preceding line.
Keep those lines together. Rustfmt accepts both layouts. Review the grouping
at normal size and with the squint test.

## Examples in the repository

| Decision | Where to read it |
|---|---|
| A gesture has one active state | [PaneDrag](https://github.com/khuedoan/kade/blob/master/crates/desktop/src/workspace/drag.rs) |
| Rows and columns have explicit names | [GridSize and the wire order](https://github.com/khuedoan/kade/blob/master/crates/protocol/src/terminal/grid_size.rs) |
| Hosts wrap and history stops at the end | [Cycle and its trace test](https://github.com/khuedoan/kade/blob/master/crates/desktop/src/cycle.rs) |
| Search ignores saved collapse settings | [Sidebar section selection and tests](https://github.com/khuedoan/kade/blob/master/crates/desktop/src/sidebar/tabs/sections.rs) |
| Verify the account before reading its UID | [NixOS account checks](https://github.com/khuedoan/kade/blob/master/nix/accounts.nix) |

## Independent review

For a change to ownership, a public interface, a rendering path or an algorithm,
ask someone who did not write it to trace a representative operation. Give the
reviewer the user action and expected result first. Ask them to find the change
point and test without a tour. Record wrong turns, hidden prerequisites and the
files that required a second read.

| Question | Evidence to look for |
|---|---|
| Can I reason about this locally? | Trace input, decisions, callbacks, effects and the visible result. Include cancellation. |
| Who owns each transition? | Find all writers. Try to bypass the owner from a sibling or caller. |
| What states can the types exclude? | Look for interchangeable units, flag combinations and stale requests. |
| Does a call explain itself? | Read callers before the signature. Check which arguments need a lookup. |
| Where would I make the next change? | Find the feature, boundary conversions, tests and any model or generator. |
| Do comments explain a constraint? | Check the external rule or safety condition. Test the behavior when possible. |
| What can we delete? | Compare a simpler algorithm on the same cases. Check repeated work, indirection and storage. |

Apply all seven visual checks above to the same path, including small helpers and
tests. File size, call depth and the spread of `impl Desktop` help select paths
for closer review. They do not decide whether a change passes.

Record the revision, path, finding, decision and verification for each issue.
Repeat the affected tests after a fix. Keep any remaining limitation visible
with a reason and a way to check it.
