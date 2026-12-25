import Std

set_option autoImplicit false

namespace Kade.Selection

variable {α : Type} (marked : α → Bool)

def remaining (tabs : List α) := tabs.filter (fun tab => !marked tab)

def move (left right : List α) : List α :=
  remaining marked left ++ (left ++ right).filter marked ++ remaining marked right

theorem moveKeepsEveryTab (left right : List α) :
    (move marked left right).Perm (left ++ right) := by
  unfold move
  apply List.Perm.trans (List.perm_append_comm.append_right _)
  rw [List.append_assoc]
  have rest : remaining marked left ++ remaining marked right = remaining marked (left ++ right) :=
    (List.filter_append left right).symm
  rw [rest]
  exact List.filter_append_perm marked (left ++ right)

theorem moveKeepsIdentities (left right : List α) (unique : (left ++ right).Nodup) :
    (move marked left right).Nodup :=
  (moveKeepsEveryTab marked left right).nodup_iff.mpr unique

private theorem filterFalse (items : List α) : items.filter (fun _ => false) = [] :=
  List.filter_eq_nil_iff.mpr (by simp)

theorem moveKeepsSelectedOrder (left right : List α) :
    (move marked left right).filter marked = (left ++ right).filter marked := by
  simp [move, remaining, List.filter_filter, filterFalse]

theorem moveKeepsRemainingOrder (left right : List α) :
    remaining marked (move marked left right) = remaining marked (left ++ right) := by
  simp [move, remaining, List.filter_filter, filterFalse]

theorem moveWithinRange (front left right back : List α)
    (start : ∀ x ∈ front, marked x = false) (finish : ∀ x ∈ back, marked x = false) :
    move marked (front ++ left) (right ++ back) =
      front ++ move marked left right ++ back := by
  have before : front.filter marked = [] := List.filter_eq_nil_iff.mpr (by simpa using start)
  have after : back.filter marked = [] := List.filter_eq_nil_iff.mpr (by simpa using finish)
  have keepFront : remaining marked front = front :=
    List.filter_eq_self.mpr (by intro x hx; simp [start x hx])
  have keepBack : remaining marked back = back :=
    List.filter_eq_self.mpr (by intro x hx; simp [finish x hx])
  unfold remaining at keepFront keepBack
  simp [move, remaining, List.filter_append, before, after, keepFront, keepBack, List.append_assoc]

variable [DecidableEq α]

def undo (order visible hidden : List α) : List α :=
  order.filter fun id => visible.contains id || hidden.contains id

theorem undoKeepsSurvivors (order visible hidden : List α) (id : α) :
    id ∈ undo order visible hidden ↔ id ∈ order ∧ (id ∈ visible ∨ id ∈ hidden) := by
  simp [undo]

theorem undoInOrder (order visible hidden : List α) :
    (undo order visible hidden).Sublist order := List.filter_sublist

theorem closeUndo (order : List α) :
    undo order (remaining marked order) (order.filter marked) = order := by
  apply List.filter_eq_self.mpr
  intro tab member
  cases h : marked tab <;> simp [remaining, member, h]

namespace Recent

def active (visible : List Nat) : List Nat → Option Nat
  | [] => visible.head?
  | id :: rest => if id ∈ visible then some id else active visible rest

theorem onlyVisible (visible history : List Nat) (id : Nat)
    (selected : active visible history = some id) : id ∈ visible := by
  induction history with
  | nil =>
    cases visible with
    | nil => simp [active] at selected
    | cons first _ =>
      simp [active] at selected
      simp [selected]
  | cons first _ ih =>
    simp only [active] at selected
    split at selected
    · rename_i present
      cases selected
      exact present
    · exact ih selected

theorem latest (visible history : List Nat) (id : Nat) (present : id ∈ visible) :
    active visible (id :: history) = some id := by
  simp [active, present]

theorem noneIffEmpty (visible history : List Nat) :
    active visible history = none ↔ visible = [] := by
  induction history with
  | nil => simp [active]
  | cons first _ ih =>
    by_cases present : first ∈ visible
    · have nonempty : visible ≠ [] := by
        intro empty
        simp [empty] at present
      simp [active, present, nonempty]
    · simp [active, present, ih]

def candidates (order history : List Nat) : List Nat :=
  match history with
  | [] => []
  | id :: _ =>
    let index := order.idxOf id
    history ++ order.drop (index + 1) ++ (order.take index).reverse

