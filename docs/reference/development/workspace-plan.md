# Workspace engineering plan

The server owns each running resource. The client owns the view of each host.
A new client must be able to edit a workspace without implementing a second
synchronization protocol.

This page tracks work across releases of the development branch. See
[Architecture](../architecture.md) for current behavior. Keep a single format
for the wire, saved state and configuration. Update producers, consumers, tests
and references together.

## Ownership

| Owner | Decisions | Check |
| --- | --- | --- |
| Session | Block identity, placement, grouped and detached resources, layout, close and Undo | A rejected edit leaves the entire state unchanged. Hidden resources keep their reservations. |
| Protocol | Framing, input limits, codecs and stable error codes | Reject malformed and unknown input before dispatch. Generate names and schemas from the wire types. |
| Transport | Endpoint discovery, authenticated peer identity and streams | A route change keeps the host identity. Knowing a public key grants no access. |
| Server | Admission, execution, storage, revisions and recovery | A failed launch releases its resources. A durable edit is saved before publication. |
| Client | Connection state, demand, outstanding changes, projections, reattachment and recovery | Check both reply orders, rejection, uncertain delivery and reconnect. Isolate hosts with equal resource IDs. |
| Terminal | Emulation, input encoding, snapshots and screen updates | Bound history and replay. Reject stale input after replacement. |
| Preview | Bounded file decoding | Enforce file limits before allocating large buffers. |
| Config | Settings, actions, shortcuts and restricted Lua | Invalid or incomplete settings cannot relax access restrictions. |
| Paths | Home, downloads, XDG directories and private file operations | Resolve paths without starting Lua or a runtime. |
| CLI | Argument parsing, output and service entry points | Preserve command arguments and machine output. Keep internal commands out of completions. |
| Desktop | Windows, input, rendering and view preferences | The sidebar and selectors consume client state without opening streams. |

## Delivery order

Decide which operations to keep before refactoring their implementations.
Apply this order to each remaining change. Keep completed work that already
meets the checks below.

1. **Define the public API.** Identify all callers of an operation and the
   owner of its state. Specify the result, failure cases and retry rules.
   Record the current behavior and any measurements needed for comparison.
2. **Remove duplication.** List the commands and formats to keep, merge or
   delete. Remove unused paths now. For each path that still has callers,
   identify the operation that will replace it.
   For example, use one tab selection operation to move one or many tabs.
3. **Settle ownership and types.** Choose the stable IDs and the owner of
   each rule before changing callers. Plan related ID changes together so
   that shared code such as Undo can use the final types directly.
4. **Migrate callers together.** Update each operation across the protocol,
   host, client, CLI, desktop and Lua where applicable. Delete each old path
   when its last caller moves. Update the models, fixtures and documentation
   with the code. Keep each commit small enough to review and test independently.
5. **Simplify the remaining code.** Remove redundant conversions, helpers
   and dependencies. Record unrelated findings separately.
6. **Verify the result.** Use targeted `cargo check` runs and focused tests
   while editing. Run the full acceptance checks at integration milestones
   and before delivery. Compare performance under the same conditions.

## Checks by area

- **Dependencies.** Compare source size, build time, binary size and dependency
  count. Check production dependency boundaries. Keep library features with
  the consuming package and shared versions in the workspace.
- **Layout and recovery.** Test the client without a window. Show edits only
  after admission. Reconcile pending edits against each host's revision.
  Check split resizing, tab selection and movement, Undo, connection
  capabilities and viewer demand. Test interrupted delivery and stale replies
  after reconnect. Check hidden reservations in the tab identity traces.
  Stage server changes and inject failures after resource acquisition.
- **CLI and protocol.** Derive commands, validation, help and completions with
  `clap` and `clap_complete`. Check the Bash, Zsh, Fish and PowerShell files
  installed by Nix. Preserve worker entry points and argument forwarding.
  Derive operation names and optional JSON schemas from the wire types.
  Compare names with Serde and test example requests against the schemas.
  Keep action IDs independent of menu labels.
