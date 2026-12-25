import Model.Compatibility

set_option autoImplicit false

open Kade.Compatibility (permits currentClient)

namespace Kade.Catalog

structure Tab where
  id : Nat
  members : List Nat
  session : Option Nat

def valid (panes sessions : List Nat) (tabs : List Tab) : Bool :=
  decide sessions.Nodup && decide (tabs.map Tab.id).Nodup &&
    decide (tabs.flatMap Tab.members).Nodup &&
    tabs.all fun tab =>
      tab.members.all (panes.contains ·) && tab.session.all (sessions.contains ·)

def consistent (panes sessions : List Nat) (tabs : List Tab) (assigned : Nat → Option Nat) : Bool :=
  valid panes sessions tabs &&
    panes.all (fun pane => (assigned pane).all (sessions.contains ·)) &&
    tabs.all fun tab => tab.members.all (fun pane => assigned pane == tab.session)

theorem placementPreservesOwner (panes sessions : List Nat) (tabs : List Tab)
    (assigned : Nat → Option Nat) (ok : consistent panes sessions tabs assigned)
    (tab : Tab) (listed : tab ∈ tabs) (pane : Nat) (owned : pane ∈ tab.members) :
    assigned pane = tab.session := by
  simp only [consistent, Bool.and_eq_true, List.all_eq_true, beq_iff_eq] at ok
  exact ok.2 tab listed pane owned

theorem ownersDisjoint (panes sessions : List Nat) (left right : List Tab)
    (ok : valid panes sessions (left ++ right)) (id : Nat)
    (owned : id ∈ left.flatMap Tab.members) : id ∉ right.flatMap Tab.members := by
  simp only [valid, Bool.and_eq_true, decide_eq_true_eq, List.flatMap_append] at ok
  exact fun other => (List.nodup_append.mp ok.1.2).2.2 id owned id other rfl

theorem knownPane (panes sessions : List Nat) (tabs : List Tab) (tab : Tab) (id : Nat)
    (ok : valid panes sessions tabs) (present : tab ∈ tabs) (member : id ∈ tab.members) :
    id ∈ panes := by
  simp only [valid, Bool.and_eq_true, List.all_eq_true, List.contains_iff_mem] at ok
  exact (ok.2 tab present).1 id member

def owner (tabs : List Tab) (pane : Nat) : Option Tab :=
  tabs.reverse.find? (fun tab => tab.members.contains pane)

theorem noOwner (tabs : List Tab) (pane : Nat) :
    owner tabs pane = none ↔ pane ∉ tabs.flatMap Tab.members := by
  simp [owner, List.find?_eq_none, List.mem_flatMap]

theorem placedOwner (panes sessions : List Nat) (left right : List Tab) (tab : Tab)
    (ok : valid panes sessions (left ++ tab :: right)) (pane : Nat)
    (member : pane ∈ tab.members) :
    owner (left ++ tab :: right) pane = some tab ∧ tab.members.idxOf pane < tab.members.length := by
  have absent : owner right pane = none := by
    apply (noOwner right pane).mpr
    apply ownersDisjoint panes sessions (left ++ [tab]) right
    · simpa using ok
    · simp [member]
  unfold owner at absent ⊢
  constructor
  · rw [List.reverse_append, List.reverse_cons, List.append_assoc, List.find?_append, absent]
    simp [member]
  · exact List.idxOf_lt_length_iff.mpr member

def ownerTraces : IO Unit := do
  let panes := [1, 3, 2]
  let samples : List (List Tab) := [
    [], [⟨1, [2, 1], none⟩], [⟨2, [1, 2], none⟩], [⟨3, [3, 2], none⟩],
    [⟨1, [2, 1], none⟩, ⟨2, [3], none⟩], [⟨3, [1], none⟩, ⟨1, [3, 2], none⟩]]
  for tabs in samples do
    let encode := fun (t : Tab) => s!"{t.id}:{String.join (t.members.map toString)}"
    let layout := if tabs.isEmpty then "-" else String.intercalate "," (tabs.map encode)
    for pane in panes do
      let tab := owner tabs pane
      let id := (tab.map Tab.id).getD 0
      let position := (tab.map (fun t => t.members.idxOf pane)).getD (panes.idxOf pane)
      IO.println s!"{layout}\t{pane}\t{id}\t{position + 1}"

def publish {α : Type} (complete valid : Bool) (old next : α) : α :=
  if complete && valid then next else old

