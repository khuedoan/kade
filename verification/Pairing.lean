import Model.Pairing

set_option autoImplicit false

namespace Kade.Pairing

def actionName : Action → String
  | .request p c true => s!"request {p} {c}"
  | .request p c false => s!"invalid {p} {c}"
  | .accept c => s!"accept {c}"
  | .respond p c => s!"respond {p} {c}"
  | .reject c => s!"reject {c}"
  | .disconnect c => s!"disconnect {c}"
  | .expire => "expire"
  | .cancel => "cancel"
  | .revoke p => s!"revoke {p}"

def snapshot (s : State) : String :=
  let pending := [11, 22, 33].filterMap fun c => (s.pending c).map (fun p => s!"{c}={p}")
  let status := match s.verifying with
    | some (c, p) => s!"verify{c}={p}"
    | none => if s.active then "open" else "closed"
  s!"{status}/{s.paired.getD 0}/" ++ String.intercalate "+" pending

def trace (s : State) : List Action → List String
  | [] => []
  | a :: rest =>
    let next := step s a
    let reply := match result s a with
      | none => "-"
      | some ok => if ok then "ok" else "error"
    s!"{reply}/{snapshot next}" :: trace next rest

def scenarios : List (List Action) :=
  let a := Action.request 1 11 true
  let b := Action.request 2 22 true
  let retry := Action.request 2 11 true
  let starts : List (List Action) := [[a, b], [b, a]]
  let choices : List Action := [.accept 11, .accept 22, .accept 33, .reject 11,
    .disconnect 22, .expire, .cancel]
  starts.flatMap (fun start => choices.map (fun choice =>
    start ++ [choice, retry, .accept 22, .accept 11, .respond 2 22, .respond 1 11,
      .revoke 2, b, .accept 22, .respond 2 22])) ++ [
    [.request 1 11 false, .accept 11, b, .accept 22, .revoke 2, a, .accept 11],
    [a, .reject 11, retry, .accept 11, .request 2 33 true, .accept 33],
    [a, .disconnect 11, retry, .accept 11, .cancel],
    [a, .accept 11, .respond 1 11, .revoke 1, a, .accept 11, b, .accept 22],
    [a, .respond 1 11, .accept 11, .respond 2 11, .respond 1 22, .respond 1 11],
    [a, .accept 11, .disconnect 11, .respond 1 11, b, .accept 22],
    [a, .accept 11, .cancel, .respond 1 11],
    [a, .accept 11, .expire, .respond 1 11],
    [.expire, a, b, .accept 11],
    [.cancel, a, .accept 11],
    [a, .reject 33, .reject 11, .reject 11, .cancel, .cancel],
    [a, b, .accept 11, .reject 22, .respond 1 11, .cancel, .respond 1 11]
  ]

end Kade.Pairing

def main : IO Unit := do
  for actions in Kade.Pairing.scenarios do
    let commands := String.intercalate "," (actions.map Kade.Pairing.actionName)
    let snapshots := String.intercalate "," (Kade.Pairing.trace {} actions)
    IO.println s!"{commands}\t{snapshots}"