- **Errors and diagnostics.** Use standard errors and `thiserror` in libraries.
  Keep `anyhow` in the applications and test tools. Match typed failures in
  Rust and Lua. Keep wire codes independent of display text. Configure
  `tracing` filters in both binaries. Check that logs exclude terminal
  content, credentials and invitations.
- **Configuration and automation.** Watch the configuration directory and
  symlink targets with `notify`. Test replacement, removal, recreation,
  invalid edits and recovery. Run configuration and automation in separate
  `mlua` states. Check source, memory and execution limits, restricted
  libraries, callbacks and protected calls in the appropriate state.
- **Terminal and desktop.** Keep feature state private. Share selectors and
  file operations. Measure input, attachment, rendering and retained memory
  before and after changes to performance-critical code.

## Reduce the NixOS VM tests

Keep one NixOS VM for the checks that need an installed system. Run application
tests as Rust integration tests on Linux. On macOS, this avoids starting a
second virtual machine inside the Docker host for normal development.

Today, Testcontainers starts one Linux container. The workspace and desktop
suites run there. The portable network suite starts a VM to run the Rust
network tests. The NixOS suite also boots separate machines for the local,
distributed and account tests.

| Check | Target runner | What must still pass |
| --- | --- | --- |
| Workspace and desktop | One container | Create sessions, switch tabs, reattach to the same process, close and undo. Test input, preview and recovery. |
| Pairing and host isolation | Two host containers and two desktop containers | Use separate identities, storage, network stacks and displays. Pair over SSH, stop SSH, reconnect by public key, reject invite reuse and revoke a live grant. |
| Shared workspace | The same four containers | Switch hosts independently. Check control handoff, prompts, shared content, forwarding, file transfer, tab edits, Undo and recovery after publisher and server restarts. |
| Network faults | Linux network namespaces | Exercise direct and relayed traffic. Use `netem` for delay and packet loss. Check interface counters to confirm the fault affected the test traffic. |
| Installation and accounts | One NixOS VM | Install the headless package and the accounts module. Check systemd startup and restart, socket permissions, process owners and access between accounts. |

Use the existing Testcontainers launcher to start sibling containers. Keep the
Docker socket outside the test containers. Reuse the Rust desktop fixtures and
the control trace. Check namespace and kernel support before selecting the
network runner. A missing capability must be visible in the test result.
On a Mac running Colima, the unprivileged test container refused
`unshare --user --map-current-user --keep-caps --net`. Keep the network
VM on such hosts until a separate Linux runner covers those tests.

Match each case in `nix/vm-tests/local.py` and `nix/vm-tests/distributed.py`
to a passing Rust test or an installation check. Run both suites on the same
revision and compare their results before removing each VM case. Measure the
default Docker run on macOS with cold and warm caches.

## Acceptance checks

Select tests by the behavior that changed. For changes limited to painting or
style resolution, run the terminal tests, rendered frames, affected desktop
cases and performance benchmarks. Reuse passing VM results for unchanged
behavior and record the revision tested. Run the relevant VM suites again
when their behavior changes, when investigating a failure, or when a
milestone or delivery requires full verification.

Use the [verification guide](verification.md) for the pinned commands. Check
local transitions with Verus and event order with Lean. Replay the generated
cases against Rust. Confirm that a deliberate fault causes the associated test
to fail. Remove the fault before committing.

Run local and remote processes with separate test directories. Pair a device,
deny an unknown device, reconnect, type into a terminal, change the layout and
restore closed work. Exercise configuration reload, scripting, server restart
and recovery. Record the tested platforms and any skipped checks.

Use the same build profile, target, feature set and workload for both revisions.
Record warm and cold builds separately. Run timing tests after VM tests and
other CPU-intensive work finish.
