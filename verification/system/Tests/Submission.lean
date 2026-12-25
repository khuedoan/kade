import Model.Submission

open Kade.Network Kade.Network.Submission

private def desktop (n : Nat) : Desktop :=
  fun _ => ⟨⟨n⟩, if n = 0 then .offline else .ready 0⟩

def main : IO Unit := do
  let t : Target := ⟨⟨0⟩, 1, 1⟩
  for issued in [0, 1, 2] do
    for accepted in [0, 1, 2] do
      for active in [0, 1, 2] do
        let pending := queue (desktop accepted) ⟨t.server, ⟨issued⟩⟩ t
        let sent := writes t pending [desktop active, desktop issued]
        IO.println s!"{issued} {accepted} {active} {pending.isSome} {sent.length}"
