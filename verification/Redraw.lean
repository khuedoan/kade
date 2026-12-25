import Std

set_option autoImplicit false

namespace Kade.Redraw

abbrev Grid := List (Nat × Nat)

structure Hold where
  visible : Grid
  target : Grid
  returning : Bool
  deadline : Nat

def start (visible : Grid) (now : Nat) : Hold :=
  ⟨visible, [], false, now + 20000⟩

def edit (h : Hold) (target : Grid) : Hold :=
  { h with target, returning := !h.target.isEmpty && target == h.visible }

def waiting (h : Hold) (current : Grid) (now : Nat) (pending : Nat → Bool) : Bool :=
  now < h.deadline && current == h.target &&
    (h.returning || h.target.any (fun tile => pending tile.1))

theorem fixed (h : Hold) (edits : List Grid) :
    let final := edits.foldl edit h
    final.visible = h.visible ∧ final.deadline = h.deadline := by
  induction edits generalizing h with
  | nil => exact ⟨rfl, rfl⟩
  | cons next rest ih => exact ih (edit h next)

theorem expires (visible current : Grid) (edits : List Grid) (t now : Nat)
    (expired : t + 20000 ≤ now) (pending : Nat → Bool) :
    waiting (edits.foldl edit (start visible t)) current now pending = false := by
  rw [waiting, (fixed (start visible t) edits).2]
  simp [start, Nat.not_lt.mpr expired]

theorem restored (h : Hold) (edits : List Grid) (last : Grid) (sent : last ≠ [])
    (now : Nat) (pending : Nat → Bool) :
    waiting ((edits ++ [last, h.visible]).foldl edit h) h.visible now pending = true ↔
      now < h.deadline := by
  simp [List.foldl_append, waiting, edit, (fixed h edits).1, (fixed h edits).2, sent]

theorem visibleOnly (h : Hold) (target current : Grid) (now : Nat)
    (pending : Nat → Bool) (different : target ≠ h.visible) :
    waiting (edit h target) current now pending = true ↔
      now < h.deadline ∧ current = target ∧
        ∃ tile ∈ target, pending tile.1 = true := by
  by_cases active : now < h.deadline <;>
    simp [waiting, edit, different, List.any_eq_true, active]

theorem changed (h : Hold) (current : Grid) (now : Nat) (pending : Nat → Bool)
    (mismatch : current ≠ h.target) : waiting h current now pending = false := by
  simp [waiting, mismatch]

def wake (now requested deadline : Nat) : Nat :=
  min deadline (max requested (now + 16000))

theorem timely (now requested deadline : Nat) (active : now < deadline) :
    now < wake now requested deadline ∧ wake now requested deadline ≤ deadline := by
  unfold wake
  omega

end Kade.Redraw

open Kade.Redraw in
def main : IO Unit := do
  let split : Grid := [(1, 1), (2, 2)]
  let zoom : Grid := [(2, 3)]
  for edits in [1, 2, 3, 4] do
    let requests := (List.range edits).map (fun i => if i % 2 == 0 then zoom else split)
    let h := requests.foldl edit (start split 0)
    for (now, requested) in [(0, 0), (0, 17000), (3000, 100000), (4001, 0),
        (19999, 19999), (20000, 0), (20001, 40000)] do
      let hold := fun (id : Nat) => (waiting h h.target now (· == id)).toNat
      let resized := h.target.map fun tile => (tile.1, tile.2 + 10)
      let row := [edits, now, requested, wake now requested h.deadline, hold 0, hold 1, hold 2,
        (waiting h resized now (fun _ => true)).toNat]
      IO.println (String.intercalate "\t" (row.map toString))
