import Model.Attachment

namespace LiveStream
open Kade.Attachment

def resize : Event := .resize ⟨80, by decide⟩ ⟨24, by decide⟩ 9 19

def token : Event → String
  | .output bytes => String.fromUTF8! ⟨bytes.toArray⟩
  | .resize .. => "R"
  | _ => "?"

def cases : List (History × Nat × List Action) :=
  let writes : List Event := [.output [65], .output [66], resize]
  writes.flatMap fun a => writes.flatMap fun b => writes.flatMap fun c =>
    let events := [a, b, c]
    (List.range (events.length + 1)).map fun cut =>
      let actions := (events.take cut).map Action.record ++ [.client 0 .attach] ++
        (events.drop cut).map Action.record ++ [.client 0 .restore]
      (events, cut, actions)

def replay : IO Unit := do
  let tokens := fun h : History => String.join (h.map token)
  for (events, cut, actions) in cases do
    let .live snap pending := (actions.foldl (step queueCapacity) initial).views 0
      | throw (IO.userError "viewer disconnected")
    IO.println s!"{tokens events}\t{cut}\t-{tokens snap}\t-{tokens pending}"

end LiveStream
