import Model.Channel
import Model.Flow

namespace Kade.Tests

example : (Completion.observe [.childExited 1, .childExited 2]).code = some 1 := by decide

private def queue : Flow.Queue :=
  { block := { incarnation := 0 }
    requests := [⟨0, 1, .input .cli 0⟩]
    output := [.childExited 2, .output [97], .eof, .output [98]]
    outputTurn := true }

private def runQueue (space : List Bool) :=
  space.foldl (Flow.service fun _ => ⟨1, .ready 0⟩) queue

example : (runQueue [false]).block.nextInput 0 = 1 := by decide
example : (runQueue [true, true]).block.nextInput 0 = 1 := by decide
example : Completion.capture (runQueue [true, true, true]).block.completion = none := by decide
example : (runQueue (List.replicate 5 true)).block.completion =
    ⟨some 2, [97], true⟩ := by decide

open Network

private def server : Server := ⟨0⟩
private def connected := Channel.step server {} .reconnect
private def flush (ch : Channel) (events : List FrameWriter.Event) :=
  ch.write ⟨server, 1⟩ (fun _ => [1, 2]) (.bootstrap 0) events

example : (flush connected [.write, .flush]).pending 0 = false := by decide
example : (flush connected [.write, .broken, .write, .flush]).pending 0 = false := by decide
example : (flush connected [.write, .interrupt, .write, .flush]).pending 0 := by decide
example : (flush (Channel.step server connected .reconnect) [.write, .write, .flush]).pending 1 =
    false := by decide

end Kade.Tests
