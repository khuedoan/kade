import Std

set_option autoImplicit false

namespace Kade.Placement

inductive Axis where
  | horizontal | vertical
  deriving DecidableEq

inductive Tree where
  | leaf (pane : Nat)
  | split (axis : Axis) (percent : Nat) (a b : Tree)
  deriving DecidableEq

open Tree

def panes : Tree → List Nat
  | leaf n => [n]
  | split _ _ a b => panes a ++ panes b

def join (d : Axis) (p : Nat) : Option Tree → Option Tree → Option Tree
  | some a, some b => some (split d p a b)
  | a, b => a.or b

def project (keep : Nat → Bool) : Tree → Option Tree
  | leaf n => if keep n then some (leaf n) else none
  | split d p a b => join d p (project keep a) (project keep b)

def members (t : Option Tree) := (t.map panes).getD []

theorem visiblePanes (keep : Nat → Bool) (t : Tree) :
    members (project keep t) = (panes t).filter keep := by
  induction t with
  | leaf n => cases h : keep n <;> simp [project, panes, members, h]
  | split d p a b left right =>
    rw [panes, List.filter_append, ← left, ← right, project]
    cases project keep a <;> cases project keep b <;> simp [join, members, panes]

def exchange (x y n : Nat) := if n = x then y else if n = y then x else n

def swap (x y : Nat) : Tree → Tree
  | leaf n => leaf (exchange x y n)
  | split d p a b => split d p (swap x y a) (swap x y b)

theorem swapTwice (x y : Nat) (t : Tree) : swap x y (swap x y t) = t := by
  induction t with
  | leaf n => simp only [swap, exchange]; grind
  | split d p a b left right => simp [swap, left, right]

theorem swapVisible (keep : Nat → Bool) (x y : Nat) (same : keep x = keep y) (t : Tree) :
    project keep (swap x y t) = (project keep t).map (swap x y) := by
  induction t with
  | leaf n =>
    have h : keep (exchange x y n) = keep n := by unfold exchange; grind
    simp only [swap, project, h]
    cases keep n <;> simp [swap]
  | split d p a b left right =>
    rw [swap, project, left, right, project]
    cases project keep a <;> cases project keep b <;> simp [join, swap]

structure Side where
  axis : Axis
  leading : Bool
  deriving DecidableEq

def insert (x y : Nat) (s : Side) : Tree → Tree
  | leaf n =>
    if n ≠ y then leaf n
    else if s.leading then split s.axis 50 (leaf x) (leaf y)
    else split s.axis 50 (leaf y) (leaf x)
  | split d p a b => split d p (insert x y s a) (insert x y s b)

theorem countInserted (x y n : Nat) (s : Side) (t : Tree) :
    (panes (insert x y s t)).count n =
      (panes t).count n + if n = x then (panes t).count y else 0 := by
  induction t with
  | leaf k =>
    by_cases h : k = y
    · subst k
      cases flag : s.leading <;>
        simp [insert, flag, panes, List.count_cons] <;> grind
    · simp [insert, h, panes, List.count_cons]
  | split d p a b left right =>
    simp only [insert, panes, List.count_append, left, right]
    split <;> omega

theorem movePanes (x y : Nat) (s : Side) (t rest : Tree) (distinct : x ≠ y)
    (source : (panes t).count x = 1) (target : (panes t).count y = 1)
    (removed : project (· != x) t = some rest) :
    (panes (insert x y s rest)).Perm (panes t) := by
  have kept := visiblePanes (· != x) t
  rw [removed] at kept
  change panes rest = _ at kept
  apply List.perm_iff_count.mpr
  intro n
  rw [countInserted, kept]
  by_cases h : n = x
  · subst n
    rw [List.count_eq_zero_of_not_mem (by simp), List.count_filter (by simp [Ne.symm distinct])]
    simp [source, target]
  · rw [List.count_filter (by simp [h])]
    simp [h]

def neighbors (x y : Nat) : Tree → Option Side
  | leaf _ => none
  | split d _ a b =>
    if a = leaf x ∧ b = leaf y then some ⟨d, true⟩
    else if a = leaf y ∧ b = leaf x then some ⟨d, false⟩
    else (neighbors x y a).or (neighbors x y b)

inductive Action where
  | beside (side : Side)
  | reverse
  deriving DecidableEq

def resolve (current : Option Side) (requested : Side) : Option Action :=
  if current = some requested then none
  else if current.map Side.axis = some requested.axis then some .reverse
  else some (.beside requested)

theorem preserveDivider (side : Side) :
    resolve (some side) side = none ∧
    resolve (some side) {side with leading := !side.leading} = some .reverse := by
  obtain ⟨d, b⟩ := side
  cases b <;> simp [resolve]

def place (t : Tree) (group : List Nat) (hidden : Bool) (x y : Nat)
    (action : Action) : Option (Tree × List Nat) := do
  guard (x != y && (panes t).contains x && (panes t).contains y)
  let fromGroup := group.contains x
  let toGroup := group.contains y
  guard (!(hidden && (fromGroup || toGroup)))
  if action = .reverse then
    guard (fromGroup == toGroup)
    return (swap x y t, group)
  let .beside requested := action | none
  if fromGroup == toGroup then
    let layer ← project (fun n => group.contains n == toGroup) t
    let move ← resolve (neighbors x y layer) requested
    if move = .reverse then return (swap x y t, group)
  let rest ← project (· != x) t
  let next := if fromGroup == toGroup then group
              else if toGroup then group ++ [x] else group.erase x
  guard (next.length < (panes t).length && next.length ≤ 12)
  return (insert x y requested rest, next)

