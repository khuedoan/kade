import Model.Attachment
import Model.Completion
import Model.Connection

/-!
# Terminal block

A block owns one process, and its output stream.
Input admission is atomic. The model does not execute PTY writes.
-/

namespace Kade
open Attachment Kade.Network

abbrev Client := ClientId
abbrev Links := Client → Link

def Ready (links : Links) (i : Client) : Prop :=
  ∃ seq, (links i).phase = .ready seq

structure TerminalBlock where
  incarnation : Incarnation
  stream : Attachment.State := Attachment.initial
  nextControl : ClientId → RequestId := fun _ => 0
  /-- The next contiguous number per client and process, across reconnects. -/
  nextInput : Client → RequestId := fun _ => 0

namespace TerminalBlock

structure Valid (links : Links) (b : TerminalBlock) : Prop where
  exactHistory : b.stream.Valid
  attached : ∀ i, b.stream.views i ≠ .detached → Ready links i

theorem Valid.fresh (links n) : Valid links { incarnation := n } := by
  constructor <;> simp [State.Valid, initial, Exact]

theorem Valid.record {links b} (ok : Valid links b) (e : Event) :
    Valid links { b with stream := step queueCapacity b.stream (.record e) } := by
  refine { ok with exactHistory := preserves _ _ _ ok.exactHistory, attached := ?_ }
  intro i active
  apply ok.attached i
  intro off
  exact active (must_reattach queueCapacity b.stream i (.record e) off (by simp))

theorem Valid.local_op {links b} (ok : Valid links b) (i op) (ready : Ready links i) :
    Valid links { b with stream := step queueCapacity b.stream (.client i op) } := by
  refine { ok with exactHistory := preserves _ _ _ ok.exactHistory, attached := ?_ }
  intro j active
  by_cases eq : j = i
  · exact eq.symm ▸ ready
  · exact ok.attached j (by simpa [step, eq] using active)

end TerminalBlock

inductive InputSource where
  | keyboard
  | cli

inductive Request where
  | view (number : RequestId) (op : Local)
  | input (source : InputSource) (number : RequestId)

inductive Operation where
  | record (offset : Nat) (event : Event)
  | replace
  | request (client : Client) (generation : Generation) (body : Request)

namespace TerminalBlock

/-- CLI input needs no display. Keyboard events belong to a restored view that
has not overrun its queue. Admission checks the queue itself, so an overrun view
loses input authority before its next poll. -/
def canSend : InputSource → View → Bool
  | .cli, _ => true
  | .keyboard, .live _ q => q.length ≤ queueCapacity
  | .keyboard, _ => false

def submit (b : TerminalBlock) (i : Client) : Request → TerminalBlock
  | .view _ op =>
    match op, b.stream.views i with
    | .attach, .live .. | .attach, .restoring .. => b
    | _, _ => { b with stream := step queueCapacity b.stream (.client i op) }
  | .input source n =>
    if canSend source (b.stream.views i) ∧ n = b.nextInput i then
      { b with nextInput := fun j => if j = i then ⟨n.val + 1⟩ else b.nextInput j }
    else b

theorem Valid.submit {links b} (ok : Valid links b) (i req)
    (ready : Ready links i) : (b.submit i req).Valid links := by
  cases req with
  | view _ op =>
    simp only [TerminalBlock.submit]
    split <;> first | exact ok | exact ok.local_op i _ ready
  | input source n =>
    simp only [TerminalBlock.submit]
    split <;> exact ⟨ok.exactHistory, ok.attached⟩

theorem attach_once (b : TerminalBlock) (i n) (active : b.stream.views i ≠ .detached) :
    b.submit i (.view n .attach) = b := by
  cases h : b.stream.views i <;> simp_all [submit]

theorem keyboard_requires_live (b : TerminalBlock) (i n)
    (inactive : ∀ h q, b.stream.views i ≠ .live h q) :
    b.submit i (.input .keyboard n) = b := by
  cases h : b.stream.views i <;> simp_all [submit, canSend]

