import Std

/-!
# Terminal stream

A fresh stream delivers decoded records in order. Snapshot parts stand for
the effects that produced the terminal state. The model excludes encoding,
offset resume and keyboard input.
-/

namespace Kade.Terminal

inductive Event where
  | output (bytes : List UInt8)
  | resize (cols rows : { n : Nat // 0 < n ∧ n ≤ 65535 }) (cellWidth cellHeight : Nat)
  | theme (palette : List UInt32)
  | childExited (code : Int)
  | eof
  deriving DecidableEq

abbrev History := List Event

inductive Record where
  | welcome
  | snapshot (part : History)
  | finish
  | update (event : Event)

inductive Client where
  | waiting
  | restoring (received : History)
  | live (applied : History)
  | failed

def receive : Client → Record → Client
  | .waiting, .welcome => .restoring []
  | .restoring h, .snapshot part => .restoring (h ++ part)
  | .restoring h, .finish => .live h
  | .live h, .update e => .live (h ++ [e])
  | _, _ => .failed

def read (c : Client) (records : List Record) := records.foldl receive c

theorem message_boundary (c : Client) (left right : List Record) :
    read c (left ++ right) = read (read c left) right := by
  simp [read]

theorem no_early_output (h e) :
    receive (.restoring h) (.update e) = .failed := rfl

theorem failure_is_final (records : List Record) :
    read .failed records = .failed := by
  induction records with
  | nil => rfl
  | cons r _ ih => cases r <;> exact ih

theorem restore_parts (parts : List History) (h : History) :
    read (.restoring h) (parts.map Record.snapshot) = .restoring (h ++ parts.flatten) := by
  induction parts generalizing h with
  | nil => simp [read]
  | cons p rest ih =>
    change read (.restoring (h ++ p)) (rest.map Record.snapshot) = _
    rw [ih]
    simp

theorem live_output (events : History) (h : History) :
    read (.live h) (events.map Record.update) = .live (h ++ events) := by
  induction events generalizing h with
  | nil => simp [read]
  | cons e rest ih =>
    change read (.live (h ++ [e])) (rest.map Record.update) = _
    rw [ih]
    simp

theorem fresh_attachment (parts : List History) (events : History) :
    read .waiting (.welcome :: (parts.map Record.snapshot ++ [.finish] ++
      events.map Record.update)) = .live (parts.flatten ++ events) := by
  change read (.restoring []) (_ ++ _ ++ _) = _
  rw [message_boundary, message_boundary, restore_parts]
  simp only [List.nil_append]
  exact live_output events _

end Kade.Terminal
