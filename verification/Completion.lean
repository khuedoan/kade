import Model.Completion

set_option autoImplicit false

namespace Kade.Completion

def jobName : Job → String
  | .foreground => "foreground"
  | .detached => "detached"
  | .kept => "kept"

def Input.label : Input → String
  | .observer => "observer"
  | .text => "text"
  | .modified => "modified"
  | .release => "release"
  | .press => "press"
  | .repeatKey => "repeat"
  | .raw => "raw"

end Kade.Completion

open Kade.Completion Kade.Terminal

def main (args : List String) : IO Unit := do
  if args == ["hold"] then
    for job in [Job.foreground, .detached, .kept] do
      for ms in [0, 249, 250, 400] do
        for code in [0, 17] do
          let some result := finish { code := some code, eof := true } job ms
            | throw (IO.userError "missing completed job")
          let header := s!"{jobName job}\t{ms}\t{code}\t{result.visible}"
          if result.visible then
            for last in [Input.raw, .press, .repeatKey] do
              let mut state := result
              let mut trace := header
              for input in [Input.observer, .text, .modified, .release, last] do
                state := key state input
                trace := trace ++ s!"\t{input.label}:{state.visible}"
              IO.println trace
          else
            IO.println header
    return
  for writersRemain in [false, true] do
    for code in [0, 38, 124] do
      let output := ("output:late", Event.output "late".toUTF8.data.toList)
      let exit := (s!"exit:{code}", Event.childExited code)
      let eof := ("eof", Event.eof)
      for actions in [[exit, output, eof], [output, exit, eof], [output, eof, exit]] do
        let mut state : State := {}
        for (label, action) in actions do
          state := step state action
          let status := ((waitCode writersRemain state).map toString).getD "-"
          let captured := (capture state).bind fun bytes => String.fromUTF8? ⟨bytes.toArray⟩
          IO.println s!"{writersRemain}\t{label}\t{status}\t{captured.getD "-"}"
