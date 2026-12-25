import Model.Flow

/-! Service order when requests and PTY output can both make progress. -/

open Kade.Flow

private def order (requests output : Nat) : String := Id.run do
  let mut queue : Queue := {
    block := { incarnation := 0 }
    requests := List.replicate requests ⟨0, 1, .input .cli 0⟩
    output := List.replicate output (.output [97]) }
  let mut result := ""
  for _ in [:requests + output] do
    queue := service (fun _ => ⟨1, .ready 0⟩) queue true
    result := result.push (if queue.outputTurn then 'r' else 'o')
  return result

def main : IO Unit := do
  for (requests, output) in [(1, 0), (0, 1), (2, 4), (4, 2), (16, 16)] do
    IO.println s!"{requests} {output} {order requests output}"
