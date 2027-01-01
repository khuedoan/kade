import Std

set_option autoImplicit false

namespace Kade.Preview

structure Selection where
  count : Nat
  index : Nat

structure State where
  generation : Nat := 0
  selection : Option Selection := none

inductive Action where
  | openAt (count index : Nat)
  | move (delta : Int)
  | close

def accepts (s : State) (token : Nat) : Bool :=
  s.selection.isSome && token == s.generation

def request (s : State) (count : Nat) (index : Int) : State :=
  if 0 ≤ index ∧ index < count then
    ⟨s.generation + 1, some ⟨count, index.toNat⟩⟩
  else s

def step (s : State) : Action → State
  | .openAt count index => request s count index
  | .move delta =>
    match s.selection with
    | none => s
    | some p =>
      if delta = -1 ∨ delta = 1 then request s p.count (p.index + delta) else s
  | .close => { s with selection := none }

def valid (s : State) : Prop :=
  ∀ p, s.selection = some p → 0 < s.generation ∧ p.index < p.count

theorem openAtIndex (s : State) (count index : Nat) (inside : index < count) :
    step s (.openAt count index) = ⟨s.generation + 1, some ⟨count, index⟩⟩ := by
  simp [step, request, inside]

theorem moveIsAdjacent (s : State) (delta : Int) (changed : step s (.move delta) ≠ s) :
    ∃ p q, s.selection = some p ∧ (step s (.move delta)).selection = some q ∧
      p.count = q.count ∧ q.index < p.count ∧
      ((delta = -1 ∧ q.index + 1 = p.index) ∨ (delta = 1 ∧ q.index = p.index + 1)) := by
  simp only [step, request] at changed ⊢
  split at changed <;> simp_all
  omega

theorem stepResult (s : State) (a : Action) :
    step s a = s ∨ step s a = { s with selection := none } ∨
      ((step s a).generation = s.generation + 1 ∧ valid (step s a) ∧
        accepts (step s a) (s.generation + 1)) := by
  cases a <;> simp only [step, request]
  all_goals repeat' split
  all_goals simp [valid, accepts] <;> omega

theorem traceBounds (s : State) (actions : List Action) (initial : valid s) :
    valid (actions.foldl step s) := by
  induction actions generalizing s with
  | nil => exact initial
  | cons a rest ih =>
    apply ih
    rcases stepResult s a with same | closed | fresh
    · rwa [same]
    · rw [closed]
      simp [valid]
    · exact fresh.2.1

theorem fromInactive (actions : List Action) : valid (actions.foldl step {}) := by
  exact traceBounds {} actions (by simp [valid])

theorem traceOrder (s : State) (actions : List Action) :
    let final := actions.foldl step s
    final = s ∨ final = { s with selection := none } ∨ s.generation < final.generation := by
  induction actions generalizing s with
  | nil => exact Or.inl rfl
  | cons a rest ih =>
    simp only [List.foldl_cons]
    rcases ih (step s a) with same | closed | later <;>
      rcases stepResult s a with unchanged | cancelled | fresh <;>
      simp_all <;> omega

theorem acceptedRequestPreservesSelection (s : State) (actions : List Action)
    (active : accepts (actions.foldl step s) s.generation) :
    actions.foldl step s = s := by
  rcases traceOrder s actions with same | closed | newer
  · exact same
  · simp [accepts, closed] at active
  · simp [accepts, Nat.ne_of_lt newer] at active

theorem staleRejected (s : State) (token : Nat) (actions : List Action)
    (stale : token < s.generation) : accepts (actions.foldl step s) token = false := by
  rcases traceOrder s actions with same | closed | newer
  · simp [accepts, same, Nat.ne_of_lt stale]
  · simp [accepts, closed]
  · simp [accepts, Nat.ne_of_lt (Nat.lt_trans stale newer)]

theorem closeCancels (s : State) (token : Nat) (actions : List Action)
    (issued : token ≤ s.generation) :
    accepts (actions.foldl step (step s .close)) token = false := by
  rcases traceOrder (step s .close) actions with same | closed | newer
  · rw [same]
    simp [step, accepts]
  · simp [closed, accepts]
  · simp [accepts, Nat.ne_of_lt (Nat.lt_of_le_of_lt issued newer)]

/-- One document owns one reader and a one-place queue. The host sends the
    same invalidation on registration, reconnect, and subsequent saves. -/
inductive Refresh where
  | idle | queued | reading | superseded | closed
  deriving DecidableEq

namespace Refresh

def invalidate : Refresh → Refresh
  | .closed => .closed
  | .idle | .queued => .queued
  | .reading | .superseded => .superseded

def start : Refresh → Refresh
  | .queued => .reading
  | state => state

def finish : Refresh → Refresh × Bool
  | .reading => (.idle, true)
  | .superseded => (.queued, false)
  | state => (state, false)

theorem coalesce (s : Refresh) : s.invalidate.invalidate = s.invalidate := by
  cases s <;> rfl

theorem staleReadRetries (s : Refresh) (busy : s = .reading ∨ s = .superseded) :
    s.invalidate.finish = (.queued, false) ∧ s.invalidate.finish.1.start = .reading := by
  rcases busy with rfl | rfl <;> decide

theorem reconnectSchedulesRead (s : Refresh) (active : s ≠ .closed) :
    s.invalidate.start = .reading ∨ s.invalidate.finish.1.start = .reading := by
  cases s <;> first | contradiction | decide

theorem acceptOnlyCurrent (s : Refresh) :
    s.finish.2 = true ↔ s = .reading := by
  cases s <;> decide

theorem closeStopsRefresh :
    closed.invalidate.start.finish = (.closed, false) := by rfl

end Refresh

def actionName : Action → String
  | .openAt count index => s!"open {count} {index}"
  | .move delta => s!"step {delta}"
  | .close => "close"

def sequences : List (List Action) :=
  let moves : List Action := [.move (-1), .move 1]
  (List.range 3).flatMap (fun i =>
    moves.flatMap (fun a => moves.map (fun b => [.openAt 3 i, a, b]))) ++ [
    [.move (-1), .move 1, .close, .openAt 0 0, .openAt 2 2],
    [.openAt 1 0, .move 1, .move (-1), .openAt 1 0, .close, .close, .move 1, .openAt 1 0],
    [.openAt 5 2, .move 0, .move (-2), .move 2, .openAt 1 1, .openAt 0 0, .move 1,
      .openAt 2 1, .move 1, .move (-1), .close, .openAt 2 0, .move 1]
  ]

end Kade.Preview

open Kade.Preview in
def main : IO Unit := do
  for (actions, i) in sequences.zipIdx do
    if i > 0 then IO.println ""
    let mut s : State := {}
    for action in actions do
      let next := step s action
      let token := if next.generation = s.generation then "-" else toString next.generation
      let index := next.selection.elim "-" (fun p => toString p.index)
      let probes := List.range (next.generation + 2)
      let accepted := String.ofList (probes.map (fun t => if accepts next t then '1' else '0'))
      IO.println s!"{actionName action}\t{token}\t{index}\t{accepted}"
      s := next
