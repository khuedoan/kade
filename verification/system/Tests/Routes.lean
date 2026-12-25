import Tests.Distributed

/-! Replay all orderings of old and current connection callbacks. Both
servers use the same session and block IDs, with different terminal text. -/
namespace Distributed
open Kade.Network

private def checkRoutes (d : Desktop) (tickets : List Connection) : IO Unit := do
  for server in [Server.mk 0, Server.mk 1] do
    for ticket in tickets do
      let expected := if routable d ticket ⟨server, 1, 1⟩ then
          if server.key == 0 then "A" else "B"
        else "-"
      IO.println s!"route {server.key} {ticket.server.key} {ticket.generation} {expected}"

def replay : IO Unit := do
  for primary in [0, 1] do
    let a : Server := ⟨primary⟩
    let b : Server := ⟨1 - primary⟩
    let old : Connection := ⟨a, 1⟩
    let current : Connection := ⟨a, 2⟩
    let other : Connection := ⟨b, 1⟩
    for order in Kade.Tests.callbackOrders old current do
      IO.println "reset"
      IO.println "distributed"
      let mut d : Desktop := fun _ => ⟨0, .offline⟩
      for ticket in [old, other, current] do
        d := connect d ticket.server
        IO.println s!"begin {ticket.server.key} {ticket.generation}"
        if ticket != current then
          d := receive d ticket (.bootstrap 1)
          IO.println s!"ready {ticket.server.key} {ticket.generation}"
      let tickets := [old, current, other]
      checkRoutes d tickets
      for (ticket, msg) in order do
        let op ← match msg with
          | .bootstrap _ => pure s!"ready {ticket.server.key} {ticket.generation}"
          | .lost => pure s!"lost {ticket.server.key} {ticket.generation}"
          | .event _ => throw (IO.userError "unexpected event")
        d := receive d ticket msg
        IO.println op
        checkRoutes d tickets

end Distributed
