import Model.Connection

namespace Kade.Network.Submission

def queue (d : Desktop) (c : Connection) (t : Target) : Option Connection :=
  if routable d c t then some c else none

def attempt (t : Target) (pending : Option Connection) (d : Desktop) :=
  ((none : Option Connection), pending.filter (fun c => routable d c t))

def writes (t : Target) (pending : Option Connection) : List Desktop → List Connection
  | [] => []
  | d :: ds =>
    let (next, sent) := attempt t pending d
    sent.toList ++ writes t next ds

theorem retired (t : Target) (ds : List Desktop) : writes t none ds = [] := by
  induction ds with
  | nil => rfl
  | cons d rest ih => simp [writes, attempt, ih]

theorem at_most_once (t : Target) (start : Desktop) (c : Connection) (ds : List Desktop) :
    (writes t (queue start c t) ds).length ≤ 1 := by
  cases ds with
  | nil => simp [writes]
  | cons d rest =>
    simp only [writes, attempt, retired, List.append_nil]
    cases Option.filter (fun c => routable d c t) (queue start c t) <;> simp

theorem same_stream (t : Target) (start d : Desktop) (c : Connection) (ds : List Desktop)
    (sent : Connection) (h : sent ∈ writes t (queue start c t) (d :: ds)) :
    sent = c ∧ c.server = t.server ∧ c.generation = (start t.server).generation ∧
    c.generation = (d t.server).generation := by
  simp only [writes, attempt, retired, List.append_nil, queue] at h
  split at h
  · rename_i ok
    simp at h
    rcases h with ⟨rfl, current⟩
    exact ⟨rfl, (routable_iff ..).mp ok |>.1, (routable_iff ..).mp ok |>.2.1,
      (routable_iff ..).mp current |>.2.1⟩
  · simp at h

end Kade.Network.Submission
