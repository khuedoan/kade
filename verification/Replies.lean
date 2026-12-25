import Std

set_option autoImplicit false

namespace Kade.Replies

inductive Reply where
  | size (rows cols : Nat)
  | cursor
  | status
  deriving DecidableEq

def size : Reply → Bool
  | .size .. => true
  | _ => false

def ordinary (q : List Reply) := q.filter fun r => !size r

def cost : Reply → Nat
  | .size .. => 0
  | .cursor => 6
  | .status => 4

def used (q : List Reply) := (q.map cost).sum

@[simp] theorem used_ordinary (q : List Reply) : used (ordinary q) = used q := by
  induction q with
  | nil => rfl
  | cons r rs ih => cases r <;> simp [used, ordinary, cost, size] at * <;> assumption

def push (capacity : Nat) (q : List Reply) (r : Reply) :=
  if size r then ordinary q ++ [r]
  else if used q + cost r ≤ capacity then q ++ [r] else q

@[simp] theorem cleared (q : List Reply) :
    (ordinary q).filter size = [] ∧ ordinary (ordinary q) = ordinary q := by
  induction q with
  | nil => simp [ordinary]
  | cons r rs ih =>
    obtain ⟨first, second⟩ := ih
    cases r <;> simp [ordinary, size] at *
    all_goals simp_all

theorem newest (cap : Nat) (q : List Reply) (r : Reply) :
    (push cap q r).filter size = if size r then [r] else q.filter size := by
  unfold push
  split
  · rename_i h
    simp [h, (cleared q).1]
  · rename_i h
    split <;> simp [h]

theorem ordered (cap : Nat) (q : List Reply) (r : Reply) :
    ordinary (push cap q r) =
      ordinary q ++ (if !size r && used q + cost r ≤ cap then [r] else []) := by
  unfold push
  split
  · rename_i h
    simp [h, ordinary]
  · rename_i h
    split <;> simp_all [ordinary]

def valid (cap : Nat) (q : List Reply) :=
  used q ≤ cap ∧ (q.filter size).length ≤ 1

theorem bounded (cap : Nat) (replies : List Reply) :
    valid cap (replies.foldl (push cap) []) := by
  apply List.foldlRecOn (motive := valid cap)
  · simp [valid, used]
  · intro q h r _
    obtain ⟨budget, reports⟩ := h
    unfold valid
    rw [newest]
    constructor
    · unfold push
      split
      · rename_i change
        have free : cost r = 0 := by cases r <;> simp_all [size, cost]
        have prior : used (ordinary q) ≤ cap := by simpa using budget
        simpa [used, free] using prior
      · split
        · rename_i fits
          simpa [used] using fits
        · exact budget
    · split <;> simp_all

def drain (q : List Reply) : List Bool → List Reply × List Reply
  | [] => ([], q)
  | ready :: rest =>
    match ready, q with
    | true, r :: tail =>
      let (sent, left) := drain tail rest
      (r :: sent, left)
    | _, _ => drain q rest

theorem delivery (q : List Reply) (schedule : List Bool) :
    (drain q schedule).1 ++ (drain q schedule).2 = q := by
  induction schedule generalizing q with
  | nil => rfl
  | cons ready rest ih =>
    cases ready <;> cases q <;> simp [drain, ih]

def capacity := 64 * 16384

structure Terminal where
  enabled : Bool := false
  large : Bool := false
  backlog : List Reply := []

def report (t : Terminal) : Terminal :=
  if t.enabled then
    let grid := if t.large then Reply.size 40 120 else Reply.size 30 100
    { t with backlog := push capacity t.backlog grid }
  else { t with backlog := ordinary t.backlog }

def apply (t : Terminal) : Char → Terminal
  | 'm' => report { t with enabled := !t.enabled }
  | 'r' => report { t with large := !t.large }
  | 'p' => { t with backlog := push capacity t.backlog .cursor }
  | _ => { t with backlog := push capacity t.backlog .status }

def bytes : Reply → String
  | .size rows cols => s!"[48;{rows};{cols};{19 * rows};{9 * cols}t"
  | .cursor => "[1;1R"
  | .status => "[0n"

def cases : List String := Id.run do
  let alphabet := ["m", "r", "p", "s"]
  let mut traces := alphabet
  for a in alphabet do
    for b in alphabet do
      traces := traces ++ [a ++ b] ++ alphabet.map (a ++ b ++ ·)
  for n in [63, 64, 65] do
    let queries := String.ofList (List.replicate n 's')
    traces := traces ++ [queries ++ "pm", "m" ++ queries ++ "r", "m" ++ queries ++ "mp"]
  return traces ++ ["mpmsr", "msrpm", "mpmrmp"]

end Kade.Replies

open Kade.Replies in
def main : IO Unit := do
  for trace in cases do
    let q := (trace.toList.foldl Kade.Replies.apply {}).backlog
    let expected := if q.isEmpty then "-" else String.intercalate "|" (q.map bytes)
    IO.println s!"{trace}\t{expected}"
