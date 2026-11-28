import Ledger

/-! Acceptance over observations made by an offline verifier. The signature,
hash, provenance of pins and independence of the witness are external inputs.
Ledger.lean models the collision assumption behind equality of chain tips. -/
namespace Governor
structure Observations where
  authenticity : Bool
  journalIntegrity : Bool
  policyBinding : Bool
  runIdentityBinding : Bool
  witnessConsistency : Bool
  evidenceCompleteness : Bool
  finalization : Bool
  verifiedPrefix : Bool
  sameCheckpoint : Bool
  rolesMatch : Bool
  artifactsMatch : Bool
  receiptConflict : Bool
  atOrPastCheckpoint : Bool
  checkpointMatches : Bool
  beyondCheckpoint : Bool
  interrupted : Bool
  deriving Repr

inductive Verdict where
  | invalid | incomplete | verifiedPrefix | witnessedFinal | witnessedInterruption
  deriving DecidableEq, Repr

def required (o : Observations) : Bool :=
  o.authenticity && o.journalIntegrity && o.policyBinding && o.runIdentityBinding &&
  o.witnessConsistency && o.evidenceCompleteness && o.finalization &&
  o.verifiedPrefix && o.sameCheckpoint

def contradiction (o : Observations) : Bool :=
  !o.authenticity || !o.runIdentityBinding || !o.policyBinding || !o.rolesMatch ||
  !o.journalIntegrity || !o.artifactsMatch || o.receiptConflict ||
  (o.atOrPastCheckpoint && !o.checkpointMatches) || (o.beyondCheckpoint && o.finalization)

def assess (o : Observations) : Verdict :=
  if (contradiction o) then .invalid
  else if required o then
    if o.interrupted then .witnessedInterruption else .witnessedFinal
  else if o.verifiedPrefix then .verifiedPrefix else .incomplete

def Accepted (o : Observations) := assess o = .witnessedFinal ∨ assess o = .witnessedInterruption

theorem accepted_evidence (o : Observations) (ok : Accepted o) :
    o.authenticity ∧ o.journalIntegrity ∧ o.policyBinding ∧ o.runIdentityBinding ∧
    o.witnessConsistency ∧ o.evidenceCompleteness ∧ o.finalization ∧
    o.verifiedPrefix ∧ o.sameCheckpoint ∧ (contradiction o) = false := by
  by_cases bad : (contradiction o)
  · simp [Accepted, assess, bad] at ok
  · by_cases enough : required o
    · simp only [required, Bool.and_eq_true] at enough
      simp_all [Bool.not_eq_true]
    · cases p : o.verifiedPrefix <;> simp [Accepted, assess, bad, enough, p] at ok

/-- Bridge from implementation observations to the abstract hash-chain model.
The witness-store premise assumes an independently retrieved receipt, pinned key
provenance, signature unforgeability and honest append-only witness operation.
Encoding identifies committed payloads. No premise attributes OS actions to them. -/
theorem accepted_history {Digest Payload : Type}
    (genesis : Digest) (hash : Digest × Payload → Digest) (anchor : Digest)
    (supplied retained : List (Korg.Entry Digest Payload))
    (o : Observations) (accepted : Accepted o)
    (checkedRows : o.journalIntegrity → Korg.Valid genesis hash supplied)
    (checkedTip : o.evidenceCompleteness → o.sameCheckpoint →
      Korg.storedTip genesis supplied = anchor)
    (honestWitness : o.authenticity → o.witnessConsistency → o.verifiedPrefix →
      Korg.Valid genesis hash retained ∧ Korg.storedTip genesis retained = anchor)
    (crypto : ¬ Korg.HashException genesis hash) :
    supplied.map Korg.Entry.payload = retained.map Korg.Entry.payload := by
  obtain ⟨auth, integrity, _, _, witness, complete, _, verified, same, _⟩ :=
    accepted_evidence o accepted
  obtain ⟨valid, tip⟩ := honestWitness auth witness verified
  by_cases equal : supplied.map Korg.Entry.payload = retained.map Korg.Entry.payload
  · exact equal
  · exact False.elim (crypto (Korg.shared_tip genesis hash supplied retained anchor
      (checkedRows integrity) valid (checkedTip complete same) tip equal))

/-! An abstract durable witness transition. Parents are exact history commitments;
a collision or dishonest store breaks that interpretation. A retry is a read. -/
structure Head where
  count : Nat
  tip : Nat
  closed : Bool
  deriving DecidableEq

def advance (old next : Head) (parent : Nat) : Option Head :=
  if next = old then some old
  else if !old.closed && next.count == old.count + 1 && parent == old.tip then some next
  else none

theorem closed_immutable (old next : Head) (p : Nat) (h : old.closed = true)
    (ok : advance old next p = some next) : next = old := by
  by_cases same : next = old
  · exact same
  · simp [advance, same, h] at ok

theorem progression (old next : Head) (p : Nat) (different : next ≠ old)
    (ok : advance old next p = some next) :
    old.closed = false ∧ next.count = old.count + 1 ∧ p = old.tip := by
  unfold advance at ok
  simp only [different, if_false] at ok
  split at ok
  next h => simpa [Bool.and_eq_true, and_assoc] using h
  next => contradiction
end Governor
