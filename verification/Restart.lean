import Model.Restart

set_option autoImplicit false

namespace Kade.Restart

def label (s : Slot) := ((disk s).map Hint.session).getD "-"

end Kade.Restart

open Kade.Restart in
def main (args : List String) : IO Unit := do
  let first := Slot.active ⟨1, "first"⟩
  for op in ["replace", "clear", "other"] do
    for canDelete in [false, true] do
      let step := fun slot => match op with
        | "replace" => replace slot ⟨1, "private"⟩ false canDelete
        | "clear" => clear slot 1 canDelete
        | _ => clear slot 2 canDelete
      let before := step (step first)
      let warning := op == "replace" || (op == "clear" && !canDelete)
      if args == ["crash"] then
        if !canDelete then
          for shutdown in [false, true] do
            for register in [false, true] do
              let slot := if register then replace before ⟨1, "recovered"⟩ true false else before
              let state := save slot
              let blocked := (replay state false).isNone
              let command := ((replay state true).join.map Hint.session).getD "-"
              IO.println s!"{op}\t{shutdown}\t{register}\t{blocked}\t{command}"
        continue
      for action in ["retry", "shutdown", "register"] do
        let updated := if action == "register" then replace before ⟨1, "recovered"⟩ true false else before
        IO.println s!"{op}\t{canDelete}\t{action}\t{label before}\t{label (retry updated true)}\t{warning}"
