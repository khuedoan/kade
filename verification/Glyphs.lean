import Std

set_option autoImplicit false

namespace Kade.Glyphs

def column : List Char → Nat → Option Nat
  | [], _ => none
  | c :: cs, byte =>
    if byte = 0 then some 0
    else if byte < c.utf8Size then none
    else (column cs (byte - c.utf8Size)).map Nat.succ

def bytes (cs : List Char) := (cs.map Char.utf8Size).sum

theorem skip (c : Char) (cs : List Char) (k : Nat) :
    column (c :: cs) (c.utf8Size + k) = (column cs k).map Nat.succ := by
  have := c.utf8Size_pos
  rw [column, ite_eq_right (by omega), ite_eq_right (by omega), Nat.add_sub_cancel_left]

theorem start (before after : List Char) (c : Char) :
    column (before ++ c :: after) (bytes before) = some before.length := by
  induction before with
  | nil => simp [bytes, column]
  | cons h t ih =>
    change column (h :: (t ++ c :: after)) (h.utf8Size + bytes t) = _
    rw [skip, ih]
    rfl

theorem inside (before after : List Char) (c : Char) (offset : Nat)
    (pos : offset > 0) (lt : offset < c.utf8Size) :
    column (before ++ c :: after) (bytes before + offset) = none := by
  induction before with
  | nil => simp [bytes, column, Nat.ne_of_gt pos, lt]
  | cons h t ih =>
    change column (h :: (t ++ c :: after)) ((h.utf8Size + bytes t) + offset) = none
    rw [Nat.add_assoc, skip, ih]
    rfl

structure Cluster where
  byte : Nat
  first : Int
  origin : Int

def step (cs : List Char) (width : Nat) (previous : Option Cluster)
    (byte : Nat) (x : Int) : Option (Cluster × Int) := do
  if let some last := previous then
    if byte < last.byte then none
    if byte = last.byte then return (last, last.origin + (x - last.first))
  let col ← column cs byte
  let origin : Int := col * width
  return (⟨byte, x, origin⟩, origin)

theorem anchored (before after : List Char) (c : Char) (width : Nat) (x : Int)
    (previous : Option Cluster) (fresh : ∀ p ∈ previous, p.byte < bytes before) :
    (step (before ++ c :: after) width previous (bytes before) x).map Prod.snd =
      some (before.length * width : Nat) := by
  cases previous with
  | none => simp [step, start]
  | some p =>
    have h := fresh p rfl
    simp [step, Nat.not_lt.mpr (Nat.le_of_lt h), Nat.ne_of_gt h, start]

theorem keepsOffset (cs : List Char) (width : Nat) (last : Cluster) (x delta : Int) :
    (step cs width (some last) last.byte (x + delta)).map Prod.snd =
      (step cs width (some last) last.byte x).map (fun p => p.2 + delta) := by
  simp [step]
  omega

theorem reordered (cs : List Char) (width : Nat) (last : Cluster) (byte : Nat) (x : Int)
    (back : byte < last.byte) : step cs width (some last) byte x = none := by
  simp [step, back]

def fit (cs : List Char) (width : Nat) :
    Option Cluster → List (Nat × Int) → Option (List Int)
  | _, [] => some []
  | prev, (byte, x) :: rest => do
    let (cluster, placed) ← step cs width prev byte x
    return placed :: (← fit cs width (some cluster) rest)

def examples : List (String × List (Nat × Int)) := [
  ("abcdefg", [(0,0), (1,34), (2,67), (3,102), (4,139), (5,172), (6,205)]),
  ("é12345|", [(0,0), (2,67), (3,134), (4,201), (5,268), (6,335), (7,402)]),
  ("é===--|", [(0,0), (2,70), (5,270), (6,337), (7,404)]),
  ("a→λ", [(0,2), (1,47), (1,41), (1,52), (4,98)]),
  ("===|", [(0,-6), (0,15), (3,93)]),
  ("abc", [(1,3), (2,34)]),
  ("é|", [(1,0)]),
  ("a→λ", [(0,0), (2,50)]),
  ("a→λ", [(0,0), (3,50)]),
  ("abc", [(1,0), (0,35)]),
  ("abc", [(3,1)]),
  ("abc", [(8,5)])
]

end Kade.Glyphs

open Kade.Glyphs in
def main : IO Unit := do
  for (text, glyphs) in examples do
    for width in [4, 29, 34, 68, 160, 480] do
      let xs := fit text.toList width none glyphs
      let source := String.intercalate "," (glyphs.map fun (b, x) => s!"{b}:{x}")
      let result := xs.map (fun values => String.intercalate "," (values.map toString))
      IO.println s!"{text}\t{width}\t{source}\t{result.getD "fallback"}"
