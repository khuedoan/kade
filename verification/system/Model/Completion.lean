import Model.Terminal

/-! The raw stream includes late PTY notifications. EOF seals the captured bytes only. -/

namespace Kade.Completion
open Terminal

structure State where
  code : Option Int := none
  bytes : List UInt8 := []
  eof : Bool := false
  deriving DecidableEq

def step (s : State) : Event → State
  | .childExited code => { s with code := s.code.or (some code) }
  | .output bytes => if s.eof then s else { s with bytes := s.bytes ++ bytes }
  | .eof => { s with eof := true }
  | .resize .. | .theme .. => s

def capture (s : State) : Option (List UInt8) :=
  if s.code.isSome && s.eof then some s.bytes else none

def waitCode (writersRemain : Bool) (s : State) : Option Int :=
  if writersRemain || s.eof then s.code else none

theorem descendant_cannot_delay_exit (s : State) (code : Int) (running : s.code = none) :
    waitCode true (step s (.childExited code)) = some code := by
  simp [step, running, Option.or, waitCode]

theorem last_writer_leaves_capture_ready (s : State) (code : Int)
    (returned : waitCode false s = some code) :
    capture s = some s.bytes := by
  cases s with
  | mk code bytes eof =>
    cases eof <;> simp [waitCode] at returned
    simp [capture, returned]

theorem capture_requires_both (s : State) (bytes : List UInt8) :
    capture s = some bytes ↔ s.code.isSome ∧ s.eof ∧ s.bytes = bytes := by
  simp [capture, and_assoc]

theorem exit_preserves_output (s : State) (code : Int) (bytes : List UInt8) :
    step (step s (.childExited code)) (.output bytes) =
      step (step s (.output bytes)) (.childExited code) := by
  simp [step]
  split <;> rfl

def observe (history : History) : State := history.foldl step {}

theorem observe_append (history : History) (e : Event) :
    observe (history ++ [e]) = step (observe history) e := by
  rw [observe, List.foldl_append]
  rfl

inductive Job where
  | foreground | detached | kept

def hold (code : Int) (elapsedMs : Nat) : Job → Bool
  | .foreground => code != 0 && elapsedMs < 250
  | .detached => false
  | .kept => true

structure Result where
  code : Int
  bytes : List UInt8
  visible : Bool

def finish (s : State) (job : Job) (elapsedMs : Nat) : Option Result := do
  let code ← s.code
  let bytes ← capture s
  return ⟨code, bytes, hold code elapsedMs job⟩

inductive Input where
  | observer | text | modified | release | press | repeatKey | raw

def Input.dismisses : Input → Bool
  | .press | .repeatKey | .raw => true
  | .observer | .text | .modified | .release => false

def key (r : Result) (input : Input) : Result :=
  if input.dismisses then { r with visible := false } else r

theorem dismissal_keeps_result (r : Result) (keys : List Input) :
    let after := keys.foldl key r
    after.code = r.code ∧ after.bytes = r.bytes ∧
      (after.visible ↔ r.visible ∧ keys.any Input.dismisses = false) := by
  induction keys generalizing r with
  | nil => simp
  | cons first tail ih =>
    simp only [List.foldl_cons]
    have h := ih (key r first)
    cases first <;> simp_all [key, Input.dismisses]

theorem early_failure (s : State) (code : Int) (ms : Nat) (failure : code ≠ 0) (early : ms < 250)
    (ended : s.code = some code) (drained : s.eof) :
    finish s .foreground ms = some ⟨code, s.bytes, true⟩ ∧
      waitCode false s = some code := by
  simp [finish, capture, hold, waitCode, ended, drained, failure, early]

theorem background_never_waits (code : Int) (ms : Nat) : hold code ms .detached = false := rfl

end Kade.Completion
