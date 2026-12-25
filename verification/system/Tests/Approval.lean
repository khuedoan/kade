import Model.Approval

open Kade.Approval

def main : IO Unit := do
  let choices : List (String × Action) := [("s1", .stage 1 0), ("s2", .stage 2 0),
    ("c1", .confirm 1 0), ("c2", .confirm 2 0), ("switch", .revoke), ("new", .reconnect)]
  for first in choices do
    for second in choices do
      for last in choices do
        let mut s : Slot := {}
        let mut trace := []
        for (name, a) in [("s1", .stage 1 0), first, second, last] do
          let (next, result) := step s a
          trace := s!"{name}:{result.map Prod.snd |>.getD 0}" :: trace
          s := next
        IO.println (" ".intercalate trace.reverse)
