import Std

/-!
# Synchronized terminal output

The clock is monotonic and measured in milliseconds. A timeout clears
the hold until the next begin command. A second begin command
during the same hold must not extend its deadline.
-/

namespace Kade.SynchronizedOutput

inductive Decision where
  | release
  | defer (deadline : Nat)
  deriving DecidableEq

def poll (previous : Decision) (enabled : Bool) (now : Nat) : Decision :=
  if !enabled then .release
  else
    match previous with
    | .release => .defer (now + 1000)
    | .defer deadline => if now < deadline then previous else .release

theorem end_releases (prev now) : poll prev false now = .release := rfl

theorem expired (deadline now : Nat) (late : deadline ≤ now) :
    poll (.defer deadline) true now = .release := by
  simp [poll, Nat.not_lt.mpr late]

theorem fixed_deadline (start : Nat) (times : List Nat)
    (early : ∀ t ∈ times, t < start + 1000) :
    times.foldl (fun prev t => poll prev true t) (poll .release true start) =
      .defer (start + 1000) := by
  induction times with
  | nil => rfl
  | cons t ts ih =>
    have same : poll (poll .release true start) true t = poll .release true start := by
      simp [poll, early t List.mem_cons_self]
    rw [List.foldl_cons, same]
    exact ih fun n mem => early n (List.mem_cons_of_mem _ mem)

inductive Command where
  | beginHold | endHold | write

def step (prev : Decision) (cmd : Command) (now : Nat) : Decision :=
  match cmd with
  | .beginHold => poll prev true now
  | .endHold => .release
  | .write => poll prev (prev matches .defer _) now

theorem timeout_clears_hold (deadline now later : Nat) (late : deadline ≤ now) :
    step (step (.defer deadline) .write now) .write later = .release := by
  change step (poll (.defer deadline) true now) .write later = .release
  rw [expired deadline now late]
  rfl

/-- The final read can end during a hold. Publish a release only if the viewer needs one. -/
def finish : Decision → Decision × Bool
  | .release => (.release, false)
  | .defer _ => (.release, true)

theorem eof_releases_once (state : Decision) :
    (finish state).1 = .release ∧ (finish (finish state).1).2 = false ∧
    ((finish state).2 = true ↔ ∃ due, state = .defer due) := by
  cases state <;> simp [finish]

end Kade.SynchronizedOutput
