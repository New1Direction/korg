import Std

/-! A model of the two hash-link checks in korg-ledger@v1 §5.
Lists are newest first so their head is the last event written. -/
namespace Korg

variable {Digest Payload : Type}
variable (genesis : Digest) (hash : Digest × Payload → Digest)

structure Entry (Digest Payload : Type) where
  prev : Digest
  payload : Payload
  digest : Digest

def storedTip (rows : List (Entry Digest Payload)) : Digest :=
  match rows with
  | [] => genesis
  | r :: _ => r.digest

def Valid : List (Entry Digest Payload) → Prop
  | [] => True
  | r :: rs => Valid rs ∧ r.prev = storedTip genesis rs ∧ r.digest = hash (r.prev, r.payload)

def tip : List Payload → Digest
  | [] => genesis
  | x :: xs => hash (tip xs, x)

theorem valid_tip (rows : List (Entry Digest Payload)) (ok : Valid genesis hash rows) :
    storedTip genesis rows = tip genesis hash (rows.map Entry.payload) := by
  induction rows with
  | nil => rfl
  | cons r rs ih =>
    obtain ⟨rest, prev, digest⟩ := ok
    change r.digest = hash (tip genesis hash (rs.map Entry.payload), r.payload)
    rw [digest, prev, ih rest]

/-- Two concrete ways for distinct histories to agree at the tip. -/
def HashException : Prop :=
  (∃ input, hash input = genesis) ∨
  (∃ a b, a ≠ b ∧ hash a = hash b)

theorem distinct_histories (xs ys : List Payload) (different : xs ≠ ys)
    (equal : tip genesis hash xs = tip genesis hash ys) : HashException genesis hash := by
  induction xs generalizing ys with
  | nil =>
    cases ys with
    | nil => exact (different rfl).elim
    | cons y ys => exact Or.inl ⟨(tip genesis hash ys, y), equal.symm⟩
  | cons x xs ih =>
    cases ys with
    | nil => exact Or.inl ⟨(tip genesis hash xs, x), equal⟩
    | cons y ys =>
      by_cases same : (tip genesis hash xs, x) = (tip genesis hash ys, y)
      · have heads : x = y := congrArg Prod.snd same
        have tails : xs ≠ ys := by
          intro h
          exact different (by rw [heads, h])
        exact ih ys tails (congrArg Prod.fst same)
      · exact Or.inr ⟨_, _, same, equal⟩

/-- Compare two accepted journals against the same independently retained tip. -/
theorem shared_tip (a b : List (Entry Digest Payload)) (saved : Digest)
    (va : Valid genesis hash a) (vb : Valid genesis hash b)
    (sa : storedTip genesis a = saved) (sb : storedTip genesis b = saved)
    (different : a.map Entry.payload ≠ b.map Entry.payload) : HashException genesis hash :=
  distinct_histories genesis hash _ _ different
    ((valid_tip genesis hash a va).symm.trans (sa.trans (sb.symm.trans (valid_tip genesis hash b vb))))

end Korg
