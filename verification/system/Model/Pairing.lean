import Std

/-!
# Single-use invitations and peer approval
-/

namespace Kade.Pairing

structure State where
  active : Bool := true
  pending : Nat → Option Nat := fun _ => none
  used : Nat → Bool := fun _ => false
  verifying : Option (Nat × Nat) := none
  paired : Option Nat := none

inductive Action where
  | request (peer code : Nat) (validToken : Bool)
  | accept (code : Nat)
  | respond (peer code : Nat)
  | reject (code : Nat)
  | disconnect (code : Nat)
  | expire
  | cancel
  | revoke (peer : Nat)

def close (s : State) : State :=
  { s with active := false, pending := fun _ => none, verifying := none }

def step (s : State) : Action → State
  | .request peer code valid =>
    if s.active && s.verifying.isNone && valid && !s.used code then
      { s with pending := fun c => if c = code then some peer else s.pending c
               used := fun c => c == code || s.used c }
    else s
  | .accept code =>
    if s.active && s.verifying.isNone then
      match s.pending code with
      | some peer => { s with verifying := some (code, peer), pending := fun _ => none }
      | none => s
    else s
  | .respond peer code =>
    if s.active ∧ s.verifying = some (code, peer) then { close s with paired := some peer }
    else s
  | .reject code => { s with pending := fun c => if c = code then none else s.pending c }
  | .disconnect code =>
    if s.verifying.map Prod.fst = some code then close s
    else { s with pending := fun c => if c = code then none else s.pending c }
  | .cancel | .expire => close s
  | .revoke peer => if s.paired = some peer then { s with paired := none } else s

theorem verification_requires_approval (s : State) (a : Action) (peer code : Nat)
    (fresh : s.verifying ≠ some (code, peer))
    (verifying : (step s a).verifying = some (code, peer)) :
    s.active ∧ a = .accept code ∧ s.pending code = some peer := by
  cases a <;> simp only [step, close] at verifying ⊢
  all_goals repeat' split at verifying
  all_goals simp_all

theorem authorization_requires_live_response (s : State) (a : Action) (peer : Nat)
    (fresh : s.paired ≠ some peer) (allowed : (step s a).paired = some peer) :
    s.active ∧ ∃ code, a = .respond peer code ∧ s.verifying = some (code, peer) ∧
      (step s a).active = false := by
  cases a <;> simp only [step, close] at allowed ⊢
  all_goals repeat' split at allowed
  all_goals simp_all

theorem closed_step (s : State) (a : Action) (closed : s.active = false) :
    (step s a).active = false ∧
      ∀ peer, (step s a).paired = some peer → s.paired = some peer := by
  cases a <;> simp [step, closed, close]
  all_goals split <;> simp [closed]

theorem closed_trace (s : State) (actions : List Action) (closed : s.active = false) :
    (actions.foldl step s).active = false ∧
      ∀ peer, (actions.foldl step s).paired = some peer → s.paired = some peer := by
  induction actions generalizing s with
  | nil => exact ⟨closed, fun _ h => h⟩
  | cons a rest ih =>
    have first := closed_step s a closed
    have later := ih (step s a) first.1
    exact ⟨later.1, fun p h => first.2 p (later.2 p h)⟩

theorem approval_alone_grants_nothing (s : State) (code : Nat) :
    (step s (.accept code)).paired = s.paired := by
  simp only [step]
  repeat' split
  all_goals rfl

theorem only_approved_peer (s : State) (code peer other : Nat) (actions : List Action)
    (active : s.active) (waiting : s.verifying = some (code, peer))
    (allowed : (actions.foldl step (step s (.respond peer code))).paired = some other) :
    other = peer := by
  have closed : (step s (.respond peer code)).active = false := by
    simp [step, active, waiting, close]
  have same := (closed_trace _ actions closed).2 other allowed
  simp [step, active, waiting] at same
  exact same.symm

theorem failed_response_cannot_grant (s : State) (code peer : Nat) (actions : List Action)
    (waiting : s.verifying = some (code, peer)) (fresh : s.paired ≠ some peer) :
    (actions.foldl step (step s (.disconnect code))).paired ≠ some peer := by
  intro allowed
  have closed : (step s (.disconnect code)).active = false := by simp [step, waiting, close]
  have same := (closed_trace _ actions closed).2 peer allowed
  simp [step, waiting, close, fresh] at same

theorem revoked_stays_revoked (s : State) (peer : Nat) (actions : List Action)
    (closed : s.active = false) (paired : s.paired = some peer) :
    (actions.foldl step (step s (.revoke peer))).paired ≠ some peer := by
  intro allowed
  have inactive : (step s (.revoke peer)).active = false := by simp [step, paired, closed]
  have prior := (closed_trace _ actions inactive).2 peer allowed
  simp [step, paired] at prior

theorem cannot_reuse_code (s : State) (peer code : Nat) (retired : s.used code) :
    step s (.request peer code true) = s := by simp [step, retired]

theorem invalid_token (s : State) (peer code : Nat) :
    step s (.request peer code false) = s := by simp [step]

def result (s : State) : Action → Option Bool
  | .accept code | .reject code =>
    some (s.active && s.verifying.isNone && (s.pending code).isSome)
  | .cancel => some s.active
  | .respond peer code => some (s.active && s.verifying == some (code, peer))
  | .request _ code valid => some (s.active && s.verifying.isNone && valid && !s.used code)
  | _ => none

theorem acceptance_starts_check (s : State) (code : Nat) :
    result s (.accept code) = some true ↔
      s.verifying = none ∧ ∃ peer, s.pending code = some peer ∧
        (step s (.accept code)).verifying = some (code, peer) := by
  cases active : s.active <;> cases verifying : s.verifying <;> cases pending : s.pending code <;>
    simp [result, step, active, verifying, pending]

theorem rejected_approval_does_not_change_state (s : State) (code : Nat)
    (rejected : result s (.accept code) = some false) :
    step s (.accept code) = s := by
  cases active : s.active <;> cases verifying : s.verifying <;> cases pending : s.pending code <;>
    simp [result, step, active, verifying, pending] at rejected ⊢

theorem response_result (s : State) (peer code : Nat)
    (accepted : result s (.respond peer code) = some true) :
    (step s (.respond peer code)).paired = some peer ∧
      (step s (.respond peer code)).active = false := by
  simp [result] at accepted
  simp [step, accepted, close]

end Kade.Pairing
