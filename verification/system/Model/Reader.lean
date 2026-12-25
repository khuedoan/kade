import Std

namespace Kade.Reader

inductive Gap where
  | deliver | spin | poll
  deriving DecidableEq, Repr

def gap (bytes spins elapsedMs : Nat) (idle : Bool) : Gap :=
  if bytes < 1024 then .deliver
  else if spins < 16 then .spin
  else if idle || elapsedMs ≥ 3 then .deliver
  else .poll

theorem poll_requires_work (bytes spins elapsedMs : Nat) (idle : Bool)
    (poll : gap bytes spins elapsedMs idle = .poll) :
    1024 ≤ bytes ∧ 16 ≤ spins ∧ elapsedMs < 3 ∧ idle = false := by
  unfold gap at poll
  split at poll <;> try contradiction
  split at poll <;> try contradiction
  split at poll <;> simp_all

theorem idle_never_waits (bytes spins elapsed : Nat) :
    gap bytes spins elapsed true ≠ .poll := by
  intro h
  have := (poll_requires_work _ _ _ _ h).2.2.2
  contradiction

/-- At a refill boundary the wake descriptor takes priority over readable PTY bytes.
The reader never drains that descriptor, so cancellation is permanent. -/
def refill (canceled : Bool) : List (Bool × Nat) → List Nat
  | [] => []
  | (wake, bytes) :: rest =>
    if canceled || wake then [] else bytes :: refill false rest

theorem cancel_stops_refills (before after : List (Bool × Nat)) (n : Nat) :
    refill false (before ++ (true, n) :: after) = refill false before := by
  induction before with
  | nil => rfl
  | cons head rest ih =>
    obtain ⟨wake, bytes⟩ := head
    cases wake <;> simp [refill, ih]

end Kade.Reader
