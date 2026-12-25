import Std

set_option autoImplicit false

namespace Kade.History

inductive Action where
  | select | copy | clear | blur
  | transfer (live : Bool)
  deriving DecidableEq

inductive Pending where
  | none | selection | clipboard
  deriving DecidableEq

def step (p : Pending) : Action → Pending
  | .transfer _ => p
  | .select => .selection
  | .copy => if p = .none then .none else .clipboard
  | .clear => .none
  | .blur => if p = .none then .none else .selection

def run (xs : List Action) := xs.foldl step .none

@[simp] theorem append (xs : List Action) (a : Action) :
    run (xs ++ [a]) = step (run xs) a := by
  simp [run]

theorem fromLast {motive : List Action → Prop} (xs : List Action)
    (nil : motive []) (snoc : ∀ xs a, motive xs → motive (xs ++ [a])) : motive xs := by
  rw [← List.reverse_reverse xs]
  generalize xs.reverse = ys
  induction ys with
  | nil => exact nil
  | cons a ys ih => simpa using snoc _ a ih

theorem requiresSelection (xs : List Action) (h : run xs ≠ .none) : .select ∈ xs := by
  induction xs using fromLast with
  | nil => exact False.elim (h rfl)
  | snoc xs a ih =>
    by_cases selected : a = .select
    · simp [selected]
    · have prev : run xs ≠ .none := by
        intro empty
        cases a <;> simp_all [step]
      exact List.mem_append_left _ (ih prev)

theorem authorized (xs : List Action) (h : run xs = .clipboard) :
    ∃ before pages, xs = before ++ [.copy] ++ pages ∧
      .select ∈ before ∧ run before ≠ .none ∧ ∀ a ∈ pages, ∃ live, a = .transfer live := by
  induction xs using fromLast with
  | nil => contradiction
  | snoc xs a ih =>
    rw [append] at h
    cases a with
    | transfer liveOutput =>
      obtain ⟨before, pages, eq, selected, live, all⟩ := ih h
      refine ⟨before, pages ++ [.transfer liveOutput], ?_, selected, live, ?_⟩
      · simp [eq]
      · simp only [List.mem_append, List.mem_singleton]
        exact fun a ha => ha.elim (all a) (fun eq => ⟨liveOutput, eq⟩)
    | copy =>
      have live : run xs ≠ .none := by
        intro empty
        simp [step, empty] at h
      exact ⟨xs, [], by simp, requiresSelection xs live, live, by simp⟩
    | blur => cases e : run xs <;> simp [step, e] at h
    | select | clear => contradiction

def complete (p : Pending) (done : Bool) : Pending × Bool :=
  if done then (.none, decide (p = .clipboard)) else (p, false)

theorem noPartialCopy (p : Pending) : complete p false = (p, false) := rfl

theorem atMostOnce (p : Pending) : (complete (complete p true).1 true).2 = false := rfl

theorem canceled (p : Pending) :
    (complete (step p .blur) true).2 = false ∧
    (complete (step p .clear) true).2 = false := by
  cases p <;> decide

def advance (rows : Nat × Nat) : Action → Nat × Nat
  | .select => (rows.1, rows.1)
  | .transfer true => (rows.1 + 1, rows.2)
  | _ => rows

def bounds (xs : List Action) := xs.foldl advance (0, 0)

theorem noLaterRows (xs suffix : List Action) (h : .select ∉ suffix) :
    (bounds (xs ++ [.select] ++ suffix)).2 = (bounds xs).1 := by
  induction suffix using fromLast with
  | nil => simp [bounds, advance]
  | snoc ys a ih =>
    simp only [List.mem_append, List.mem_singleton, not_or] at h
    rw [← List.append_assoc]
    have fixed := ih h.1
    simp only [bounds, List.foldl_append, List.foldl_cons, List.foldl_nil] at fixed ⊢
    cases a with
    | select => exact False.elim (h.2 rfl)
    | transfer live => cases live <;> exact fixed
    | _ => exact fixed

def code : Action → String
  | .select => "s"
  | .copy => "c"
  | .transfer false => "p"
  | .transfer true => "o"
  | .clear => "x"
  | .blur => "b"

def older (offset distance : Nat) : Nat := offset - distance

def newer (last offset distance : Nat) : Nat := min last (offset + distance)

def halfPage (rows : Nat) : Nat := (rows + 1) / 2

def splitRow (height pixels near : Int) : Int × Int :=
  let rest := pixels - near * height
  if rest < 0 then (near - 1, height + rest) else (near, rest)

