set_option autoImplicit false

namespace Kade.Service

inductive Lifetime where
  | fresh | detached | member | retired
  deriving DecidableEq

structure State where
  resource : Lifetime := .fresh
  sessionOpen : Bool := true
  deriving DecidableEq

inductive Event where
  | acquire | fail | assign | detach | close | hide | undo | inspect
  deriving DecidableEq

def visible (s : State) : Bool :=
  s.resource == .detached || (s.resource == .member && s.sessionOpen)

def step (s : State) (event : Event) : Option State :=
  match event with
  | .acquire | .fail =>
    if s.resource = .fresh && event == .acquire then
      some { s with resource := .detached }
    else if visible s then some s else none
  | .assign => if s.sessionOpen && visible s then some { s with resource := .member } else none
  | .detach => if visible s then some { s with resource := .detached } else none
  | .close => if visible s then some { s with resource := .retired } else none
  | .hide => some { s with sessionOpen := false }
  | .undo => if s.sessionOpen then none else some { s with sessionOpen := true }
  | .inspect => if visible s then some s else none

def apply (s : State) (event : Event) : State :=
  (step s event).getD s

theorem rejectedPreservesState (s : State) (event : Event) (rejected : step s event = none) :
    apply s event = s := by
  simp [apply, rejected]

theorem failedAcquisitionDoesNotReserve (s : State) :
    apply s .fail = s := by
  simp [apply, step]
  split <;> rfl

theorem retryCannotReplaceLiveResource (s : State) (live : visible s) :
    step s .acquire = some s := by
  cases s with
  | mk resource sessionOpen =>
    cases resource <;> cases sessionOpen <;> first | contradiction | decide | simp [visible] at live

theorem releasedStaysReleased (s : State) (events : List Event) (ended : s.resource = .retired) :
    (events.foldl apply s).resource = .retired := by
  induction events generalizing s with
  | nil => exact ended
  | cons event rest ih =>
    apply ih
    cases s with
    | mk resource sessionOpen =>
      cases ended
      cases sessionOpen <;> cases event <;> decide

theorem heldIsUnavailable (s : State) (held : s.resource = .member) (closed : !s.sessionOpen)
    (event : Event) (resourceAction : event ≠ .hide ∧ event ≠ .undo) :
    step s event = none := by
  cases event <;> simp_all [step, visible]

theorem undoRestoresMembership (s : State) (live : s.sessionOpen) :
    apply (apply s .hide) .undo = s := by
  cases s with
  | mk resource sessionOpen =>
    cases sessionOpen <;> simp_all [apply, step]

def events : List (String × Event) :=
  [("open", .acquire), ("fail", .fail), ("assign", .assign), ("detach", .detach),
   ("close", .close), ("hide", .hide), ("undo", .undo), ("inspect", .inspect)]

def paths : List (List (String × Event)) :=
  let acquire := ("open", Event.acquire)
  let hide := ("hide", Event.hide)
  let assign := ("assign", Event.assign)
  let close := ("close", Event.close)
  [[], [hide], [acquire], [acquire, hide], [acquire, assign], [acquire, assign, hide],
   [acquire, close], [acquire, close, hide], [("fail", .fail)], [acquire, assign, hide, ("undo", .undo)]]

def describe (s : State) : String :=
  if visible s then if s.resource = .member then "member" else "detached" else "absent"

end Kade.Service

open Kade.Service in
def main : IO Unit := do
  for path in paths do
    for event in events do
      let initial := path.foldl (fun s pair => apply s pair.2) {}
      let result := step initial event.2
      let final := result.getD initial
      let names := String.intercalate "," ((path ++ [event]).map Prod.fst)
      IO.println s!"{names}\t{result.isSome}\t{initial != final}\t{describe final}"
