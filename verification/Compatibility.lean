import Model.Compatibility

set_option autoImplicit false

namespace Kade.Compatibility

def hosts : List (Option Nat) :=
  none :: [0, currentClient - 1, currentClient, currentClient + 1].map some

def describe (host : Option Nat) : String := (host.map toString).getD "failed"

structure Restored where
  id : String
  panes : List String
  session : String

inductive Request where
  | panes (id : String) (members : List String)
  | group (ids : List String)
  | session (id : String)

def allows (request : Request) (rows : List Restored) : Bool :=
  decide (rows.map (·.id)).Nodup && decide (rows.flatMap (·.panes)).Nodup &&
  match request with
  | .panes id members => match rows with
    | [row] => row.id == id && row.panes.any members.contains
    | _ => false
  | .group ids => !rows.isEmpty && rows.all (fun row => ids.contains row.id)
  | .session id => rows.all (fun row => row.session == id)

theorem requestedPane (rows : List Restored) (id : String) (members : List String)
    (h : allows (.panes id members) rows) :
    ∃ row, rows = [row] ∧ row.id = id ∧
      ∃ pane ∈ row.panes, pane ∈ members := by
  match rows with
  | [] | _ :: _ :: _ => simp [allows] at h
  | [row] =>
    simp [allows] at h
    exact ⟨row, rfl, h.2.1, h.2.2⟩

theorem sameShell (rows : List Restored) (id pane : String)
    (h : allows (.panes id [pane]) rows) :
    ∃ row, rows = [row] ∧ row.id = id ∧ pane ∈ row.panes := by
  simpa using requestedPane rows id [pane] h

theorem onlyGroup (ids : List String) (rows : List Restored)
    (h : allows (.group ids) rows) :
    (rows.map (·.id)).Nodup ∧ (rows.flatMap (·.panes)).Nodup ∧
      ∀ row ∈ rows, row.id ∈ ids := by
  simp [allows] at h
  exact ⟨h.1.1, h.1.2, h.2.2⟩

theorem onlySession (id : String) (rows : List Restored)
    (h : allows (.session id) rows) :
    ∀ row ∈ rows, row.session = id := by
  simp [allows] at h
  exact h.2

def undoReplies : IO Unit := do
  let a : Restored := ⟨"a", ["x"], "s"⟩
  let b : Restored := ⟨"b", ["y"], "s"⟩
  let samples := [[], [a], [b], [b,a], [a,b], [a,a], [a, {a with panes := ["y"]}],
    [a, {b with panes := ["x"]}], [{a with panes := ["y"]}],
    [{b with id := "c"}], [a, {b with session := "t"}], [{a with session := "t"}],
    [{a with panes := ["x","y"]}], [{a with panes := ["z"]}], [{a with panes := ["x","x"]}]]
  for (name, req) in [("single", Request.group ["a"]), ("pane", .panes "a" ["x"]),
      ("panes", .panes "a" ["x","y"]),
      ("selection", .group ["a", "b"]), ("session", .session "s")] do
    for rows in samples do
      let encode := fun (r : Restored) => s!"{r.id}{String.join r.panes}{r.session}"
      let reply := if rows.isEmpty then "-" else String.intercalate "," (rows.map encode)
      IO.println s!"{name}\t{reply}\t{allows req rows}"

end Kade.Compatibility

open Kade.Compatibility

def main (args : List String) : IO Unit := do
  if args == ["undo"] then return ← undoReplies
  if args == ["close"] then
    for host in hosts do
      for op in ["window.close_blocks", "window.close", "session.close"] do
        let writes := dispatch currentClient host (· + 1) 0
        IO.println s!"{describe host}\t{op}\t{writes}"
  else
    for host in none :: [0, 23, 24, 25, 26, 27, 28, 29].map some do
      for (op, legacy) in [("block.rename", true), ("server.info", true),
          ("client.resolve_undo", false)] do
        let writes := if cliPermits host host true legacy then 1 else 0
        IO.println s!"{describe host}\t{op}\t{writes}"
