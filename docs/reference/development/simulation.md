# Session simulation and control

## Session simulation

The [simulator](https://github.com/khuedoan/kade/blob/master/crates/server/src/blocks/terminal/simulation/timeline.rs) runs the same pane code as the host. It encodes terminal messages, reads them with the client decoder, and checks the resulting Ghostty screen. It uses a virtual clock, a test PTY, and in-memory connections. Messages on a stream keep their order. Other clients and new connections can overtake them.

Proptest generates up to 96 actions per case. The simulator checks the current controller, the waiting list, the bytes that reach the PTY, and the screen after a reconnect. Fixed cases also check full input and output queues, changes of terminal size, and a cursor that is too old for replay.

Run these commands from the repository root. The two arguments to `simulate` are the number of cases and the seed.

```sh
nix develop .#tools --command just simulate 10000 20261215
nix develop .#tools --command just replay-session target/session-failure.json
```

The workspace suite runs 256 cases with seed `1262568517` by default. On failure, Proptest reduces the sequence and the test writes the seed and actions to `target/session-failure.json`. CI saves this file as an artifact. Replay uses the recorded actions directly. The [larger run](https://github.com/khuedoan/kade/blob/master/.github/workflows/simulation.yml) uses the GitHub run ID as its seed. It runs on changes to the session code on `master`. The nightly schedule takes effect when the workflow is on the default branch.

The simulation does not schedule OS threads or run Iroh. The [desktop test](https://github.com/khuedoan/kade/blob/master/crates/desktop/tests/desktop-e2e/desktop/connection.rs) interrupts a real local socket during a snapshot. It checks that the original screen returns and keyboard input reaches the same shell process. Use the network and VM tests for direct connections, relay fallback, and device revocation.

## Pane control

Verus checks the [ownership rules](https://github.com/khuedoan/kade/blob/master/crates/session/src/terminal/control.rs) that the server runs. After every step the owner is connected, and a pane has no owner only if no connected client waits. No client waits twice or waits for itself. A new request cannot displace a connected owner, and a client that is not the owner cannot release control. A client that lost its connection while it owned the pane can return to it.

The server matches network streams to clients and rejects a claim from an older stream. The proof excludes that step. The [Rust replay](https://github.com/khuedoan/kade/blob/master/crates/server/src/blocks/terminal/simulation.rs) covers it. The replay compares the owner, control mode, queue order and permission to write with traces from the [session model](https://github.com/khuedoan/kade/blob/master/verification/Session.lean). The model also describes automatic focus, the return of a disconnected owner, and the rule for accepting queued input.

The graphical VM test runs a fixed [sequence of claims](https://github.com/khuedoan/kade/blob/master/nix/vm-tests/control.txt) from two desktops. After each command it compares the controller and the queue. The waiting client tries to create a file. The owner writes its shell process ID. The test checks that only the owner can write and that the shell stays alive. The local socket test forces both return orders after two owners disconnect. The Iroh test restarts a publisher with live clients.

## Tab identity

The host holds the workspace lock while it moves a tab between the live catalog and the Undo records. It reserves the tab ID while either a closed tab or a closed pane refers to it. A debug assertion checks that a live tab and a closed tab cannot share an ID.

The [Lean model](https://github.com/khuedoan/kade/blob/master/verification/TabIdentity.lean) tracks one tab ID. It proves that the live and closed tab states are disjoint for all model traces. A pending Undo blocks allocation of the same ID. Closing and restoring a live tab returns the original state. It abstracts pending pane closures to one flag. It does not prove storage durability, shell behavior, or network timing. The [Rust integration test](https://github.com/khuedoan/kade/blob/master/crates/cli/tests/workspace/tabs.rs) connects to the actual socket and checks 84 traces. For create, adopt, close and Undo, the model proves that the state changes exactly when visibility changes. A retry keeps the state. The test checks the revision, visibility and command result at each step. It also compares the restored tab with the first live record.

The [reservation test](https://github.com/khuedoan/kade/blob/master/crates/cli/tests/workspace/reservations.rs) replays ten more traces. It compares the running terminals with the visible catalog to identify each shell held for Undo. It checks that a failed request leaves the tab list and revision unchanged, and that expiry releases the ID for reuse.

The [detach and floating group proofs](https://github.com/khuedoan/kade/blob/master/verification/TabIdentity.lean) check pane membership, rejection of a move to an occupied destination, and the order of panes that remain in a group. They exclude storage and network timing. The [restart scenario](https://github.com/khuedoan/kade/blob/master/crates/cli/tests/workspace/restore.rs) checks the resulting membership over a host socket. The [desktop scenarios](https://github.com/khuedoan/kade/blob/master/crates/desktop/tests/desktop-e2e/desktop/navigation.rs) check shell identity, terminal size, and control after closing the first window. These scenarios are separate from the 84 tab visibility traces.

Verus checks the reservation predicate used by the host. Lean tests sequences of tab operations. The client represents a live connection with a nonzero generation and checks it again before sending queued input.

## Terminal scrolling

Use the following command to measure the time to move the viewport and build a terminal frame. The measurement excludes text shaping, window drawing, and display time.

```sh
nix develop .#test --command cargo bench --locked -p kade-terminal --bench scroll
```

The benchmark uses 155 columns and 46 rows. Each line is 14 pixels high. It reads a log, full rows, Unicode text, and alternating colors. Each case moves up and back 36 times after one warm-up pair. The test checks the visible text and the scroll position after each step. A 4-pixel move starting 7 pixels above the bottom must also reuse the same frame.

Append `-- --smoke` to run one pair per case or `-- --quick` to run six.
