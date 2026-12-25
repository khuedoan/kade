import Std

/-!
# Durable revocation of restart instructions
-/

namespace Kade.Restart

structure Hint where
  owner : Nat
  session : String
  deriving DecidableEq

inductive Slot where
  | empty
  | active (hint : Hint)
  | revoked (hint : Hint)
  deriving DecidableEq

def disk : Slot → Option Hint
  | .empty => none
  | .active hint | .revoked hint => some hint

def clear (s : Slot) (owner : Nat) (canDelete : Bool) : Slot :=
  match s with
  | .active old =>
    if old.owner != owner then s
    else if canDelete then .empty else .revoked old
  | _ => s

def replace (s : Slot) (next : Hint) (canWrite canDelete : Bool) : Slot :=
  if canWrite then .active next else clear s next.owner canDelete

def retry (s : Slot) (canDelete : Bool) : Slot :=
  match s with
  | .revoked _ => if canDelete then .empty else s
  | _ => s

theorem failed_update_then_recovery (old next : Hint) (same : old.owner = next.owner)
    (canDelete : Bool) :
    disk (retry (replace (.active old) next false canDelete) true) = none := by
  cases canDelete <;> simp [replace, clear, same, retry, disk]

theorem failed_update_preserves_other_owner (old next : Hint) (other : old.owner ≠ next.owner)
    (canDelete : Bool) :
    replace (.active old) next false canDelete = .active old := by
  simp [replace, clear, other]

theorem later_write_cancels_retry (s : Slot) (next : Hint) (canDelete : Bool)
    (retries : List Bool) :
    retries.foldl retry (replace s next true canDelete) = .active next := by
  simp only [replace, ↓reduceIte]
  induction retries with
  | nil => rfl
  | cons _ _ ih => exact ih

theorem revocation_survives_failed_deletions (old : Hint) (n : Nat) :
    (List.replicate n false).foldl retry (.revoked old) = .revoked old := by
  induction n with
  | zero => rfl
  | succ n ih => rw [List.replicate_succ]; exact ih

structure Saved where
  command : Option Hint
  revoked : Option Nat

def save (s : Slot) : Saved :=
  ⟨disk s, match s with | .revoked h => some h.owner | _ => none⟩

def replay (s : Saved) (canDelete : Bool) : Option (Option Hint) :=
  match s.revoked with
  | none => some s.command
  | some pid =>
    if canDelete then some (s.command.filter fun h => h.owner != pid) else none

def live : Slot → Option Hint
  | .active h => some h
  | _ => none

theorem replay_after_retries (s : Slot) (attempts : List Bool) (canDelete : Bool) :
    (replay (save (attempts.foldl retry s)) canDelete).join = live s := by
  induction attempts generalizing s with
  | nil => cases s <;> cases canDelete <;> simp [replay, save, disk, live]
  | cons can tail ih =>
    rw [List.foldl_cons, ih]
    cases s <;> cases can <;> rfl

theorem failed_update_never_restarts (old next : Hint) (same : old.owner = next.owner)
    (canDelete : Bool) (attempts : List Bool) (atStartup : Bool) :
    (replay (save (attempts.foldl retry (replace (.active old) next false canDelete)))
      atStartup).join = none := by
  rw [replay_after_retries]
  cases canDelete <;> simp [replace, clear, same, live]

theorem blocked_replay_stops_startup (old : Hint) :
    replay (save (.revoked old)) false = none := rfl

theorem different_owner_survives (old : Hint) (pid : Nat) (different : old.owner ≠ pid) :
    replay ⟨some old, some pid⟩ true = some (some old) := by
  simp [replay, different]

end Kade.Restart
