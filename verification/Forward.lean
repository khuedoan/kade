import Std

set_option autoImplicit false

namespace Kade.Forward

inductive Entry where
  | absent | file | link | socket (token : Nat)

def release : Entry → Nat → Entry
  | .socket token, owner => if token = owner then .absent else .socket token
  | entry, _ => entry

theorem absentStaysAbsent (owners : List Nat) :
    owners.foldl release .absent = .absent := by
  induction owners with
  | nil => rfl
  | cons _ _ ih => exact ih

theorem foreignEntriesSurvive (owners : List Nat) :
    owners.foldl release .file = .file ∧ owners.foldl release .link = .link := by
  induction owners with
  | nil => exact ⟨rfl, rfl⟩
  | cons _ _ ih => exact ih

theorem socketLifetime (owners : List Nat) (token : Nat) :
    owners.foldl release (.socket token) =
      if token ∈ owners then .absent else .socket token := by
  induction owners with
  | nil => simp
  | cons owner rest ih =>
    by_cases same : token = owner
    · subst owner
      simp [release, absentStaysAbsent]
    · simp [release, same, ih]

def kind : Entry → String
  | .absent => "absent"
  | .file => "file"
  | .link => "link"
  | .socket _ => "socket"

end Kade.Forward

open Kade.Forward in
def main : IO Unit := do
  let entries := [("old", Entry.socket 1), ("new", .socket 2), ("file", .file),
                  ("link", .link), ("absent", .absent)]
  for (name, entry) in entries do
    for first in [1, 2] do
      let next := release entry first
      let finalEntry := release next (3 - first)
      IO.println s!"{name}\t{first}\t{kind next}\t{kind finalEntry}"
