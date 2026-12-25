import Std

set_option autoImplicit false

namespace Kade.Attachment

inductive Phase where
  | waiting | history | complete
  deriving DecidableEq

structure Reader where
  phase : Phase := .waiting
  cursor : Nat := 5

inductive Frame where
  | fragment | screen | page | finish | replay | ready | output | resize | status
  deriving DecidableEq

def advance (s : Reader) (frame : Frame) : Reader :=
  match frame with
  | .screen => { s with phase := .history }
  | .finish | .ready => { s with phase := .complete }
  | .output | .resize => { s with cursor := s.cursor + 1 }
  | _ => s

def live (frame : Frame) : Bool :=
  frame == .output || frame == .resize

def resume (s : Reader) : Option Nat :=
  if s.phase = .complete then some s.cursor else none

theorem exactReplayPosition (frames : List Frame) (s : Reader) :
    (frames.foldl advance s).cursor = s.cursor + frames.countP live := by
  induction frames generalizing s with
  | nil => simp
  | cons e rest ih =>
    rw [List.foldl_cons, ih, List.countP_cons]
    cases e <;> simp [live, advance] <;> omega

theorem noPrematureResume (s : Reader) (partialLoad : s.phase ≠ .complete)
    (frames : List Frame) (noEnd : ∀ f ∈ frames, f ≠ .finish ∧ f ≠ .ready) :
    resume (frames.foldl advance s) = none := by
  induction frames generalizing s with
  | nil => simp [resume, partialLoad]
  | cons e rest ih =>
    simp only [List.forall_mem_cons] at noEnd
    apply ih _ _ noEnd.2
    cases e <;> simp_all [advance]

theorem completedSnapshotResumes (frames : List Frame) (s : Reader) :
    resume (advance (frames.foldl advance s) .finish) =
      some (s.cursor + frames.countP live) := by
  simp [resume, advance, exactReplayPosition]

def accepts (issued active : Nat) : Bool := issued != 0 && issued == active

def deliver {α : Type} (displayed queued written : Nat) (batch : List α) : List α :=
  if accepts displayed queued && accepts displayed written then batch else []

theorem crossedConnection {α : Type} (batch : List α) (shown queued written : Nat)
    (changed : shown < queued ∨ queued < written) :
    deliver shown queued written batch = [] := by
  unfold deliver
  split
  · rename_i h
    simp [accepts] at h
    omega
  · rfl

theorem stableBatch {α : Type} (batch : List α) (shown : Nat) (active : shown ≠ 0) :
    deliver shown shown shown batch = batch := by
  simp [deliver, accepts, active]

def label : Frame → String
  | .fragment => "k"
  | .screen => "r"
  | .page => "p"
  | .finish => "d"
  | .replay => "j"
  | .ready => "t"
  | .output => "o"
  | .resize => "s"
  | .status => "m"

def traces : List (List Frame) := [
  [.fragment, .screen, .output, .page, .status, .resize, .output, .finish, .output],
  [.fragment, .screen, .page, .resize, .finish, .status, .output, .resize],
  [.replay, .replay, .ready, .output, .resize, .status]
]

def cuts := traces.flatMap fun frames =>
  (List.range (frames.length + 1)).map fun n => frames.take n

inductive Screen where
  | connecting | live | busy | disconnected | closed | missing
  deriving DecidableEq

inductive Decision where
  | cancel | wait | show
  deriving DecidableEq

def failed : Screen → Bool
  | .disconnected | .closed | .missing => true
  | _ => false

def decideTab (target catalog : Bool) (screens : List Screen) : Decision :=
  if !target || screens.isEmpty || screens.any failed then .cancel
  else if !catalog || screens.contains .connecting then .wait
  else .show

theorem shown (target catalog : Bool) (screens : List Screen)
    (h : decideTab target catalog screens = .show) :
    target = true ∧ catalog = true ∧ screens ≠ [] ∧
      ∀ s ∈ screens, s = .live ∨ s = .busy := by
  unfold decideTab at h
  split at h
  · contradiction
  rename_i valid
  split at h
  · contradiction
  rename_i loaded
  simp at valid loaded
  obtain ⟨⟨target, nonempty⟩, ok⟩ := valid
  obtain ⟨catalog, ready⟩ := loaded
  refine ⟨target, catalog, nonempty, ?_⟩
  intro s mem
  specialize ok s mem
  cases s <;> simp_all [failed]

theorem waitForAll (screens : List Screen) (h : screens ≠ [])
    (ok : ∀ s ∈ screens, failed s = false) (catalog : Bool) :
    decideTab true catalog screens = .wait ↔
      catalog = false ∨ .connecting ∈ screens := by
  have good : screens.any failed = false := by simpa using ok
  cases catalog <;> simp [decideTab, h, good]

theorem changedFocus (screens : List Screen) (catalog : Bool) :
    decideTab false catalog screens = .cancel := by simp [decideTab]

