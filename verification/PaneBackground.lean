import Std

set_option autoImplicit false

namespace Kade.PaneBackground

def strips (w h r x y : Nat) : Nat :=
  (if r ≤ x ∧ x < w - r ∧ y < r then 1 else 0) +
  (if x < w ∧ r ≤ y ∧ y < h - r then 1 else 0) +
  (if r ≤ x ∧ x < w - r ∧ h - r ≤ y ∧ y < h then 1 else 0)

def corner (w h r x y : Nat) : Bool :=
  (x < r || w - r ≤ x) && (y < r || h - r ≤ y)

theorem partition (w h r x y : Nat) (width : 2 * r ≤ w) (height : 2 * r ≤ h)
    (insideX : x < w) (insideY : y < h) :
    strips w h r x y = if corner w h r x y then 0 else 1 := by
  simp only [strips, corner, Bool.and_eq_true, Bool.or_eq_true, decide_eq_true_eq]
  split <;> split <;> split <;> split <;> omega

def visible (scale offset width height radius cut : Nat) : String := Id.run do
  let edges := [offset, offset + width, offset + height, offset + radius,
                offset + width - radius, offset + height - radius, offset + cut]
  if edges.any (fun edge => edge * scale % 16 != 0) then return "-"
  let pixels := fun n => n * scale / 16
  let w := pixels width
  let h := pixels height
  let r := pixels radius
  let mut count := 0
  for y in [:h] do
    for x in [pixels cut:w] do
      if !corner w h r x y then count := count + 1
  return toString count

end Kade.PaneBackground

open Kade.PaneBackground in
def main : IO Unit := do
  for scale in [4, 5, 6, 8] do
    for (offset, w, h, r) in [(0, 96, 64, 16), (0, 80, 80, 40), (0, 64, 80, 32),
        (0, 80, 64, 32), (2, 84, 60, 14), (1, 84, 60, 15), (0, 88, 64, 24)] do
      for cut in [0, 1, 2, 16, 48] do
        let result := visible scale offset w h r cut
        IO.println s!"{scale}\t{offset}\t{w}\t{h}\t{r}\t{cut}\t{result}"
