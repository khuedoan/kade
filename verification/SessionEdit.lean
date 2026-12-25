import Std

set_option autoImplicit false

namespace Kade.SessionEdit

structure Session where
  name : String
  tabs : List Nat
  hidden : Bool := false
  deriving DecidableEq

abbrev Layout := List Session

def visible (layout : Layout) : Layout := layout.filter (!·.hidden)

structure State where
  live : Layout
  disk : Layout
  revision : Nat

def publish (state : State) (next : Layout) (saved : Bool) : State :=
  if saved then ⟨next, visible next, state.revision + 1⟩ else state

def applyEdit (state : State) (edit : (Layout → Layout) × Bool) : State :=
  publish state (edit.1 state.live) edit.2

theorem durable (s : State) (consistent : s.disk = visible s.live)
    (trace : List ((Layout → Layout) × Bool)) :
    let final := trace.foldl applyEdit s
    final.disk = visible final.live ∧
    final.revision = s.revision + (trace.filter Prod.snd).length := by
  induction trace generalizing s with
  | nil => simp [consistent]
  | cons edit tail ih =>
    rcases edit with ⟨f, _ | _⟩
    · simpa [applyEdit, publish] using ih s consistent
    · have step := ih (publish s (f s.live) true) rfl
      simp [applyEdit, publish] at step ⊢
      exact ⟨step.1, by omega⟩

theorem failedRetries (s : State) (edits : List (Layout → Layout)) :
    (edits.map (·, false)).foldl applyEdit s = s := by
  induction edits with
  | nil => rfl
  | cons _ _ ih => exact ih

def toggle (name : String) (rows : Layout) : Layout :=
  rows.map fun row => if row.name = name then {row with hidden := !row.hidden} else row

theorem undoRestoresIdentityAndOrder (name : String) (rows : Layout) :
    toggle name (toggle name rows) = rows := by
  induction rows with
  | nil => rfl
  | cons row rows ih =>
    rcases row with ⟨label, tabs, hidden⟩
    by_cases eq : label = name <;> simp [toggle, eq] at ih ⊢ <;> exact ih

theorem hidingPreservesMembership (name : String) (rows : Layout) :
    (toggle name rows).map Session.tabs = rows.map Session.tabs := by
  induction rows with
  | nil => rfl
  | cons row rows ih =>
    by_cases eq : row.name = name <;> simp [toggle, eq] at ih ⊢ <;> exact ih

def edits : List (String × (Layout → Layout)) := [
  ("create", (· ++ [⟨"Empty", [], false⟩])),
  ("rename", fun rows => rows.map fun row =>
    if row.name = "Work" then {row with name := "Build"} else row),
  ("order", List.reverse),
  ("close", toggle "Build"),
  ("undo", toggle "Build"),
  ("delete", fun rows => rows.filter (·.name != "Empty")),
  ("create-with-windows", (· ++ [⟨"Tools", [2, 3], false⟩]))
]

end Kade.SessionEdit

open Kade.SessionEdit in
def main : IO Unit := do
  let initial := [Session.mk "Work" [1] false]
  let mut state : State := ⟨initial, initial, 0⟩
  for (name, edit) in edits do
    for saved in [false, true] do
      state := applyEdit state (edit, saved)
      let names := String.intercalate "," (state.disk.map Session.name)
      let tabs := (state.disk.flatMap Session.tabs).length
      IO.println s!"{name}\t{saved}\t{state.revision}\t{names}\t{tabs}"
