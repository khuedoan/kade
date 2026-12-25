import Std

set_option autoImplicit false

namespace Kade.Indexes

def previous (last current : Nat) := if current = 0 then last else current - 1

def next (last current : Nat) := if current = last then 0 else current + 1

theorem cycleRestores (last current : Nat) (valid : current ≤ last) :
    previous last current ≤ last ∧ next last current ≤ last ∧
    next last (previous last current) = current ∧
    previous last (next last current) = current := by
  unfold previous next
  repeat' first | omega | split

def above (width current : Nat) := if width ≤ current then current - width else current

def below (width last current : Nat) :=
  if current / width < last / width then min (current + width) last else current

theorem rowAbove (width current : Nat) (positive : width > 0) :
    above width current ≤ current ∧
    above width current / width = current / width - 1 := by
  unfold above
  split
  · rename_i fits
    have step := Nat.add_div_right (current - width) positive
    rw [Nat.sub_add_cancel fits] at step
    rw [step, Nat.add_sub_cancel]
    exact ⟨Nat.sub_le _ _, rfl⟩
  · rename_i short
    simp [Nat.div_eq_of_lt (Nat.lt_of_not_ge short)]

theorem rowBelow (width last current : Nat) (positive : width > 0) (valid : current ≤ last) :
    current ≤ below width last current ∧ below width last current ≤ last ∧
    below width last current / width = min (current / width + 1) (last / width) := by
  have within : current / width ≤ last / width := Nat.div_le_div_right valid
  have step := Nat.add_div_right current positive
  unfold below
  split
  · rw [Nat.min_def]
    split
    · omega
    · rename_i short
      have bound : last / width ≤ (current + width) / width :=
        Nat.div_le_div_right (Nat.le_of_not_ge short)
      omega
  · omega

def gridTraces : IO Unit := do
  for (count, width) in [(1,1), (2,2), (3,2), (5,1), (7,3), (8,3), (12,4), (32,6)] do
    let last := count - 1
    for current in List.range count do
      let moves := [current - 1, min (current + 1) last, above width current, below width last current,
                    0, last, previous last current, next last current]
      let row := [count, width, current] ++ moves
      IO.println (String.intercalate "\t" (row.map toString))

def firstFree (first budget : Nat) (used : List Nat) : Option Nat :=
  (List.range' first (budget + 1)).find? fun n => !used.contains n

theorem firstFreeSpec (first budget : Nat) (used : List Nat) (size : used.length ≤ budget) :
    ∃ n, firstFree first budget used = some n ∧ first ≤ n ∧ n ≤ first + budget ∧
      n ∉ used ∧ ∀ k, first ≤ k → k < n → k ∈ used := by
  unfold firstFree
  cases h : (List.range' first (budget + 1)).find? (fun n => !used.contains n) with
  | none =>
    have subset : List.range' first (budget + 1) ⊆ used := by
      intro n hn
      simpa using List.find?_eq_none.mp h n hn
    have bound := (List.nodup_range' 1).length_le_of_subset subset
    simp only [List.length_range'] at bound
    omega
  | some n =>
    obtain ⟨free, i, lt, eq, earlier⟩ := List.find?_eq_some_iff_getElem.mp h
    simp only [List.length_range'] at lt
    simp only [List.getElem_range', Nat.one_mul] at eq
    refine ⟨n, rfl, by omega, by omega, by simpa using free, ?_⟩
    intro k lower upper
    have before := earlier (k - first) (by omega)
    simpa [Nat.add_sub_of_le lower] using before

-- A Lua table can report a length that skips holes.
def dense (keys : List Nat) (len : Nat) : Bool :=
  keys.length == len && keys.all (fun i => 1 ≤ i && i ≤ len)

theorem noMissingIndex (keys : List Nat) (len : Nat) (distinct : keys.Nodup)
    (accepted : dense keys len) :
    ∀ k, 1 ≤ k → k ≤ len → k ∈ keys := by
  simp [dense] at accepted
  obtain ⟨count, bounds⟩ := accepted
  intro k lower upper
  apply Decidable.byContradiction
  intro missing
  have member : k ∈ List.range' 1 len := List.mem_range'_1.mpr (by omega)
  have subset : keys ⊆ (List.range' 1 len).erase k := by
    intro i hi
    have different : i ≠ k := by rintro rfl; contradiction
    rw [List.mem_erase_of_ne different, List.mem_range'_1]
    have := bounds i hi
    omega
  have bound := distinct.length_le_of_subset subset
  rw [List.length_erase_of_mem member, List.length_range'] at bound
  omega

def checked (items ids : List String) : List String :=
  items.filter fun item => decide (item ∈ ids)

theorem selectionRoundTrip (items ids : List String) (unique : items.Nodup) :
    ids.isSublist items = true ↔ checked items ids = ids := by
  rw [List.isSublist_iff_sublist]
  constructor
  · intro ordered
    have self : checked ids ids = ids := by
      apply List.filter_eq_self.mpr
      simp
    have kept : (checked ids ids).Sublist (checked items ids) := ordered.filter _
    rw [self] at kept
    have distinct : (checked items ids).Nodup := List.filter_sublist.nodup unique
    exact (kept.eq_of_length_le (distinct.length_le_of_subset (by
      intro item present
      exact of_decide_eq_true (List.mem_filter.mp present).2))).symm
  · intro emitted
    exact emitted ▸ (List.filter_sublist : (checked items ids).Sublist items)

end Kade.Indexes

open Kade.Indexes

def main (args : List String) : IO Unit := do
  if args == ["grid"] then return ← gridTraces
  if args == ["selection"] then
    let items := ["web", "cli", "docs"]
    let mut answers := [[]]
    for _ in [0:4] do
      for ids in answers do
        IO.println s!"{String.intercalate " " ids}\t{checked items ids == ids}"
      answers := answers.flatMap fun ids => (items ++ ["other"]).map (· :: ids)
    return
  if args == ["cycle"] then
    IO.println "0\t-\t-\t-"
    for size in [1, 2, 3, 5, 12] do
      let last := size - 1
      IO.println s!"{size}\t-\t{last}\t0"
      for i in [0:size] do
        IO.println s!"{size}\t{i}\t{previous last i}\t{next last i}"
    return
  for mask in [0:32] do
    let used := (List.range' 1 5).filter fun n => mask.testBit (n - 1)
    let indexes := String.intercalate " " (used.map toString)
    if args == ["choices"] then
      IO.println s!"{indexes}\t{dense used used.length}"
    else
      let host := firstFree 1 used.length used
      let tab := firstFree 2 used.length used
      IO.println s!"{indexes}\t{host.getD 0}\t{tab.getD 0}"
