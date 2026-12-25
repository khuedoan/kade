import Std

set_option autoImplicit false

namespace Kade.Position

structure Cursor where
  row : Nat
  used : Nat
  deriving DecidableEq

def step (rows cols : Nat) (p : Cursor) (width : Nat) : Cursor :=
  if p.used + width ≤ cols then ⟨p.row, p.used + width⟩
  else ⟨min rows (p.row + 1), width⟩

def report (cols : Nat) (p : Cursor) := (p.row, min cols (p.used + 1))

theorem bounded (rows cols : Nat) (p : Cursor) (width : Nat)
    (row : 1 ≤ p.row ∧ p.row ≤ rows) (fits : width ≤ cols) :
    let q := step rows cols p width
    1 ≤ q.row ∧ q.row ≤ rows ∧ q.used ≤ cols := by
  simp only [step]
  split <;> simp only <;> omega

theorem combine (rows cols : Nat) (p : Cursor) (inside : p.used ≤ cols) :
    step rows cols p 0 = p := by simp [step, inside]

theorem delayedWrap (rows cols : Nat) (p : Cursor) (width : Nat)
    (full : p.used = cols) (positive : 0 < width) :
    report cols p = (p.row, cols) ∧
    step rows cols p width = ⟨min rows (p.row + 1), width⟩ := by
  simp [report, step, full]
  omega

theorem wideAtEdge (rows cols : Nat) (p : Cursor) (oneLeft : p.used + 1 = cols) :
    step rows cols p 2 = ⟨min rows (p.row + 1), 2⟩ := by
  simp [step, ← oneLeft]

theorem validReply (rows cols : Nat) (p : Cursor) (widths : List Nat)
    (positive : 0 < cols) (row : 1 ≤ p.row ∧ p.row ≤ rows)
    (fits : ∀ w ∈ widths, w ≤ cols) :
    let (y, x) := report cols (widths.foldl (step rows cols) p)
    1 ≤ y ∧ y ≤ rows ∧ 1 ≤ x ∧ x ≤ cols := by
  induction widths generalizing p with
  | nil =>
    simp only [List.foldl_nil, report]
    omega
  | cons w ws ih =>
    simp only [List.foldl_cons]
    obtain ⟨low, high, _⟩ := bounded rows cols p w row (fits w (by simp))
    exact ih _ ⟨low, high⟩ (fun v h => fits v (List.mem_cons_of_mem _ h))

end Kade.Position

open Kade.Position in
def main : IO Unit := do
  for (rows, cols, row, col) in [(6, 16, 5, 9), (5, 16, 5, 15), (5, 16, 3, 16),
                                (5, 16, 3, 15), (5, 16, 5, 16), (5, 16, 2, 14)] do
    for text in ["a", "界", "é", "界é", "éx", "界界", "x界é"] do
      let widths := text.toList.map fun c => if c = '界' then 2 else if c.toNat = 0x301 then 0 else 1
      let p := widths.foldl (step rows cols) ⟨row, col - 1⟩
      let (y, x) := report cols p
      IO.println s!"{rows}\t{cols}\t{row}\t{col}\t{text}\t{y}\t{x}"
