import Std

set_option autoImplicit false

namespace Kade.Keyboard

structure Batch where
  user : Bool
  written : Bool

def submitted (b : Batch) := b.user
def finished (b : Batch) := b.user && b.written
def lost (b : Batch) := b.user && !b.written

theorem accounting (xs : List Batch) :
    xs.countP submitted = xs.countP finished + xs.countP lost := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    obtain ⟨user, written⟩ := x
    cases user <;> cases written <;>
      simp [List.countP_cons, submitted, finished, lost] at * <;> omega

theorem detectInterruption (xs : List Batch) :
    xs.countP submitted ≠ xs.countP finished ↔ ∃ x ∈ xs, lost x := by
  rw [accounting, Nat.add_comm]
  rw [← List.countP_pos_iff]
  omega

structure Event where
  connected : Bool
  press : Bool
  chord : String

inductive Decision where
  | wait | resume | interrupt
  deriving DecidableEq

def recovery (e : Event) : Decision :=
  if e.connected && e.press then
    match e.chord with
    | "escape" => .resume
    | "ctrl-c" => .interrupt
    | _ => .wait
  else .wait

def explicit (e : Event) : Prop :=
  e.connected ∧ e.press ∧ (e.chord = "escape" ∨ e.chord = "ctrl-c")

theorem explicitOnly (e : Event) :
    recovery e ≠ .wait ↔ explicit e := by
  simp [recovery, explicit]
  split <;> simp_all

def resumeAt : List Event → List String
  | [] => []
  | e :: rest =>
    match recovery e with
    | .wait => resumeAt rest
    | .resume => rest.map Event.chord
    | .interrupt => e.chord :: rest.map Event.chord

theorem noSuffix (xs tail : List Event) (noReset : ∀ e ∈ xs, ¬ explicit e) :
    resumeAt (xs ++ tail) = resumeAt tail := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    simp only [List.forall_mem_cons] at noReset
    have wait : recovery x = .wait := by
      apply Classical.byContradiction
      intro h
      exact noReset.1 ((explicitOnly x).mp h)
    simp [resumeAt, wait, ih noReset.2]

theorem noImplicitResume (xs : List Event) (h : ∀ e ∈ xs, ¬ explicit e) :
    resumeAt xs = [] := by
  simpa [resumeAt] using noSuffix xs [] h

theorem cancelFirst (xs : List Event) :
    resumeAt (⟨true, true, "ctrl-c"⟩ :: xs) = "ctrl-c" :: xs.map Event.chord := by
  rfl

abbrev Held := String → Option Nat × Bool

inductive Release where
  | pane (id : Nat) | pending | ignore
  deriving DecidableEq

def forgetPane (keys : Held) (id : Nat) : Held := fun key =>
  (if (keys key).1 = some id then none else (keys key).1, (keys key).2)

def release (keys : Held) (key : String) (captured : Bool) : Release × Held :=
  let target : Release := match (keys key).1 with
    | some id => .pane id
    | none => if (keys key).2 || captured then .ignore else .pending
  (target, fun other => if other = key then (none, false) else keys other)

theorem onlyOwner (keys : Held) (key : String) (captured : Bool) (id : Nat) :
    (release keys key captured).1 = .pane id ↔ (keys key).1 = some id := by
  cases h : (keys key).1 with
  | none => cases captured <;> cases s : (keys key).2 <;> simp [release, h, s]
  | some => simp [release, h]

theorem noSecondReport (keys : Held) (key : String) (first next : Bool) (id : Nat) :
    (release (release keys key first).2 key next).1 ≠ .pane id := by
  rw [ne_eq, onlyOwner]
  simp [release]

theorem otherKeys (keys : Held) (key other : String) (captured : Bool) (h : other ≠ key) :
    (release keys key captured).2 other = keys other := by
  simp [release, h]

theorem disconnected (keys : Held) (key : String) (captured : Bool) (id : Nat) :
    (release (forgetPane keys id) key captured).1 ≠ .pane id := by
  rw [ne_eq, onlyOwner]
  by_cases h : (keys key).1 = some id <;> simp [forgetPane, h]

def destination : Release → String
  | .pane id => toString id
  | .pending => "pending"
  | .ignore => "ignore"

-- The wire follows Kitty. Ghostty interchanges Alt and Control.
structure Modifiers where
  shift : Bool
  alt : Bool
  ctrl : Bool
  platform : Bool
  deriving DecidableEq

