import Std
namespace Resource

-- A grant ID here denotes the digest of the entire independently pinned signed grant.
structure Grant where
  id : Nat
  expires : Nat
structure Request where
  grant : Nat
  requestId : Nat
  payload : Int
  deriving DecidableEq
structure Entry where
  intent : Request
  tx : Nat
  atTime : Nat
  deriving DecidableEq
structure State where
  effect : Option Entry
  receipt : Option Entry
  consumed : Nat
  revoked : Bool
  closed : Bool
  deriving DecidableEq

def initial : State := ⟨none, none, 0, false, false⟩
def authorized (g : Grant) (holderVerified : Request → Prop) (s : State) (e : Entry) :=
  holderVerified e.intent ∧ e.intent.grant = g.id ∧ e.atTime < g.expires ∧
  s.closed = false ∧ s.revoked = false ∧ s.consumed = 0 ∧ s.effect = none
def installed (s : State) (e : Entry) : State :=
  { s with effect := some e, receipt := some e, consumed := 1 }

inductive Step (g : Grant) (v : Request → Prop) : State → State → Prop where
  | append (s e) : authorized g v s e → Step g v s (installed s e)
  | revoke (s) : s.closed = false → Step g v s {s with revoked := true}
  | finish (s) : Step g v s {s with closed := true}
  | unchanged (s) : Step g v s s

inductive Reach (g : Grant) (v : Request → Prop) : State → Prop where
  | zero : Reach g v initial
  | next : Reach g v s → Step g v s t → Reach g v t

def invariant (s : State) := s.effect = s.receipt ∧
  ((s.consumed = 0 ∧ s.effect = none) ∨ (s.consumed = 1 ∧ ∃ e, s.effect = some e))

theorem conservation (h : Reach g v s) : invariant s := by
  induction h with
  | zero => exact ⟨rfl, Or.inl ⟨rfl,rfl⟩⟩
  | next _ step ih =>
    cases step with
    | append e _ => exact ⟨rfl, Or.inr ⟨rfl,e,rfl⟩⟩
    | revoke _ => exact ih
    | finish => exact ih
    | unchanged => exact ih

theorem every_change (step : Step g v s t) (change : s.effect ≠ t.effect) :
    ∃ e, authorized g v s e ∧ t = installed s e := by
  cases step with
  | append e ok => exact ⟨e,ok,rfl⟩
  | revoke _ => exact False.elim (change rfl)
  | finish => exact False.elim (change rfl)
  | unchanged => exact False.elim (change rfl)

theorem monotonic (step : Step g v s t) : s.consumed ≤ t.consumed := by
  cases step with
  | append _ ok => simp [installed, ok.2.2.2.2.2.1]
  | revoke _ => exact Nat.le_refl _
  | finish => exact Nat.le_refl _
  | unchanged => exact Nat.le_refl _

theorem final_immutable (step : Step g v s t) (done : s.closed = true) : t = s := by
  cases step with
  | append _ ok => simp [done] at ok <;> simp [authorized,done] at *
  | revoke openRun => simp [done] at openRun
  | finish => cases s; simp_all
  | unchanged => rfl

def recover (s : State) (r : Request) : Option Entry :=
  s.receipt.bind fun e => if e.intent = r then some e else none

theorem retry_same (h : s.receipt = some e) : recover s e.intent = some e := by
  simp [recover,h]

theorem committed_stays (step : Step g v s t) (present : s.effect = some e) :
    t.effect = some e := by
  cases step with
  | append _ ok => simp [authorized,present] at ok
  | revoke _ => exact present
  | finish => exact present
  | unchanged => exact present

theorem revocation_persists (step : Step g v s t) (revoked : s.revoked = true) :
    t.revoked = true := by
  cases step with
  | append _ ok => simp [authorized,revoked] at ok
  | revoke _ => rfl
  | finish => exact revoked
  | unchanged => exact revoked

-- The destination holds the directory lock throughout. Rename selects bytes
-- visible to the owner. No external reader/ack observes that intermediate state.
inductive Disk where
  | stable (committed : State)
  | staged (old next : State)
  | renamed (old next : State)

def durable : Disk → State
  | .stable s | .staged s _ | .renamed s _ => s

inductive IOstep (g : Grant) (v : Request → Prop) : Disk → Disk → Prop where
  | prepare (s t) : Step g v s t → IOstep g v (.stable s) (.staged s t)
  | discard (s t) : IOstep g v (.staged s t) (.stable s)
  | rename (s t) : IOstep g v (.staged s t) (.renamed s t)
  | syncOrRecoverNew (s t) : Step g v s t → IOstep g v (.renamed s t) (.stable t)
  | recoverOldBeforeSync (s t) : IOstep g v (.renamed s t) (.stable s)
  | fetchOrRetry (s) : IOstep g v (.stable s) (.stable s)

theorem simulation (h : IOstep g v a b) : Step g v (durable a) (durable b) := by
  cases h with
  | prepare _ _ _ => exact .unchanged _
  | discard => exact .unchanged _
  | rename => exact .unchanged _
  | syncOrRecoverNew _ _ ok => exact ok
  | recoverOldBeforeSync => exact .unchanged _
  | fetchOrRetry => exact .unchanged _

inductive Trace (r : α → α → Prop) : α → α → Prop where
  | empty (s) : Trace r s s
  | extend : Trace r a b → r b c → Trace r a c

theorem trace_refinement (history : Trace (IOstep g v) a b) :
    Trace (Step g v) (durable a) (durable b) := by
  induction history with
  | empty => exact .empty _
  | extend _ step ih => exact .extend ih (simulation step)

inductive Ack : Disk → Entry → Prop where
  | emit (s e) : s.receipt = some e → Ack (.stable s) e

theorem acknowledged_is_durable (a : Ack d e) (consistent : invariant (durable d)) :
    (durable d).effect = some e := by
  cases a with
  | emit _ _ stored => exact consistent.1.trans stored
end Resource