def advance (current base : Nat × Nat) (revision : Nat) : Bool :=
  decide (current = base ∧ current.2 < revision)

theorem staleDelta {α : Type} (current base : Nat × Nat) (revision : Nat) (valid : Bool)
    (old update : α) (stale : base ≠ current ∨ revision ≤ current.2) :
    publish (advance current base revision) valid old update = old := by
  rcases stale with wrong | repeated
  · simp [publish, advance, Ne.symm wrong]
  · simp [publish, advance, Nat.not_lt.mpr repeated]

def acceptSnapshot (live : Bool) (current incoming : Nat × Nat) : Bool :=
  decide (current.1 ≠ incoming.1 ∨ current.2 < incoming.2 ∨
    (live = false ∧ current.2 = incoming.2))

theorem noSnapshotRollback (live : Bool) (epoch old next : Nat) (older : next < old) :
    acceptSnapshot live (epoch, old) (epoch, next) = false := by
  simp [acceptSnapshot, Nat.not_lt_of_ge (Nat.le_of_lt older), Nat.ne_of_gt older]

theorem sameSnapshotOnlyOnResume (live : Bool) (version : Nat × Nat) :
    acceptSnapshot live version version = !live := by
  cases live <;> simp [acceptSnapshot]

theorem newRunStartsIndependently (live : Bool) (old next : Nat × Nat)
    (changed : old.1 ≠ next.1) : acceptSnapshot live old next = true := by
  simp [acceptSnapshot, changed]

def snapshotTraces : IO Unit := do
  for live in [true, false] do
    for current in [1, 2, 5] do
      for epoch in [1, 2] do
        for next in [1, 2, 4, 5, 6] do
          let accepted := acceptSnapshot live (1, current) (epoch, next)
          IO.println s!"{live}\t{current}\t{epoch}\t{next}\t{accepted}"

def reordered (rows : List Nat) (indices : List Nat) : Option (List Nat) := do
  let values ← indices.mapM fun i => rows[i]?
  guard values.Nodup
  return values

def deltaTraces : IO Unit := do
  for host in [1, 2] do
    for base in [4, 5, 6] do
      for next in [4, 5, 6, 8] do
        for order in [[0], [1, 0], [1, 1], [2]] do
          let result := reordered [1, 2] order
          let valid := advance (1, 5) (host, base) next && result.isSome
          let panes := publish true valid [1, 2] (result.getD [])
          IO.println s!"delta\t{host}\t{base}\t{next}\t{order}\t{valid}\t{panes}"

theorem retrySameRevision {α : Type} (complete valid : Bool) (old rejected retry : α)
    (bad : complete = false ∨ valid = false) :
    publish complete valid old rejected = old ∧
    publish true true (publish complete valid old rejected) retry = retry := by
  rcases bad with h | h <;> simp [publish, h]

theorem incompatibleCanRetry {α : Type} (client host : Nat) (different : host ≠ client)
    (old rejected retry : α) (complete : Bool) :
    let saved := publish complete (permits client (some host)) old rejected
    saved = old ∧ publish true (permits client (some client)) saved retry = retry := by
  simp [publish, permits, different]

def focus (previous : Option (Nat × Nat)) (epoch revision requested : Nat) : Bool :=
  previous.any fun (host, seen) =>
    host == epoch && decide (seen < requested) && decide (requested ≤ revision)

theorem noFocusOnConnect (epoch revision requested : Nat) :
    focus none epoch revision requested = false := rfl

theorem noFocusAcrossRestarts (old epoch seen revision requested : Nat) (changed : old ≠ epoch) :
    focus (some (old, seen)) epoch revision requested = false := by
  simp [focus, changed]

theorem focusOnce (old epoch seen revision requested : Nat)
    (applied : focus (some (old, seen)) epoch revision requested)
    (later next : Nat) (after : revision ≤ later) :
    focus (some (epoch, later)) epoch next requested = false := by
  have stale : ¬ later < requested := by
    simp [focus] at applied
    omega
  simp [focus, stale]

def confirmed (epoch : Nat) (receipt : Option (Nat × Nat)) : Bool :=
  receipt.any fun position => position.1 == epoch

def observed (epoch revision : Nat) (receipt : Option (Nat × Nat)) : Bool :=
  receipt.any fun position => position.1 == epoch && decide (position.2 ≤ revision)

theorem noReceiptAfterRestart (epoch : Nat) : confirmed epoch none = false := rfl