theorem exactRow (height pixels near : Int)
    (close : -height < pixels - near * height ∧ pixels - near * height < height) :
    let (row, shift) := splitRow height pixels near
    pixels / height = row ∧ pixels % height = shift := by
  dsimp only
  rw [Int.ediv_emod_unique (show 0 < height by omega)]
  simp only [splitRow]
  split <;> simp only [Int.mul_sub, Int.mul_one, Int.mul_comm height near] <;> omega

def visibleEnd (last rows top shift : Nat) : Nat :=
  top + rows + if 0 < shift ∧ top < last then 1 else 0

theorem visibleRows (last rows top height shift row : Nat)
    (valid : top ≤ last) (withinRow : shift < height) :
    (top ≤ row ∧ row < visibleEnd last rows top shift) ↔
      row < last + rows ∧ top * height + shift < (row + 1) * height ∧
        row * height < (top + rows) * height + shift := by
  unfold visibleEnd
  by_cases before : row < top
  · have := Nat.mul_le_mul_right height (show row + 1 ≤ top from before)
    omega
  have above := Nat.mul_le_mul_right height (show top ≤ row by omega)
  rw [Nat.succ_mul]
  rcases Nat.lt_trichotomy row (top + rows) with below | atEdge | past
  · have gap := Nat.mul_le_mul_right height (show row + 1 ≤ top + rows from below)
    rw [Nat.succ_mul] at gap
    split <;> omega
  · subst row
    split <;> omega
  · have gap := Nat.mul_le_mul_right height (show top + rows + 1 ≤ row from past)
    rw [Nat.succ_mul] at gap
    split <;> omega

theorem scrollBounds (last offset distance : Nat) (valid : offset ≤ last) :
    older offset distance ≤ offset ∧ offset ≤ newer last offset distance ∧
    newer last offset distance ≤ last := by
  unfold older newer
  omega

theorem scrollBack (last offset distance : Nat) (valid : offset ≤ last)
    (enough : distance ≤ offset) :
    newer last (older offset distance) distance = offset := by
  unfold older newer
  omega

theorem scrollForward (last offset distance : Nat) (enough : offset + distance ≤ last) :
    older (newer last offset distance) distance = offset := by
  unfold older newer
  omega

theorem halfPageRoundsUp (rows : Nat) (positive : 0 < rows) :
    0 < halfPage rows ∧ rows ≤ 2 * halfPage rows ∧ 2 * halfPage rows ≤ rows + 1 := by
  unfold halfPage
  omega

def reveal (rows offset target : Nat) : Nat :=
  max (min offset target) (target + 1 - rows)

theorem copyVisible (rows last offset target : Nat) (positive : 0 < rows)
    (valid : offset ≤ last) (existsRow : target < last + rows) :
    let top := reveal rows offset target
    top ≤ last ∧ top ≤ target ∧ target < top + rows ∧
      (offset ≤ target ∧ target < offset + rows → top = offset) := by
  simp only [reveal]
  omega

inductive Motion where
  | top | bottom | up (lines : Nat) | down (lines : Nat)

def scroll (last offset : Nat) : Motion → Nat
  | .top => 0
  | .bottom => last
  | .up distance => older offset distance
  | .down distance => newer last offset distance

theorem boundedTrace (last offset : Nat) (valid : offset ≤ last) (steps : List Motion) :
    steps.foldl (scroll last) offset ≤ last := by
  induction steps generalizing offset with
  | nil => exact valid
  | cons move rest ih =>
    rw [List.foldl_cons]
    apply ih
    cases move with
    | top => exact Nat.zero_le _
    | bottom => exact Nat.le_refl _
    | up n => exact Nat.le_trans (Nat.sub_le _ n) valid
    | down n => exact Nat.min_le_left last (offset + n)

def motion (rows : Nat) : Char → Motion
  | 'u' => .up 1
  | 'd' => .down 1
  | 'U' => .up (halfPage rows)
  | 'D' => .down (halfPage rows)
  | 't' => .top
  | 'b' => .bottom
  | '-' => .up 2
  | '+' => .down 100
  | _ => .up 0

def moveMatch (atMatch : Int) (older : Bool) := atMatch + if older then 1 else -1

def nextMatch (count : Nat) (atMatch : Int) (older : Bool) :=
  moveMatch atMatch older % count

def reducedSteps (count : Nat) (offset : Int) : Int :=
  let steps : Int := ↑(offset.natAbs % count)
  if offset > 0 then steps else -steps

theorem reduceOffset (count : Nat) (offset : Int) :
    reducedSteps count offset % count = offset % count := by
  unfold reducedSteps
  simp only [Int.natCast_emod]
  split
  · rw [Int.natAbs_of_nonneg (by omega), Int.emod_emod]
  · have h : (offset.natAbs : Int) = -offset := by omega
    rw [h, ← Int.zero_sub, ← Int.zero_sub offset, Int.sub_emod_emod]
    simp

