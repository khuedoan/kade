import Model.Split

set_option autoImplicit false

open Kade.Split in
def main (args : List String) : IO Unit := do
  if args == ["floating"] then
    for (span, start, size) in [(1, 0, 1), (119, 0, 119), (120, 0, 120),
        (219, 0, 219), (220, 0, 220), (800, 53, 301), (800, 499, 301)] do
      for delta in ([-2147483648, -39, 0, 17, 2147483647] : List Int) do
        let (x, w) := resize true span 220 start size delta
        let (y, h) := resize true span 120 start size delta
        let (_, right) := resize false span 220 start size delta
        let (_, bottom) := resize false span 120 start size delta
        let row := [span, start, size, delta, x, y, w, h, right, bottom]
        IO.println (String.intercalate "\t" (row.map toString))
    return
  for n in [0, 1, 2, 9, 10, 11, 99, 100, 101, 240, 309, 310, 311, 799, 801, 1520, 1000000, 2147483647] do
    for share in [10000, 100000, 450000, 455555, 500000, 503290, 603923, 900000, 990000] do
      let start : Int := divider n share
      let (lo, hi) := limits n start 150 160
      let deltas : List Int := [-2147483648, -17, 0, 39, 2147483647]
      let targets := deltas.map (fun d => toString (drag n start 150 160 d))
      IO.println (String.intercalate "\t" ([toString n, toString share, toString start,
        toString (saved n start.toNat),
        toString lo, toString hi] ++ targets))
