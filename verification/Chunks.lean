import Std

set_option autoImplicit false

namespace Kade.Chunks

abbrev frame := 16384

structure Limits where
  minimum : Nat
  maximum : Nat

def message : Limits := ⟨frame + 1, 2097152⟩

def read {α : Type} (size : α → Nat) (limits : Limits) (ended : Bool)
    (used : Nat) : List α → Option (List α)
  | [] => if ended ∧ limits.minimum ≤ used ∧ used ≤ limits.maximum then some [] else none
  | chunk :: rest =>
    if 0 < size chunk ∧ size chunk ≤ frame ∧ used % frame = 0 ∧
        used + size chunk ≤ limits.maximum then
      (read size limits ended (used + size chunk) rest).map (chunk :: ·)
    else none

theorem accepted {α : Type} (size : α → Nat) (limits : Limits) (ended : Bool)
    (used : Nat) (chunks output : List α) (ok : read size limits ended used chunks = some output) :
    ended ∧ limits.minimum ≤ used + (chunks.map size).sum ∧
    used + (chunks.map size).sum ≤ limits.maximum ∧ output = chunks := by
  induction chunks generalizing used output with
  | nil =>
    simp only [read] at ok
    split at ok
    · simp_all
    · contradiction
  | cons chunk rest ih =>
    simp only [read] at ok
    split at ok
    · obtain ⟨tail, h, rfl⟩ := Option.map_eq_some_iff.mp ok
      simpa [Nat.add_assoc] using ih _ _ h
    · contradiction

theorem noPartialDelivery {α : Type} (size : α → Nat) (limits : Limits)
    (chunks : List α) : read size limits false 0 chunks = none := by
  cases h : read size limits false 0 chunks with
  | none => rfl
  | some output => exact absurd (accepted _ _ _ _ _ _ h).1 (by decide)

theorem shortMustBeLast (limits : Limits) (ended : Bool) (used n next : Nat)
    (rest : List Nat) (short : n < frame) :
    read id limits ended used (n :: next :: rest) = none := by
  rw [read]
  split
  · rw [read]
    split
    · simp only [id_eq, frame] at *; omega
    · rfl
  · rfl

def encode {α : Type} (bytes : List α) : List (List α) :=
  if _h : frame < bytes.length then bytes.take frame :: encode (bytes.drop frame)
  else if bytes.isEmpty then [] else [bytes]
termination_by bytes.length
decreasing_by simp [frame] at *; omega

theorem roundTrip {α : Type} (limits : Limits) (used : Nat) (bytes : List α)
    (aligned : used % frame = 0)
    (lo : limits.minimum ≤ used + bytes.length) (hi : used + bytes.length ≤ limits.maximum) :
    (read List.length limits true used (encode bytes)).map List.flatten = some bytes := by
  rw [encode]
  split
  · have take : (bytes.take frame).length = frame :=
      by rw [List.length_take, Nat.min_eq_left (by omega)]
    have head : 0 < frame ∧ frame ≤ frame ∧ used % frame = 0 ∧ used + frame ≤ limits.maximum :=
      ⟨by decide, Nat.le_refl _, aligned, by omega⟩
    rw [read, take, ite_eq_left head]
    have tail := roundTrip limits (used + frame) (bytes.drop frame)
      (by rwa [Nat.add_mod_right]) (by rw [List.length_drop]; omega)
      (by rw [List.length_drop]; omega)
    obtain ⟨parts, h, join⟩ := Option.map_eq_some_iff.mp tail
    simp [h, join]
  · split
    · simp_all [read]
    · rename_i positive
      have head : 0 < bytes.length ∧ bytes.length ≤ frame ∧ used % frame = 0 ∧
          used + bytes.length ≤ limits.maximum :=
        ⟨by simpa [List.length_pos_iff] using positive, by omega, aligned, hi⟩
      simp [read, head, lo]
termination_by bytes.length
decreasing_by simp [frame] at *; omega

end Kade.Chunks

open Kade.Chunks in
def main : IO Unit := do
  let maximum := message.maximum / frame
  for count in [0, 1, maximum - 1, maximum] do
    for tail in [[], [0], [1], [frame - 1], [3, 1], [frame]] do
      let lengths := List.replicate count frame ++ tail
      for ended in [false, true] do
        let received := (read id message ended 0 lengths).map List.sum
        let extra := String.intercalate "," (tail.map toString)
        IO.println s!"{count}\t{extra}\t{ended}\t{received.map toString |>.getD "-"}"
