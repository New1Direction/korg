# What does a saved journal tip commit to?

Suppose two journals pass the hash-link checks and both end at the tip you saved. If their sequences of committed payloads differ, one of two things must have happened. Two distinct hash inputs produced the same digest, or an event hashed to the genesis value. Lean checks this statement for journals of any finite length, including empty journals and histories of different lengths.

The proof works backward. For two nonempty histories, compare the final hash inputs. If they differ, their equal outputs are a collision. If they agree, the payload and preceding tip agree too, so the argument continues with the preceding entries. If only one history runs out, the other history has an entry whose digest equals genesis. [Proof of `shared_tip`](Ledger.lean)

## Check it locally

With the Lean toolchain manager Elan installed, run these commands from the repository root:

```sh
cd spec/korg-ledger-v1/lean
lean -DwarningAsError=true Ledger.lean
```

A successful check exits zero. The adjacent `lean-toolchain` file pins the compiler. The governor and verifier run independently of Lean.

## Connection to Korg

`Valid` models the two comparisons in the ledger spec: the stored previous digest must match the preceding tip, and the stored digest must match the recomputed hash. `Payload` represents the fields committed by the hashing scheme. The model treats the pair of previous digest and payload as the hash input. Applying the result to bytes assumes that canonical encoding distinguishes those pairs. The Rust, Python and JavaScript conformance vectors exercise the concrete encoding. [Ledger specification](../SPEC.md)

The theorem gives a structural consequence of a collision or genesis preimage. It does not establish the security of SHA-256, verify the Rust implementation, authenticate who recorded an event, or cover fields excluded from the preimage. An operator who checks only the journal's internal links can accept a completely rewritten chain. Save the tip independently to make the comparison meaningful.
