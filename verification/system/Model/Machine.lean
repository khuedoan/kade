import Veil.Core.Tools.ModelChecker.TransitionSystem

/-!
# Executable state machines

Veil reachability is equivalent to running a finite list of inputs.
-/

namespace Kade

/-- Interpret an executable handler as a Veil system with one label per input. -/
def machine (start : σ) (handle : σ → α → σ) : Veil.RelationalTransitionSystem Unit σ α where
  assumptions _ := True
  init _ s := s = start
  tr _ s input next := next = handle s input

theorem machine.induction {start : σ} {handle : σ → α → σ} {P : σ → Prop}
    (init : P start) (step : ∀ s a, (machine start handle).reachable () s → P s → P (handle s a))
    {s : σ} (reached : (machine start handle).reachable () s) : P s := by
  induction reached with
  | init s _ start => exact start ▸ init
  | step s next prior transition ih =>
    obtain ⟨a, eq⟩ := transition
    exact eq ▸ step s a prior ih

theorem machine.reachable_iff {start : σ} {handle : σ → α → σ} {s : σ} :
    (machine start handle).reachable () s ↔ ∃ inputs : List α, inputs.foldl handle start = s := by
  constructor
  · intro reached
    induction reached with
    | init s _ initial => exact ⟨[], Eq.symm initial⟩
    | step s next _ transition ih =>
      obtain ⟨inputs, rfl⟩ := ih
      obtain ⟨input, eq⟩ := transition
      exact ⟨inputs ++ [input], by rw [List.foldl_append]; exact Eq.symm eq⟩
  · rintro ⟨inputs, rfl⟩
    apply List.foldlRecOn (motive := (machine start handle).reachable ())
    · exact .init start trivial rfl
    · exact fun s prior input _ => .step s _ prior ⟨input, rfl⟩

end Kade