theorem applyKeys (count : Nat) (start : Int) (keys : List Bool) :
    keys.foldl (nextMatch count) (start % count) = keys.foldl moveMatch start % count := by
  induction keys generalizing start with
  | nil => rfl
  | cons key rest ih =>
    simp only [List.foldl_cons, nextMatch, moveMatch, Int.emod_add_emod]
    exact ih _

theorem frameIndependent (count : Nat) (early late : List Bool) :
    late.foldl (nextMatch count) (reducedSteps count (early.foldl moveMatch 0) % count) =
      (early ++ late).foldl (nextMatch count) 0 := by
  rw [reduceOffset, List.foldl_append, ← applyKeys, Int.zero_emod]

inductive Search where
  | copy | pending (offset : Int) | applied

def rebind : Search → Search
  | .applied => .pending 0
  | state => state

theorem rebindTwice (s : Search) : rebind (rebind s) = rebind s := by
  cases s <;> rfl

def beforeMatch (s : Search) : Option Bool → Search
  | none => rebind s
  | some direction => match s with
    | .pending offset => .pending (moveMatch offset direction)
    | other => other

theorem pendingKeys (events : List (Option Bool)) (start : Int) :
    events.foldl beforeMatch (.pending start) =
      .pending ((events.filterMap id).foldl moveMatch start) := by
  induction events generalizing start with
  | nil => rfl
  | cons event rest ih =>
    cases event <;> simp [beforeMatch, rebind, ih]

theorem copyKeepsSelection (events : List (Option Bool)) :
    events.foldl beforeMatch .copy = .copy := by
  induction events with
  | nil => rfl
  | cons event rest ih =>
    cases event <;> simp [beforeMatch, rebind, ih]

theorem afterReplacements (count : Nat) (events : List (Option Bool)) (late : List Bool)
    (offset : Int) (ready : events.foldl beforeMatch (.pending 0) = .pending offset) :
    late.foldl (nextMatch count) (reducedSteps count offset % count) =
      (events.filterMap id ++ late).foldl (nextMatch count) 0 := by
  rw [pendingKeys] at ready
  injection ready with eq
  rw [← eq, frameIndependent]

theorem withinMatches (count : Nat) (h : count > 0) (offset : Int) :
    0 ≤ reducedSteps count offset % count ∧ reducedSteps count offset % count < count :=
  ⟨Int.emod_nonneg _ (by omega), Int.emod_lt_of_pos _ (by omega)⟩

end Kade.History

open Kade.History in
def main (args : List String) : IO Unit := do
  if args == ["pixels"] then
    for last in [0, 1, 10, 200] do
      for h in ([1, 13, 49, 56, 79, 127] : List Int) do
        let limit := last * h
        let mut pos := limit
        let mut trace := s!"{last}\t{h}"
        for delta in [-1, 1, -3*h, h, h-1, 2, -1, -h-1, -limit, -1, 1, 0,
                      2*h+1, -2*h, -1, limit, 1, -1, -limit-1, h+1] do
          pos := max 0 (min limit (pos + delta))
          trace := trace ++ s!"\t{delta}\t{pos / h}\t{pos % h}"
        IO.println trace
    return
  if args == ["find"] then
    for count in [1, 2, 3, 5] do
      for input in ["", "o", "n", "oo", "on", "no", "nn", "oon", "nno", "onon", "ooooooo", "nnnnnnn"] do
        let keys := input.toList.map (· == 'o')
        let selected := keys.foldl (nextMatch count) 0
        IO.println s!"{count}\t{input}\t{selected}"
    return
  if args == ["scroll"] then
    let steps := "-U+DtuudDUUdDbb"
    for rows in [3, 4, 5, 24, 25, 300] do
      for last in [0, 1, 12, 40] do
        let mut offset := last
        let mut positions := ""
        for c in steps.toList do
          offset := scroll last offset (motion rows c)
          let endRow := visibleEnd last rows offset 7
          positions := positions ++ s!"\t{offset}\t{endRow}"
        for target in [0, rows - 1, last + rows - 1, last / 2, last, 0] do
          offset := reveal rows offset target
          positions := positions ++ s!"\t{target}\t{offset}"
        IO.println s!"{rows}\t{last}\t{steps}{positions}"
    return
  let actions : List Action := [.select, .copy, .transfer false, .transfer true, .clear, .blur]
  for a in actions do
    for b in actions do
      for c in actions do
        let xs := [a, b, c]
        let state := run xs
        IO.println s!"{code a}{code b}{code c}\t{decide (state ≠ .none)}\t{(complete state true).2}\t{(bounds xs).2}"
