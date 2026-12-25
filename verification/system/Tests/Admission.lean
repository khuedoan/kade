import Model.Admission

/-! Typed input after zero, one and many mode changes. The view applies a
prefix of the published events, prepares the input, and submits it after the
worker publishes the rest. Filler events change no mode. The last cases put
the view one event inside, at and beyond the queue capacity.

Each line lists the changes, the filler count, the delivered and applied counts, the intent
and the result. Written bytes are decimal. -/

open Kade.Worker

private def changeToken : ModeChange → String
  | .cursorKeys on => s!"c{if on then 1 else 0}"
  | .bracketed on => s!"b{if on then 1 else 0}"
  | .linefeed on => s!"l{if on then 1 else 0}"

private def patterns : List (List ModeChange) :=
  [[], [.cursorKeys true], [.bracketed true], [.linefeed true],
   [.cursorKeys true, .bracketed true, .linefeed true],
   [.linefeed true, .bracketed true, .cursorKeys true, .linefeed false],
   [.bracketed true, .bracketed false]]

private def newline : List UInt8 := [97, 10, 98]

private def intents : List (String × Intent) :=
  [("up", .up), ("enter", .enter), ("x", .paste [120] none), ("paste", .paste newline none),
   ("paste0", PendingPaste.confirm ⟨newline, false⟩), ("paste1", PendingPaste.confirm ⟨endPaste, true⟩)]

private def result : Admission → String
  | .lagged => "lagged"
  | .rejected => "rejected"
  | .written bytes => ",".intercalate (bytes.map (toString ·.toNat))

private def line (changes : List ModeChange) (filler delivered applied : Nat) (name : String)
    (intent : Intent) : String :=
  let modes := changes.foldl Modes.set {}
  let names := if changes.isEmpty then "-" else ",".intercalate (changes.map changeToken)
  let published := changes.length + filler
  s!"{names} {filler} {delivered} {applied} {name} {result (admit modes published delivered applied intent)}"

def main : IO Unit := do
  for changes in patterns do
    for applied in ([0, 1, changes.length].filter (· ≤ changes.length)).eraseDups do
      for (name, intent) in intents do
        IO.println (line changes 0 applied applied name intent)
  let cap := Kade.Attachment.queueCapacity
  for filler in [cap - 2, cap - 1, cap] do
    IO.println (line [.bracketed true] filler 0 0 "x" (.paste [120] none))
    IO.println (line [] filler 0 0 "paste" (.paste newline none))
  for (published, delivered, applied) in [(0, 0, 1), (1, 0, 1), (1, 1, 1),
      (cap + 1, cap + 1, 0), (cap + 1, cap + 1, 1)] do
    IO.println (line [] published delivered applied "x" (.paste [120] none))
