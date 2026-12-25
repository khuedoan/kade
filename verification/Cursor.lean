import Std

set_option autoImplicit false

namespace Kade.Cursor

inductive Shape where
  | block | underline | bar
  deriving DecidableEq, Repr

structure Appearance where
  shape : Shape
  blink : Bool
  deriving DecidableEq, Repr

-- DECSCUSR 0 uses the viewer's settings. Values 1 through 6 select both
-- a shape and a blink mode. Only the shape is local to each screen.
abbrev Request := Option Appearance

structure Saved where
  primary : Option Shape
  alternate : Option Shape
  blink : Option Bool

def enter (primary : Request) : Saved :=
  let shape := primary.map Appearance.shape
  ⟨shape, shape, primary.map Appearance.blink⟩

def select (s : Saved) (req : Request) : Saved :=
  { s with alternate := req.map Appearance.shape, blink := req.map Appearance.blink }

def view (s : Saved) (alt : Bool) (pref : Appearance) : Appearance :=
  let shape := if alt then s.alternate else s.primary
  ⟨shape.getD pref.shape, s.blink.getD pref.blink⟩

theorem sameOnEntry (req : Request) (pref : Appearance) :
    view (enter req) true pref = req.getD pref := by
  cases req <;> rfl

theorem activeSelection (s : Saved) (req : Request) (pref : Appearance) :
    view (select s req) true pref = req.getD pref := by
  cases req <;> rfl

theorem primarySurvives (s : Saved) (requests : List Request) (pref : Appearance) :
    (view (requests.foldl select s) false pref).shape = (view s false pref).shape := by
  induction requests generalizing s with
  | nil => rfl
  | cons r rs ih => exact ih (select s r)

theorem lastBlink (s : Saved) (req : Request) (alt : Bool) (pref : Appearance) :
    (view (select s req) alt pref).blink = (req.getD pref).blink := by
  cases req <;> rfl

theorem explicitShapeIgnoresPreferences
    (primary a b : Appearance) (alt : Request) :
    let saved := select (enter (some primary)) alt
    (view saved false a).shape = (view saved false b).shape := by rfl

def code (cursor : Appearance) : Nat :=
  let steady := match cursor.shape with
    | .block => 2
    | .underline => 4
    | .bar => 6
  if cursor.blink then steady - 1 else steady

def choices : List Appearance :=
  [Shape.block, .underline, .bar].flatMap fun s => [⟨s, true⟩, ⟨s, false⟩]

def requests : List Request := none :: choices.map some

def command (req : Request) : Nat := (req.map code).getD 0

end Kade.Cursor

open Kade.Cursor in
def main : IO Unit := do
  for pref in choices do
    for primary in requests do
      for alt in requests do
        let saved := select (enter primary) alt
        let active := code (view saved true pref)
        let restored := code (view saved false pref)
        IO.println s!"{code pref}\t{command primary}\t{command alt}\t{active}\t{restored}"
