import Std

set_option autoImplicit false

namespace Kade.Shortcuts

structure Mode where
  name : String
  once : Bool
  exclusive : Bool

def dispatch (matchesKey : String → Bool) : List Mode → String × List Mode
  | [] => (if matchesKey "global" then "global" else "default", [])
  | m :: rest =>
    if matchesKey m.name then (m.name, if m.once then rest else m :: rest)
    else if m.exclusive then ("pending", m :: rest)
    else let (result, below) := dispatch matchesKey rest
         (result, m :: below)

theorem firstMatch (matchesKey : String → Bool) (above below : List Mode) (m : Mode)
    (skip : ∀ a ∈ above, matchesKey a.name = false ∧ a.exclusive = false)
    (hit : matchesKey m.name = true) :
    dispatch matchesKey (above ++ m :: below) =
      (m.name, above ++ if m.once then below else m :: below) := by
  induction above with
  | nil => simp [dispatch, hit]
  | cons a above ih =>
    simp only [List.forall_mem_cons] at skip
    simp [dispatch, skip.1.1, skip.1.2, ih skip.2]

theorem exclusiveStops (matchesKey : String → Bool) (above below : List Mode) (m : Mode)
    (skip : ∀ a ∈ above, matchesKey a.name = false ∧ a.exclusive = false)
    (miss : matchesKey m.name = false) (stop : m.exclusive = true) :
    dispatch matchesKey (above ++ m :: below) = ("pending", above ++ m :: below) := by
  induction above with
  | nil => simp [dispatch, miss, stop]
  | cons a above ih =>
    simp only [List.forall_mem_cons] at skip
    simp [dispatch, skip.1.1, skip.1.2, ih skip.2]

def escape (stack : List Mode) (pending : Bool) : List Mode × Bool :=
  if pending then (stack, false) else (stack.tail, false)

def cancel : Nat → List Mode × Bool → List Mode × Bool
  | 0, s => s
  | n + 1, (stack, pending) => cancel n (escape stack pending)

theorem escapeCount (stack : List Mode) (n : Nat) :
    cancel (n + 1) (stack, true) = (stack.drop n, false) := by
  suffices ∀ s, cancel n (s, false) = (s.drop n, false) from this stack
  induction n with
  | zero => simp [cancel]
  | succ n ih =>
    intro s
    simp [cancel, escape, ih]

def replay (stack : List Mode) (waiting : Bool) : List String → String × List Mode × Bool
  | [] => ("pending", stack, waiting)
  | "g" :: rest => replay stack true rest
  | "escape" :: rest =>
    let (stack, pending) := escape stack waiting
    replay stack pending rest
  | key :: _ =>
    let (result, stack) := dispatch (· == key) stack
    (result, stack, false)

end Kade.Shortcuts

open Kade.Shortcuts in
def main : IO Unit := do
  for parent in [false, true] do
    for child in [false, true] do
      for exclusive in [false, true] do
        let initial := [Mode.mk "child" child exclusive, Mode.mk "parent" parent false]
        for start in [[], ["g"], ["g", "escape"], ["escape"], ["g", "escape", "escape"]] do
          for last in [[], ["parent"], ["child"], ["global"], ["unknown"]] do
            let keys := start ++ last
            let (result, stack, waiting) := replay initial false keys
            let trace := String.intercalate "," keys
            let modes := String.intercalate "," (stack.map Mode.name)
            IO.println s!"{parent}\t{child}\t{exclusive}\t{trace}\t{result}\t{modes}\t{waiting}"
