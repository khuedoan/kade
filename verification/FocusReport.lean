import Std

set_option autoImplicit false

namespace Kade.FocusReport

structure View where
  owner : Nat
  enabled : Bool

structure Gate where
  view : View
  generation : Nat

def advance (g : Gate) (next : View) : Gate :=
  if next.enabled ∧ next.owner = g.view.owner then ⟨next, g.generation⟩
  else ⟨next, g.generation + 1⟩

def issue (g : Gate) (sender : Nat) : Option Nat :=
  if g.view.enabled ∧ sender = g.view.owner then some g.generation else none

theorem monotone (g : Gate) (changes : List View) :
    g.generation ≤ (changes.foldl advance g).generation := by
  induction changes generalizing g with
  | nil => simp
  | cons next rest ih =>
    apply Nat.le_trans _ (ih (advance g next))
    unfold advance
    split <;> simp

theorem uninterrupted (g : Gate) (changes : List View) :
    (changes.foldl advance g).generation = g.generation ↔
      ∀ v ∈ changes, v.enabled ∧ v.owner = g.view.owner := by
  induction changes generalizing g with
  | nil => simp
  | cons next rest ih =>
    rw [List.foldl_cons, List.forall_mem_cons]
    by_cases valid : next.enabled ∧ next.owner = g.view.owner
    · have same := ih ⟨next, g.generation⟩
      simpa [advance, valid.1, valid.2] using same
    · have later := monotone (advance g next) rest
      have step : (advance g next).generation = g.generation + 1 := by
        simp [advance, valid]
      rw [step] at later
      exact iff_of_false (by omega) (fun h => valid h.1)

theorem deliver (g : Gate) (sender : Nat) (changes : List View) :
    issue g sender = some (changes.foldl advance g).generation ↔
      (g.view.enabled ∧ sender = g.view.owner) ∧
      ∀ v ∈ changes, v.enabled ∧ v.owner = g.view.owner := by
  unfold issue
  split
  · rename_i valid
    rw [Option.some.injEq, eq_comm, uninterrupted]
    simp [valid]
  · rename_i invalid
    simp [invalid]

def change (g : Gate) (c : Char) : Gate :=
  advance g (match c with
    | 'a' => {g.view with owner := 0}
    | 'b' => {g.view with owner := 1}
    | 'e' => {g.view with enabled := true}
    | _ => {g.view with enabled := false})

end Kade.FocusReport

open Kade.FocusReport in
def main : IO Unit := do
  for enabled in [false, true] do
    let start : Gate := ⟨⟨0, enabled⟩, 0⟩
    for sender in [0, 1] do
      for trace in ["-", "a", "b", "ba", "e", "d", "de", "ee", "bdea", "aeba", "edae"] do
        let final := if trace == "-" then start else trace.toList.foldl change start
        let send := issue start sender == some final.generation
        IO.println s!"{enabled}\t{sender}\t{trace}\t{final.view.owner}\t{send}"
