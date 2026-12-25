import Std

/-!
# Partial writes and interrupted flushes
-/

namespace Kade.FrameWriter

inductive Event where
  | write | interrupt | broken | zero | flush
  deriving DecidableEq

inductive Status where
  | writing | done | broken | zero
  deriving DecidableEq

structure State where
  pending : List UInt8
  sent : List UInt8 := []
  status : Status := .writing
  wakeups : Nat := 0

def step (s : State) (event : Event) : State :=
  if s.status ≠ .writing then s else
  match event, s.pending with
  | .write, b :: rest => { s with pending := rest, sent := s.sent ++ [b] }
  | .flush, [] => { s with status := .done }
  | .broken, _ => { s with status := .broken, wakeups := s.wakeups + 1 }
  | .zero, _ :: _ => { s with status := .zero, wakeups := s.wakeups + 1 }
  | _, _ => s

def Valid (wire : List UInt8) (s : State) : Prop :=
  s.sent ++ s.pending = wire ∧
  (s.status = .done → s.pending = []) ∧
  s.wakeups = if s.status = .broken ∨ s.status = .zero then 1 else 0

theorem preserves (wire : List UInt8) (s : State) (event : Event) (h : Valid wire s) :
    Valid wire (step s event) := by
  obtain ⟨pending, sent, status, wakeups⟩ := s
  cases status <;> cases event <;> cases pending <;> simp_all [Valid, step]

theorem trace (wire : List UInt8) (events : List Event) :
    Valid wire (events.foldl step { pending := wire }) := by
  apply List.foldlRecOn (motive := Valid wire)
  · simp [Valid]
  · exact fun s h event _ => preserves wire s event h

theorem complete_once (wire : List UInt8) (events : List Event)
    (done : (events.foldl step { pending := wire }).status = .done) :
    (events.foldl step { pending := wire }).sent = wire := by
  obtain ⟨content, last, _⟩ := trace wire events
  simpa [last done] using content

theorem interruptions (events : List Event) (s : State) :
    (events.filter (· != .interrupt)).foldl step s = events.foldl step s := by
  induction events generalizing s with
  | nil => rfl
  | cons event events ih =>
    have retry : step s .interrupt = s := by
      unfold step
      split <;> simp
    cases event <;> simp [ih, retry]

end Kade.FrameWriter
