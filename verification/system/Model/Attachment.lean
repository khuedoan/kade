import Model.Identity
import Model.Terminal

/-!
# Terminal attachment

Each attached viewer has a restored prefix and an unread suffix.
A detached viewer has no history obligation.
-/

namespace Kade.Attachment

structure ProcessRef where
  boot : Boot
  block : BlockId
  process : Incarnation
  deriving DecidableEq

def connect (boot : Boot) (running : List (BlockId × Incarnation)) (actual expected : ProcessRef) :
    Option ProcessRef :=
  if actual.boot = boot ∧ (actual.block, actual.process) ∈ running ∧ actual = expected then some actual else none

theorem connect_iff (boot running actual expected result) :
    connect boot running actual expected = some result ↔
    actual.boot = boot ∧ (actual.block, actual.process) ∈ running ∧ actual = expected ∧ actual = result := by
  simp [connect, and_assoc]

export Kade.Terminal (Event History)

def queueCapacity := 128

inductive View where
  | detached
  | restoring (snapshot pending : History)
  | live (applied pending : History)

inductive Local where
  | attach | restore | poll | disconnect

inductive Action where
  | record (event : Event)
  | client (id : ClientId) (op : Local)

structure State where
  history : History
  views : ClientId → View

def initial : State := ⟨[], fun _ => .detached⟩

def enqueue (e : Event) : View → View
  | .detached => .detached
  | .restoring snap q => .restoring snap (q ++ [e])
  | .live seen q => .live seen (q ++ [e])

inductive PollResult where
  | closed | awaitingRestore | empty | lagged
  | event (value : Event)

def poll (capacity : Nat) : View → View × PollResult
  | .detached => (.detached, .closed)
  | v@(.restoring ..) => (v, .awaitingRestore)
  | v@(.live _ []) => (v, .empty)
  | .live seen (e :: q) =>
    if capacity < q.length + 1 then (.detached, .lagged)
    else (.live (seen ++ [e]) q, .event e)

def localStep (capacity : Nat) (history : History) (v : View) : Local → View
  | .attach => .restoring history []
  | .restore => match v with
    | .restoring snap q => .live snap q
    | _ => v
  | .poll => (poll capacity v).1
  | .disconnect => .detached

def step (capacity : Nat) (s : State) : Action → State
  | .record e => ⟨s.history ++ [e], fun i => enqueue e (s.views i)⟩
  | .client id op => { s with views := fun i =>
      if i = id then localStep capacity s.history (s.views i) op else s.views i }

def Exact (history : History) : View → Prop
  | .detached => True
  | .restoring snap q => snap ++ q = history
  | .live seen q => seen ++ q = history

theorem poll_exact {h v} (c : Nat) (ok : Exact h v) : Exact h (poll c v).1 := by
  cases v with
  | live seen q =>
    cases q with
    | nil => exact ok
    | cons e rest =>
      simp only [poll]
      split
      · trivial
      · simpa [Exact] using ok
  | _ => exact ok

def State.Valid (s : State) : Prop := ∀ i, Exact s.history (s.views i)

theorem preserves (c : Nat) (s : State) (a : Action) (ok : s.Valid) :
    (step c s a).Valid := by
  intro i
  specialize ok i
  cases a with
  | record e =>
    simp only [step]
    cases hv : s.views i <;> rw [hv] at ok <;>
      simp [Exact, enqueue, ← List.append_assoc] at ok ⊢ <;> assumption
  | client id op =>
    simp only [step]
    split
    · cases op with
      | attach => simp [localStep, Exact]
      | disconnect => trivial
      | poll => exact poll_exact c ok
      | restore => cases hv : s.views i <;> rw [hv] at ok <;> exact ok
    · exact ok

theorem valid_of_trace (c : Nat) (actions : List Action) :
    (actions.foldl (step c) initial).Valid := by
  apply List.foldlRecOn (motive := State.Valid)
  · intro i
    trivial
  · exact fun s ok a _ => preserves c s a ok

theorem snapshot_boundary (c : Nat) (h : History) (v : View) :
    localStep c h v .attach = .restoring h [] := rfl

theorem restore_preserves_pending (c : Nat) (h snap q : History) :
    localStep c h (.restoring snap q) .restore = .live snap q := rfl

theorem next_event (c : Nat) (seen q : History) (e : Event) (fits : q.length + 1 ≤ c) :
    poll c (.live seen (e :: q)) = (.live (seen ++ [e]) q, .event e) := by
  simp [poll, Nat.not_lt.mpr fits]

theorem isolated (c : Nat) (s : State) (i j : ClientId) (op : Local) (h : j ≠ i) :
    (step c s (.client i op)).views j = s.views j ∧
    (step c s (.client i op)).history = s.history := by
  simp [step, h]

theorem overflow_detaches (c : Nat) (seen q : History) (h : c < q.length) :
    poll c (.live seen q) = (.detached, .lagged) := by
  cases q <;> simp_all [poll]

theorem must_reattach (c : Nat) (s : State) (i : ClientId) (a : Action)
    (off : s.views i = .detached) (noAttach : a ≠ .client i .attach) :
    (step c s a).views i = .detached := by
  cases a with
  | record => simp [step, off, enqueue]
  | client j op =>
    by_cases eq : i = j
    · subst j
      cases op <;> simp_all [step, localStep, poll]
    · simp [step, eq, off]

end Kade.Attachment