def mask (m : Modifiers) : Nat :=
  m.shift.toNat + 2 * m.alt.toNat + 4 * m.ctrl.toNat + 8 * m.platform.toNat

def decode (n : Nat) : Option Modifiers :=
  if n < 16 then
    some ⟨n % 2 == 1, n / 2 % 2 == 1, n / 4 % 2 == 1, n / 8 % 2 == 1⟩
  else none

def swap (m : Modifiers) : Modifiers := ⟨m.shift, m.ctrl, m.alt, m.platform⟩

theorem roundTrip (m : Modifiers) : decode (mask m) = some m := by
  rcases m with ⟨s, a, c, p⟩
  cases s <;> cases a <;> cases c <;> cases p <;> decide

theorem invalidModifiers (n : Nat) : decode n = none ↔ 16 ≤ n := by
  simp [decode]

theorem distinctHostKeys (a b : Modifiers) (same : mask (swap a) = mask (swap b)) :
    a = b := by
  have swapped := congrArg decode same
  rw [roundTrip, roundTrip, Option.some.injEq] at swapped
  exact congrArg swap swapped

def chord (m : Modifiers) : String :=
  String.intercalate "+" <| ([(m.shift, "shift"), (m.alt, "alt"), (m.ctrl, "ctrl"),
    (m.platform, "super"), (true, "escape")].filter Prod.fst).map Prod.snd

def printableKeys : List (Char × Char) :=
  let digits := "1234567890".toList.zip "!@#$%^&*()".toList
  let letters := "abcdefghijklmnopqrstuvwxyz".toList.map fun c => (c, c.toUpper)
  let symbols := [('`', '~'), ('-', '_'), ('=', '+'), ('[', '{'), (']', '}'),
    ('\\', '|'), (';', ':'), ('\'', '"'), (',', '<'), ('.', '>'), ('/', '?')]
  digits ++ letters ++ symbols

set_option maxRecDepth 4096 in
theorem printableCoverage :
    let codes := printableKeys.flatMap fun (a, b) => [a.toNat, b.toNat]
    codes.length = 94 ∧ ∀ n ∈ List.range' 33 94, codes.count n = 1 := by decide +kernel

def printableTraces : IO Unit := do
  for (base, shifted) in (' ', ' ') :: printableKeys do
    let name := if base = ' ' then "space" else String.singleton base
    IO.println s!"{name}\t{base.toNat}\t{shifted.toNat}"

end Kade.Keyboard

open Kade.Keyboard in
def main (args : List String) : IO Unit := do
  if args == ["releases"] then
    for owner in [none, some 7, some 11] do
      for closed in [none, some 7, some 11] do
        for suppressed in [false, true] do
          for captured in [false, true] do
            let keys : Held := fun k => if k = "a" then (owner, suppressed) else (some 11, false)
            let active := closed.elim keys (forgetPane keys)
            let (target, after) := release active "a" captured
            let (again, rest) := release after "a" false
            let other := (release rest "b" false).1
            IO.println <| String.intercalate "\t" [
              toString (owner.getD 0), toString (closed.getD 0), toString suppressed,
              toString captured, destination target, destination again, destination other]
    return
  if args == ["symbols"] then return ← printableTraces
  if args == ["modifiers"] then
    for n in [:16] do
      if let some m := decode n then
        IO.println s!"{chord m}\t{mask m}\t{mask (swap m)}\t{mask m + 1}"
    return
  if args == ["writes"] then
    let batches := fun (s : String) (done : Bool) =>
      s.toList.map fun ch => Batch.mk (ch != 't') done
    for sent in ["t", "u", "r", "urut"] do
      for pending in ["t", "u", "r", "tr", "utru"] do
        let xs := batches sent true ++ batches pending false
        IO.println s!"{sent}\t{pending}\t{xs.countP submitted != xs.countP finished}"
    return
  for status in ["live", "busy", "connecting", "disconnected", "closed"] do
    for action in ["press", "repeat", "release"] do
      for key in ["escape", "ctrl-c", "enter", "ctrl-shift-c", "shift-escape", "c", "alt-c"] do
        let result := recovery ⟨status == "live" || status == "busy", action == "press", key⟩
        let decision := match result with
          | .wait => "wait"
          | .resume => "resume"
          | .interrupt => "interrupt"
        IO.println s!"{status}\t{action}\t{key}\t{decision}"
