set_option autoImplicit false

namespace Kade.Demand

structure View where
  visible : List Nat
  recent : List Nat

def budget : Nat := 4

def visibleNow (view : View) (panes : List Nat) : View :=
  if panes.isEmpty then ⟨[], []⟩
  else
    let candidates := (view.recent ++ view.visible).filter fun id => !panes.contains id
    ⟨panes, candidates.drop (candidates.length - budget)⟩

def retains (view : View) (pane : Nat) : Bool :=
  view.visible.contains pane || view.recent.contains pane

theorem visibleRetained (view : View) (pane : Nat) (visible : pane ∈ view.visible) :
    retains view pane = true := by
  simp [retains, visible]

theorem recentBounded (view : View) (panes : List Nat) :
    (visibleNow view panes).recent.length ≤ budget := by
  unfold visibleNow
  split
  · simp
  · simp only [List.length_drop]
    omega

theorem hideReleases (view : View) (pane : Nat) : retains (visibleNow view []) pane = false := by
  simp [retains, visibleNow]

def release (retained restoring known attached ready queued : Bool) : Bool :=
  !retained && !restoring && known && attached && (ready || !queued)

theorem restoringKeepsViewer (retained known attached ready queued : Bool) :
    release retained true known attached ready queued = false := by
  simp [release]

theorem retainedKeepsViewer (restoring known attached ready queued : Bool) :
    release true restoring known attached ready queued = false := by
  simp [release]

theorem keepFirstInput (retained restoring known attached : Bool) :
    release retained restoring known attached false true = false := by
  simp [release]

def releaseTraces : IO Unit := do
  let screens : List (String × Bool × Bool) :=
    [("dormant", false, false), ("connecting", true, false), ("live", true, true),
     ("busy", true, true), ("disconnected", true, false), ("closed", false, false)]
  for (name, attached, ready) in screens do
    for retained in [false, true] do
      for restoring in [false, true] do
        for known in [false, true] do
          for queued in [false, true] do
            let result := release retained restoring known attached ready queued
            IO.println s!"release\t{name}\t{retained}\t{restoring}\t{known}\t{queued}\t{result}"

def operations : List (String × List Nat) :=
  [("-", []), ("0", [0]), ("1", [1]), ("5", [5]), ("01", [0, 1]), ("34", [3, 4])]

def visibility : IO Unit := do
  for initial in [[], [0, 1, 2, 3, 4, 5]] do
    let state := initial.foldl (fun state pane => visibleNow state [pane]) (⟨[], []⟩ : View)
    for a in operations do
      for b in operations do
        let view := visibleNow (visibleNow state a.2) b.2
        let start := if initial.isEmpty then "" else "0,1,2,3,4,5,"
        let mask := String.join ((List.range 6).map fun id => if retains view id then "1" else "0")
        IO.println s!"show\t{start}{a.1},{b.1}\t{mask}"

inductive Screen where
  | dormant | disconnected | connecting | live | closed
  deriving DecidableEq

def wakeOnDisplay (sameBlock sameRun sameProcess : Bool) (screen : Screen) : Bool :=
  sameBlock && (!sameRun || sameProcess) &&
    (screen == .dormant || (screen == .disconnected && !sameRun))

theorem hiddenRestartWakes (sameProcess : Bool) :
    wakeOnDisplay true false sameProcess .disconnected = true := by
  simp [wakeOnDisplay]

theorem redrawDoesNotRetry (sameProcess : Bool) :
    wakeOnDisplay true true sameProcess .disconnected = false := by
  simp [wakeOnDisplay]

theorem redrawNeverRedirects (sameRun sameProcess : Bool) (screen : Screen) :
    wakeOnDisplay false sameRun sameProcess screen = false := by
  simp [wakeOnDisplay]

theorem replacementInSameRunRejected (screen : Screen) :
    wakeOnDisplay true true false screen = false := by
  simp [wakeOnDisplay]

def wakeTraces : IO Unit := do
  let screens : List (String × Screen) :=
    [("dormant", .dormant), ("disconnected", .disconnected), ("connecting", .connecting),
     ("live", .live), ("closed", .closed)]
  for (name, screen) in screens do
    for block in [true, false] do
      for run in [true, false] do
        for process in [true, false] do
          let result := wakeOnDisplay block run process screen
          IO.println s!"wake\t{name}\t{block}\t{run}\t{process}\t{result}"

end Kade.Demand

open Kade.Demand in
def main : IO Unit := do
  visibility
  releaseTraces
  wakeTraces
