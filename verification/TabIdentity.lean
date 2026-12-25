import Std

set_option autoImplicit false

namespace Kade.TabIdentity

structure State where
  live : Bool := false
  closedTab : Bool := false
  closedPane : Bool := false
  deriving DecidableEq

inductive Action where
  | create | adopt | closeTab | undoTab | retryUndo | reapTab
  | closePane | closeLastPane | undoLastPane | reapPane | moveLastPane

def valid (state : State) : Bool := !(state.live && state.closedTab)

def canAllocate (state : State) : Bool :=
  !(state.live || state.closedTab || state.closedPane)

def canResolveUndo (state : State) : Bool := state.closedTab

def step (state : State) (action : Action) : State :=
  match action with
  | .create | .adopt =>
    if canAllocate state then { state with live := true } else state
  | .closeTab =>
    if state.live then { state with live := false, closedTab := true } else state
  | .undoTab =>
    if canResolveUndo state then { state with live := true, closedTab := false } else state
  | .retryUndo => state
  | .reapTab => { state with closedTab := false }
  | .closePane =>
    if state.live then { state with closedPane := true } else state
  | .closeLastPane =>
    if state.live then { state with live := false, closedPane := true } else state
  | .undoLastPane =>
    if state.closedPane && !state.closedTab then
      { state with live := true, closedPane := false }
    else state
  | .reapPane => { state with closedPane := false }
  | .moveLastPane => { state with live := false }

theorem preservesIdentity (state : State) (action : Action) :
    valid state = true → valid (step state action) = true := by
  cases state with
  | mk live closedTab closedPane =>
    cases live <;> cases closedTab <;> cases closedPane <;> cases action <;> decide

theorem tracePreservesIdentity (state : State) (actions : List Action)
    (initial : valid state = true) : valid (actions.foldl step state) = true := by
  induction actions generalizing state with
  | nil => exact initial
  | cons action rest check => exact check (step state action) (preservesIdentity state action initial)

theorem reservedCannotAllocate (s : State)
    (reserved : s.closedTab || s.closedPane) :
    step s .create = s ∧ step s .adopt = s := by
  simp [step, canAllocate, Bool.or_assoc, reserved]

theorem undoRestoresLiveTab (s : State) (initial : valid s) (live : s.live) :
    step (step s .closeTab) .undoTab = s := by
  cases s <;> simp_all [valid, step, canResolveUndo]

theorem noNewLookupAfterUndo (s : State) :
    canResolveUndo (step s .undoTab) = false := by
  cases s with
  | mk live closedTab closedPane => cases closedTab <;> rfl

theorem retriesPreserveReservation (s : State) (reserved : s.closedTab)
    (actions : List Action) (onlyRetries : ∀ a ∈ actions, a = .adopt ∨ a = .create) :
    actions.foldl step s = s := by
  induction actions with
  | nil => rfl
  | cons a rest ih =>
    have blocked := reservedCannotAllocate s (by simp [reserved])
    simp only [List.foldl_cons]
    rcases onlyRetries a (by simp) with rfl | rfl <;>
      simp only [blocked.1, blocked.2] <;>
      exact ih (fun b h => onlyRetries b (by simp [h]))

example : ([.create, .closePane, .moveLastPane, .undoLastPane].foldl step {}).live = true := by decide

def actionName (action : Action) : String :=
  match action with
  | .create => "create"
  | .adopt => "adopt"
  | .closeTab => "close"
  | .undoTab => "undo"
  | .retryUndo => "retry-undo"
  | .reapTab => "expire-tab"
  | .closePane => "close-pane"
  | .closeLastPane => "close-last"
  | .undoLastPane => "undo-pane"
  | .reapPane => "expire-pane"
  | .moveLastPane => "move-last"

def commands : List Action := [.create, .adopt, .closeTab, .undoTab]

theorem visibilityDetectsChange (s : State) (a : Action) (command : a ∈ commands) :
    valid s = true → ((step s a).live = s.live ↔ step s a = s) := by
  cases s with
  | mk live closedTab closedPane =>
    cases a <;> simp [commands] at command <;>
      cases live <;> cases closedTab <;> cases closedPane <;> decide

theorem retryKeepsState (s : State) (a : Action) (command : a ∈ commands) (retries : Nat) :
    (List.replicate retries a).foldl step (step s a) = step s a := by
  have once : step (step s a) a = step s a := by
    cases s with
    | mk live closedTab closedPane =>
      cases a <;> simp [commands] at command <;>
        cases live <;> cases closedTab <;> cases closedPane <;> decide
  induction retries with
  | zero => rfl
  | succ n ih => rw [List.replicate_succ, List.foldl_cons, once, ih]

def statesAfter (state : State) (actions : List Action) : List State :=
  match actions with
  | [] => []
  | action :: rest =>
    let next := step state action
    next :: statesAfter next rest

def undoReplies (state : State) (receipt : Bool) (actions : List Action) : List Bool :=
  match actions with
  | [] => []
  | action :: rest =>
    let (accepted, keep) := match action with
      | .undoTab => (canResolveUndo state, receipt || canResolveUndo state)
      | .retryUndo => (receipt, receipt)
      | .closeTab => (false, receipt && !state.live)
      | _ => (false, receipt)
    accepted :: undoReplies (step state action) keep rest

