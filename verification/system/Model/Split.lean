import Std

/-!
# Divider movement and minimum pane sizes
-/

namespace Kade.Split

def scale : Nat := 1000000

def boundary (span share : Nat) : Nat := span * min share scale / scale

def divider (span share : Nat) : Nat :=
  if span > 1 then max 1 (min (span - 1) (boundary span share)) else 0

theorem both_visible (span share : Nat) (room : 1 < span) :
    0 < divider span share ∧ divider span share < span := by
  unfold divider
  split <;> omega

theorem inside (span share : Nat) : boundary span share ≤ span := by
  have := Nat.mul_le_mul_left span (Nat.min_le_right share 1000000)
  unfold boundary scale
  omega

theorem widened_product (span share : Nat) (fits : span ≤ 2147483647) :
    span * min share scale ≤ 9223372036854775807 := by
  have := Nat.mul_le_mul_left span (Nat.min_le_right share scale)
  unfold scale at *
  omega

def ratio (span pixel : Nat) : Nat :=
  if pixel = span / 2 then scale / 2 else (pixel * scale + span - 1) / span

theorem roundtrip (span pixel : Nat) (positive : 0 < span)
    (fits : span ≤ scale) (inside : pixel ≤ span) :
    boundary span (ratio span pixel) = pixel := by
  unfold boundary ratio scale at *
  split
  · change span * 500000 / 1000000 = pixel
    omega
  · have upper : (pixel * 1000000 + span - 1) / span ≤ 1000000 := by
      apply Nat.le_of_lt_succ
      rw [Nat.div_lt_iff_lt_mul positive, Nat.mul_comm 1000001]
      omega
    rw [Nat.min_eq_left upper]
    have := Nat.div_add_mod (pixel * 1000000 + span - 1) span
    have := Nat.mod_lt (pixel * 1000000 + span - 1) positive
    omega

def saved (span pixel : Nat) : Nat := max 10000 (min 990000 (ratio span pixel))

theorem saved_boundary (span pixel : Nat) (positive : 0 < span)
    (fits : span ≤ scale) (lo : span ≤ pixel * 100) (hi : pixel * 100 ≤ span * 99) :
    divider span (saved span pixel) = pixel := by
  have bounded : saved span pixel = ratio span pixel := by
    unfold saved ratio scale
    split
    · omega
    · have lower : 10000 ≤ (pixel * 1000000 + span - 1) / span := by
        rw [Nat.le_div_iff_mul_le positive, Nat.mul_comm 10000]
        omega
      have upper : (pixel * 1000000 + span - 1) / span < 990001 := by
        rw [Nat.div_lt_iff_lt_mul positive, Nat.mul_comm 990001]
        omega
      omega
  unfold divider
  rw [bounded, roundtrip span pixel positive fits (by omega)]
  split <;> omega

theorem margin (n : Int) :
    n / 10 + (if n % 10 = 0 then 0 else 1) = (n + 9) / 10 := by
  split <;> omega

def limits (n start a b : Int) : Int × Int :=
  let edge := (n + 9) / 10
  let lo := max edge a
  let hi := n - max edge b
  if lo ≤ hi then (min start lo, max start hi)
  else (min start edge, max start (n - edge))

theorem contains_start (n start a b : Int) (valid : 0 ≤ start ∧ start ≤ n) :
    let (lo, hi) := limits n start a b
    0 ≤ lo ∧ lo ≤ start ∧ start ≤ hi ∧ hi ≤ n := by
  simp only [limits]
  split <;> simp only <;> omega

def clamp (lo hi x : Int) : Int := max lo (min hi x)

def drag (n start a b delta : Int) : Int :=
  let (lo, hi) := limits n start a b
  clamp lo hi (start + delta)

theorem stationary (n start a b : Int) (valid : 0 ≤ start ∧ start ≤ n) :
    drag n start a b 0 = start := by
  have := contains_start n start a b valid
  simp only [drag, clamp] at *
  omega

theorem saturating_add (n start a b delta : Int)
    (valid : 0 ≤ start ∧ start ≤ n) (fits : n ≤ 2147483647) :
    let (lo, hi) := limits n start a b
    clamp lo hi (clamp (-2147483648) 2147483647 (start + delta)) = drag n start a b delta := by
  have := contains_start n start a b valid
  simp only [drag, clamp] at *
  omega

theorem partition (n start a b delta : Int) (valid : 0 ≤ start ∧ start ≤ n) :
    let x := drag n start a b delta
    0 ≤ x ∧ 0 ≤ n - x ∧ x + (n - x) = n := by
  have := contains_start n start a b valid
  simp only [drag, clamp] at *
  omega

theorem respects_minima (n start a b delta : Int)
    (room : max ((n + 9) / 10) a ≤ n - max ((n + 9) / 10) b)
    (alreadyFits : a ≤ start ∧ b ≤ n - start) :
    let x := drag n start a b delta
    a ≤ x ∧ b ≤ n - x := by
  simp only [drag, limits, ite_eq_left room, clamp]
  omega

theorem monotone (n start a b x y : Int) (h : x ≤ y) :
    drag n start a b x ≤ drag n start a b y := by
  simp only [drag, clamp]
  omega

def resize (leading : Bool) (span minimum start size delta : Int) : Int × Int :=
  let room := if leading then start + size else span - start
  let wanted := if leading then size - delta else size + delta
  let length := clamp (min minimum room) room wanted
  (if leading then start + size - length else start, length)

theorem fixed_edge (leading : Bool) (span minimum start size delta : Int)
    (valid : 0 ≤ start ∧ 0 < size ∧ start + size ≤ span) (positive : 0 < minimum) :
    let (x, w) := resize leading span minimum start size delta
    0 ≤ x ∧ 0 < w ∧ x + w ≤ span ∧
    (if leading then x + w = start + size else x = start) ∧
    (minimum ≤ w ∨ (if leading then x = 0 else x + w = span)) := by
  cases leading <;> simp [resize, clamp] <;> omega

end Kade.Split
