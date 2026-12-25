import Std

set_option autoImplicit false

namespace Kade.Viewport

def limitDimension (bound n : Nat) : Nat := min bound (max 1 n)

theorem preserveDimension (bound n : Nat) (ok : 0 < n ∧ n ≤ bound) :
    limitDimension bound n = n := by
  unfold limitDimension
  omega

theorem sizeRoundTrip (n : Nat) (fits : n ≤ 65535) :
    n / 256 < 256 ∧ n % 256 < 256 ∧ n / 256 * 256 + n % 256 = n := by
  omega

def cellExtent (pixels cells : Nat) : Option Nat :=
  let size := pixels / cells
  if cells > 0 ∧ pixels % cells = 0 ∧ 0 < size ∧ size ≤ 65535 then some size else none

theorem validExtent (pixels cells size : Nat) (valid : cellExtent pixels cells = some size) :
    0 < cells ∧ cells * size = pixels ∧ 0 < size ∧ size ≤ 65535 := by
  simp only [cellExtent] at valid
  split at valid
  · rename_i h
    obtain ⟨pos, exactSize, lo, hi⟩ := h
    have eq := Nat.mod_add_div pixels cells
    simp only [exactSize, Nat.zero_add] at eq
    cases valid
    exact ⟨pos, eq, lo, hi⟩
  · contradiction

theorem extentRoundTrip (cells size : Nat) (count : 0 < cells ∧ cells ≤ 65535)
    (bounds : 0 < size ∧ size ≤ 65535) :
    size * cells ≤ 4294967295 ∧ cellExtent (size * cells) cells = some size := by
  constructor
  · exact Nat.le_trans (Nat.mul_le_mul bounds.2 count.2) (by decide)
  · simp [cellExtent, Nat.mul_div_cancel _ count.1, count.1, bounds]

inductive Change where
  | resize (cols : Nat)
  | progress (count : Nat)
  | applied
  | ready

structure View where
  generation : Nat := 0
  size : Option Nat := none
  progress : Option Nat := none
  applied : Bool := false
  ready : Bool := false

def update (g : Nat) (v : View) (action : Change) : View :=
  let current := if v.generation = g then v else { generation := g }
  match action with
  | .resize cols => { current with size := some cols }
  | .progress count => { current with progress := some count }
  | .applied => { current with applied := true }
  | .ready => { current with ready := true }

def sizeOfChange : Change → Option Nat
  | .resize cols => some cols
  | _ => none

def progressOfChange : Change → Option Nat
  | .progress count => some count
  | _ => none

def finishes : Change → Bool
  | .applied => true
  | _ => false

theorem latestSize (g : Nat) (v : View) (active : v.generation = g) (xs : List Change) :
    (xs.foldl (update g) v).size = (xs.filterMap sizeOfChange).getLast?.or v.size := by
  induction xs generalizing v with
  | nil => rfl
  | cons x xs ih =>
    rw [List.foldl_cons, ih (update g v x) (by cases x <;> simp [update, active])]
    cases x <;> simp [update, active, sizeOfChange, List.getLast?_cons]

theorem latestProgress (g : Nat) (v : View) (active : v.generation = g) (xs : List Change) :
    (xs.foldl (update g) v).progress = (xs.filterMap progressOfChange).getLast?.or v.progress := by
  induction xs generalizing v with
  | nil => rfl
  | cons x xs ih =>
    rw [List.foldl_cons, ih (update g v x) (by cases x <;> simp [update, active])]
    cases x <;> simp [update, active, progressOfChange, List.getLast?_cons]

theorem appliedSurvives (g : Nat) (v : View) (active : v.generation = g) (xs : List Change) :
    (xs.foldl (update g) v).applied = (v.applied || xs.any finishes) := by
  induction xs generalizing v with
  | nil => simp
  | cons x xs ih =>
    rw [List.foldl_cons, ih (update g v x) (by cases x <;> simp [update, active])]
    cases x <;> simp [update, active, finishes]

def enablesControl : Change → Bool
  | .ready => true
  | _ => false

theorem requestAfterScreen (g : Nat) (v : View) (active : v.generation = g) (xs : List Change) :
    (xs.foldl (update g) v).ready = (v.ready || xs.any enablesControl) := by
  induction xs generalizing v with
  | nil => simp
  | cons x xs ih =>
    rw [List.foldl_cons, ih (update g v x) (by cases x <;> simp [update, active])]
    cases x <;> simp [update, active, enablesControl]

theorem freshAfterReconnect (g : Nat) (v : View) (changed : v.generation ≠ g)
    (action : Change) :
    update g v action = update g { generation := g } action := by
  simp [update, changed]

