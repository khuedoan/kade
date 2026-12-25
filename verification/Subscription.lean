import Std

set_option autoImplicit false

namespace Kade.Subscription

structure State where
  epoch : Nat
  window : Nat
  enabled : Bool
  time : Nat

inductive Change where
  | move | stop | register | tick

def step (s : State) : Change → State
  | .move => {s with window := s.window + 1}
  | .stop => {s with enabled := false}
  | .register => {s with epoch := s.epoch + 1, enabled := true}
  | .tick => {s with time := s.time + 1}

def route (epoch : Nat) (s : State) : Option Nat :=
  if s.enabled && epoch == s.epoch then some s.window else none

def current (epoch window deadline : Nat) (s : State) : Bool :=
  route epoch s == some window && s.time < deadline

theorem cannotResume (epoch window deadline : Nat) (s : State) (events : List Change)
    (old : epoch ≤ s.epoch)
    (invalid : current epoch window deadline s = false)
    (queued : window ≤ s.window) :
    current epoch window deadline (events.foldl step s) = false := by
  induction events generalizing s with
  | nil => exact invalid
  | cons event rest ih =>
    apply ih
    · cases event <;> simp [step] <;> omega
    · cases event <;> simp only [step] <;> simp [current, route] at invalid ⊢
      · omega
      · omega
      · intro h e w
        exact Nat.le_succ_of_le (invalid h e w)
    · cases event <;> simp [step] <;> omega

theorem moveKeepsLink (s : State) (live : s.enabled = true) (n : Nat) :
    route s.epoch ((List.replicate n Change.move).foldl step s) = some (s.window + n) := by
  induction n generalizing s with
  | zero => simp [route, live]
  | succ n ih =>
    rw [List.replicate_succ, List.foldl_cons]
    have h := ih (step s .move) live
    simpa [step, Nat.add_assoc, Nat.add_comm 1 n] using h

def symbol : Change → String
  | .move => "m"
  | .stop => "-"
  | .register => "+"
  | .tick => "t"

end Kade.Subscription

open Kade.Subscription in
def main : IO Unit := do
  let changes := [Change.move, .stop, .register, .tick]
  let emit := fun (trace : List Change) => do
    let s := trace.foldl step ⟨0, 0, true, 0⟩
    let destination := ((route 0 s).map toString).getD "-"
    IO.println s!"{String.join (trace.map symbol)}\t{current 0 0 2 s}\t{destination}"
  for a in changes do
    emit [a]
    for b in changes do
      emit [a, b]
      for c in changes do
        emit [a, b, c]
