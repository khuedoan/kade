import Std

set_option autoImplicit false

namespace Kade.Retention

variable {α : Type} (fits : List α → Prop) [DecidablePred fits]

def keep : List α → List α
  | [] => []
  | x :: xs => if fits (x :: xs) then x :: xs else keep xs

theorem bounded (empty : fits []) (xs : List α) :
    keep fits xs <:+ xs ∧ fits (keep fits xs) := by
  induction xs with
  | nil => exact ⟨List.suffix_refl _, empty⟩
  | cons x xs ih =>
    rw [keep]
    split
    · exact ⟨List.suffix_refl _, by assumption⟩
    · exact ⟨ih.1.trans (List.suffix_cons x xs), ih.2⟩

theorem longest (xs ys : List α) (suffix : ys <:+ xs) (bound : fits ys) :
    ys <:+ keep fits xs := by
  induction xs with
  | nil => exact suffix
  | cons x xs ih =>
    rw [keep]
    split
    · exact suffix
    · rcases List.suffix_cons_iff.mp suffix with rfl | h
      · contradiction
      · exact ih h

end Kade.Retention

namespace Kade.Scrollback

abbrev limit := 65536
abbrev frame := 16384
def marker := "\r\n[Kade restored previous output]\r\n".toList

def bytes (xs : List Char) : Nat := (xs.map Char.utf8Size).sum

@[simp] theorem bytes_append (xs ys : List Char) :
    bytes (xs ++ ys) = bytes xs + bytes ys := by simp [bytes]

abbrev retain (room : Nat) := Retention.keep (fun xs => bytes xs ≤ room)

theorem fits (room : Nat) (xs : List Char) :
    retain room xs <:+ xs ∧ bytes (retain room xs) ≤ room :=
  Retention.bounded _ (Nat.zero_le room) xs

theorem reserveEnd (room : Nat) (xs ys : List Char) (bound : bytes ys ≤ room) :
    retain room (xs ++ ys) = retain (room - bytes ys) xs ++ ys := by
  induction xs with
  | nil => cases ys <;> simp_all [retain, Retention.keep]
  | cons c cs ih =>
    unfold retain at *
    rw [List.cons_append, Retention.keep, Retention.keep]
    have h : bytes (c :: (cs ++ ys)) = bytes (c :: cs) + bytes ys :=
      bytes_append (c :: cs) ys
    split <;> split <;> first | rfl | exact ih | omega

def control (c : Char) : Prop := c.toNat < 32 ∨ (127 ≤ c.toNat ∧ c.toNat ≤ 159)

instance (c : Char) : Decidable (control c) := by unfold control; infer_instance

def render (c : Char) : List Char :=
  if c = '\n' then ['\r', '\n'] else if control c then [] else [c]

def display (xs : List Char) := (retain limit xs).flatMap render ++ marker

def safe (c : Char) : Prop := c = '\r' ∨ c = '\n' ∨ ¬control c

theorem plainText (xs : List Char) (c : Char) (member : c ∈ display xs) : safe c := by
  rcases List.mem_append.mp member with printed | fixed
  · obtain ⟨d, _, emitted⟩ := List.mem_flatMap.mp printed
    unfold render at emitted
    split at emitted
    · simp at emitted; exact emitted.imp_right Or.inl
    · split at emitted <;> simp_all [safe]
  · have h : ∀ c ∈ marker, c = '\r' ∨ c = '\n' ∨ ¬control c := by decide
    exact h c fixed

theorem expansion (xs : List Char) : bytes (xs.flatMap render) ≤ 2 * bytes xs := by
  induction xs with
  | nil => simp [bytes]
  | cons c cs ih =>
    have step : bytes (render c) ≤ 2 * c.utf8Size := by
      unfold render
      split
      · subst c; decide
      · split <;> simp [bytes] <;> omega
    have h : bytes (c :: cs) = c.utf8Size + bytes cs := by simp [bytes]
    rw [List.flatMap_cons, bytes_append, h]
    omega

theorem startup (xs : List Char) : (bytes (display xs) + frame - 1) / frame ≤ 9 := by
  have fixed : bytes marker = 35 := by decide
  have := (fits limit xs).2
  have := expansion (retain limit xs)
  unfold display
  rw [bytes_append, fixed]
  unfold limit frame at *
  omega

end Kade.Scrollback

namespace Kade.Replay

abbrev maxSequence := 2^64 - 1
abbrev maxGeneration := 2^128 - 1

structure Window (α : Type) where
  generation : Nat
  next : Nat
  frames : List α

variable {α : Type} (size : α → Nat)

def fits (xs : List α) : Prop :=
  xs.length ≤ 256 ∧ (xs.map size).sum ≤ 256 * 1024

instance (xs : List α) : Decidable (fits size xs) := by unfold fits; infer_instance

def successor (g : Nat) := if g = maxGeneration then 0 else g + 1

