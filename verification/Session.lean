import Std

set_option autoImplicit false
namespace Kade.Session

structure State where
  claims : List Nat := []
  priority : List Nat := []
  absent : List Nat := []
  automatic : List Nat := []
  manual : List Nat := []

inductive Action where
  | focus | request | take | release | drop | reconnect

def label : Action → String
  | .focus => "focus"
  | .request => "request"
  | .take => "take"
  | .release => "release"
  | .drop => "drop"
  | .reconnect => "reconnect"

def front (x : Nat) (xs : List Nat) := x :: xs.filter (· != x)

def live (s : State) :=
  let pinned := s.claims.any s.manual.contains
  s.claims.filter (fun c =>
    s.manual.contains c || (pinned && s.claims.head? == some c && s.automatic.contains c))

def current (s : State) := (live s).head? <|> s.automatic.head?

def waiting (s : State) :=
  let rest := (live s).drop 1
  rest.filter (s.priority.contains ·) ++ rest.filter (!s.priority.contains ·)

def promote (s : State) (c : Nat) : State :=
  { s with claims := front c (s.claims.filter (!s.automatic.contains ·)),
           manual := front c s.manual, automatic := s.automatic.erase c }

def request (s : State) (c : Nat) : State :=
  if c ∈ s.claims && c ∈ s.manual then s
  else if c ∈ s.absent then
    let cancelled := (s.absent.dropWhile (· != c)).drop 1
    promote { s with absent := s.absent.takeWhile (· != c),
                     priority := s.priority.filter (!cancelled.contains ·) } c
  else match current s with
    | none =>
      if c ∈ s.claims then promote s c
      else promote { s with absent := [], priority := s.priority.filter (!s.absent.contains ·) } c
    | some owner =>
      if owner = c then
        let pinned := !(live s).isEmpty && c ∉ s.manual
        promote { s with priority := if pinned then front c s.priority else s.priority } c
      else
        let queue := if c ∈ s.claims then s.claims else front c s.claims
        { s with claims := front owner queue,
                 manual := front c s.manual, automatic := s.automatic.erase c }

def unpin (claims manual automatic : List Nat) :=
  if claims.any manual.contains then claims else claims.filter (!automatic.contains ·)

def leave (s : State) (c : Nat) (lost : Bool) : State :=
  let save := lost && s.claims.head? == some c && c ∈ s.manual
  let keep := lost && c ∈ waiting s
  let rest := if keep then s.claims else s.claims.erase c
  let claims := match (waiting s).head? with
    | some next => if s.claims.head? == some c then front next rest else rest
    | none => rest
  let manual := if lost then s.manual.erase c else front c s.manual
  let cancel := !lost && s.claims.head? == some c
  let priority := if cancel then s.priority.filter (!s.absent.contains ·) else s.priority
  { claims := unpin claims manual s.automatic, automatic := s.automatic.erase c, manual,
    priority := if save || keep then priority else priority.erase c,
    absent := if cancel then [] else if save then s.absent.erase c ++ [c] else s.absent.erase c }

def step (s : State) (event : Nat × Action) : State :=
  let c := event.1
  match event.2 with
  | .request | .reconnect => request s c
  | .take => promote { s with claims := live s,
                               priority := front c (s.priority.filter (live s).contains), absent := [] } c
  | .release => leave s c false
  | .drop => leave s c true
  | .focus => if (live s).isEmpty && c ∉ s.manual then
                { s with automatic := front c s.automatic }
              else s

theorem requestRetry (s : State) (c : Nat) (queued : c ∈ s.claims) (explicit : c ∈ s.manual) :
    step s (c,.request) = s := by
  simp [step, request, queued, explicit]

theorem focusCannotSteal (s : State) (c : Nat) (claimed : live s ≠ []) :
    step s (c,.focus) = s := by
  simp [step, claimed]