theorem overrun_rejects_keyboard (b : TerminalBlock) (i n seen q)
    (live : b.stream.views i = .live seen q) (overrun : queueCapacity < q.length) :
    b.submit i (.input .keyboard n) = b := by
  simp [submit, canSend, live, Nat.not_le.mpr overrun]

/-- Recording more output cannot restore authority to an overrun view. -/
theorem overrun_persists (b : TerminalBlock) (i e seen q)
    (live : b.stream.views i = .live seen q) (overrun : queueCapacity < q.length) :
    ∃ q', (step queueCapacity b.stream (.record e)).views i = .live seen q' ∧
      queueCapacity < q'.length := by
  refine ⟨q ++ [e], by simp [step, live, enqueue], ?_⟩
  simp only [List.length_append, List.length_cons, List.length_nil]
  omega

def inOrder (b : TerminalBlock) (i : ClientId) : Request → Bool
  | .view n _ => n == b.nextControl i
  | .input .. => true

def consume (b : TerminalBlock) (i : ClientId) : Request → TerminalBlock
  | .view n _ =>
    { b with nextControl := fun j => if j = i then ⟨n.val + 1⟩ else b.nextControl j }
  | .input .. => b

def dispatch (b : TerminalBlock) (links : Links) : Operation → TerminalBlock
  | .record offset e =>
    if offset = b.stream.history.length then
      { b with stream := step queueCapacity b.stream (.record e) }
    else b
  | .replace => { incarnation := ⟨b.incarnation.val + 1⟩ }
  | .request i gen req =>
    if (links i).accepts gen && b.inOrder i req then (b.submit i req).consume i req else b

/-- Offsets count events within one process. A gap needs the missing prefix
or a new snapshot. Ignoring a gap alone does not guarantee progress. -/
theorem record_at_boundary (b : TerminalBlock) (links offset e) :
    (b.dispatch links (.record offset e)).stream.history =
      if offset = b.stream.history.length then b.stream.history ++ [e] else b.stream.history := by
  simp only [dispatch]
  split <;> rfl

def completion (b : TerminalBlock) := Completion.observe b.stream.history

theorem record_completion (b : TerminalBlock) (links offset e) :
    (b.dispatch links (.record offset e)).completion =
      if offset = b.stream.history.length then Completion.step b.completion e else b.completion := by
  unfold completion
  rw [record_at_boundary]
  split
  · exact Completion.observe_append _ _
  · rfl

theorem duplicate_record (b : TerminalBlock) (links offset e) :
    let next := b.dispatch links (.record offset e)
    next.dispatch links (.record offset e) = next := by
  by_cases current : offset = b.stream.history.length
  · simp [dispatch, current, step]
  · simp [dispatch, current]

/-- A delayed duplicate cannot overwrite later output in the same process. -/
theorem delayed_record (b : TerminalBlock) (links offset e)
    (past : offset < b.stream.history.length) (writes : List (Nat × Event)) :
    let later := writes.foldl (fun t r => t.dispatch links (.record r.1 r.2)) b
    later.dispatch links (.record offset e) = later := by
  induction writes generalizing b with
  | nil => simp [dispatch, Nat.ne_of_lt past]
  | cons r rest ih =>
    apply ih
    rw [record_at_boundary]
    split
    · simp only [List.length_append, List.length_cons, List.length_nil]
      omega
    · exact past

theorem stale_request (links : Links) (b : TerminalBlock) (i gen req)
    (old : (links i).generation ≠ gen) : b.dispatch links (.request i gen req) = b := by
  simp [dispatch, Link.accepts_iff, old]

theorem Valid.dispatch {links b} (ok : Valid links b) (op) :
    (b.dispatch links op).Valid links := by
  cases op with
  | record offset e =>
    simp only [TerminalBlock.dispatch]
    split
    · exact ok.record e
    · exact ok
  | replace => exact Valid.fresh _ _
  | request i gen req =>
    simp only [TerminalBlock.dispatch]
    split
    · rename_i accepted
      have ready := ((Link.accepts_iff _ _).mp (Bool.and_eq_true_iff.mp accepted).1).2
      have v := ok.submit i req ready
      cases req <;> exact ⟨v.exactHistory, v.attached⟩
    · exact ok

end TerminalBlock
end Kade
