import Protocol.Epoch
import Model.Connection

/-!
# Connection generations and delayed messages

The first allocated generation is 1. Veil index n names generation n+1.
Pending deliveries belong to the network and survive a link replacement.
-/

namespace Kade.Network
namespace Link

noncomputable abbrev epochs := Epoch.relationalTransitionSystem Nat

def observe (link : Link) (pending : Nat → Bool) : Epoch.State (Epoch.FieldAbstractType Nat) :=
  let active := !(link.phase matches .offline)
  { current := fun n => decide (n + 1 = link.generation.val) && active
    retired := fun n => decide (n + 1 < link.generation.val) ||
      (decide (n + 1 = link.generation.val) && !active)
    pending }

variable (d : Desktop) (s : Server) (pending : Nat → Bool)

theorem connect_step :
    epochs.tr {} ((d s).observe pending) (.connect (d s).generation.val)
      ((connect d s s).observe pending) := by
  simp only [epochs, Epoch.relationalTransitionSystem, Epoch.Next, Epoch.NextAct,
    Epoch.connect.ext.derived_eq, Epoch.connect.ext.tr]
  refine ⟨?_, ?_, trivial, ?_⟩
  · simp [getFrom, Veil.FieldRepresentation.get, observe]
  · simp [getFrom, Veil.FieldRepresentation.get, observe]
  · apply Epoch.State.ext <;> funext g <;> simp only [nextSimp, getFrom, setIn] <;>
      simp [observe, connect, update] <;> grind

/-- Only loss of the current active connection retires a generation.
Bootstrap and event messages leave the epoch projection unchanged. -/
def lossIndex (link : Link) (m : Message) : Option Nat :=
  match m, link.phase, link.generation.val with
  | .lost, .connecting, n + 1 | .lost, .ready _, n + 1 => some n
  | _, _, _ => none

theorem receive_step (c : Connection) (m : Message) :
    let before := (d s).observe pending
    let after := (receive d c m s).observe pending
    if s = c.server ∧ (d s).generation = c.generation then
      match lossIndex (d s) m with
      | some g => epochs.tr {} before (.disconnect g) after
      | none => before = after
    else before = after := by
  simp only [receive, lossIndex]
  split
  · cases phase : (d s).phase <;> cases m <;> try (solve | simp [observe, phase, advance])
    all_goals
      cases gen : (d s).generation.val with
      | zero => simp [observe, gen]
      | succ g =>
        simp only [epochs, Epoch.relationalTransitionSystem, Epoch.Next, Epoch.NextAct,
          Epoch.disconnect.ext.derived_eq, Epoch.disconnect.ext.tr]
        refine ⟨?_, trivial, ?_⟩
        · simp [getFrom, Veil.FieldRepresentation.get, observe, phase, gen]
        · apply Epoch.State.ext <;> funext j <;> simp only [nextSimp, getFrom, setIn] <;>
            simp [observe, phase, gen, advance] <;> grind
  · rfl

local macro "compare_pending" : tactic => `(tactic|
  (apply Epoch.State.ext <;> funext j <;> simp only [nextSimp, getFrom, setIn] <;> simp [observe]
   grind))

theorem send_step (link : Link) (g : Nat) (active : (link.observe pending).current g = true) :
    epochs.tr {} (link.observe pending) (.send g)
      (link.observe (fun j => if j = g then true else pending j)) := by
  simp only [epochs, Epoch.relationalTransitionSystem, Epoch.Next, Epoch.NextAct,
    Epoch.send.ext.derived_eq, Epoch.send.ext.tr]
  refine ⟨active, trivial, ?_⟩
  compare_pending

theorem deliver_step (link : Link) (g : Nat) (queued : pending g = true) :
    epochs.tr {} (link.observe pending) (.deliver g)
      (link.observe (fun j => if j = g then false else pending j)) := by
  simp only [epochs, Epoch.relationalTransitionSystem, Epoch.Next, Epoch.NextAct,
    Epoch.deliver.ext.derived_eq, Epoch.deliver.ext.tr]
  refine ⟨queued, trivial, ?_⟩
  compare_pending

end Link
end Kade.Network
