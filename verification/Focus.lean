import Std

set_option autoImplicit false

namespace Kade.Focus

structure Visit where
  window : Nat
  pane : Nat
  singleSession : Bool

structure History where
  past : List Visit := []
  future : List Visit := []

def remember (h : History) (v : Visit) : History :=
  match h.past with
  | [] => ⟨[v], []⟩
  | x :: xs =>
    if v.window = x.window ∧ v.pane = x.pane then ⟨v :: xs, h.future⟩
    else ⟨v :: (x :: xs).take 63, []⟩

def back : History → History
  | ⟨x :: y :: rest, later⟩ => ⟨y :: rest, x :: later⟩
  | h => h

def forward : History → History
  | ⟨past, x :: rest⟩ => ⟨x :: past, rest⟩
  | h => h

theorem bounded (h : History) (v : Visit) (limit : h.past.length + h.future.length ≤ 64) :
    (remember h v).past.length + (remember h v).future.length ≤ 64 := by
  rcases h with ⟨_|⟨x, xs⟩, future⟩
  · simp [remember]
  · simp only [remember, List.length_cons] at *
    split <;> simp only [List.length_cons, List.length_nil, List.length_take] <;> omega

theorem changeFilter (x : Visit) (scope : Bool) (xs later : List Visit) :
    remember ⟨x :: xs, later⟩ {x with singleSession := scope} =
      ⟨{x with singleSession := scope} :: xs, later⟩ := by
  simp [remember]

theorem otherWindow (x : Visit) (window : Nat) (other : window ≠ x.window) (xs later : List Visit) :
    (remember ⟨x :: xs, later⟩ {x with window}).past[1]? = some x := by
  simp [remember, other]

theorem newBranch (x v : Visit) (xs later : List Visit)
    (different : v.window ≠ x.window ∨ v.pane ≠ x.pane) :
    (remember ⟨x :: xs, later⟩ v).future = [] := by
  rcases different with hw | hp
  · simp [remember, hw]
  · simp [remember, hp]

theorem roundTrip (x y : Visit) (xs later : List Visit) :
    forward (back ⟨x :: y :: xs, later⟩) = ⟨x :: y :: xs, later⟩ := rfl

theorem backFromForward (x y : Visit) (xs later : List Visit) :
    back (forward ⟨x :: xs, y :: later⟩) = ⟨x :: xs, y :: later⟩ := rfl

def step (h : History) (key : Char) : History :=
  match key with
  | '<' => back h
  | '>' => forward h
  | _ => remember h ⟨if key.toLower == 'c' then 2 else 1,
                       if key.toLower == 'b' then 2 else 1, key.isUpper⟩

def name (v : Visit) : Char :=
  let key := if v.window == 2 then 'c' else if v.pane == 2 then 'b' else 'a'
  if v.singleSession then key.toUpper else key

def traces : IO Unit := do
  let full := String.join (List.replicate 32 "aB")
  for start in ["aB", "AaB", "aC", "BaC", "cbA", full, full ++ "C"] do
    for action in ["", "<", "<>", "<a>", "<A>", "<<>>"] do
      let keys := start ++ action
      let h := keys.toList.foldl step {}
      let entries := (h.past.reverse ++ h.future).map name
      IO.println s!"{keys}\t{String.ofList entries}\t{h.past.length - 1}"

end Kade.Focus

def main : IO Unit := Kade.Focus.traces