def choose (order visible history : List Nat) : Option Nat :=
  active visible (candidates order history)

theorem chooseVisible (order visible history : List Nat) (id : Nat)
    (selected : choose order visible history = some id) : id ∈ visible :=
  onlyVisible visible _ id selected

theorem chooseNone (order visible history : List Nat) :
    choose order visible history = none ↔ visible = [] :=
  noneIffEmpty visible _

theorem visitBeforeNeighbors (visible history extra : List Nat) (id : Nat)
    (present : id ∈ history) (live : id ∈ visible) :
    active visible (history ++ extra) = active visible history := by
  induction history with
  | nil => simp at present
  | cons head tail ih =>
    by_cases first : head ∈ visible
    · simp [active, first]
    · have different : id ≠ head := by rintro rfl; exact first live
      simp only [List.mem_cons, different, false_or] at present
      simp [active, first, ih present]

theorem adjacent (left right visible : List Nat) (closed neighbor : Nat)
    (gone : closed ∉ visible) (live : neighbor ∈ visible) :
    active visible ([closed] ++ (neighbor :: right) ++ left.reverse) = some neighbor := by
  simp [active, gone, live]

end Recent

namespace Panes

structure State (α : Type) where
  visible : List α
  hidden : List α := []
  revision : Nat := 0
  deriving DecidableEq

def valid (order ids : List α) : Bool :=
  !ids.isEmpty && decide ids.Nodup && ids.all (order.contains ·)

def close (order ids : List α) (saved : Bool) : State α :=
  if valid order ids && saved then
    ⟨remaining ids.contains order, order.filter ids.contains, 1⟩
  else ⟨order, [], 0⟩

theorem rejected (order ids : List α) (saved : Bool)
    (h : valid order ids = false ∨ saved = false) :
    close order ids saved = ⟨order, [], 0⟩ := by
  rcases h with h | h <;> simp [close, h]

theorem partition (order ids : List α) (saved : Bool) :
    let result := close order ids saved
    (result.hidden ++ result.visible).Perm order := by
  simp only [close]
  split
  · exact List.filter_append_perm ids.contains order
  · simp

theorem allOrNone (order ids : List α) (saved : Bool) (id : α) :
    id ∈ (close order ids saved).hidden ↔
    valid order ids = true ∧ saved = true ∧ id ∈ ids := by
  by_cases ok : valid order ids = true
  · have member : ∀ x ∈ ids, x ∈ order := by
      simpa [valid] using (show ids.all (order.contains ·) = true from
        (Bool.and_eq_true_iff.mp ok).2)
    cases saved <;> simp [close, ok, and_iff_right_of_imp (member id)]
  · simp [close, Bool.eq_false_iff.mpr ok]

theorem restore (order ids : List α) (saved : Bool) (survives : α → Bool) :
    let result := close order ids saved
    undo order (result.visible.filter survives) (result.hidden.filter survives) =
      order.filter survives := by
  apply List.filter_congr
  intro id member
  simp [close, remaining]
  split <;> by_cases h : id ∈ ids <;> simp [h, member]

def traces : IO Unit := do
  let order := "abc".toList
  let encode := fun (xs : List Char) => if xs.isEmpty then "-" else String.ofList xs
  for ids in ["", "a", "ac", "ca", "abc", "aba", "acx"] do
    for saved in [false, true] do
      let result := close order ids.toList saved
      let restored := undo order result.visible result.hidden
      IO.println s!"{encode ids.toList}\t{saved}\t{result.revision}\t{encode result.visible}\t{encode result.hidden}\t{encode restored}"

end Panes

def locate (target : α) (rows : List α) : Option Nat :=
  let i := rows.idxOf target
  if i < rows.length then some i else none

theorem lookupAfterRefresh (rows : List α) (target : α) :
    (locate target rows).bind (fun i => rows[i]?) =
      if target ∈ rows then some target else none := by
  by_cases h : target ∈ rows
  · have lt := List.idxOf_lt_length_iff.mpr h
    simp [locate, lt, h, List.getElem_idxOf lt]
  · simp [locate, h, List.idxOf_eq_length h]

theorem appendKeepsRow (rows batch : List α) (target : α) (shown : target ∈ rows) :
    locate target (rows ++ batch) = locate target rows := by
  have here := List.idxOf_lt_length_iff.mpr shown
  have still : rows.idxOf target < rows.length + batch.length := by omega
  simp [locate, List.idxOf_append, shown, here, still]

