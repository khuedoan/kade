import Std

set_option autoImplicit false

namespace Kade.Directories

def publish {α : Type} (slot attempt : Option α) : Option α := attempt.or slot

structure Result (α : Type) where
  layout : α
  attempted : Bool
  success : Bool

def finish {α : Type} (original : α) (changed slot : Option α) (saved : Bool) : Result α :=
  match slot, changed with
  | some current, _ => ⟨current, false, true⟩
  | none, none => ⟨original, false, true⟩
  | none, some next => ⟨if saved then next else original, true, saved⟩

theorem lastLayoutWins {α : Type} (original latest : α) (earlier : List (Option α))
    (failed : Nat) (changed : Option α) (saved : Bool) :
    finish original changed
      ((earlier ++ [some latest] ++ List.replicate failed none).foldl publish none) saved =
      ⟨latest, false, true⟩ := by
  induction failed with
  | zero => simp [publish, finish]
  | succ n ih =>
    rw [List.replicate_succ', ← List.append_assoc, List.foldl_append]
    exact ih

theorem retryAfterFailure {α : Type} (original next : α) (failed : Nat) :
    finish original (some next) ((List.replicate failed none).foldl publish none) false =
      ⟨original, true, false⟩ := by
  induction failed with
  | zero => rfl
  | succ n ih =>
    rw [List.replicate_succ', List.foldl_append]
    exact ih

def writes : List (List String) := [
  [], ["fail"], ["empty"], ["first"], ["first", "fail"],
  ["fail", "first", "second", "fail"]
]

end Kade.Directories

open Kade.Directories in
def main : IO Unit := do
  for attempts in writes do
    let slot := (attempts.map fun name => if name == "fail" then none else some name).foldl publish none
    let order := if attempts.isEmpty then "-" else String.intercalate "," attempts
    for cwd in ["missing", "old", "new"] do
      let changed := if cwd == "new" then some cwd else none
      for saved in [false, true] do
        let r := finish "old" changed slot saved
        IO.println s!"{order}\t{cwd}\t{saved}\t{r.layout}\t{r.attempted}\t{r.success}"
