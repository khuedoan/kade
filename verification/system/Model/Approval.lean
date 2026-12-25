import Std

namespace Kade.Approval

structure Slot where
  stream : Nat := 0
  last : Nat := 0
  pending : Option Nat := none

inductive Action where
  | stage (number revision : Nat)
  | confirm (number revision : Nat)
  | revoke
  | reconnect

abbrev Receipt := Nat × Nat

def step (s : Slot) : Action → Slot × Option Receipt
  | .stage n r =>
    if s.last < n then (⟨s.stream, n, some r⟩, none)
    else ({s with pending := none}, none)
  | .confirm n r =>
    ({s with pending := none},
      if n = s.last ∧ s.pending = some r then some (s.stream, n) else none)
  | .revoke => ({s with pending := none}, none)
  | .reconnect => (⟨s.stream + 1, 0, none⟩, none)

def retired (id : Receipt) (s : Slot) : Prop :=
  id.1 < s.stream ∨ (id.1 = s.stream ∧
    (id.2 < s.last ∨ (id.2 = s.last ∧ s.pending = none)))

theorem consumed (s : Slot) (a : Action) (id : Receipt)
    (accepted : (step s a).2 = some id) : retired id (step s a).1 := by
  cases a <;> simp [step] at accepted ⊢
  · split at accepted <;> contradiction
  · rcases accepted with ⟨⟨rfl, _⟩, rfl⟩
    simp [retired]

theorem at_most_once (id : Receipt) (s : Slot) (actions : List Action)
    (used : retired id s) :
    retired id (actions.foldl (fun slot a => (step slot a).1) s) ∧
    ∀ a, (step (actions.foldl (fun slot a => (step slot a).1) s) a).2 ≠ some id := by
  induction actions generalizing s with
  | nil =>
    refine ⟨used, ?_⟩
    intro a accepted
    change (step s a).2 = some id at accepted
    cases a <;> simp [step] at accepted
    · split at accepted <;> contradiction
    · rcases accepted with ⟨⟨rfl, pending⟩, rfl⟩
      simp [retired, pending] at used
  | cons a rest ih =>
    apply ih
    cases a <;> simp [step, retired] at used ⊢ <;> try omega
    split <;> simp <;> omega

end Kade.Approval