def overviewRow (rows : List α) (selected : Option α) (active : α) : Nat :=
  ((selected.bind (locate · rows)).or (locate active rows)).getD 0

theorem overviewAfterRefresh (rows : List α) (selected : Option α) (active : α) :
    rows[overviewRow rows selected active]? =
      ((selected.filter (fun id => rows.contains id)).or
        (if active ∈ rows then some active else rows.head?)) := by
  have fallback : rows[(locate active rows).getD 0]? =
      if active ∈ rows then some active else rows.head? := by
    by_cases h : active ∈ rows
    · have inside := List.idxOf_lt_length_iff.mpr h
      simp [locate, inside, h, List.getElem_idxOf inside]
    · simp [locate, List.idxOf_eq_length h, h, List.head?_eq_getElem?]
  cases selected with
  | none => exact fallback
  | some target =>
    by_cases here : target ∈ rows
    · have inside := List.idxOf_lt_length_iff.mpr here
      simp [overviewRow, Option.filter, locate, here, inside, List.getElem_idxOf inside]
    · have gone : locate target rows = none := by simp [locate, List.idxOf_eq_length here]
      simpa [overviewRow, Option.filter, gone, here] using fallback

theorem lookupAfterMove (left right : List α) (target : α) (h : target ∈ left ++ right) :
    let rows := move marked left right
    (locate target rows).bind (fun i => rows[i]?) = some target := by
  have kept := (moveKeepsEveryTab marked left right).mem_iff.mpr h
  simp [lookupAfterRefresh, kept]

theorem closedRowHasNoReplacement (rows : List α) (target : α) (closed : marked target) :
    locate target (remaining marked rows) = none := by
  have missing : target ∉ remaining marked rows := by simp [remaining, closed]
  simp [locate, List.idxOf_eq_length missing]

def refresh (state : List α × Option String) (reply : Except String (List α)) :=
  match reply with
  | .ok rows => (rows, state.2)
  | .error reason =>
    let message := if state.1.isEmpty then reason else "Home unavailable. Showing saved hosts."
    (state.1, state.2.or (some message))

omit [DecidableEq α] in
theorem refreshKeepsNotice (rows : List α) (notice : String)
    (replies : List (Except String (List α))) :
    (replies.foldl refresh (rows, some notice)).2 = some notice := by
  induction replies generalizing rows with
  | nil => rfl
  | cons first rest ih => cases first <;> simp [refresh, Option.or, ih]

theorem failedRefreshKeepsSelection (rows : List α) (notice : Option String)
    (reason : String) (target : α) :
    locate target (refresh (rows, notice) (.error reason)).1 = locate target rows := rfl

theorem successfulRefreshFollowsSelection (state : List α × Option String)
    (rows : List α) (target : α) :
    let updated := (refresh state (.ok rows)).1
    (locate target updated).bind (fun i => updated[i]?) =
      if target ∈ rows then some target else none :=
  lookupAfterRefresh rows target

def orderText (order : List Nat) := if order.isEmpty then "-" else String.join (order.map toString)

namespace Drag

structure State (α : Type) where
  revision : Nat
  selected : List α

inductive Event (α : Type) where
  | toggle (tab : α)
  | hide (tab : α)
  | reopen

def step (s : State α) : Event α → State α
  | .toggle tab =>
    let ids := if tab ∈ s.selected then s.selected.erase tab else s.selected ++ [tab]
    ⟨s.revision + 1, ids⟩
  | .hide tab =>
    if tab ∈ s.selected then ⟨s.revision + 1, s.selected.erase tab⟩ else s
  | .reopen => ⟨s.revision + 1, []⟩

def accepts (start current : State α) (target : α) : Bool :=
  start.revision == current.revision && !current.selected.contains target

theorem monotone (s : State α) (events : List (Event α)) :
    s.revision ≤ (events.foldl step s).revision := by
  induction events generalizing s with
  | nil => exact Nat.le_refl _
  | cons e rest ih =>
    apply Nat.le_trans _ (ih (step s e))
    cases e <;> simp [step]
    split <;> simp

theorem editCancelsDrop (start s : State α) (e : Event α) (later : List (Event α))
    (began : start.revision ≤ s.revision)
    (changed : ∀ tab, e = .hide tab → tab ∈ s.selected)
    (target : α) (left right : List α) :
    let current := later.foldl step (step s e)
    (if accepts start current target then move start.selected.contains left right
     else left ++ right) = left ++ right := by
  have edited : s.revision < (step s e).revision := by
    cases e with
    | hide tab => simp [step, changed tab rfl]
    | _ => simp [step]
  have stale := Nat.lt_of_le_of_lt began (Nat.lt_of_lt_of_le edited (monotone (step s e) later))
  simp [accepts, Nat.ne_of_lt stale]

