import Std

/-!
# Protocol identities

The tag separates identifiers at compile time. Numeric literals keep
scenario data compact.
-/

namespace Kade

inductive Kind where
  | session | block | client | boot | connection | process | request

structure TaggedId (kind : Kind) where
  val : Nat
  deriving DecidableEq, Inhabited

instance : OfNat (TaggedId k) n := ⟨⟨n⟩⟩
instance : ToString (TaggedId k) := ⟨fun i => toString i.val⟩

abbrev SessionId := TaggedId .session
abbrev BlockId := TaggedId .block
abbrev ClientId := TaggedId .client
abbrev Boot := TaggedId .boot
abbrev Generation := TaggedId .connection
abbrev Incarnation := TaggedId .process
abbrev RequestId := TaggedId .request

structure Address where
  session : SessionId
  block : BlockId
  deriving DecidableEq

end Kade
