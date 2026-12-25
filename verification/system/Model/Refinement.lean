import Model.Machine
import Model.Attachment

/-!
# Bounded receiver refinement

A receiver can discard the unread suffix on overflow. Its next poll
must report lag, then close. Both models are Lean implementations.
-/

namespace Kade.Refinement
open Attachment

inductive Queue where
  | pending (events : History)
  | gap

def compress (capacity : Nat) (q : History) : Queue :=
  if capacity < q.length then .gap else .pending q

def push (capacity : Nat) (e : Event) : Queue → Queue
  | .gap => .gap
  | .pending q => compress capacity (q ++ [e])

theorem push_exact (c e q) :
    push c e (compress c q) = compress c (q ++ [e]) := by
  by_cases h : c < q.length
  · have longer : c < q.length + 1 := by omega
    simp [compress, h, push, longer]
  · simp [compress, h, push]

inductive Receiver where
  | closed
  | restoring (snapshot : History) (q : Queue)
  | live (seen : History) (q : Queue)

def project (c : Nat) : View → Receiver
  | .detached => .closed
  | .restoring h q => .restoring h (compress c q)
  | .live h q => .live h (compress c q)

def read : Receiver → Receiver × PollResult
  | .closed => (.closed, .closed)
  | v@(.restoring ..) => (v, .awaitingRestore)
  | .live _ .gap => (.closed, .lagged)
  | v@(.live _ (.pending [])) => (v, .empty)
  | .live h (.pending (e :: q)) => (.live (h ++ [e]) (.pending q), .event e)

theorem poll_exact (c v) :
    read (project c v) = Prod.map (project c) id (poll c v) := by
  cases v with
  | detached | restoring => rfl
  | live h q =>
    cases q with
    | nil => simp [project, compress, read, poll]
    | cons e rest =>
      by_cases gap : c < rest.length + 1
      · simp [project, compress, read, poll, gap]
      · have fits : ¬c < rest.length := by omega
        simp [project, compress, read, poll, gap, fits]

def send (c : Nat) (e : Event) : Receiver → Receiver
  | .closed => .closed
  | .restoring h q => .restoring h (push c e q)
  | .live h q => .live h (push c e q)

def handleOp (h : History) (v : Receiver) : Local → Receiver
  | .attach => .restoring h (.pending [])
  | .disconnect => .closed
  | .poll => (read v).1
  | .restore => match v with
    | .restoring snap q => .live snap q
    | _ => v

structure Replica where
  history : History
  views : ClientId → Receiver

def implement (c : Nat) (s : Replica) : Action → Replica
  | .record e => ⟨s.history ++ [e], fun i => send c e (s.views i)⟩
  | .client id op =>
    { s with views := fun i =>
        if i = id then handleOp s.history (s.views i) op else s.views i }

def projectState (c : Nat) (s : State) : Replica :=
  ⟨s.history, fun i => project c (s.views i)⟩

theorem simulate (c s a) :
    implement c (projectState c s) a = projectState c (step c s a) := by
  cases a with
  | record e =>
    simp only [implement, projectState, step, Replica.mk.injEq, true_and]
    funext i
    cases s.views i <;> simp [project, enqueue, send, push_exact]
  | client i op =>
    simp only [implement, projectState, step, Replica.mk.injEq, true_and]
    funext j
    split
    · cases op with
      | poll => simp [handleOp, localStep, poll_exact]
      | restore => cases s.views j <;> rfl
      | attach => simp [handleOp, localStep, project, compress]
      | disconnect => rfl
    · rfl

theorem refinement (c s) (actions : List Action) :
    actions.foldl (implement c) (projectState c s) =
      projectState c (actions.foldl (step c) s) := by
  induction actions generalizing s with
  | nil => rfl
  | cons a rest ih => simp only [List.foldl_cons, simulate, ih]

/-- Every reachable receiver is the projection of a reachable full history,
and every such history has a reachable implementation. -/
theorem reachable_iff (c : Nat) (r : Replica) :
    (machine (projectState c initial) (implement c)).reachable () r ↔
      ∃ s, (machine initial (step c)).reachable () s ∧ projectState c s = r := by
  simp only [machine.reachable_iff]
  constructor
  · rintro ⟨actions, rfl⟩
    exact ⟨_, ⟨actions, rfl⟩, (refinement c initial actions).symm⟩
  · rintro ⟨_, ⟨actions, rfl⟩, rfl⟩
    exact ⟨actions, refinement c initial actions⟩

def drain : Nat → Receiver → Terminal.Client → Terminal.Client
  | 0, _, client => client
  | n + 1, receiver, client =>
    match read receiver with
    | (next, .event e) => drain n next (Terminal.receive client (.update e))
    | (_, .empty) => client
    | _ => .failed

theorem drain_pending (seen q : History) :
    drain q.length (.live seen (.pending q)) (.live seen) = .live (seen ++ q) := by
  induction q generalizing seen with
  | nil => simp [drain]
  | cons e q ih =>
    change drain q.length (.live (seen ++ [e]) (.pending q)) (.live (seen ++ [e])) = _
    simpa using ih (seen ++ [e])

end Kade.Refinement
