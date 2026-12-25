import Std

set_option autoImplicit false

namespace Kade.Graphics

inductive Medium where
  | file | temporary | shared
  deriving DecidableEq

structure Source where
  medium : Medium
  regular : Bool
  marked : Bool
  owned : Bool
  singleLink : Bool
  sameObject : Bool

def limit : Nat := 3 * 1024 * 1024

def transfer (s : Source) (bytes : List UInt8) (offset : Nat) (size : Option Nat)
    (pixels : Nat) : Option (List UInt8 × Bool) :=
  let count := size.getD (bytes.length - offset)
  let remove := s.medium != .file
  if s.regular && s.marked && s.owned && s.singleLink && (!remove || s.sameObject) &&
     0 < count && count ≤ limit && offset + count ≤ bytes.length && pixels == count
  then some (((bytes.drop offset).take count), remove)
  else none

theorem exactPixels {s : Source} {bytes data : List UInt8} {offset pixels : Nat}
    {size : Option Nat} {remove : Bool}
    (h : transfer s bytes offset size pixels = some (data, remove)) :
    data = (bytes.drop offset).take pixels ∧ data.length = pixels ∧
    0 < pixels ∧ pixels ≤ limit ∧ offset + pixels ≤ bytes.length := by
  simp only [transfer] at h
  split at h <;> simp_all
  rw [← h.1, List.length_take, List.length_drop]
  omega

theorem removeOnlyVerified {s : Source} {bytes data : List UInt8} {offset pixels : Nat}
    {size : Option Nat} (h : transfer s bytes offset size pixels = some (data, true)) :
    s.medium ≠ .file ∧ s.regular ∧ s.marked ∧ s.owned ∧ s.singleLink ∧ s.sameObject := by
  simp only [transfer] at h
  split at h <;> simp_all

def chunks (data : List UInt8) : List (List UInt8) :=
  if data.length = 0 then [] else data.take 3072 :: chunks (data.drop 3072)
termination_by data.length
decreasing_by simp; omega

theorem reassemble (bytes : List UInt8) : (chunks bytes).flatten = bytes := by
  induction bytes using chunks.induct with
  | case1 data empty => simp_all [chunks]
  | case2 data nonempty ih =>
    rw [chunks, ite_eq_right nonempty, List.flatten_cons, ih, List.take_append_drop]

theorem base64Bound (data part : List UInt8) (h : part ∈ chunks data) :
    4 * ((part.length + 2) / 3) ≤ 4096 := by
  induction data using chunks.induct with
  | case1 data empty => simp [chunks, empty] at h
  | case2 data nonempty ih =>
    rw [chunks, ite_eq_right nonempty, List.mem_cons] at h
    rcases h with rfl | rest
    · rw [List.length_take]; omega
    · exact ih rest

def code : Medium → String
  | .file => "f"
  | .temporary => "t"
  | .shared => "s"

end Kade.Graphics

open Kade.Graphics in
def main : IO Unit := do
  let bytes := "abcdefghijkl".toUTF8.data.toList
  for medium in [Medium.file, .temporary, .shared] do
    for marked in [false, true] do
      let source : Source := ⟨medium, true, marked, true, true, true⟩
      for offset in [0, 1, 9, 10, 12, 13, 4294967295] do
        for size in [none, some 0, some 3, some 4, some 4294967295] do
          let result := transfer source bytes offset size 3
          let data := result.map fun (value, _) => String.ofList (value.map (fun b => Char.ofNat b.toNat))
          let remove := result.any Prod.snd
          IO.println s!"{code medium}\t{marked}\t{offset}\t{size.map toString |>.getD "-"}\t{data.getD "-"}\t{remove}"
