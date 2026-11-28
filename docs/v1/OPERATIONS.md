# Architecture and operator guide

The launcher owns the policy and run UUID. The governor starts a local HTTP/S proxy, applies configured allowlist and tripwire rules, supervises the child, and commits observations to a hash-linked journal. An enrolled signer authenticates checkpoints. A separately enrolled witness checks each extension and durably acknowledges it. The resource authority owns one run-scoped object and serializes authorization, mutation, single consumption and receipt installation. The auditor takes trusted controls separately from the bytes under examination.

## Witness and resource custody

On the supervisor and witness respectively, create separate keys with `governor evidence keygen --output signer.key` and `governor evidence keygen --output witness.key`. Use private directories (0700), protect seeds from the child, and exchange the printed public pins via the auditor’s authenticated channel. The witness operator runs:

```sh
umask 077
mkdir store
governor evidence serve --store store --socket "$PWD/witness.sock" \
  --witness-key witness.key --trusted-signer "$SIGNER_PIN"
```

Forward the socket through an authenticated channel restricted to the supervisor. Agree on the run UUID and export the effective policy from the approved binary before launch. In Bash on the supervisor, with the signer provisioned by a custodian accessible only to the supervisor:

```bash
governor evidence policy --allow-host api.openai.com > policy.json
governor run --allow-host api.openai.com --run-id "$RUN_ID" --audit-dir "$AUDIT_DIR" \
  --trusted-witness "$WITNESS_PIN" --witness-socket "$SOCKET" --signing-fd 3 \
  -- codex 3< <(read-governor-seed)
```

`read-governor-seed` is an operator-supplied custody command writing 32 raw bytes. On witness startup, enroll the expected signer, retain acknowledged history on durable storage, and protect backups against rollback. On outage, retain the pending request and use `governor evidence retry --help`. Independently fetch the receipt from the witness store. Supply the separately retained policy, journal, UUID and pins on the auditor host:

```sh
ssh witness-host governor evidence fetch --store store --run-id "$RUN_ID" > witness.json
governor evidence audit --journal journal.jsonl --receipt witness.json --run-id "$RUN_ID" \
  --expected-policy policy.json --trusted-signer "$SIGNER_PIN" --trusted-witness "$WITNESS_PIN"
```

For the independent resource profile, the owner alone initializes the grant and object with `evidence resource init`, grants one holder key one append in the named epoch, and independently exports the approved grant. The holder signs a request bound to the auditor's challenge. Use `resource append` at the owner, `resource fetch` to recover and `resource close` before final reconciliation (each under `governor evidence`). Use the same signed request for an exact retry. Obtain inventories over the owner’s authenticated channel; enroll expected policy, grant digest, run, resource and challenge before accepting a matching response. The runnable single-host transcript is in demo.py. Its locally generated controls are suitable for familiarization.

## Guarantee matrix and threat model

| Profile / evidence | Positive claim | Trust or residual risk |
|---|---|---|
| Local cooperative | A hash chain, independently checkable signatures under supplied pins, one signed owner effect | Same administrator controls all local roles. A dishonest supervisor may omit or fabricate journal events. Same-bundle pins alone establish self-consistency. |
| Isolated execution | OS policy constrains a child within the configured network, filesystem and process boundary | Trust OS, supervisor, correct launch, key custody and selected policy. Codex can retry WebSockets before falling back to HTTPS. The governor does not promise complete WebSocket frame observation. Non-Claude MCP hosts require explicit stdio wrapping. macOS process groups and no-spawn restrictions have narrower semantics than arbitrary spawn-depth tracking. |
| Independent witness | A retained receipt fixes a committed prefix or terminal checkpoint across later executor compromise | Trust independently enrolled witness, continuity and receipt custody. A prefix cannot establish completion. Offline evidence has no built-in freshness. Stolen signer keys undermine new observations. Witness compromise can hide or fork history. |
| Independently administered resource | Owner-signed receipt binds the run, grant, intent, transaction and sampled-time decision. Authenticated closure and reconciled inventories support progressively stronger claims | Trust actual ownership, restricted writers, unshared keys, freshness and honest recovery. Owner/root can rewrite or roll back storage. An inventory alone cannot prove complete mediation. Lost acknowledgement requires independent fetch. UTC accuracy and physical persistence rely on external conditions. |
| Experimental binary assurance | Optional registered historical images have exact-byte predicate evidence and retained theorem records | Registration is specific to each original image. Every new RC image needs separate evidence before making a binary claim. File identity cannot establish loaded code or continuing integrity. Lean and HOL4 are optional. |

Attested observations can survive later execution-host compromise if an auditor kept the journal and independent receipts. Deletion can still destroy availability. The audited effect is one mutation of the declared owner object. Other business effects, observation completeness, administrator independence, physical power-loss durability and hardware attestation need independent evidence. Protect exports as sensitive metadata (hostnames, identities, counters, timing, policy, correlation and termination). Use synthetic data for reviewer transcripts.