theorem staleMove (old epoch seen committed : Nat) (changed : old ≠ epoch) :
    confirmed epoch (some (old, committed)) = false ∧
      observed epoch seen (some (old, committed)) = false := by
  simp [confirmed, observed, changed]

theorem incomingMove (epoch seen committed : Nat) :
    confirmed epoch (some (epoch, committed)) = true ∧
      (observed epoch seen (some (epoch, committed)) = true ↔ committed ≤ seen) := by
  simp [confirmed, observed]

theorem staysObserved (epoch seen later : Nat) (receipt : Option (Nat × Nat))
    (visible : observed epoch seen receipt) (advanced : seen ≤ later) :
    confirmed epoch receipt ∧ observed epoch later receipt := by
  cases receipt with
  | none => contradiction
  | some p =>
    simp [observed] at visible
    simp [confirmed, observed, visible.1, Nat.le_trans visible.2 advanced]

def moveTraces : IO Unit := do
  let live := 2
  let committed := 3
  for accepted in [none, some 1, some 2] do
    for seen in [0, 2, 3, 4] do
      let receipt := accepted.map (·, committed)
      let issuer := (accepted.map toString).getD "-"
      let state := s!"{issuer}\t{committed}\t{live}\t{seen}"
      IO.println s!"{state}\t{confirmed live receipt}\t{observed live seen receipt}"

structure Placement where
  window : Nat
  process : Nat
  deriving DecidableEq

def livePlacement (exited : List Nat) (actual expected : Placement) : Bool :=
  decide (actual = expected) && !exited.contains expected.process

def admitMove (exited : List Nat) (source requested : Placement)
    (anchor : Option (Placement × Placement)) : Bool :=
  livePlacement exited source requested &&
    anchor.all fun (actual, expected) => livePlacement exited actual expected

theorem sourceStillLive {exited : List Nat} {source requested : Placement}
    {anchor : Option (Placement × Placement)}
    (accepted : admitMove exited source requested anchor) :
    source = requested ∧ requested.process ∉ exited := by
  simp [admitMove, livePlacement] at accepted
  exact accepted.1

theorem anchorStillLive {exited : List Nat} {source requested current target : Placement}
    (accepted : admitMove exited source requested (some (current, target))) :
    current = target ∧ target.process ∉ exited := by
  simp [admitMove, livePlacement] at accepted
  exact accepted.2

def moveAdmissionTraces : IO Unit := do
  let source : Placement := ⟨1, 1⟩
  let target : Placement := ⟨2, 2⟩
  for dead in [[], [1], [2], [1, 2]] do
    for window in [1, 2] do
      for process in [1, 2] do
        for after in [none, some 1, some 2] do
          let anchor := after.map fun p => (target, Placement.mk 2 p)
          let accepted := admitMove dead source ⟨window, process⟩ anchor
          let exits := s!"{dead.contains 1}\t{dead.contains 2}"
          IO.println s!"{exits}\t{window}\t{process}\t{after.getD 0}\t{accepted}"

def scope (requested : Option Nat) (continuous : Bool)
    (published : Option (Option Nat)) : Option Nat :=
  published.getD (if continuous then requested else none)

def siblings (session : Option Nat) (others : List Tab) : List Tab :=
  others.filter fun tab => tab.session == session

theorem pendingSiblings (requested : Nat) (others : List Tab) (tab : Tab)
    (closed : tab ∈ siblings (scope (some requested) true none) others) :
    tab.session = some requested := by
  simpa [siblings, scope] using (List.mem_filter.mp closed).2

theorem sameGroupOnConfirmation (requested : Option Nat) (others : List Tab) :
    siblings (scope requested true none) others =
      siblings (scope none true (some requested)) others := rfl

theorem publicationWins (requested actual : Option Nat) (continuous : Bool) :
    scope requested continuous (some actual) = actual := rfl

theorem lostOpening (requested : Option Nat) :
    scope requested false none = none := rfl

def sessionTabs (id : Nat) (published opening : List Tab) : List Tab :=
  siblings (some id) published ++ siblings (some id) opening

theorem visibleInSession (id : Nat) (published opening : List Tab) (tab : Tab) :
    tab ∈ sessionTabs id published opening ↔
      (tab ∈ published ∨ tab ∈ opening) ∧ tab.session = some id := by
  simp [sessionTabs, siblings, or_and_right]

theorem firstReplyKeepsOrder (id : Nat) (published : List Tab) (tab : Tab) (pending : List Tab) :
    sessionTabs id published (tab :: pending) =
      sessionTabs id (published ++ [tab]) pending := by
  simp [sessionTabs, siblings, List.filter_append, List.filter_cons]
  split <;> simp

