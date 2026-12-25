import Model.Channel

namespace Kade.Tests
open Kade.Network

private def orders : List α → List (List α)
  | [] => [[]]
  | x :: xs => (orders xs).flatMap fun ys =>
      (List.range (ys.length + 1)).map fun n => ys.take n ++ [x] ++ ys.drop n

def callbackOrders (old current : Connection) : List (List (Connection × Message)) :=
  orders [(old, .bootstrap 1), (old, .lost), (current, .bootstrap 2), (current, .lost)]

private def isolated (a b : Server) : Bool := Id.run do
  let old : Connection := ⟨a, 1⟩
  let current : Connection := ⟨a, 2⟩
  let other : Connection := ⟨b, 1⟩
  let start : Desktop := fun _ => ⟨0, .offline⟩
  let first := receive (connect start a) old (.bootstrap 1)
  let both := receive (connect first b) other (.bootstrap 1)
  for order in callbackOrders old current do
    let mut d := connect both a
    for (c, m) in order do
      d := receive d c m
      if routable d old ⟨a, 1, 1⟩ || routable d current ⟨b, 1, 1⟩ ||
          !routable d other ⟨b, 1, 1⟩ then return false
    if routable d current ⟨a, 1, 1⟩ then return false
  return true

example : isolated ⟨0⟩ ⟨1⟩ && isolated ⟨1⟩ ⟨0⟩ := by decide

private def staleBootstrap : Channel :=
  let actions : List Channel.Action := [.reconnect, .send (.bootstrap 5), .reconnect, .deliver 0]
  actions.foldl (Channel.step ⟨0⟩) {}

example : (staleBootstrap.desktop ⟨0⟩).phase = .connecting := by rfl
example : routable staleBootstrap.desktop ⟨⟨0⟩, 2⟩ ⟨⟨0⟩, 1, 1⟩ = false := by decide

private def delayed : Channel :=
  let actions : List Channel.Action :=
    [.reconnect, .send (.bootstrap 8), .send .lost, .reconnect, .send (.bootstrap 10),
     .deliver 1, .deliver 0, .send (.event 11), .deliver 0, .deliver 1]
  actions.foldl (Channel.step ⟨0⟩) {}

example : (delayed.desktop ⟨0⟩).generation = 2 := by decide
example : (delayed.desktop ⟨0⟩).phase = .ready 11 := by rfl
example : (delayed.pending 0 || delayed.pending 1) = false := by decide

end Kade.Tests
