import Model.Worker

/-! Exhaust three-event prefixes. Distinct bytes expose reordering.
A final output, exit and EOF force publication even after a failed write. -/

open Kade.Worker

private def events : List IoEvent :=
  [.writeFailed, .terminal (.output [65]), .terminal (.output [66]),
   .terminal (.childExited 17), .terminal .eof]

private def text (bytes : List UInt8) : String :=
  String.ofList (bytes.map fun b ↦ Char.ofNat b.toNat)

private def token : IoEvent → String
  | .writeFailed => "fail"
  | .terminal (.childExited code) => s!"exit{code}"
  | .terminal .eof => "eof"
  | .terminal (.output bytes) => text bytes
  | _ => "unsupported"

def main : IO Unit := do
  for a in events do
    for b in events do
      for c in events do
        let mut state : IoState := {}
        for e in [a, b, c, .terminal (.output [67]), .terminal (.childExited 0), .terminal .eof] do
          state := state.handle e
          let s := state.completion
          let resize := observe s == .running
          let status := if s.eof then s.code else none
          let code := (status.map toString).getD "-"
          IO.println s!"{token e} {state.writable} {resize} {code} [{text s.bytes}]"
