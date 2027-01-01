import Std

set_option autoImplicit false

namespace Kade.Compatibility

def currentClient : Nat := 28

def permits (client : Nat) (protocol : Option Nat) : Bool :=
  protocol == some client

def dispatch {W : Type} (client : Nat) (host : Option Nat) (perform : W → W) (state : W) : W :=
  if permits client host then perform state else state

def cliPermits (host confirmed : Option Nat) (sameRun legacyCommand : Bool) : Bool :=
  permits currentClient host ||
    ((host == some 27 || (legacyCommand && (host == some 23 || host == some 26))) && confirmed == host && sameRun)

theorem legacyRequiresSameRun (host confirmed : Option Nat) (legacyCommand : Bool)
    (different : host ≠ some currentClient) :
    cliPermits host confirmed false legacyCommand = false := by
  simp [cliPermits, permits, different]

theorem legacyRequiresSameProtocol (host confirmed : Option Nat) (sameRun legacyCommand : Bool)
    (older : host ≠ some currentClient) (different : confirmed ≠ host) :
    cliPermits host confirmed sameRun legacyCommand = false := by
  simp [cliPermits, permits, older, different]

variable {W : Type} (client : Nat) (perform : W → W) (state : W) (protocol : Nat)

theorem failedDiscoveryPreservesState :
    dispatch client none perform state = state := by
  simp [dispatch, permits]

theorem incompatiblePreservesState (different : protocol ≠ client) :
    dispatch client (some protocol) perform state = state := by
  simp [dispatch, permits, different]

theorem matchingRuns :
    dispatch client (some client) perform state = perform state := by
  simp [dispatch, permits]

theorem rejectedTracePreservesState (trace : List (Option Nat))
    (blocked : ∀ host ∈ trace, permits client host = false) :
    trace.foldl (fun s host => dispatch client host perform s) state = state := by
  induction trace with
  | nil => rfl
  | cons host rest ih =>
    have first := blocked host (by simp)
    simp only [List.foldl_cons, dispatch, first, Bool.false_eq_true, ↓reduceIte]
    exact ih (fun other mem => blocked other (by simp [mem]))

end Kade.Compatibility
