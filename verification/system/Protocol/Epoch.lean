module
public import Veil

/-!
# Connection replacement

One client and one server. Each epoch names a distinct connection.
A pending bit represents a nonempty queue. Retirement preserves queued messages.
Channel.delivery checks which deliveries can change the desktop.
-/

open Lentil
set_option veil.solver "grind"
set_option veil.smt.trust false

veil module Epoch
type generation

relation current : generation → Bool
relation retired : generation → Bool
relation pending : generation → Bool

#gen_state
after_init {
  current G := false
  retired G := false
  pending G := false
}

action connect (g : generation) {
  require ¬ retired g
  require ¬ current g
  retired G := retired G || current G
  current G := G == g
}

action send (g : generation) {
  require current g
  pending g := true
}

action disconnect (g : generation) {
  require current g
  current g := false
  retired g := true
}

action deliver (g : generation) {
  require pending g
  pending g := false
}

safety [unique] current G ∧ current H → G = H
safety [fresh] current G → ¬ retired G
safety [origin] pending G → current G ∨ retired G

temporal [drain] ∀ g, 𝒲ℱ (deliver g) → □ (⌜ pending g ⌝ → ◇ ⌜ ¬ pending g ⌝)

#gen_spec
#model_check interpreted { generation := Fin 3 } {}
#temporal_check interpreted { generation := Fin 3 }
#check_invariants
#updr (expect := invariant) certify
#gen_theorems

end Epoch