def shape : Tree → String
  | leaf n => toString n
  | split d p a b =>
    let axis := if d = .horizontal then "x" else "y"
    s!"{axis}{p}({shape a},{shape b})"

def render : Option (Tree × List Nat) → String
  | none => "-"
  | some (t, members) => s!"{shape t}/{members}"

-- Other contains the leaves of all tabs except the one being edited.
abbrev Store (α : Type) := Nat → Option α

def owns {α : Type} (blocks : Store α) (layout : Option Tree) (other : List Nat) : Prop :=
  ∀ n, (members layout).count n + other.count n = if (blocks n).isSome then 1 else 0

def release {α : Type} (blocks : Store α) (x : Nat) : Store α :=
  fun n => if n = x then none else blocks n

variable {α β : Type} {blocks : Store α} {t : Tree} {other : List Nat}

theorem emptyWorkspace : owns (α := α) (fun _ => none) none [] := by
  intro n
  simp [members]

theorem uniqueReference (valid : owns blocks (some t) other) {x : Nat} (here : x ∈ panes t) :
    (panes t).count x = 1 ∧ other.count x = 0 ∧ (blocks x).isSome := by
  have pos := List.count_pos_iff.mpr here
  have hx := valid x
  simp only [members, Option.map_some, Option.getD_some] at hx
  split at hx
  · rename_i known
    exact ⟨by omega, by omega, known⟩
  · omega

theorem firstBlock (valid : owns blocks none other) (x : Nat) (value : α) (fresh : blocks x = none) :
    owns (fun n => if n = x then some value else blocks n) (some (leaf x)) other := by
  intro n
  by_cases h : n = x
  · subst n
    have hx := valid x
    simp [members, fresh] at hx
    simp [members, panes, hx]
  · simpa [members, panes, h, Ne.symm h] using valid n

theorem changeContent {layout : Option Tree} (valid : owns blocks layout other) (f : Nat → α → β) :
    owns (fun n => (blocks n).map (f n)) layout other := by
  intro n
  simpa using valid n

theorem closeBlock (valid : owns blocks (some t) other) (x : Nat) (here : x ∈ panes t) :
    owns (release blocks x) (project (· != x) t) other := by
  intro n
  rw [visiblePanes]
  by_cases h : n = x
  · subst n
    rw [List.count_eq_zero_of_not_mem (by simp)]
    simp [release, (uniqueReference valid here).2.1]
  · rw [List.count_filter (by simp [h])]
    simpa [release, h, members] using valid n

theorem openBlock (valid : owns blocks (some t) other) (x y : Nat) (s : Side)
    (value : α) (fresh : blocks x = none) (target : y ∈ panes t) :
    owns (fun n => if n = x then some value else blocks n) (some (insert x y s t)) other := by
  intro n
  change (panes (insert x y s t)).count n + other.count n = _
  rw [countInserted]
  by_cases h : n = x
  · subst n
    have hx := valid x
    simp [members, fresh] at hx
    simp [hx, (uniqueReference valid target).1]
  · simpa [h, members] using valid n

theorem moveBlock (valid : owns blocks (some t) other) (x y : Nat) (s : Side)
    (distinct : x ≠ y) (source : x ∈ panes t) (target : y ∈ panes t)
    (rest : Tree) (removed : project (· != x) t = some rest) :
    owns blocks (some (insert x y s rest)) other := by
  have perm := movePanes x y s t rest distinct
    (uniqueReference valid source).1 (uniqueReference valid target).1 removed
  intro n
  exact (congrArg (· + other.count n) (List.perm_iff_count.mp perm n)).trans (valid n)

def blockTraces : IO Unit := do
  let pair := insert 2 1 ⟨.horizontal, false⟩ (leaf 1)
  let full := insert 3 2 ⟨.vertical, false⟩ pair
  for kinds in ["ttt", "ttf", "tft", "tff", "ftt", "ftf", "fft", "fff"] do
    for x in [1:4] do
      for y in [1:4] do
        if x == y then continue
        let some rest := project (· != x) full | unreachable!
        let moved := insert x y ⟨.horizontal, true⟩ rest
        for closed in [1:4] do
          let after := project (· != closed) moved
          IO.println s!"{kinds}\t{x}\t{y}\t{closed}\t{panes full}\t{panes moved}\t{members after}"

end Kade.Placement

open Kade.Placement Kade.Placement.Tree

def main (args : List String) : IO Unit := do
  if args == ["blocks"] then return ← blockTraces
  let t := split .horizontal 70 (leaf 0) (split .vertical 35 (leaf 1) (leaf 2))
  let actions : List Action := [.beside ⟨.horizontal, true⟩, .beside ⟨.horizontal, false⟩,
    .beside ⟨.vertical, true⟩, .beside ⟨.vertical, false⟩, .reverse]
  for (group, hidden) in [([], false), ([1], false), ([2], false), ([0, 2], false),
      ([1, 2], false), ([1, 2], true)] do
    for x in [0:4] do
      for y in [0:4] do
        let results := actions.map (fun a => render (place t group hidden x y a))
        IO.println (String.intercalate "\t" ([toString group, toString hidden, toString x,
          toString y] ++ results))