theorem failureCancels (head tail : List Screen) (s : Screen)
    (h : failed s = true) (target catalog : Bool) :
    decideTab target catalog (head ++ s :: tail) = .cancel := by
  simp [decideTab, List.any_append, h]

def screenCode : Screen → String
  | .connecting => "connecting"
  | .live => "live"
  | .busy => "busy"
  | .disconnected => "disconnected"
  | .closed => "closed"
  | .missing => "missing"

def decisionCode : Decision → String
  | .cancel => "cancel"
  | .wait => "wait"
  | .show => "show"

def revealTraces : IO Unit := do
  let screens : List Screen := [.connecting, .live, .busy, .disconnected, .closed, .missing]
  for target in [false, true] do
    for catalog in [false, true] do
      for left in screens do
        for right in screens do
          let state := decideTab target catalog [left, right]
          IO.println s!"{target}\t{catalog}\t{screenCode left}\t{screenCode right}\t{decisionCode state}"

structure Binding where
  boot : Nat
  block : Nat
  process : Nat
  deriving DecidableEq

def rediscover (previous : Binding) (candidate : Option Binding) : Option Binding :=
  match candidate with
  | none => some previous
  | some next =>
    if next = previous ∨ (next.block = previous.block ∧ next.boot ≠ previous.boot) then
      some next
    else none

theorem sameBlock (previous : Binding) (candidate : Option Binding) (target : Binding)
    (accepted : rediscover previous candidate = some target) : target.block = previous.block := by
  cases candidate with
  | none => simp [rediscover] at accepted; exact accepted ▸ rfl
  | some next =>
    simp only [rediscover] at accepted
    split at accepted
    · simp only [Option.some.injEq] at accepted
      subst target
      rcases ‹next = previous ∨ _› with h | h
      · rw [h]
      · exact h.1
    · contradiction

theorem noLocalReplacement (previous next : Binding) (sameRun : previous.boot = next.boot)
    (changed : previous.process ≠ next.process) : rediscover previous (some next) = none := by
  have different : next ≠ previous := by
    intro h
    exact changed (congrArg Binding.process h.symm)
  simp [rediscover, different, sameRun]

theorem rebindOnRestart (previous next : Binding) (same : previous.block = next.block)
    (restart : previous.boot ≠ next.boot) : rediscover previous (some next) = some next := by
  simp [rediscover, same, Ne.symm restart]

private def identity : Option Binding → String
  | none => "-"
  | some target => s!"{target.boot}{target.block}{target.process}"

def bindingTraces : IO Unit := do
  let previous : Binding := ⟨1, 1, 1⟩
  IO.println s!"-\t{identity (rediscover previous none)}"
  for boot in [1, 2] do
    for block in [1, 2] do
      for process in [1, 2] do
        let next := some (Binding.mk boot block process)
        IO.println s!"{identity next}\t{identity (rediscover previous next)}"

def recoverLaunch (boot window : Nat) (known : Option Binding)
    (placement : Option (Nat × Binding)) : Option Binding :=
  match placement with
  | none => none
  | some (owner, target) =>
    if target.boot = boot ∧ owner = window ∧ (known = none ∨ known = some target)
    then some target else none

theorem launchedHere (boot window : Nat) (known : Option Binding)
    (placement : Option (Nat × Binding)) (target : Binding)
    (accepted : recoverLaunch boot window known placement = some target) :
    placement = some (window, target) ∧ target.boot = boot ∧
      (known = none ∨ known = some target) := by
  rcases placement with _ | ⟨owner, candidate⟩
  · contradiction
  simp only [recoverLaunch] at accepted
  split at accepted
  · simp only [Option.some.injEq] at accepted
    subst target
    obtain ⟨epoch, rfl, prior⟩ := ‹candidate.boot = _ ∧ _ ∧ _›
    exact ⟨rfl, epoch, prior⟩
  · contradiction

def launchTraces : IO Unit := do
  let current : Binding := ⟨1, 1, 1⟩
  for boot in [1, 2] do
    for window in [1, 2] do
      for live in [false, true] do
        for known in [none, some current, some { current with process := 2 }] do
          let placement := if live then some (window, { current with boot }) else none
          let watch := recoverLaunch 1 1 known placement
          IO.println s!"{boot}\t{window}\t{live}\t{identity known}\t{watch.isSome}"

end Kade.Attachment

open Kade.Attachment in
def main (args : List String) : IO Unit := do
  if args == ["launch"] then return ← launchTraces
  if args == ["binding"] then return ← bindingTraces
  if args == ["reveal"] then return ← revealTraces
  for trace in cuts.eraseDups do
    let frames := if trace.isEmpty then "-" else String.join (trace.map label)
    let state := trace.foldl advance {}
    let request := (resume state).map toString |>.getD "watch"
    IO.println s!"{frames}\t{request}"