theorem focusAutomatic (s : State) (c : Nat) (free : live s = []) (auto : c ∉ s.manual) :
    current (step s (c,.focus)) = some c := by
  have none : ∀ a ∈ s.claims, a ∉ s.manual := by
    intro a mem
    have absent := (List.filter_eq_nil_iff.mp free) a mem
    simp at absent
    exact absent.1
  have empty : live { s with automatic := front c s.automatic } = [] := by
    apply List.filter_eq_nil_iff.mpr
    intro a mem
    simp [none a mem]
    intro x mem explicit
    exact (none x mem explicit).elim
  simp [step, free, auto]
  unfold current
  rw [empty]
  simp [front]

theorem returningOwner (s : State) (c : Nat) (away : c ∈ s.absent) (offline : c ∉ s.claims) :
    current (step s (c,.reconnect)) = some c ∧
      (step s (c,.reconnect)).absent = s.absent.takeWhile (· != c) := by
  simp [step, request, away, offline, current, promote, live, front]

theorem takeCancelsRecovery (s : State) (c : Nat) :
    (step s (c,.take)).absent = [] := rfl

def acceptsInput (queued active : Nat) : Bool := queued != 0 && queued == active

theorem onlyActiveInput (queued active : Nat) :
    acceptsInput queued active = true ↔ queued ≠ 0 ∧ queued = active := by
  simp [acceptsInput]

theorem staleInput (queued active : Nat) (earlier : queued < active) :
    acceptsInput queued active = false := by
  simp [acceptsInput, Nat.ne_of_lt earlier]

def run (events : List (Nat × Action)) : State := events.foldl step {}

theorem lastWaiterWithdraws (owner waiter other : Nat) (lost : Bool)
    (distinct : owner ≠ waiter) (different : other ≠ waiter) :
    let s : State := { claims := [owner, waiter], automatic := [owner], manual := [waiter] }
    current (step (leave s waiter lost) (other,.focus)) = some other := by
  cases lost <;> simp [step, leave, unpin, current, waiting, live, front,
    distinct, Ne.symm distinct, different]

theorem reconnectKeepsRank (s : State) (owner c : Nat) (tail : List Nat)
    (held : current s = some owner) (head : s.claims = owner :: tail)
    (unique : owner ∉ tail) (queued : c ∈ tail) (away : c ∉ s.manual)
    (waiter : c ∉ s.absent) :
    (step s (c,.reconnect)).claims = s.claims ∧
      (step s (c,.reconnect)).priority = s.priority := by
  have other : owner ≠ c := by intro eq; exact unique (eq.symm ▸ queued)
  have fixed : tail.filter (· != owner) = tail := by
    apply List.filter_eq_self.mpr
    intro x h
    simp only [bne_iff_ne]
    exact fun eq => unique (eq ▸ h)
  simp [step, request, held, head, queued, away, waiter, other, front, fixed]

theorem newestTakeFirst :
    current (run [(0,.take),(1,.take),(2,.take),(2,.release)]) = some 1 := by decide

theorem releaseEndsRecovery (s : State) (owner : Nat) (held : s.claims.head? = some owner) :
    (leave s owner false).absent = [] := by
  simp [leave, held]

theorem returningWaiterPreservesRecovery (s : State) (c : Nat) (vacant : current s = none)
    (queued : c ∈ s.claims) (waiter : c ∉ s.absent) :
    (request s c).absent = s.absent := by
  simp [request, vacant, queued, waiter, promote]
  split <;> rfl

theorem vacantClaimEndsRecovery (s : State) (c : Nat) (vacant : current s = none)
    (fresh : c ∉ s.claims) (online : c ∉ s.absent) :
    (request s c).absent = [] := by
  simp [request, vacant, fresh, online, promote]

def newOwner : List (Nat × Action) :=
  [(0,.take),(0,.drop),(1,.request),(0,.reconnect)]

theorem newOwnerKeepsControl : current (run newOwner) = some 1 := by decide

