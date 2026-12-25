import Model.Reader

/-! Reader decisions on both sides of each boundary. -/

open Kade.Reader

def main (args : List String) : IO Unit := do
  if args == ["refill"] then
    let sizes := [1023, 1, 2048, 1024, 8]
    for stop in List.range (sizes.length + 1) do
      let reads := sizes.zipIdx.map fun (n, i) => (decide (i = stop), n)
      let accepted := refill false reads
      for (n, i) in sizes.zipIdx do
        IO.println s!"{i} {stop} {n} {accepted[i]?.getD 0}"
    return
  for bytes in [1, 1023, 1024, 1025, 65535] do
    for spins in [0, 15, 16] do
      for elapsed in [0, 2, 3, 4] do
        for idle in [true, false] do
          let decision := match gap bytes spins elapsed idle with
            | .spin => "spin"
            | .poll => "poll"
            | .deliver => "deliver"
          IO.println s!"{bytes} {spins} {elapsed} {idle} {decision}"
