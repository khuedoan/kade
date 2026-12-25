import Model.Completion

/-! The PTY reader drains independently of input delivery and child exit. -/

namespace Kade.Worker

inductive Phase where
  | starting | running | draining | waiting | finished | failed | stopped
  deriving DecidableEq, Repr

inductive Event where
  | start | exit | eof | fail | stop
  deriving DecidableEq, Repr

def Phase.live : Phase → Bool
  | .running | .draining | .waiting => true
  | _ => false

def step (phase : Phase) (event : Event) : Phase :=
  match phase, event with
  | .finished, _ | .failed, _ | .stopped, _ => phase
  | _, .fail => .failed
  | _, .stop => .stopped
  | .starting, .start => .running
  | .running, .exit => .draining
  | .running, .eof => .waiting
  | .draining, .eof | .waiting, .exit => .finished
  | _, _ => phase

def observe (s : Completion.State) : Phase :=
  match s.code, s.eof with
  | none, false => .running
  | some _, false => .draining
  | none, true => .waiting
  | some _, true => .finished

theorem observe_exit (s : Completion.State) (code : Int) :
    observe (Completion.step s (.childExited code)) = step (observe s) .exit := by
  obtain ⟨_ | code, bytes, _ | _⟩ := s <;> rfl

theorem observe_eof (s : Completion.State) :
    observe (Completion.step s .eof) = step (observe s) .eof := by
  obtain ⟨_ | code, bytes, _ | _⟩ := s <;> rfl

theorem finished_iff_capture (s : Completion.State) :
    observe s = .finished ↔ Completion.capture s = some s.bytes := by
  rw [Completion.capture_requires_both]
  obtain ⟨_ | code, bytes, _ | _⟩ := s <;> simp [observe]

/-- A write can fail while the child is still producing output. -/
inductive IoEvent where
  | writeFailed
  | terminal (event : Terminal.Event)
  deriving DecidableEq

structure IoState where
  completion : Completion.State := {}
  writeFailed : Bool := false

def IoState.writable (s : IoState) : Bool :=
  !s.writeFailed && observe s.completion == .running

def IoState.handle (s : IoState) : IoEvent → IoState
  | .writeFailed => { s with writeFailed := true }
  | .terminal event => { s with completion := Completion.step s.completion event }

def IoEvent.record : IoEvent → Option Terminal.Event
  | .writeFailed => none
  | .terminal e => some e

/-- Removing every write failure leaves the complete output and exit status unchanged. -/
theorem output_history (s : IoState) (events : List IoEvent) :
    (events.foldl IoState.handle s).completion =
      (events.filterMap IoEvent.record).foldl Completion.step s.completion := by
  induction events generalizing s with
  | nil => rfl
  | cons e rest ih =>
    rw [List.foldl_cons, ih]
    cases e <;> rfl

theorem failed_input_stays_closed (s : IoState) (events : List IoEvent) :
    (events.foldl IoState.handle (s.handle .writeFailed)).writable = false := by
  suffices ∀ state : IoState, state.writeFailed = true →
      (events.foldl IoState.handle state).writeFailed = true by
    simp [IoState.writable, this (s.handle .writeFailed) rfl]
  induction events with
  | nil => exact fun _ h ↦ h
  | cons e rest ih =>
    intro state h
    apply ih (state.handle e)
    cases e <;> simp [IoState.handle, h]

theorem failed_input_preserves_capture (s : IoState) (events : List IoEvent) :
    Completion.capture (events.foldl IoState.handle (s.handle .writeFailed)).completion =
      Completion.capture (events.foldl IoState.handle s).completion := by
  rw [output_history, output_history]
  rfl

/-- Once both notifications arrive, late output and write failures cannot reopen the worker. -/
theorem shutdown (s : IoState) (events : List IoEvent)
    (exit : s.completion.code.isSome ∨ ∃ n, .terminal (.childExited n) ∈ events)
    (eof : s.completion.eof ∨ .terminal .eof ∈ events) :
    observe (events.foldl IoState.handle s).completion = .finished := by
  induction events generalizing s with
  | nil =>
    obtain ⟨⟨_ | code, bytes, _ | _⟩, failed⟩ := s <;> simp_all [observe]
  | cons e rest ih =>
    apply ih
    · cases e with
      | writeFailed => simpa [IoState.handle] using exit
      | terminal event =>
        cases event <;> simp_all [IoState.handle, Completion.step, Option.or]
        all_goals split <;> simp_all
    · cases e with
      | writeFailed => simpa [IoState.handle] using eof
      | terminal event =>
        cases event <;> simp_all [IoState.handle, Completion.step]
        all_goals split <;> simp_all

end Kade.Worker
