import Std

set_option autoImplicit false

namespace Kade.Paste

variable {α : Type}

def push (limit : Nat) (queue : Option (List α)) (key : α) : Option (List α) := do
  let keys ← queue
  if keys.length < limit then some (keys ++ [key]) else none

theorem overflow (limit : Nat) (xs : List α) :
    xs.foldl (push limit) none = none := by
  induction xs with
  | nil => rfl
  | cons _ _ ih => exact ih

theorem record (limit : Nat) (keys xs : List α) (ok : keys.length ≤ limit) :
    xs.foldl (push limit) (some keys) =
      if keys.length + xs.length ≤ limit then some (keys ++ xs) else none := by
  induction xs generalizing keys with
  | nil => simp [ok]
  | cons x xs ih =>
    rw [List.foldl_cons]
    by_cases more : keys.length < limit
    · have fits : (keys ++ [x]).length ≤ limit := by simp; omega
      rw [show push limit (some keys) x = some (keys ++ [x]) by simp [push, more]]
      rw [ih _ fits]
      simp [Nat.add_assoc, Nat.add_comm 1]
    · have full : ¬ keys.length + (x :: xs).length ≤ limit := by simp; omega
      rw [show push limit (some keys) x = none by simp [push, more], overflow]
      simp only [full, ite_false]

def deliver (limit : Nat) (paste : Option α) (xs : List α) : Option (List α) :=
  (xs.foldl (push limit) (some [])).map (paste.toList ++ ·)

theorem order (limit : Nat) (paste : Option α) (xs : List α) :
    deliver limit paste xs =
      if xs.length ≤ limit then some (paste.toList ++ xs) else none := by
  unfold deliver
  rw [record limit [] xs (by simp)]
  simp

theorem enterFollowsPath (limit : Nat) (path enter : α) (xs : List α)
    (fits : xs.length < limit) :
    deliver limit (some path) (enter :: xs) = some (path :: enter :: xs) := by
  have ok : (enter :: xs).length ≤ limit := by simp; omega
  simp only [order, ok, ite_true]
  rfl

end Kade.Paste

open Kade.Paste in
def main : IO Unit := do
  for path in [none, some "path"] do
    for n in [0, 1, 2, 5, 255, 256, 257, 258, 1024] do
      let keys := (List.range n).map fun i => if i == 0 then "enter" else toString i
      let result := (deliver 256 path keys).map (String.intercalate ",")
      IO.println s!"{path.isSome}\t{n}\t[{result.getD "overflow"}]"
