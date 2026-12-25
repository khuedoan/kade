import Model.Block
import Model.Refinement
import Tests.Routes
import Tests.LiveStream

open Kade Kade.Attachment

open LiveStream (resize token)

def describe (s t : State) : Action → String
  | .record e => "write " ++ token e
  | .client i .attach => s!"attach {i}"
  | .client i .disconnect => s!"drop {i}"
  | .client i .restore =>
    match t.views i with
    | .live seen _ => s!"restore {i} -{String.join (seen.map token)}"
    | _ => "invalid"
  | .client i .poll =>
    let result := match (Refinement.read (Refinement.project queueCapacity (s.views i))).2 with
      | .closed => "closed"
      | .awaitingRestore => "invalid"
      | .empty => "empty"
      | .lagged => "lagged"
      | .event e => token e
    s!"poll {i} {result}"

def trace (actions : List Action) : IO Unit := do
  IO.println "reset"
  let mut s := initial
  for a in actions do
    if let .client i .poll := a then
      if let .live _ q := s.views i then
        if q.length ≥ queueCapacity then
          IO.println s!"keyboard {i} {TerminalBlock.canSend .keyboard (s.views i)}"
    let t := step queueCapacity s a
    IO.println (describe s t a)
    s := t

def main (args : List String) : IO Unit := do
  if args == ["live"] then return ← LiveStream.replay

  let addresses : List ProcessRef := [
    ⟨1, 1, 1⟩, ⟨1, 1, 2⟩, ⟨1, 2, 1⟩, ⟨1, 2, 2⟩,
    ⟨2, 1, 1⟩, ⟨2, 1, 2⟩, ⟨2, 2, 1⟩, ⟨2, 2, 2⟩]
  for a in addresses do
    for b in addresses do
      let ok := (connect 1 [(1, 1)] a b).isSome
      IO.println "reset"
      IO.println s!"connect {a.boot} {a.block} {a.process} {b.boot} {b.block} {b.process} {ok}"
  let openView := [Action.client 0 .attach, .client 0 .restore]
  let read := Action.client 0 .poll
  for (events, _, actions) in LiveStream.cases do
    trace (actions ++ List.replicate (events.length + 1) read)
  trace (openView ++ [.client 1 .attach, .record (.output [65]), .client 1 .restore,
    .client 0 .disconnect, .record resize, .record (.output [66]),
    .client 1 .poll, .client 1 .poll, .client 1 .poll, .client 1 .poll] ++ openView)
  for n in [queueCapacity, queueCapacity + 1] do
    trace (openView ++ List.replicate n (.record (.output [65])) ++ [read, read, .record (.output [66]), read] ++ openView)
  for n in [0, 1, queueCapacity - 1, queueCapacity, queueCapacity + 1] do
    let writes := (List.range n).map fun i =>
      Action.record (.output (toString i).toUTF8.data.toList)
    let polls := if n > queueCapacity then 2 else n + 1
    trace ([.client 0 .attach] ++ writes ++ [.client 0 .restore] ++ List.replicate polls read)
  Distributed.replay
