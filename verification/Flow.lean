import Model.Flow

set_option autoImplicit false

namespace Kade.Flow

theorem requestWithinTwo (turn bytes space nextBytes nextSpace : Bool) :
    choose turn true bytes space = .request ∨
    (choose turn true bytes space = .output ∧
     choose false true nextBytes nextSpace = .request) := by
  cases turn <;> cases bytes <;> cases space <;> simp [choose]

theorem outputWithinTwo (turn requests nextRequests : Bool) :
    choose turn requests true true = .output ∨
    (choose turn requests true true = .request ∧
     choose true nextRequests true true = .output) := by
  cases turn <;> cases requests <;> simp [choose]

def eventBudget (pause : Nat) : Nat :=
  min 50000000 (max 2000000 (pause / 10))

theorem fastRedraw (pause : Nat) (h : pause ≤ 20000000) :
    eventBudget pause = 2000000 := by
  unfold eventBudget
  omega

theorem longerPause (a b : Nat) (h : a ≤ b) : eventBudget a ≤ eventBudget b := by
  unfold eventBudget
  omega

theorem admitNext (pause elapsed : Nat) :
    elapsed < eventBudget pause ↔
      elapsed < 50000000 ∧ (elapsed < 2000000 ∨ 10 * (elapsed + 1) ≤ pause) := by
  unfold eventBudget
  omega

def label : Service → String
  | .request => "request"
  | .output => "output"
  | .wait => "wait"

end Kade.Flow

open Kade.Flow in
def main (args : List String) : IO Unit := do
  if args == ["desktop"] then
    for pause in [0, 1000000, 4166667, 16666667, 19999999, 20000000, 20000009,
                  20000010, 80000000, 499999999, 500000000, 500000010, 2^64 - 1] do
      IO.println s!"{pause}\t{eventBudget pause}"
    return
  let flags := [false, true]
  for turn in flags do
    for requests in flags do
      for bytes in flags do
        for space in flags do
          let result := choose turn requests bytes space
          IO.println s!"{turn}\t{requests}\t{bytes}\t{space}\t{label result}"
