import Model.Block

/-! Service bounds count scheduler decisions. Output needs capacity on both decisions. -/

namespace Kade.Flow

inductive Service where
  | request | output | wait
  deriving DecidableEq

def choose (outputTurn requests bytes space : Bool) : Service :=
  if requests && !outputTurn then .request
  else if bytes && space then .output
  else if requests then .request else .wait

theorem blocked_controller (turn bytes : Bool) :
    choose turn true bytes false = .request := by
  cases turn <;> cases bytes <;> decide

structure Pending where
  client : ClientId
  generation : Generation
  request : Request

structure Queue where
  block : TerminalBlock
  requests : List Pending := []
  output : Terminal.History := []
  outputTurn : Bool := false

def service (links : Links) (q : Queue) (space : Bool) : Queue :=
  let choice := choose q.outputTurn (!q.requests.isEmpty) (!q.output.isEmpty) space
  match choice, q.requests, q.output with
  | .request, r :: rest, _ =>
    let op := Operation.request r.client r.generation r.request
    { q with block := q.block.dispatch links op, requests := rest, outputTurn := true }
  | .output, _, e :: rest =>
    let op := Operation.record q.block.stream.history.length e
    { q with block := q.block.dispatch links op, output := rest, outputTurn := false }
  | _, _, _ => q

theorem valid_service {links q} (ok : q.block.Valid links) (space) :
    (service links q space).block.Valid links := by
  simp only [service]
  split
  · rename_i r rest _ _
    exact ok.dispatch (.request r.client r.generation r.request)
  · rename_i e rest _ _
    exact ok.dispatch (.record q.block.stream.history.length e)
  · exact ok

private theorem request_history (b : TerminalBlock) (links i gen req) :
    (b.dispatch links (.request i gen req)).stream.history = b.stream.history := by
  simp only [TerminalBlock.dispatch]
  split
  · cases req <;> simp only [TerminalBlock.consume, TerminalBlock.submit] <;>
      first | rfl | split <;> rfl
  · rfl

theorem output_order (links : Links) (q : Queue) (space : List Bool) :
    let final := space.foldl (service links) q
    final.block.stream.history ++ final.output = q.block.stream.history ++ q.output := by
  induction space generalizing q with
  | nil => rfl
  | cons flag rest ih =>
    simp only [List.foldl_cons, ih, service]
    split
    · rw [request_history]
    · simp [TerminalBlock.record_at_boundary]
      symm
      assumption
    · rfl

theorem request_progress (links : Links) (b : TerminalBlock) (r : Pending)
    (rs output turn space later) :
    let queue : Queue := ⟨b, r :: rs, output, turn⟩
    let next := service links queue space
    next.requests = rs ∨ (service links next later).requests = rs := by
  cases output <;> cases turn <;> cases space <;> cases later <;> simp [service, choose]

theorem output_progress (links : Links) (b : TerminalBlock) (requests e es turn) :
    let queue : Queue := ⟨b, requests, e :: es, turn⟩
    let next := service links queue true
    next.output = es ∨ (service links next true).output = es := by
  cases requests <;> cases turn <;> simp [service, choose]

end Kade.Flow
