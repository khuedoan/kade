import Model.Attachment

/-!
# Progress after output stops

A restored viewer eventually catches up if its queue fits and polls continue.
The schedule permits arbitrarily long finite waits between polls.
-/

namespace Kade
open Attachment

structure Fair (c : Nat) (trace : Nat → View) where
  scheduled : Nat → Bool
  progress : ∀ t, ∃ delay, scheduled (t + delay) = true
  transition : ∀ t, trace (t + 1) =
    if scheduled t then (poll c (trace t)).1 else trace t

theorem Fair.next {c trace} (fair : Fair c trace) (t : Nat) :
    ∃ u, t < u ∧ trace u = (poll c (trace t)).1 := by
  obtain ⟨delay, scheduled⟩ := fair.progress t
  induction delay generalizing t with
  | zero =>
    rw [Nat.add_zero] at scheduled
    exact ⟨t + 1, by omega, by simpa [scheduled] using fair.transition t⟩
  | succ n ih =>
    cases now : fair.scheduled t with
    | true => exact ⟨t + 1, by omega, by simpa [now] using fair.transition t⟩
    | false =>
      have idle : trace (t + 1) = trace t := by simpa [now] using fair.transition t
      obtain ⟨u, later, result⟩ := ih (t + 1) (by
        rw [show t + 1 + n = t + n.succ by omega]
        exact scheduled)
      exact ⟨u, by omega, by rwa [idle] at result⟩

theorem drain {c trace} (fair : Fair c trace) (t : Nat) (h q : History)
    (start : trace t = .live h q) (fits : q.length ≤ c) :
    ∃ u, t ≤ u ∧ trace u = .live (h ++ q) [] := by
  induction q generalizing t h with
  | nil => exact ⟨t, Nat.le_refl _, by simpa using start⟩
  | cons e rest ih =>
    obtain ⟨u, later, polled⟩ := fair.next t
    rw [start, next_event c h rest e fits] at polled
    obtain ⟨v, after, done⟩ := ih u _ polled (by simp at fits; omega)
    exact ⟨v, by omega, by simpa using done⟩

theorem liveness {c trace} (fair : Fair c trace) (t : Nat) (s : State) (i : ClientId)
    (valid : s.Valid) (same : trace t = s.views i)
    (live : ∃ h q, s.views i = .live h q ∧ q.length ≤ c) :
    ∃ u, t ≤ u ∧ trace u = .live s.history [] := by
  obtain ⟨h, q, restored, fits⟩ := live
  have exactHistory := valid i
  rw [restored] at exactHistory
  change h ++ q = s.history at exactHistory
  rw [← exactHistory]
  exact drain fair t h q (same.trans restored) fits

end Kade
