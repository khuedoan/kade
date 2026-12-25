import Model.Attachment

namespace Kade.Worker

/-! ## Input admission

The model counts published events, deliveries and events applied by the viewer.
The host revokes input on queue overrun. The worker encodes input with its
own modes. In the Rust replay the attachment writer drains the queue. These
counts do not measure when a remote display paints the corresponding frame.
Raw CLI bytes bypass encoding and line feed conversion.

The replay alphabet covers ASCII and the paste end marker.
The user confirms the exact pending text. A different paste needs its own decision. -/

structure Modes where
  cursorKeys : Bool := false
  bracketed : Bool := false
  linefeed : Bool := false
  deriving DecidableEq

inductive ModeChange where
  | cursorKeys (on : Bool)
  | bracketed (on : Bool)
  | linefeed (on : Bool)
  deriving DecidableEq

def Modes.set (m : Modes) : ModeChange → Modes
  | .cursorKeys on => { m with cursorKeys := on }
  | .bracketed on => { m with bracketed := on }
  | .linefeed on => { m with linefeed := on }

/-- A confirmed paste names the framing that the user approved. -/
inductive Intent where
  | up
  | enter
  | paste (text : List UInt8) (approved : Option Bool)
  deriving DecidableEq

def startPaste : List UInt8 := [27, 91, 50, 48, 48, 126]
def endPaste : List UInt8 := [27, 91, 50, 48, 49, 126]

structure PendingPaste where
  text : List UInt8
  bracketed : Bool
  deriving DecidableEq

def PendingPaste.confirm (pending : PendingPaste) : Intent :=
  .paste pending.text (some pending.bracketed)

/-- An embedded end marker needs confirmation even with bracketed paste on. -/
def unsafePaste (bracketed : Bool) (text : List UInt8) : Bool :=
  decide (endPaste <:+: text) || (!bracketed && (text.contains 10 || text.contains 13))

/-- The control bytes replaced by Ghostty's input/paste.zig before framing. -/
def pasteByte (b : UInt8) : UInt8 :=
  if [0, 3, 4, 5, 8, 15, 17, 18, 19, 21, 22, 23, 26, 27, 28, 127].contains b then 32 else b

theorem paste_no_escape (text : List UInt8) : 27 ∉ text.map pasteByte := by
  intro h
  obtain ⟨b, _, hb⟩ := List.mem_map.mp h
  unfold pasteByte at hb
  split at hb
  · contradiction
  · subst b
    contradiction

def encode (m : Modes) : Intent → List UInt8
  | .up => if m.cursorKeys then [27, 79, 65] else [27, 91, 65]
  | .enter => [13]
  | .paste text _ =>
    let text := text.map pasteByte
    if m.bracketed then startPaste ++ text ++ endPaste
    else text.map fun b => if b = 10 then 13 else b

/-- ANSI mode 20 converts each carriage return once, before byte accounting. -/
def crlf (m : Modes) (bytes : List UInt8) : List UInt8 :=
  if m.linefeed then bytes.flatMap fun b => if b = 13 then [13, 10] else [b] else bytes

def prompt (bracketed : Bool) (text : List UInt8) (approved : Option Bool) :
    Option PendingPaste :=
  if unsafePaste bracketed text && approved != some bracketed then some ⟨text, bracketed⟩
  else none

inductive Admission where
  | written (bytes : List UInt8)
  | lagged
  | rejected
  deriving DecidableEq

def admit (m : Modes) (published delivered applied : Nat) (i : Intent) : Admission :=
  if Attachment.queueCapacity < published - delivered then .lagged
  else if delivered < applied ∨ published < applied ∨ Attachment.queueCapacity < published - applied
    then .rejected
  else match i with
    | .paste text approved =>
      if (prompt m.bracketed text approved).isSome then .rejected
      else .written (crlf m (encode m i))
    | _ => .written (crlf m (encode m i))

theorem written_in_window (m : Modes) (published delivered applied : Nat) (i : Intent)
    (bytes : List UInt8) (written : admit m published delivered applied i = .written bytes) :
    applied ≤ delivered ∧ applied ≤ published ∧ published ≤ applied + Attachment.queueCapacity := by
  unfold admit at written
  split at written
  · contradiction
  split at written
  · contradiction
  omega

theorem overrun_rejected (m : Modes) (published delivered applied : Nat) (i : Intent)
    (gap : Attachment.queueCapacity < published - delivered) :
    admit m published delivered applied i = .lagged := by
  simp [admit, gap]

theorem stale_confirmation (m : Modes) (published delivered applied : Nat) (text : List UInt8)
    (approved : Option Bool) (fits : published - delivered ≤ Attachment.queueCapacity)
    (risky : unsafePaste m.bracketed text = true) (stale : approved ≠ some m.bracketed) :
    admit m published delivered applied (.paste text approved) = .rejected := by
  simp [admit, Nat.not_lt.mpr fits, prompt, risky, stale]

theorem confirmation_preserves_text (bracketed : Bool) (text : List UInt8)
    (approval : Option Bool) (pending : PendingPaste)
    (asked : prompt bracketed text approval = some pending) :
    pending.confirm = .paste text (some bracketed) := by
  unfold prompt at asked
  split at asked
  · cases asked
    rfl
  · contradiction

end Kade.Worker
