import Std

set_option autoImplicit false

/-! A close reply and the catalog that omits the window can arrive in either
order, or on different connections to the same host run. -/

namespace Kade.Close

structure View where
  live : Bool
  absent : Bool
  /-- The tracker still orders later edits after this close. -/
  waiting : Bool
  sameRun : Bool
  closed : Bool
  expired : Bool
  restored : Bool
  deriving DecidableEq

inductive Event where
  | remove | accept | reject | disconnect | resume | restart | withoutUndo | expire | restore

def initial : View := ⟨true, false, true, true, false, false, false⟩

def step (view : View) : Event → View
  | .remove => { view with absent := true, waiting := view.waiting && !view.live }
  | .accept =>
    { view with
      closed := view.closed || (view.sameRun && !view.expired && !view.restored)
      waiting := false }
  | .reject | .withoutUndo => { view with waiting := false }
  | .disconnect => { view with live := false, waiting := false }
  | .resume => { view with live := true }
  | .restart => ⟨true, false, false, false, false, false, false⟩
  | .expire => { view with expired := true }
  | .restore => { view with absent := false, closed := false, restored := true }

def canUndo (view : View) : Bool :=
  view.live && view.absent && view.closed && !view.expired

theorem publicationCommutesWithReply (view : View) :
    step (step view .remove) .accept = step (step view .accept) .remove := by
  cases view <;> simp [step]

theorem bothSignalsRequired :
    canUndo (step initial .remove) = false ∧ canUndo (step initial .accept) = false ∧
    canUndo (step (step initial .accept) .remove) = true := by
  decide

theorem reconnectKeepsUndo :
    canUndo ([.disconnect, .accept, .remove, .resume].foldl step initial) = true := by
  decide

theorem deadlinePrecedesHostExpiry (clientStart hostStart hostExpiry : Nat)
    (ordered : clientStart ≤ hostStart) (live : hostStart ≤ hostExpiry) :
    clientStart + (hostExpiry - hostStart) ≤ hostExpiry := by
  omega

theorem delayedReplyCannotGrantUndo :
    canUndo ([.remove, .expire, .accept].foldl step initial) = false ∧
    canUndo ([.remove, .restore, .accept].foldl step initial) = false ∧
    canUndo ([.remove, .withoutUndo].foldl step initial) = false := by
  decide

theorem retiredRun (view : View) (events : List Event)
    (other : view.sameRun = false ∧ view.closed = false) :
    (events.foldl step view).closed = false := by
  induction events generalizing view with
  | nil => exact other.2
  | cons event events ih =>
    apply ih
    cases event <;> simp [step, other]

theorem restartRejectsReply (view : View) (events : List Event) :
    canUndo (events.foldl step (step view .restart)) = false := by
  simp [canUndo, retiredRun (step view .restart) events ⟨rfl, rfl⟩]

def choices : List (String × Event) :=
  [("M", .remove), ("A", .accept), ("X", .reject), ("D", .disconnect),
   ("R", .resume), ("B", .restart)]

end Kade.Close

open Kade.Close in
def main : IO Unit := do
  for a in choices do
    for b in choices do
      for c in choices do
        let view := [a.2, b.2, c.2].foldl step initial
        IO.println s!"{a.1}{b.1}{c.1}\t{view.waiting}\t{canUndo view}"
  for (trace, events) in [
    ("MTA", [.remove, .expire, .accept]),
    ("MAT", [.remove, .accept, .expire]),
    ("MSA", [.remove, .restore, .accept]),
    ("MAS", [.remove, .accept, .restore]),
    ("MS", [.remove, .restore]),
    ("MN", [.remove, .withoutUndo]),
    ("NM", [.withoutUndo, .remove])] do
    let view := events.foldl step initial
    IO.println s!"{trace}\t{view.waiting}\t{canUndo view}"
