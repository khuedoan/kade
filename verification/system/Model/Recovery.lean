import Std

/-! A failed layout read or shell start prevents checkpoint writes. -/

namespace Kade.Recovery

structure Rule where
  program : Nat
  args : Option (List String)
  cwd : Option Nat
  executable : Nat
  resume : List String
  deriving DecidableEq, BEq

structure Process where
  image : Nat
  args : List String
  cwd : Nat

structure Snapshot where
  rule : Rule
  cwd : Nat
  deriving DecidableEq

structure Launch where
  executable : Nat
  args : List String
  cwd : Nat
  deriving DecidableEq

def matchesRule (r : Rule) (p : Process) : Bool :=
  r.program == p.image && r.args.all (· == p.args) && r.cwd.all (· == p.cwd)

def shutdown (r : Rule) : Option Process → Option Snapshot
  | none => none
  | some p => if matchesRule r p then some ⟨r, p.cwd⟩ else none

def restart (saved : Option Snapshot) (current : Rule) (cwd : Nat) :
    Option Snapshot × Option Launch :=
  if saved = some ⟨current, cwd⟩ then
    (none, some ⟨current.executable, current.resume, cwd⟩)
  else (none, none)

theorem only_matched_process_restarts (old current : Rule) (p : Process) (cwd : Nat) (cmd : Launch)
    (ran : (restart (shutdown old (some p)) current cwd).2 = some cmd) :
    matchesRule old p ∧ old = current ∧ p.cwd = cwd ∧
      cmd = ⟨old.executable, old.resume, p.cwd⟩ := by
  simp only [shutdown, restart] at ran
  by_cases ok : matchesRule old p
  · simp only [ok, ↓reduceIte] at ran
    split at ran <;> simp_all
  · simp [ok] at ran

theorem completed_cannot_restart (old current : Rule) (cwd : Nat) :
    (restart (shutdown old none) current cwd).2 = none := by
  simp [shutdown, restart]

theorem one_attempt (saved : Option Snapshot) (first next : Rule) (a b : Nat) :
    (restart (restart saved first a).1 next b).2 = none := by
  unfold restart
  split <;> simp

inductive ReadResult where
  | future | unreadable | missing | invalidLayout | valid
  deriving DecidableEq, Repr

def ready (read : ReadResult) (starts : List Bool) : Bool :=
  decide (read = .valid) && starts.all id

def checkpoint {α : Type} (active : Bool) (disk next : α) : α :=
  if active then next else disk

theorem inactive_keeps_disk {α : Type} (disk : α) (attempts : List α) :
    attempts.foldl (checkpoint false) disk = disk := by
  induction attempts with
  | nil => rfl
  | cons _ _ ih => exact ih

theorem failed_restore_preserves_layout {α : Type} (disk : α) (attempts : List α)
    (read : ReadResult) (starts : List Bool)
    (fault : read ≠ .valid ∨ false ∈ starts) :
    attempts.foldl (checkpoint (ready read starts)) disk = disk := by
  have inactive : ready read starts = false := by
    by_cases valid : read = .valid
    · have failed : starts.all id ≠ true := by
        intro all
        have mem := fault.resolve_left (fun invalid => invalid valid)
        exact Bool.false_ne_true (List.all_eq_true.mp all false mem)
      simp [ready, failed]
    · simp [ready, valid]
  rw [inactive, inactive_keeps_disk]

end Kade.Recovery
