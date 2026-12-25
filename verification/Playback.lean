import Std

set_option autoImplicit false

namespace Kade.Playback

def advance (frames index loops : Nat) : Option (Nat × Nat) :=
  if index + 1 < frames then some (index + 1, loops)
  else if loops = 1 then none
  else some (0, loops - 1)

theorem infinite (frames index : Nat) (valid : index < frames) :
    ∃ next, advance frames index 0 = some (next, 0) ∧ next < frames := by
  unfold advance
  split <;> simp <;> omega

theorem finite (frames index loops : Nat) (valid : index < frames) (positive : 0 < loops) :
    match advance frames index loops with
    | none => index + 1 = frames ∧ loops = 1
    | some (next, left) =>
      next < frames ∧ 0 < left ∧ frames * left - next + 1 = frames * loops - index := by
  have bound := Nat.mul_le_mul_left frames positive
  rw [Nat.mul_one] at bound
  by_cases middle : index + 1 < frames
  · simp [advance, middle]
    omega
  by_cases last : loops = 1
  · simp [advance, middle, last]
    omega
  simp [advance, middle, last, Nat.mul_sub]
  omega

def stopsAfter (frames index loops : Nat) : Nat → Prop
  | 0 => advance frames index loops = none
  | n + 1 => ∃ next left, advance frames index loops = some (next, left) ∧
      stopsAfter frames next left n

theorem exactLength (frames index loops n : Nat) (valid : index < frames)
    (positive : 0 < loops) (length : frames * loops - index = n + 1) :
    stopsAfter frames index loops n := by
  induction n generalizing index loops with
  | zero =>
    have h := finite frames index loops valid positive
    cases step : advance frames index loops with
    | none => exact step
    | some pair =>
      obtain ⟨next, left⟩ := pair
      rw [step] at h
      obtain ⟨inside, nonzero, count⟩ := h
      have bound := Nat.mul_le_mul_left frames nonzero
      rw [Nat.mul_one] at bound
      omega
  | succ n ih =>
    have h := finite frames index loops valid positive
    cases step : advance frames index loops with
    | none =>
      rw [step] at h
      obtain ⟨last, one⟩ := h
      rw [one, Nat.mul_one] at length
      omega
    | some pair =>
      obtain ⟨next, left⟩ := pair
      rw [step] at h
      obtain ⟨inside, nonzero, count⟩ := h
      exact ⟨next, left, step, ih next left inside nonzero (by omega)⟩

end Kade.Playback

def main : IO Unit := do
  for frames in [2, 3, 120] do
    for loops in [0, 1, 2, 4294967295] do
      for index in [0, frames - 1] do
        let result := match Kade.Playback.advance frames index loops with
          | none => "stop"
          | some (next, left) => s!"{next} {left}"
        IO.println s!"{frames}\t{index}\t{loops}\t{result}"
