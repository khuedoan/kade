import Std

set_option autoImplicit false

namespace Kade.Preedit

-- GPUI indexes the marked text in UTF-16 code units. A Rust slice uses bytes.
def width (c : Char) : Nat := if c.toNat < 0x10000 then 1 else 2

def units (cs : List Char) : Nat := (cs.map width).sum

def bytes (cs : List Char) : Nat := (cs.map Char.utf8Size).sum

theorem positive (c : Char) : 0 < width c := by
  unfold width
  split <;> decide

def cut : List Char → Nat → Option (List Char × List Char)
  | [], n => if n = 0 then some ([], []) else none
  | c :: cs, n =>
    if n = 0 then some ([], c :: cs)
    else if n < width c then none
    else (cut cs (n - width c)).map fun (left, right) => (c :: left, right)

theorem skip (c : Char) (cs : List Char) (n : Nat) :
    cut (c :: cs) (width c + n) =
      (cut cs n).map fun (left, right) => (c :: left, right) := by
  have := positive c
  rw [cut, ite_eq_right (by omega), ite_eq_right (by omega), Nat.add_sub_cancel_left]

theorem boundary (left right : List Char) :
    cut (left ++ right) (units left) = some (left, right) := by
  induction left with
  | nil => cases right <;> simp [cut, units]
  | cons c cs ih =>
    change cut (c :: (cs ++ right)) (width c + units cs) = _
    rw [skip, ih]
    rfl

theorem surrogate (left right : List Char) (c : Char) (pair : width c = 2) :
    cut (left ++ c :: right) (units left + 1) = none := by
  induction left with
  | nil => simp [cut, units, pair]
  | cons h t ih =>
    change cut (h :: (t ++ c :: right)) ((width h + units t) + 1) = none
    rw [Nat.add_assoc, skip, ih]
    rfl

theorem pastEnd (cs : List Char) (n : Nat) :
    cut cs (units cs + n + 1) = none := by
  induction cs with
  | nil => simp [cut, units]
  | cons c cs ih =>
    change cut (c :: cs) (width c + units cs + n + 1) = none
    rw [Nat.add_assoc, Nat.add_assoc, skip, ← Nat.add_assoc, ih]
    rfl

def edit (cs : List Char) (first last : Nat) (insert : List Char) :
    Option (Nat × Nat × List Char) := do
  guard (first ≤ last)
  let (left, rest) ← cut cs first
  let (removed, right) ← cut rest (last - first)
  return (bytes left, bytes left + bytes removed, left ++ insert ++ right)

theorem reversed (cs insert : List Char) (first last : Nat) (h : last < first) :
    edit cs first last insert = none := by
  simp [edit, guard, Nat.not_le.mpr h]

theorem replace (left removed right insert : List Char) :
    edit (left ++ (removed ++ right)) (units left) (units left + units removed) insert =
      some (bytes left, bytes left + bytes removed, left ++ insert ++ right) := by
  simp [edit, guard, boundary]

inductive Draft where
  | empty | visible | hidden
  deriving DecidableEq

inductive Change where
  | mark (noEcho : Bool)
  | mode (samePane noEcho : Bool)
  | clear
  deriving DecidableEq

def observe (draft : Draft) : Change → Draft
  | .clear => .empty
  | .mark noEcho => if noEcho || draft == .hidden then .hidden else .visible
  | .mode here noEcho =>
    if here && noEcho && draft != .empty then .hidden else draft

theorem privateUntilClear (changes : List Change) (kept : Change.clear ∉ changes) :
    changes.foldl observe .hidden = .hidden := by
  induction changes with
  | nil => rfl
  | cons head tail ih =>
    simp only [List.mem_cons, not_or] at kept
    have hidden : observe .hidden head = .hidden := by
      cases head <;> simp_all [observe]
    rw [List.foldl_cons, hidden, ih kept.2]

theorem otherPane (d : Draft) (mode : Bool) :
    observe d (.mode false mode) = d := by
  simp [observe]

theorem afterClear (d : Draft) :
    observe (observe d .clear) (.mark false) = .visible := by
  rfl

def label : Draft → String
  | .empty => "empty"
  | .visible => "visible"
  | .hidden => "hidden"

end Kade.Preedit

open Kade.Preedit in
def main (args : List String) : IO Unit := do
  if args == ["privacy"] then
    let events : List (String × Change) := [
      ("mark", .mark false), ("mark-private", .mark true), ("clear", .clear),
      ("echo", .mode true false), ("hide", .mode true true),
      ("other-echo", .mode false false), ("other-hide", .mode false true)]
    for draft in [Draft.empty, .visible, .hidden] do
      for (name, event) in events do
        IO.println s!"{label draft}\t{name}\t{label (observe draft event)}"
    return
  for text in ["", "a😀猫z", "é🦀", "🇻🇳", "𝄞é"] do
    let cs := text.toList
    for first in [:units cs + 2] do
      for last in [:units cs + 2] do
        let result := match edit cs first last "犬𝗔".toList with
          | none => "-"
          | some (a, b, output) => s!"{a}:{b}:{String.ofList output}"
        IO.println s!"{text}\t{first}\t{last}\t{result}"