def push (w : Window α) (x : α) : Window α :=
  if w.next = maxSequence then ⟨successor w.generation, 0, []⟩
  else { w with next := w.next + 1, frames := Retention.keep (fits size) (w.frames ++ [x]) }

def after (w : Window α) (g seq : Nat) : Option (List α) :=
  let base := w.next - w.frames.length
  if g = w.generation ∧ base ≤ seq ∧ seq ≤ w.next then some (w.frames.drop (seq - base))
  else none

def valid (w : Window α) : Prop :=
  w.frames.length ≤ w.next ∧ w.next ≤ maxSequence ∧ fits size w.frames

theorem pushValid (w : Window α) (x : α) (h : valid size w) : valid size (push size w x) := by
  unfold push
  split
  · simp [valid, fits]
  · have kept := Retention.bounded (fits size) (by simp [fits]) (w.frames ++ [x])
    have length := kept.1.length_le
    simp only [List.length_append, List.length_singleton] at length
    simp only [valid] at *
    exact ⟨by omega, by omega, kept.2⟩

theorem rollover (w : Window α) (x : α) (seq : Nat) (h : w.next = maxSequence) :
    after (push size w x) w.generation seq = none := by
  have changed : w.generation ≠ successor w.generation := by
    unfold successor
    split <;> unfold maxGeneration at * <;> omega
  simp [after, push, h, changed]

theorem accepted (w : Window α) (g seq : Nat) :
    (after w g seq).isSome = true ↔
      g = w.generation ∧ w.next - w.frames.length ≤ seq ∧ seq ≤ w.next := by
  simp [after]

def represents (w : Window α) (all : List α) : Prop :=
  w.next = all.length ∧ w.frames <:+ all

theorem append (w : Window α) (x : α) (all : List α)
    (h : represents w all) (room : w.next ≠ maxSequence) :
    represents (push size w x) (all ++ [x]) := by
  obtain ⟨count, discarded, rfl⟩ := h
  have kept := Retention.bounded (fits size) (by simp [fits]) (w.frames ++ [x])
  simp only [represents, push, ite_eq_right room]
  refine ⟨by simp [count, Nat.add_assoc], kept.1.trans ?_⟩
  exact ⟨discarded, by simp⟩

theorem exactReplay (w : Window α) (all out : List α) (g seq : Nat)
    (history : represents w all) (h : after w g seq = some out) :
    out = all.drop seq ∧ out.length = w.next - seq := by
  obtain ⟨count, dropped, rfl⟩ := history
  rw [List.length_append] at count
  simp only [after, count, Nat.add_sub_cancel_right] at h
  split at h
  · rename_i bounds
    cases h
    rw [List.drop_append, List.drop_eq_nil_of_le bounds.2.1, List.nil_append, List.length_drop]
    exact ⟨rfl, by omega⟩
  · contradiction

theorem replayBound (size : α → Nat) (w : Window α) (g seq : Nat) (out : List α)
    (h : valid size w) (ok : after w g seq = some out) : fits size out := by
  simp only [after] at ok
  split at ok
  · cases ok
    have suffix := List.drop_suffix (seq - (w.next - w.frames.length)) w.frames
    obtain ⟨_, _, lengths, total⟩ := h
    have count := Nat.le_trans suffix.length_le lengths
    refine ⟨count, ?_⟩
    obtain ⟨discarded, hs⟩ := suffix
    rw [← hs, List.map_append, List.sum_append] at total
    omega
  · contradiction

def traces : IO Unit := do
  let cases : List (List (Nat × Nat)) := [
    [], [(1, 0)], [(3, 4), (1, 7)], [(255, 1)], [(256, 1)], [(257, 1)],
    [(255, 1), (3, 0)], [(15, 16384)], [(16, 16384)], [(17, 16384)],
    [(1, 1), (16, 16384)], [(16, 16384), (1, 1)], [(240, 1), (16, 16384)],
    [(240, 1024), (1, 16384), (1, 16384)], [(16, 16384), (257, 4)]
  ]
  for runs in cases do
    let frames := runs.flatMap fun (n, bytes) => List.replicate n bytes
    let w := frames.foldl (push id) ⟨0, 0, []⟩
    let code := if runs.isEmpty then "-" else
      String.intercalate "," (runs.map fun (n, bytes) => s!"{n}x{bytes}")
    let start := w.next - w.frames.length
    IO.println s!"{code}\t{start}\t{w.next}\t{w.frames.sum}"

end Kade.Replay

open Kade.Scrollback in
def main (args : List String) : IO Unit := do
  if args == ["replay"] then return ← Kade.Replay.traces
  let codes := fun (text : List Char) =>
    if text.isEmpty then "-" else String.intercalate "," (text.map fun c => toString c.toNat)
  for source in ["aé界🙂z", "x\r\ny\t\x1b]52;\x07", "a\x00b\x1fc\x7fd\x80e\x9bf\x9fg "] do
    for room in [:bytes source.toList + 2] do
      let tail := retain room source.toList
      IO.println s!"{codes source.toList}\t{limit - room}\t{codes (tail.flatMap render)}"
