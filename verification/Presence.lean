set_option autoImplicit false

namespace Kade.Presence

inductive Group where
  | session | windows | panes
  deriving DecidableEq

inductive State where
  | listed | held (group : Group) | closing | exited
  deriving DecidableEq

inductive Event where
  | hold (group : Group) | restore (group : Group) | expire (group : Group)
  | close | exit | staleExit
  deriving DecidableEq

def step (s : State) (event : Event) : Option State :=
  match s, event with
  | .listed, .hold owner => some (.held owner)
  | .listed, .close => some .closing
  | .held owner, .restore group => if owner = group then some .listed else none
  | .held owner, .expire group => if owner = group then some .closing else none
  | .exited, _ => none
  | _, .exit => some .exited
  | _, _ => none

def apply (s : State) (event : Event) : State :=
  (step s event).getD s

theorem restoreRequiresOwner (owner group : Group) :
    apply (.held owner) (.restore group) = .listed ↔ owner = group := by
  cases owner <;> cases group <;> decide

theorem otherCloseHasNoEffect (owner group : Group) (other : owner ≠ group) :
    apply (.held owner) (.expire group) = .held owner ∧
    apply (.held owner) (.restore group) = .held owner := by
  simp [apply, step, other]

theorem staleExitHasNoEffect (s : State) : apply s .staleExit = s := by
  cases s <;> rfl

theorem closingNeverReturns (events : List Event) (s : State)
    (closed : s = .closing ∨ s = .exited) :
    events.foldl apply s = .closing ∨ events.foldl apply s = .exited := by
  induction events generalizing s with
  | nil => exact closed
  | cons event rest ih =>
    apply ih
    rcases closed with rfl | rfl <;> cases event <;> simp [apply, step]

def groups : List (String × Group) :=
  [("session", .session), ("windows", .windows), ("panes", .panes)]

def events : List (String × Event) :=
  groups.flatMap (fun (name, group) =>
    [("hold-" ++ name, .hold group), ("restore-" ++ name, .restore group),
     ("expire-" ++ name, .expire group)]) ++
  [("close", .close), ("exit", .exit), ("stale-exit", .staleExit)]

def describe : State → String
  | .listed => "listed"
  | .held .session => "session"
  | .held .windows => "windows"
  | .held .panes => "panes"
  | .closing => "closing"
  | .exited => "exited"

def paths : List (List (String × Event)) :=
  [[], [("close", .close)], [("exit", .exit)]] ++
    groups.flatMap (fun (name, group) =>
      let hold := ("hold-" ++ name, Event.hold group)
      [[hold], [hold, ("restore-" ++ name, .restore group)],
       [hold, ("expire-" ++ name, .expire group)], [hold, ("exit", .exit)]])

end Kade.Presence

open Kade.Presence in
def main : IO Unit := do
  for path in paths do
    for event in events do
      let mut state := State.listed
      let mut trace := []
      for (name, action) in path ++ [event] do
        let next := step state action
        state := next.getD state
        trace := s!"{name} {next.isSome} {describe state}" :: trace
      IO.println (String.intercalate "\t" trace.reverse)