def reservations : List (List Action) :=
  let hidden := [
    [Action.create, .closeLastPane],
    [.create, .closePane, .moveLastPane],
    [.create, .closePane, .closeTab]]
  hidden.flatMap (fun start =>
    [[Action.create, .adopt], [.adopt, .create]].map fun retry =>
      start ++ retry ++ [.undoLastPane, .undoTab, .undoLastPane]) ++ [
    [.create, .closePane, .undoLastPane],
    [.create, .closeLastPane, .reapPane, .adopt],
    [.create, .closeTab, .reapTab, .adopt],
    [.create, .closePane, .moveLastPane, .reapPane, .adopt]
  ]

def paneUndoReplays (state : State) (receipt : Bool) (actions : List Action) : List Bool :=
  match actions with
  | [] => []
  | action :: rest =>
    let next := step state action
    let (replay, keep) := match action with
      | .undoLastPane => (receipt && state.live && !state.closedPane,
          receipt || (state.closedPane && !next.closedPane))
      | .closePane | .closeLastPane | .closeTab | .moveLastPane => (false, false)
      | _ => (false, receipt)
    replay :: paneUndoReplays next keep rest

def reservationRow (actions : List Action) : String :=
  let states := statesAfter {} actions
  let bits := fun values : List Bool => String.ofList (values.map fun b => if b then '1' else '0')
  let flags (field : State → Bool) :=
    bits (states.map field)
  String.intercalate "\t" [
    String.intercalate "," (actions.map actionName),
    flags State.live, flags State.closedTab, flags State.closedPane, bits (paneUndoReplays {} false actions)]

def sequences : List (List Action) :=
  let starts : List (List Action) := [[], [.create], [.adopt], [.create, .closeTab], [.adopt, .closeTab]]
  starts.flatMap (fun history =>
    commands.flatMap (fun a => commands.map (fun b => history ++ [a, b]))) ++ [
  [.create, .create, .closeTab, .create, .undoTab, .undoTab],
  [.create, .closeTab, .adopt, .undoTab, .closeTab, .undoTab],
  [.closeTab, .undoTab, .adopt, .closeTab, .adopt, .undoTab],
  [.adopt, .create, .closeTab, .create, .undoTab, .closeTab],
  [.create, .closeTab, .undoTab, .retryUndo, .closeTab, .retryUndo, .undoTab]
]

end Kade.TabIdentity

namespace Kade.Detach

structure Split where
  left : List Nat
  selected : Nat
  right : List Nat

def source (s : Split) := s.left ++ s.selected :: s.right

def detach (s : Split) (dest : Option (List Nat)) : List Nat × Option (List Nat) :=
  if dest.isSome || (s.left.isEmpty && s.right.isEmpty) then (source s, dest)
  else (s.left ++ s.right, some [s.selected])

theorem lastPaneStays (pane : Nat) :
    detach ⟨[], pane, []⟩ none = ([pane], none) := by rfl

theorem existingDestinationStays (s : Split) (panes : List Nat) :
    detach s (some panes) = (source s, some panes) := by rfl

private theorem moveToFront (left right : List Nat) (pane : Nat) :
    (left ++ pane :: right).Perm (pane :: (left ++ right)) := by
  induction left with
  | nil => exact List.Perm.refl _
  | cons head tail ih =>
    exact (List.Perm.cons head ih).trans (List.Perm.swap pane head (tail ++ right))

theorem preservesPanes (s : Split) :
    (source s).Perm ((detach s none).2.getD [] ++ (detach s none).1) := by
  unfold detach
  split
  · exact List.Perm.refl _
  · exact moveToFront s.left s.right s.selected

end Kade.Detach

namespace Kade.Floating

structure Group where
  pane : Nat
  splits : List Nat
  minimized : Bool

def members : Option Group → List Nat
  | none => []
  | some group => group.pane :: group.splits

def project (group : Group) (remap : Nat → Option Nat) : Option Group :=
  match (members (some group)).filterMap remap with
  | [] => none
  | pane :: splits => some ⟨pane, splits, group.minimized⟩

theorem survivingOrder (group : Group) (remap : Nat → Option Nat) :
    members (project group remap) = (members (some group)).filterMap remap := by
  unfold project
  cases (members (some group)).filterMap remap <;> rfl

theorem promoteAfterDetach (first second next : Nat) (rest : List Nat) (hidden : Bool)
    (remap : Nat → Option Nat) (removed : remap first = none)
    (kept : remap second = some next) :
    project ⟨first, second :: rest, hidden⟩ remap =
      some ⟨next, rest.filterMap remap, hidden⟩ := by
  simp [project, members, removed, kept]

end Kade.Floating

open Kade.TabIdentity

def main (args : List String) : IO Unit := do
  match args with
  | ["reservations"] =>
    for actions in reservations do
      IO.println (reservationRow actions)
  | [] =>
    for actions in sequences do
      let actionsText := String.intercalate "," (actions.map actionName)
      let states := statesAfter {} actions
      let visible := String.ofList (states.map fun s => if s.live then '1' else '0')
      let accepted := String.ofList (undoReplies {} false actions |>.map fun b => if b then '1' else '0')
      IO.println s!"{actionsText}\t{visible}\t{accepted}"
  | _ => throw (IO.userError "expected zero arguments or reservations")