structure Queue where
  messages : Nat
  reading : Bool
  pending : Bool

inductive Step where
  | key | publish | receive | take

def step (capacity : Nat) (q : Queue) : Step → Queue
  | .key => { q with messages := min capacity (q.messages + 1) }
  | .publish => { q with pending := true, messages :=
      if q.pending then q.messages else min capacity (q.messages + 1) }
  | .receive =>
      if q.messages > 0 && !q.reading
      then { q with messages := q.messages - 1, reading := true } else q
  | .take => if q.reading then { q with reading := false, pending := false } else q

def scheduled (q : Queue) : Prop := q.pending → q.reading ∨ 0 < q.messages

theorem noLostWake (capacity : Nat) (positive : 0 < capacity) (q : Queue)
    (ready : scheduled q) (trace : List Step) :
    scheduled (trace.foldl (step capacity) q) := by
  induction trace generalizing q with
  | nil => exact ready
  | cons x xs ih =>
    apply ih
    cases q with
    | mk messages reading pending =>
      cases x <;> cases reading <;> cases pending <;>
        simp_all [scheduled, step] <;> first | omega | split <;> simp_all

inductive Interest where
  | request (key : Nat)
  | take
  | release

def pending (key : Option Nat) : Interest → Option Nat
  | .request k => some k
  | .take => key
  | .release => none

theorem cancelBeforeReady (xs : List Interest) (k : Option Nat) :
    (xs ++ [Interest.release]).foldl pending k = none := by
  simp [List.foldl_append, pending]

theorem noEarlyTake (xs : List Interest) (k : Option Nat) :
    (xs ++ [Interest.take]).foldl pending k = xs.foldl pending k := by
  simp [List.foldl_append, pending]

theorem latestRequest (xs : List Interest) (key : Nat) (k : Option Nat) :
    (xs ++ [Interest.request key]).foldl pending k = some key := by
  simp [List.foldl_append, pending]

def rejoin (shown active : Nat) (key : Option Nat) : Option Nat :=
  if shown != 0 && shown == active then key else none

theorem delayedScreen (old active : Nat) (late : old < active)
    (before after : List Interest) (initial : Option Nat) :
    let key := before.foldl pending initial
    rejoin old active key = none ∧
      rejoin active active (after.foldl pending key) = (before ++ after).foldl pending initial := by
  simp [rejoin, Nat.ne_of_lt late, Nat.ne_of_gt (Nat.zero_lt_of_lt late), List.foldl_append]

end Kade.Viewport

open Kade.Viewport in
def main (args : List String) : IO Unit := do
  if args == ["requests"] then
    let commands := ["r", "t", "x"]
    for a in commands do
      for b in "" :: commands do
        for c in "" :: commands do
          if b.isEmpty && !c.isEmpty then continue
          let steps := a ++ b ++ c
          let requests := steps.toList.zipIdx.map fun (ch, i) =>
            if ch == 'r' then Interest.request (i+1)
            else if ch == 't' then Interest.take else Interest.release
          let key := (rejoin 1 1 (requests.foldl pending none)).getD 0
          IO.println s!"{steps}\t{key}"
    return
  if args == ["cells"] then
    for count in [0, 1, 24, 80, 300, 600, 65535] do
      for pixels in [0, 1, count * 9, count * 19, count * 19 + 1,
                     count * 65535, count * 65536, 4294967295].eraseDups do
        IO.println s!"{count}\t{pixels}\t{(cellExtent pixels count).getD 0}"
    return
  let traces := ["g", "a", "ab", "gb", "bga", "agbg", "rg", "argb", "gabr", "p", "pq", "pgaq", "pbrqg"]
  for old in traces do
    for next in "" :: traces do
      let mut view : View := {}
      let mut wakes := ""
      for (g, trace) in [(1, old), (2, next)] do
        for c in trace.toList do
          wakes := wakes ++ if view.generation != g then "+" else "-"
          let change := if c == 'g' then Change.applied
            else if c == 'r' then Change.ready
            else if c == 'p' then Change.progress 0
            else if c == 'q' then Change.progress 16
            else Change.resize (if c == 'a' then 80 else 180)
          view := update g view change
      for writer in [1, 2] do
        let last := if writer = view.generation then view else {}
        let size := last.size.getD 0
        let progress := (last.progress.map toString).getD "-"
        let ack := if last.applied then 1 else 0
        let request := if last.ready then 1 else 0
        IO.println s!"{old}/{next}\t{wakes}\t{writer}\t{size}\t{progress}\t{ack}\t{request}"
