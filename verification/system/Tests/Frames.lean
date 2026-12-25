import Model.SynchronizedOutput

open Kade.SynchronizedOutput

private def name : Command → String
  | .beginHold => "begin"
  | .endHold => "end"
  | .write => "write"

def main : IO Unit := do
  for start in [0, 1234] do
    for delay in [0, 1, 999, 1000, 1001, 5000] do
      for stop in [false, true] do
        IO.println "reset"
        let mut prev := Decision.release
        let trace : List (Nat × Command) :=
          [(0, .beginHold), (delay / 2, .beginHold), (delay, if stop then .endHold else .write),
           (delay, .write), (delay + 1000, .write),
           (delay + 1001, .beginHold), (delay + 1002, .endHold)]
        for (offset, cmd) in trace do
          let now := start + offset
          prev := step prev cmd now
          let result := match prev with
            | .release => "release"
            | .defer deadline => toString deadline
          IO.println s!"{now} {name cmd} {result}"
  IO.println "reset"
  let first := step .release .beginHold 0
  let next := step (step first .endHold 900) .beginHold 900
  for (now, label, state) in [(0, "begin", first), (900, "restart", next),
      (1000, "write", step next .write 1000), (1900, "write", step next .write 1900)] do
    let result := match state with
      | .release => "release"
      | .defer deadline => toString deadline
    IO.println s!"{now} {label} {result}"
  for delay in [0, 999, 1000] do
    IO.println "reset"
    let held := step .release .beginHold 0
    IO.println "0 begin 1000"
    let (done, release) := finish held
    if release && done == .release then IO.println s!"{delay} eof release"
