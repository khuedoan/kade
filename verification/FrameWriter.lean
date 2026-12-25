import Model.FrameWriter

set_option autoImplicit false

namespace Kade.FrameWriter

def code : Event → Char
  | .write => 'w'
  | .interrupt => 'i'
  | .broken => 'b'
  | .zero => 'z'
  | .flush => 'f'

def result : Status → String
  | .writing => "pending"
  | .done => "ok"
  | .broken => "broken"
  | .zero => "zero"

end Kade.FrameWriter

open Kade.FrameWriter in
def main : IO Unit := do
  let wire : List UInt8 := [111, 0, 0, 0, 3, 97, 98, 99]
  for offset in List.range (wire.length + 1) do
    for n in [0, 1, 3] do
      let start := List.replicate offset Event.write ++ List.replicate n Event.interrupt
      let success := List.replicate (wire.length - offset) Event.write ++ [.flush]
      let endings := [success, [.broken]] ++ if offset < wire.length then [[.zero]] else []
      for ending in endings do
        let events := start ++ ending
        let s := events.foldl step { pending := wire }
        IO.println s!"{String.ofList (events.map code)}\t{s.sent.length}\t{result s.status}\t{s.wakeups}"
