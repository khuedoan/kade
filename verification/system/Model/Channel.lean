import Model.FrameWriter
import Model.Connection
import Model.Machine

/-! One write trace describes one frame on its original server connection. -/

namespace Kade.Network

structure Channel where
  desktop : Desktop := fun _ => ⟨0, .offline⟩
  queues : Nat → List Message := fun _ => []

namespace Channel

inductive Action where
  | reconnect
  | send (message : Message)
  | deliver (index : Nat)

def pending (ch : Channel) (g : Nat) : Bool := !(ch.queues g).isEmpty

def step (server : Server) (ch : Channel) : Action → Channel
  | .reconnect => { ch with desktop := connect ch.desktop server }
  | .send m =>
    let link := ch.desktop server
    match link.generation.val, link.phase with
    | 0, _ | _, .offline => ch
    | g + 1, _ => { ch with queues := fun j => if j = g then ch.queues g ++ [m] else ch.queues j }
  | .deliver g =>
    match ch.queues g with
    | [] => ch
    | m :: rest =>
      { desktop := receive ch.desktop ⟨server, ⟨g + 1⟩⟩ m
        queues := fun j => if j = g then rest else ch.queues j }

def protocol (server : Server) := machine ({} : Channel) (step server)

def write (ch : Channel) (connection : Connection) (encode : Message → List UInt8)
    (m : Message) (events : List FrameWriter.Event) : Channel :=
  let writer := events.foldl FrameWriter.step { pending := encode m }
  if writer.status = .done ∧ (ch.desktop connection.server).generation = connection.generation
  then
    step connection.server ch (.send m)
  else ch

theorem write_committed {ch : Channel} {c : Connection} {encode m events}
    (changed : ch.write c encode m events ≠ ch) :
    let writer := events.foldl FrameWriter.step { pending := encode m }
    writer.status = .done ∧ writer.sent = encode m ∧
      (ch.desktop c.server).generation = c.generation ∧
      ch.write c encode m events = step c.server ch (.send m) := by
  simp only [write] at changed ⊢
  split at changed
  · rename_i ok
    exact ⟨ok.1, FrameWriter.complete_once _ _ ok.1, ok.2, by rw [ite_eq_left ok]⟩
  · contradiction

theorem write_enqueues {ch : Channel} {c : Connection} {encode : Message → List UInt8}
    {m g} {events : List FrameWriter.Event} (active : (ch.desktop c.server).phase ≠ .offline)
    (current : (ch.desktop c.server).generation = c.generation)
    (index : c.generation.val = g + 1)
    (flushed : (events.foldl FrameWriter.step { pending := encode m }).status = .done) :
    (ch.write c encode m events).queues g = ch.queues g ++ [m] := by
  cases phase : (ch.desktop c.server).phase <;> simp_all [write, step]

theorem write_reachable {ch : Channel} (c : Connection) (encode m events)
    (prior : (protocol c.server).reachable () ch) :
    (protocol c.server).reachable () (ch.write c encode m events) := by
  simp only [write]
  split
  · exact .step _ _ prior ⟨.send m, rfl⟩
  · exact prior

end Channel
end Kade.Network
