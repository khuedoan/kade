import Model.Recovery

set_option autoImplicit false

namespace Kade.Recovery

def rule : Rule := ⟨1, some ["two words", ""], some 2, 3, ["literal $x", ""]⟩
def program : Process := ⟨1, ["two words", ""], 2⟩

def observations : List (String × Option Process) := [
  ("running", some program),
  ("completed", none),
  ("other-image", some { program with image := 4 }),
  ("other-directory", some { program with cwd := 5 }),
  ("missing-argument", some { program with args := ["two words"] }),
  ("extra-argument", some { program with args := program.args ++ ["more"] })
]

def startups : List (String × Rule × Nat) := [
  ("same", rule, 2),
  ("changed-args", { rule with args := none }, 2),
  ("changed-resume", { rule with resume := ["different"] }, 2),
  ("replaced-program", { rule with program := 6 }, 2),
  ("replaced-executable", { rule with executable := 7 }, 2),
  ("replaced-directory", { rule with cwd := some 8 }, 8)
]

/-- A checkpoint file and the file that keeps a rejected one. -/
structure Files (α : Type) where
  current : Option α
  aside : Option α
  deriving DecidableEq

def rejected (read : ReadResult) : Bool :=
  !(read == .valid || read == .missing)

/-- Only the owner of the lock can move or replace a file. -/
def openDesktop {α : Type} (read : ReadResult) (owns : Bool) (files : Files α) : Files α :=
  if owns && rejected read then ⟨none, files.current⟩ else files

def saveDesktop {α : Type} (owns : Bool) (files : Files α) (next : α) : Files α :=
  { files with current := checkpoint owns files.current (some next) }

theorem saveKeepsAside {α : Type} (owns : Bool) (attempts : List α) (files : Files α) :
    (attempts.foldl (saveDesktop owns) files).aside = files.aside := by
  induction attempts generalizing files with
  | nil => rfl
  | cons _ _ ih => exact ih _

theorem otherViewKeepsFiles {α : Type} (read : ReadResult) (attempts : List α) (files : Files α) :
    attempts.foldl (saveDesktop false) (openDesktop read false files) = files := by
  simp only [openDesktop, Bool.false_and, Bool.false_eq_true, ↓reduceIte]
  induction attempts with
  | nil => rfl
  | cons _ _ ih => exact ih

theorem rejectedIsKept {α : Type} (read : ReadResult) (attempts : List α) (files : Files α)
    (bad : rejected read = true) :
    (attempts.foldl (saveDesktop true) (openDesktop read true files)).aside = files.current := by
  rw [saveKeepsAside]
  simp [openDesktop, bad]

theorem finalDesktopSave {α : Type} (latest : α) (earlier : List α) (files : Files α) :
    ((earlier ++ [latest]).foldl (saveDesktop true) files).current = some latest := by
  simp [saveDesktop, checkpoint]

structure Target where
  host : String
  protocol : Nat
  deriving DecidableEq

def readTarget (expected saved : Target) : ReadResult :=
  if expected = saved then .valid else .unreadable

theorem foreignCheckpoint (expected saved : Target)
    (foreign : expected.host ≠ saved.host ∨ expected.protocol ≠ saved.protocol) :
    rejected (readTarget expected saved) = true := by
  have different : expected ≠ saved := by
    rintro rfl
    simp at foreign
  simp only [readTarget, different, ↓reduceIte]
  decide

private def localTarget : Target := ⟨"local", 1⟩

def desktopTraces : List (String × ReadResult) := [
  ("valid", readTarget localTarget localTarget), ("first", .missing), ("future", .future),
  ("truncated", .unreadable), ("wrong-target", readTarget localTarget ⟨"other", 1⟩),
  ("wrong-protocol", readTarget localTarget ⟨"local", 0⟩),
  ("duplicate", .invalidLayout), ("missing-pane", .invalidLayout),
  ("invalid-float", .invalidLayout), ("minimized-focus", .invalidLayout),
  ("all-floating", .invalidLayout), ("missing-window", .invalidLayout)
]

def startupTraces : List (String × ReadResult × List Bool) := [
  ("partial", .valid, [true, true, false]),
  ("future", .future, []),
  ("unreadable", .unreadable, []),
  ("missing", .missing, []),
  ("duplicate", .invalidLayout, []),
  ("retry", .valid, [true, true, true])
]

def checkpointTabs (confirmed openTabs : List Nat) : List Nat :=
  openTabs.filter fun id => confirmed.contains id

def checkpointSelection (confirmed openTabs : List Nat) (active : Nat) : Option Nat :=
  if active ∈ checkpointTabs confirmed openTabs then some active else none

theorem noProvisionalTab (confirmed openTabs : List Nat) (id : Nat) :
    id ∈ checkpointTabs confirmed openTabs ↔ id ∈ openTabs ∧ id ∈ confirmed := by
  simp [checkpointTabs]

theorem exactSelection (confirmed openTabs : List Nat) (active : Nat) :
    checkpointSelection confirmed openTabs active = some active ↔
    active ∈ openTabs ∧ active ∈ confirmed := by
  simp [checkpointSelection, noProvisionalTab]

private def tabList : List Nat → String
  | [] => "-"
  | ids => String.join (ids.map toString)

def selectionTraces : IO Unit := do
  let confirmed := [1, 2]
  for ordered in [[], [1], [2], [3], [2, 1], [1, 2], [3, 2, 1], [1, 3, 2], [1, 3]] do
    let tabs := checkpointTabs confirmed ordered
    for active in [1, 2, 3] do
      let selected := checkpointSelection confirmed ordered active
      IO.println s!"{tabList ordered}\t{active}\t{tabList tabs}\t{selected.getD 0}"

end Kade.Recovery

open Kade.Recovery in
def main (args : List String) : IO Unit := do
  if args == ["selection"] then return ← selectionTraces
  if args == ["desktop"] then
    for (name, result) in desktopTraces do
      for owns in [true, false] do
        let start : Files Nat := ⟨if result == .missing then none else some 0, none⟩
        let files := (List.range' 1 32).foldl (saveDesktop owns) (openDesktop result owns start)
        let revision := files.current.getD 0
        IO.println s!"{name}\t{owns}\t{result == .valid}\t{revision}\t{files.aside.isSome}"
    return
  if args == ["workspace"] then
    for (name, result, starts) in startupTraces do
      let online := ready result starts
      IO.println s!"{name}\t{online}\t{checkpoint online true false}"
    return
  for (observation, process) in observations do
    let saved := shutdown rule process
    for (startup, current, cwd) in startups do
      let (_, command) := restart saved current cwd
      IO.println s!"{observation}\t{startup}\t{saved.isSome}\t{command.isSome}"