theorem hideOtherKeepsDrop (s : State α) (tab target : α) (other : tab ∉ s.selected) :
    accepts s (step s (.hide tab)) target = !s.selected.contains target := by
  simp [accepts, step, other]

def traces : IO Unit := do
  let start : State Nat := ⟨0, [0, 1]⟩
  let inputs := [("toggle0", Event.toggle 0), ("toggle1", .toggle 1), ("hide1", .hide 1),
                 ("hide2", .hide 2), ("reopen", .reopen)]
  for (a, first) in inputs do
    for (b, second) in inputs do
      let current := step (step start first) second
      let targets := (List.range 3).filter (accepts start current)
      IO.println s!"{a}\t{b}\t{orderText current.selected}\t{orderText targets}"

end Drag

def traces : List String := Id.run do
  let order := List.range 4
  let mut history := [0]
  let mut result := []
  for mask in List.range 16 do
    let select := mask.testBit
    let selected := order.filter select
    let visible := remaining select order
    for gap in List.range 6 do
      let allowed := !selected.isEmpty && (gap == order.length || visible.contains gap)
      let moved := move select (order.take gap) (order.drop gap)
      let expected := if allowed then orderText moved else "!"
      let crossed := order.filter fun i =>
        selected.any fun id => (id ≤ i && i ≤ gap) || (gap ≤ i && i ≤ id)
      let affected := if allowed then orderText crossed else "!"
      let next := if allowed then moved else order
      let close := allowed && gap == order.length
      let focus := if close then Recent.choose next visible history else none
      let active := (focus.map toString).getD "-"
      result := s!"{orderText selected}\t{gap}\t{expected}\t{orderText visible}\t{affected}\t{active}" :: result
      if close then
        let kept := history.filter visible.contains
        history := (history.take 1 ++ focus.toList ++ kept).eraseDups
      history := history.map next.idxOf
  return result.reverse

def recent : IO Unit := do
  let order := List.range 4
  for history in [[], [0], [1], [2], [3], [2,0], [1,2], [3,2,1,0], [1,2,0,3], [0,2,3,1]] do
    for mask in List.range 16 do
      let visible := order.filter mask.testBit
      let selected := fun direction =>
        (Recent.choose direction visible history).map toString |>.getD "-"
      IO.println s!"{orderText history}\t{orderText visible}\t{selected order}\t{selected order.reverse}"

def visibleLists := [[0,1,2,3], [2,1,0,3], [3,2,0,1], [3,0], [1,2], [0], []]

def overview : IO Unit := do
  for rows in visibleLists do
    for active in [0, 2] do
      for target in [none, some 0, some 1, some 3] do
        let input := (target.map toString).getD "-"
        IO.println s!"{orderText rows}\t{input}\t{active}\t{overviewRow rows target active}"

def picker : IO Unit := do
  for rows in visibleLists do
    for target in List.range 4 do
      let position := (locate target rows).map toString |>.getD "-"
      IO.println s!"{orderText rows}\t{target}\t{position}"

def hosts : IO Unit := do
  for notice in [none, some "Connecting…", some "Connection failed"] do
    let original := ['a', 'b']
    for reply in [Except.ok ['a', 'b'], .ok ['b', 'a'], .ok ['c', 'a'], .ok [], .error "Offline"] do
      let (shown, status) := refresh (original, notice) reply
      let input := match reply with
        | .ok rows => String.ofList rows
        | .error _ => "!"
      let atRow := (locate 'b' shown).map toString |>.getD "-"
      IO.println s!"{notice.getD ""}\t{input}\t{String.ofList shown}\t{atRow}\t{status.getD "-"}"

end Kade.Selection

def main (args : List String) : IO Unit :=
  if args == ["panes"] then Kade.Selection.Panes.traces
  else if args == ["recent"] then Kade.Selection.recent
  else if args == ["picker"] then Kade.Selection.picker
  else if args == ["drag"] then Kade.Selection.Drag.traces
  else if args == ["overview"] then Kade.Selection.overview
  else if args == ["hosts"] then Kade.Selection.hosts
  else Kade.Selection.traces.forM IO.println
