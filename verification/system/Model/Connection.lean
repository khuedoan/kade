import Model.Identity

/-!
# Connection contract

Each server has a stable local key. The adapter binds callbacks to the
original server and generation, even after replacement. Generations are
local and increase on reconnect. Only a successful bootstrap enables input.

Deliver decoded control events in order per connection. Buffer early events
until bootstrap and discard events covered by its sequence number. Signal
loss if continuity fails. Independent servers need no common ordering.
The server checks block membership separately. Peer authentication and
permission checks are outside this model.
-/

namespace Kade.Network

structure Server where
  key : Nat
  deriving DecidableEq

structure Connection where
  server : Server
  generation : Generation
  deriving DecidableEq

structure Target where
  server : Server
  session : SessionId
  block : BlockId

inductive Phase where
  | offline
  | connecting
  | ready (seq : Nat)

structure Link where
  generation : Generation
  phase : Phase

def Link.accepts (link : Link) (gen : Generation) : Bool :=
  link.generation == gen && (link.phase matches .ready _)

theorem Link.accepts_iff (link : Link) (gen : Generation) :
    link.accepts gen ↔ link.generation = gen ∧ ∃ seq, link.phase = .ready seq := by
  cases phase : link.phase <;> simp [accepts, phase]

abbrev Desktop := Server → Link

def update (d : Desktop) (s : Server) (link : Link) : Desktop :=
  fun other => if other = s then link else d other

def connect (d : Desktop) (s : Server) : Desktop :=
  update d s ⟨⟨(d s).generation.val + 1⟩, .connecting⟩

inductive Message where
  | bootstrap (seq : Nat)
  | event (seq : Nat)
  | lost

def advance : Phase → Message → Phase
  | _, .lost => .offline
  | .connecting, .bootstrap seq => .ready seq
  | .ready current, .event seq => .ready (if seq = current + 1 then seq else current)
  | p, _ => p

def receive (d : Desktop) (c : Connection) (m : Message) : Desktop :=
  fun s =>
    let link := d s
    if s = c.server ∧ link.generation = c.generation then
      { link with phase := advance link.phase m }
    else link

theorem connect_isolated (d : Desktop) (s other : Server) (h : other ≠ s) :
    connect d s other = d other := by simp [connect, update, h]

theorem message_isolated (d : Desktop) (c : Connection) (other : Server)
    (h : other ≠ c.server) (m : Message) :
    receive d c m other = d other := by simp [receive, h]

theorem independent_order (d : Desktop) (a b : Connection) (x y : Message)
    (h : a.server ≠ b.server) :
    receive (receive d a x) b y = receive (receive d b y) a x := by
  funext s
  by_cases ha : s = a.server
  · subst s
    rw [message_isolated _ _ _ h]
    simp [receive, h]
  · rw [message_isolated (receive d b y) a s ha]
    by_cases hb : s = b.server
    · subst s
      simp [receive, Ne.symm h]
    · rw [message_isolated _ _ _ hb, message_isolated _ _ _ ha, message_isolated _ _ _ hb]

theorem old_connection_ignored (d : Desktop) (c : Connection) (m : Message)
    (old : c.generation.val ≤ (d c.server).generation.val) :
    receive (connect d c.server) c m = connect d c.server := by
  have stale : (connect d c.server c.server).generation ≠ c.generation := by
    intro same
    have eq := congrArg TaggedId.val same
    simp [connect, update] at eq
    omega
  funext s
  by_cases eq : s = c.server
  · subst s
    simp [receive, stale]
  · simp [receive, eq]

theorem loss_requires_reconnect (messages : List Message) :
    messages.foldl advance .offline = .offline := by
  induction messages with
  | nil => rfl
  | cons m _ ih => cases m <;> exact ih

theorem stale_event (current incoming : Nat) (h : incoming ≤ current) :
    advance (.ready current) (.event incoming) = .ready current := by
  simp [advance, show incoming ≠ current + 1 by omega]

theorem gap_requires_prefix (current incoming : Nat) (gap : current + 1 < incoming) :
    advance (.ready current) (.event incoming) = .ready current := by
  simp [advance, Nat.ne_of_gt gap]

theorem fresh_bootstrap (d : Desktop) (s : Server) (seq : Nat) :
    let c : Connection := ⟨s, ⟨(d s).generation.val + 1⟩⟩
    (receive (connect d s) c (.bootstrap seq) s).phase = .ready seq := by
  simp [connect, update, receive, advance]

def routable (d : Desktop) (c : Connection) (t : Target) : Bool :=
  c.server == t.server && (d t.server).accepts c.generation

theorem routable_iff (d : Desktop) (c : Connection) (t : Target) :
    routable d c t = true ↔ c.server = t.server ∧
      c.generation = (d t.server).generation ∧ ∃ seq, (d t.server).phase = .ready seq := by
  simp [routable, Link.accepts_iff, eq_comm (a := c.generation)]

theorem loss_stops_input (d : Desktop) (c : Connection) (t : Target) :
    routable (receive d c .lost) c t = false := by
  simp only [Bool.eq_false_iff, ne_eq, routable_iff]
  rintro ⟨same, current, seq, ready⟩
  simp only [receive, same] at current ready
  split at ready
  · contradiction
  · grind

theorem no_fallback (d : Desktop) (c : Connection) (t : Target) (h : c.server ≠ t.server) :
    routable d c t = false := by
  simp [Bool.eq_false_iff, routable_iff, h]

theorem no_stale_input (d : Desktop) (c : Connection) (t : Target)
    (h : c.generation ≠ (d t.server).generation) :
    routable d c t = false := by
  simp [Bool.eq_false_iff, routable_iff, h]

theorem input_needs_bootstrap (d : Desktop) (c : Connection) (t : Target) :
    routable (connect d t.server) c t = false := by
  simp [routable, connect, update, Link.accepts]

end Kade.Network