def releasedRecovery : List (Nat × Action) :=
  [(0,.take),(2,.request),(1,.request),(0,.drop),(1,.release),(0,.reconnect)]

theorem releaseCancelsRecovery : current (run releasedRecovery) = some 2 := by decide

def restart (waiterDropsFirst waiterReturnsFirst : Bool) : List (Nat × Action) :=
  let both (waiterFirst : Bool) (action : Action) : List (Nat × Action) :=
    if waiterFirst then [(1, action), (0, action)] else [(0, action), (1, action)]
  [(0,.take), (1,.request)] ++ both waiterDropsFirst .drop ++ both waiterReturnsFirst .reconnect

theorem restartKeepsControl (drops returns : Bool) :
    let s := run (restart drops returns)
    current s = some 0 ∧ waiting s = [1] := by
  cases drops <;> cases returns <;> decide

def traces : List (List (Nat × Action)) :=
  ([false,true] : List Bool).flatMap (fun drops => [restart drops false, restart drops true]) ++ [
  newOwner, releasedRecovery,
  [(0,.focus),(1,.request),(1,.drop),(1,.focus),(2,.focus),(3,.request),(1,.request)],
  [(0,.focus),(1,.request),(1,.drop),(1,.focus),(0,.request),(1,.request),
    (1,.drop),(1,.reconnect),(1,.release)],
  [(0,.focus),(1,.request),(1,.release),(2,.focus)],
  [(0,.focus),(1,.request),(1,.drop),(2,.focus),(1,.reconnect),(2,.release)],
  [(0,.take),(1,.request),(1,.drop),(2,.focus)],
  [(0,.take),(1,.take),(2,.take),(2,.release)],
  [(0,.take),(1,.request),(2,.request),(1,.drop),(1,.reconnect),(0,.release)],
  [(0,.take),(1,.request),(2,.request),(2,.drop),(0,.release),(2,.reconnect)],
  [(0,.take),(1,.request),(2,.request),(1,.release),(1,.reconnect),(0,.release)],
  [(0,.take),(1,.take),(2,.take),(0,.drop),(0,.reconnect),(2,.release)],
  [(0,.take),(1,.request),(2,.request),(1,.drop),(3,.take),(1,.reconnect),(3,.release)],
  [(0,.take),(1,.request),(2,.request),(1,.request),(0,.release),(2,.release)],
  [(0,.take),(1,.take),(2,.request),(3,.request),(0,.request),(1,.release),(0,.release)],
  [(0,.focus),(1,.request),(0,.request),(2,.take),(3,.request),(2,.release)],
  [(0,.focus),(1,.focus),(2,.request),(0,.focus),(2,.release),(1,.release),(0,.focus)],
  [(0,.take),(1,.request),(2,.request),(0,.drop),(2,.drop),(1,.drop),
    (2,.reconnect),(1,.reconnect),(0,.reconnect),(0,.release)],
  [(0,.take),(1,.request),(0,.drop),(2,.take),(0,.reconnect),(2,.release)],
  [(0,.take),(1,.take),(1,.drop),(2,.take),(1,.reconnect),(3,.request),(2,.release)],
  [(0,.take),(1,.request),(2,.request),(0,.reconnect),(1,.reconnect),(0,.release)]
]

end Kade.Session

open Kade.Session in
def main : IO Unit := do
  for queued in [0, 1, 2, 2^64 - 1] do
    for active in [0, 1, 2, 2^64 - 1] do
      IO.println s!"input\t{queued}\t{active}\t{acceptsInput queued active}"
  for trace in traces do
    let mut s : State := {}
    IO.println "start"
    for (c,a) in trace do
      s := step s (c,a)
      let owner := match current s with
        | none => "-"
        | some n => (if n ∈ s.manual then "e" else "a") ++ toString n
      let queue := String.intercalate "," ((waiting s).map toString)
      IO.println s!"{c}\t{label a}\t{owner}\t{if queue.isEmpty then "-" else queue}"