theorem eachTabOnce (id : Nat) (published opening : List Tab)
    (unique : ((published ++ opening).map Tab.id).Nodup) :
    ((sessionTabs id published opening).map Tab.id).Nodup := by
  have sub : List.Sublist (sessionTabs id published opening) (published ++ opening) := by
    unfold sessionTabs siblings
    exact (List.filter_sublist).append List.filter_sublist
  exact (sub.map Tab.id).nodup unique

def scopeTraces : IO Unit := do
  let name := fun (session : Option Nat) => (session.map toString).getD "-"
  for link in ["live", "disconnect", "restart"] do
    for requested in [none, some 1, some 2] do
      for published in [none, some none, some (some 1), some (some 2)] do
        let listed := (published.map name).getD "?"
        let session := scope requested (link == "live") published
        let editable := published.isSome || link == "live"
        IO.println s!"{link}\t{name requested}\t{listed}\t{name session}\t{editable}"

structure View where
  cached : Option String
  live : Bool

def observe : Option String → View → View
  | some host, _ => ⟨some host, true⟩
  | none, v => { v with live := false }

def current (events : List (Option String)) : View :=
  events.foldr observe ⟨none, false⟩

theorem latest (events : List (Option String)) :
    (current events).cached = events.findSome? id ∧
    (current events).live = events.head?.join.isSome := by
  induction events with
  | nil => exact ⟨rfl, rfl⟩
  | cons h events ih =>
    cases h <;> simp [current, observe] at * <;> exact ih.1

theorem connectionLost (silent : Nat) (host : String) (history : List (Option String)) :
    let view := current (List.replicate (silent + 1) none ++ some host :: history)
    view.cached = some host ∧ view.live = false := by
  induction silent with
  | zero => exact ⟨rfl, rfl⟩
  | succ n ih =>
    rw [List.replicate_succ, List.cons_append]
    exact ⟨ih.1, rfl⟩

def editable (v : View) (confirmed : Bool) : Bool :=
  confirmed && v.live

theorem hostRequiresLiveTab (events : List (Option String)) (confirmed : Bool) :
    editable (current events) confirmed = true ↔
      confirmed = true ∧ events.head?.join.isSome = true := by
  unfold editable
  rw [(latest events).2]
  simp

def traces : IO Unit := do
  let choices := [some "A", some "B", none]
  let name := fun (host : Option String) => host.getD "-"
  for a in choices do
    for b in choices do
      for c in choices do
        let trace := [a, b, c]
        let view := current trace.reverse
        let targets := [false, true].map fun confirmed =>
          if editable view confirmed then "H" else "-"
        IO.println s!"{String.join (trace.map name)}\t{name view.cached}\t{view.live}\t{String.join targets}"

end Kade.Catalog

open Kade.Catalog in
def main (args : List String) : IO Unit := do
  if args == ["edits"] then return ← traces
  if args == ["owners"] then return ← ownerTraces
  if args == ["snapshots"] then return ← snapshotTraces
  if args == ["moves"] then return ← moveTraces
  if args == ["move-admission"] then return ← moveAdmissionTraces
  if args == ["scope"] then return ← scopeTraces
  deltaTraces
  for epoch in [1, 2] do
    for next in [0, 2, 3] do
      let accepted := advance (1, 2) (epoch, 2) next
      IO.println s!"metadata\t{epoch}\t{next}\t{accepted}"
  for protocol in none :: ((List.range (currentClient + 1) ++ [65535]).map some) do
    let wire := (protocol.map toString).getD "-"
    IO.println s!"protocol\t{wire}\t{permits currentClient protocol}"
  for member in [1, 2, 3] do
    for session in [none, some 1, some 2] do
      for id in [1, 2] do
        let tabs := [Tab.mk 1 [1] none, Tab.mk id [member] session]
        for assigned in [none, some 1, some 2] do
          let ownerOf := fun pane => if member == pane then assigned else none
          let ok := consistent [1,2] [1] tabs ownerOf
          IO.println s!"tabs\t{member}\t{session.getD 0}\t{id}\t{assigned.getD 0}\t{ok}"
  for old in [0, 1, 2] do
    for seen in [1, 3, 5] do
      for request in List.range 7 do
        let previous := if old == 0 then none else some (old, seen)
        IO.println s!"focus\t{old}\t{seen}\t{request}\t{focus previous 1 5 request}"
