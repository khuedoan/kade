import Std

set_option autoImplicit false

namespace Kade.Transfer

/-- The empty list represents the end of the stream. -/
def complete (size received : Nat) : List Nat → Bool
  | [] => received == size
  | count :: rest =>
    if received ≤ size ∧ count ≤ size - received then
      complete size (received + count) rest
    else false

theorem exactLength (size received : Nat) (chunks : List Nat) :
    complete size received chunks ↔ received + chunks.sum = size := by
  induction chunks generalizing received with
  | nil => simp [complete]
  | cons count rest ih =>
    simp only [complete, List.sum_cons]
    split
    · rw [ih, Nat.add_assoc]
    · simp only [Bool.false_eq_true, false_iff]
      omega

theorem progressBound (size received count : Nat)
    (bounded : size < UInt64.size) (valid : received ≤ size) (fits : count ≤ size - received) :
    received ≤ received + count ∧ received + count ≤ size ∧ received + count < UInt64.size := by
  omega

def previewLimit := 8 * 1024 * 1024
def downloadLimit := 16 * 1024 * 1024 * 1024

inductive Verdict where
  | tooLarge | mismatch | accept
  deriving DecidableEq

def check (limit size : Nat) (chunks : List Nat) : Verdict :=
  if limit < size then .tooLarge
  else if complete size 0 chunks then .accept
  else .mismatch

theorem acceptsExactly (limit size : Nat) (chunks : List Nat) :
    check limit size chunks = .accept ↔ size ≤ limit ∧ chunks.sum = size := by
  by_cases large : limit < size
  · simp [check, large, Nat.not_le.mpr large]
  · simp [check, large, exactLength, Nat.le_of_not_lt large]

theorem sameLength (limit size : Nat) (first second : List Nat)
    (same : first.sum = second.sum) :
    check limit size first = check limit size second := by
  simp [check, exactLength, same]

theorem previewFitsDownload (size : Nat) (chunks : List Nat)
    (ok : check previewLimit size chunks = .accept) :
    check downloadLimit size chunks = .accept := by
  rw [acceptsExactly] at ok ⊢
  exact ⟨Nat.le_trans ok.1 (by decide), ok.2⟩

def label : Verdict → String
  | .tooLarge => "limit"
  | .mismatch => "length"
  | .accept => "ok"

def examples : List (Nat × List Nat) :=
  [(UInt64.size - 1, []), (2, [1]), (0, [1]), (0, []), (1, [1]),
   (2, [1, 1, 1]), (65537, [65536, 1]), (65537, [1, 65535, 1]),
   (previewLimit, []), (previewLimit + 1, []),
   (64 * 1024 * 1024 + 1, []), (600 * 1024 * 1024, []),
   (4 * 1024 * 1024 * 1024 + 1, []),
   (downloadLimit, []), (downloadLimit + 1, []), (3, [1, 2])]

inductive State where
  | staging (bytes : Nat)
  | canceled | published | failed
  deriving DecidableEq

inductive Event where
  | received (count : Nat)
  | cancel | commit

def step (size : Nat) : State → Event → State
  | .staging bytes, .received n => .staging (bytes + n)
  | .staging _, .cancel => .canceled
  | .staging bytes, .commit =>
      if check downloadLimit size [bytes] = .accept then .published else .failed
  | state, _ => state

theorem terminal (size : Nat) (state : State) (events : List Event)
    (done : state = .canceled ∨ state = .published ∨ state = .failed) :
    events.foldl (step size) state = state := by
  induction events with
  | nil => rfl
  | cons event rest ih =>
    have fixed : step size state event = state := by
      rcases done with rfl | rfl | rfl <;> rfl
    rw [List.foldl_cons, fixed, ih]

theorem cancelBeforeCommit (size bytes : Nat) (late : List Event) :
    (Event.cancel :: late).foldl (step size) (.staging bytes) = .canceled :=
  terminal size .canceled late (Or.inl rfl)

theorem commitExactly (size bytes : Nat) (late : List Event) :
    (Event.commit :: late).foldl (step size) (.staging bytes) = .published ↔
      size ≤ downloadLimit ∧ bytes = size := by
  rw [List.foldl_cons]
  simp only [step, acceptsExactly, List.sum_cons, List.sum_nil, Nat.add_zero]
  split
  · rw [terminal size .published late (Or.inr (Or.inl rfl))]
    simp_all
  · rw [terminal size .failed late (Or.inr (Or.inr rfl))]
    simp_all

def cancelTraces : IO Unit := do
  for size in [0, 1, 65537] do
    let first := Event.received (min 1 size)
    let last := Event.received (size - 1)
    let events : List (String × List Event) := [("start", [.cancel, first, last, .commit]),
                   ("first", [first, .cancel, last, .commit]),
                   ("last", [first, last, .cancel, .commit]),
                   ("after", [first, last, .commit, .cancel])]
    for (cut, trace) in events do
      let state := trace.foldl (step size) (.staging 0)
      IO.println s!"{size}\t{cut}\t{decide (state = .published)}"

end Kade.Transfer

open Kade.Transfer in
def main (args : List String) : IO Unit := do
  if args == ["cancel"] then return ← cancelTraces
  for (size, chunks) in examples do
    let sizes := String.intercalate "," (chunks.map toString)
    let preview := label (check previewLimit size chunks)
    let download := label (check downloadLimit size chunks)
    IO.println s!"{size}\t{sizes}\t{preview}\t{download}"
