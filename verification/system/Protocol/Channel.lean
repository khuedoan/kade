import Model.Channel
import Protocol.Connections

namespace Kade.Network.Channel

variable {server : Server} {ch : Channel}

def Represents (server : Server) (ch : Channel) : Prop :=
  Link.epochs.reachable {} ((ch.desktop server).observe ch.pending)

private theorem received (d : Desktop) (pending : Nat → Bool)
    (r : Link.epochs.reachable {} ((d server).observe pending)) (c : Connection) (m : Message) :
    Link.epochs.reachable {} ((receive d c m server).observe pending) := by
  have change := Link.receive_step d server pending c m
  dsimp only at change
  split at change
  · split at change
    · exact .step _ _ r ⟨_, change⟩
    · rwa [← change]
  · rwa [← change]

theorem Represents.send (r : Represents server ch) (m : Message) :
    Represents server (step server ch (.send m)) := by
  simp only [step]
  split
  · exact r
  · exact r
  · rename_i g gen active
    have current : ((ch.desktop server).observe ch.pending).current g = true := by
      cases e : (ch.desktop server).phase <;> simp [Link.observe, gen, e]
      grind
    refine .step _ _ r ⟨.send g, ?_⟩
    have queued : (fun j => if j = g then true else ch.pending j) =
        pending { ch with queues := fun j =>
          if j = g then ch.queues g ++ [m] else ch.queues j } := by
      funext j
      by_cases eq : j = g <;> simp [pending, eq]
    exact queued ▸ Link.send_step ch.pending _ g current

theorem Represents.deliver (r : Represents server ch) (g : Nat) :
    Represents server (step server ch (.deliver g)) := by
  cases q : ch.queues g with
  | nil => simpa [step, q] using r
  | cons m rest =>
    simp only [step, q, Represents]
    apply received
    change Link.epochs.reachable {} ((ch.desktop server).observe
      (pending { ch with queues := fun j => if j = g then rest else ch.queues j }))
    cases rest with
    | nil =>
      have queued : ch.pending g = true := by simp [pending, q]
      have cleared : pending { ch with queues := fun j => if j = g then [] else ch.queues j } =
          fun j => if j = g then false else ch.pending j := by
        funext j
        by_cases eq : j = g <;> simp [pending, eq]
      rw [cleared]
      exact .step _ _ r ⟨.deliver g, Link.deliver_step ch.pending _ g queued⟩
    | cons n tail =>
      have same : pending { ch with queues := fun j => if j = g then n :: tail else ch.queues j } =
          ch.pending := by
        funext j
        by_cases eq : j = g <;> simp [pending, eq, q]
      rw [same]
      exact r

theorem projects (reached : (protocol server).reachable () ch) : Represents server ch := by
  refine machine.induction ?_ (fun s cmd _ ih => ?_) reached
  · exact .init _ trivial ⟨trivial, rfl⟩
  · cases cmd with
    | reconnect => exact .step _ _ ih ⟨_, Network.Link.connect_step s.desktop server s.pending⟩
    | send m => exact ih.send m
    | deliver g => exact ih.deliver g

def EpochSafe (s : Epoch.State (Epoch.FieldAbstractType Nat)) : Prop :=
  Epoch.Safeties (Epoch.Theory Nat) (Epoch.State (Epoch.FieldAbstractType Nat)) Nat
    (Epoch.FieldAbstractType Nat) (χ_rep := Epoch.instAbstractFieldRepresentation Nat)
    (χ_rep_lawful := Epoch.instLawfulAbstractFieldRepresentation Nat) {} s

theorem safety (reached : (protocol server).reachable () ch) :
    EpochSafe ((ch.desktop server).observe ch.pending) :=
  Epoch.ic3_safe Nat {} _ (projects reached)

theorem delivery (reached : (protocol server).reachable () ch) (g : Nat)
    (changed : (step server ch (.deliver g)).desktop ≠ ch.desktop) :
    ch.pending g = true ∧ ((ch.desktop server).observe ch.pending).current g = true := by
  cases q : ch.queues g with
  | nil => simp [step, q] at changed
  | cons m rest =>
    have queued : ch.pending g = true := by simp [pending, q]
    refine ⟨queued, ?_⟩
    rcases (safety reached).2.2 g queued with active | retired
    · exact active
    exfalso
    apply changed
    funext s
    by_cases same : s = server
    · subst s
      simp [step, q, receive]
      intro eq
      have gen := congrArg TaggedId.val eq
      cases phase : (ch.desktop server).phase <;>
        simp [Veil.FieldRepresentation.get, phase, gen] at retired
      cases m <;> simp [advance] <;> rw [← phase]
    · simp [step, q, receive, same]

end Kade.Network.Channel
