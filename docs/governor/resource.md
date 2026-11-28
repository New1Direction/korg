# Single-append resource, draft protocol v1

**Question answered.** Did the destination commit one signed integer append to the independently approved run-owned object? The object is the destination's own stored value. An HTTP response, database mirror or downstream business action is outside this boundary. The executor can disappear after delivery. The auditor obtains the object and receipt directly from the destination. Governor and witness wire formats remain compatible.

## Authority and provisioning

The resource administrator creates one private mode-0700 directory on a trusted local filesystem for one object/epoch. Allocate a unique resource UUID in the owner's registry; never provision two live directories for that identity. Pin the resource owner and independently approve the exact grant before entrusting the holder with it. `resource init` atomically installs an empty object plus its grant and refuses replacement. The signed grant binds run UUID, resource UUID, random epoch and grant UUIDs, owner and holder public keys, governor policy digest and the resource policy. Policy v1 authorizes exactly one `append` of a signed 32-bit integer, with an exclusive Unix-seconds expiry. The resource policy digest covers verb, maximum and expiry. The grant digest covers all identities and both policies.

The capability consists of this public grant and possession of its holder signing key. A holder signs the complete grant digest, verb, request UUID and value. A signature on a different grant or verb cannot authorize this object. A holder can delegate its key or an already signed request; the capability establishes possession rather than process identity. A third-party grant observer checks the owner signature with its own pin and countersigns the exact grant digest. This observation witnesses the grant decision only. It establishes neither delivery nor execution. The holder never needs the owner key.

Under the same private-directory lock, the destination authenticates the request, checks grant scope and live state, and samples the trusted owner clock. It checks expiry at authorization; fsync and acknowledgement may complete later. Revoke is an immediate serialized fence for new consumption. Closure is terminal. Every authenticated retry of the same **typed request body** after a commit recovers the original receipt, including after expiry, revocation and closure. A different request, including reuse of a request ID with a different value, is refused after consumption. An exact retry requires a valid signature on that same intent; no new effect occurs. Expiration requires an accurate owner clock protected against rollback.

## Storage and linearization

The resource is a small bounded record. Its signed inventory contains separate fields for the grant, actual object item (value and transaction UUID), consumption count, authoritative commit receipt, revocation marker, and optional closure. The receipt binds the holder-signed request, transaction, authorization time, and digest of the committed item. The request's grant reference binds the receipt to run, resource, epoch, grant, owner and policy. Closure signs the digest of the entire final object inventory, including the receipt and consumed amount. The whole snapshot has its own owner signature. Fetch validates signatures, recomputes both policy and object commitments and checks exact correspondence. A valid signature over an inconsistent inventory fails verification.

The implementation holds an exclusive flock on the stable **directory inode** across read, decision, mutation, signing, installation and sync. A private temporary file holds the complete next generation. Its data is synced first; replacement of the name `object.json` is the visibility linearization point. Initialization uses no-clobber installation. The directory is synced before any successful commit response. Readers take the same lock and sync the directory on recovery before acknowledging the selected state. No separate database, quota row, receipt server or distributed transaction is required. A stale private temporary file has no authority. Failed acknowledgement is an unknown outcome until retrieval or retry. Process death and power failure have different semantics: the former is tested; local filesystem atomicity and truthful stable-storage barriers are assumptions for the latter. Recovery after an **unacknowledged** power loss may select an old or new generation. Recovery after acknowledged commitment must preserve the new generation.

| Lifecycle event | Durable outcome |
|---|---|
| Initialize and authorize | Empty object, approved owner-signed grant, consumption zero |
| Deny / interrupted before installation | Prior generation remains authoritative |
| First permitted append | Item, consumption one and receipt installed together |
| Lost reply / exact retry | Retrieve the same transaction and receipt |
| Revoke | Record current consumption and prohibit new effects |
| Close | Seal final inventory; a repeat close returns without changing bytes |
| Fetch | Independently retrieve and validate the selected generation without a signing key |

All signed messages reuse Korg's integer-domain canonical JSON and Ed25519 verification. Domains have the prefix `korg/resource/` and suffix `/v1`. The separate names are `grant`, `policy`, `grant-id`, `request`, `object`, `commit`, `final-inventory`, `closed`, `inventory`, `inventory-id`, and `witnessed-grant`. Inputs are domain bytes, NUL and canonical typed JSON. Duplicate input keys and unrecognized schema fields are rejected. Signed fields, item and receipts are public evidence; the payload is intentionally a synthetic integer. Use independent keys for owner, holder, governor signer and witness roles.

## Operator and auditor interface

Build with `cargo build --locked -p governor`. Run the following commands on their respective principals' machines. The names below refer to files and public pins that those principals provisioned. `governor evidence keygen --output KEY` provisions each private role key and prints its verification pin. The expected governor policy comes from a trusted copy of the target binary with the intended flags. The auditor obtains the grant directly from provisioning, checks its fields against the intended contract, and retains it with the expected pins.

```sh
# Resource administrator
umask 077
mkdir object-store
governor evidence resource init --dir object-store --owner-key owner.key \
  --run-id "$RUN" --resource "$OBJECT" --holder "$HOLDER_PIN" \
  --governor-policy governor-policy.json --expires-unix "$EXPIRY" > grant.json

# Independent observer and holder, respectively
governor evidence resource observe-grant --grant grant.json --trusted-owner "$OWNER_PIN" \
  --witness-key observer.key > observation.json
governor evidence resource request --grant grant.json --trusted-owner "$OWNER_PIN" \
  --holder-key holder.key --request-id "$REQUEST" --value 17 > intent.json

# Fixed resource-side endpoint; consumes a bounded signed request on stdin.
governor evidence resource append --dir object-store --owner-key owner.key < intent.json > receipt.json
governor evidence resource close --dir object-store --owner-key owner.key
governor evidence resource fetch --dir object-store --trusted-owner "$OWNER_PIN" > inventory.json

# Auditor, using an independently retrieved inventory.
governor evidence resource audit --expected-grant grant.json --trusted-owner "$OWNER_PIN" \
  --inventory inventory.json --decision-observation observation.json \
  --trusted-decision-witness "$OBSERVER_PIN"
```

Expose only the fixed append command to the executor, e.g. an independently managed authenticated transport with a forced command and no shell or forwarding rights. Its store path and key path are constant destination-side arguments. Close, revoke, issuance and the inventory export channel belong to separate administrative interfaces. Never grant the executor login as the resource account or access to its filesystem. The relevant boundary includes every privileged writer, backup job, mount, retained writable handle and provisioning channel.

The last example returns exit 2 even for a genuine committed and closed inventory when independent writer coverage is unestablished. The report distinguishes resource grant authorization, independent observation of that grant, authenticated committed effect, closure, conditional resource reconciliation and optional witnessed governor history. Admission without commit, transport forwarding, reply delivery, and attribution to a specific executable cannot be inferred. A grant observation is optional; its absence remains visible. A final governor history can describe interruption or a failed child. Effect commitment is independent of either outcome.

For joint verification add `--journal`, `--certificate` or `--witness-receipt` (both can be supplied), `--governor-policy`, `--trusted-signer`, and `--trusted-witness`. The existing verifier checks the expected run and the **same** policy digest bound by the destination. Joint reconciliation binds two authorities to the run and policies. It does not establish a happens-before relation between governor exit and resource commit.

Writer coverage requires the auditor's **own** inspection of the entire epoch. The optional `--local-coverage-review FILE` accepts a locally trusted assessment pinned to the exact inventory ID. Fields are `inventory_id`, a nonempty `writer_inventory` description, and four boolean findings: `trusted_path_and_mounts`, `exclusive_writer`, `independent_administration`, `continuous_epoch`. Treat this file like an auditor-controlled trust policy. Copying it from an executor or accepting an unreviewed owner's self-attestation invalidates the coverage claim. All findings, a signed closure and exact reconciliation are required for exit 0. Otherwise normal incomplete evidence returns 2. Contradictions or malformed inputs return 1. An open inventory can prove a committed effect; it cannot establish completeness for the epoch.

## Reproduce the evidence

```sh
cargo test --release --locked -p governor
cargo build --release --locked -p governor
python3 crates/governor/tests/resource.py target/release/governor "$(command -v lean)"
```

Use Lean 4.19.0. The process test sends SIGKILL to a real writer before save and after durable save without emitting a response, reopens it, and verifies exactly-once recovery. The CLI experiment exercises ordinary append, exact/different retry, wrong grant binding, permissions, revocation, expiry, concurrent last-use competition, racing closure versus append, closed zero/one inventory, missing and tampered evidence. Rust tests also create genuinely signed inconsistent states. The trace test projects six concrete Rust transitions into Lean, including a denied request, revocation, close and exact retries. The original 17-case investigation's two crash cuts and forbidden/orphan states are split between the process and CLI tests. Single-directory bootstrap, close and replay remain compatible with the original zero/one-effect model.

**OS-boundary demo.** Supply the same offline Linux bzImage, static BusyBox, QEMU and static serial helper used by the witnessed-run fixture. Build governor for the native auditor and `x86_64-unknown-linux-musl`. Compile the existing `crates/governor/tests/witness_vm/relay.c` with an x86-64 Linux musl compiler.

```sh
python3 crates/governor/tests/resource_vm.py /path/to/native/governor \
  /path/to/musl/governor /path/to/bzImage /path/to/busybox.static \
  /path/to/static-relay new-public-output
```

The launcher boots **two** networkless guests with separate RAM filesystems, no shared mounts or persistent data disks. The execution guest generates its holder and supervisor keys and the unprivileged governed child signs an intent. The resource guest generates the owner key internally, receives only the signed request and commits the item. The relay reports commitment to the execution fixture. That guest deletes its execution evidence and powers down. Only then does the resource administrator seal and independently export the inventory. The native auditor checks both histories, first with coverage unknown and then with its own test-topology review. It retains public evidence only. The resource guest tests actual non-owner key-read, object-write, file-create and directory-rename attempts. Its fixed init program and root-owned maintenance operations form the complete trusted writer set in this bounded fixture. Isolation is from the entire execution guest. The hypervisor, fixture operator and native auditor remain trusted; the trial does not establish independent organizations or production deployment integrity.

## Formal obligations and residual risks

[Resource.lean](../../spec/korg-ledger-v1/lean/Resource.lean) defines authorization on the pre-state, conservation of the one grant, receipt/effect correspondence, recoverable retry identity, monotonic consumption, persistence of a committed effect, and immutability after closure. It proves each effect-changing abstract step requires authorization. Its cut-point simulation projects private staging, discard, installation and acknowledgement to either one abstract step or stuttering. The durability cut distinguishes staged, renamed and stable generations. Acknowledgement requires a stable corresponding effect; pre-sync power loss can recover either generation. The sync/installation rules **assume** an authorized transition; the Rust trace checks give finite implementation evidence for that assumption. This is neither a proof of all Rust traces nor a model of kernel crash recovery. Signature verification, canonical digest collision resistance, correct typed decoding, clock behavior, syscall semantics and faithful projection remain obligations.

| Residual risk | Scope of guarantee |
|---|---|
| Host or holder compromise | Can exercise or delegate the existing unused grant; cannot enlarge it without the owner's key under the model. |
| Owner, backing store or hypervisor compromise | Can fabricate, fork, restore or hide effects and receipts. Independent retention helps compare views. A rollback/fork of the authoritative directory violates continuity; this prototype has no anti-rollback hardware or distributed consensus. |
| Alternate writers | Unix mode/ancestor checks enforce only part of the deployment contract. Exclusive ownership of the underlying mount, key, privileged jobs and stable directory identity is an external condition. Missing coverage yields an incomplete result. |
| Concurrent close, late replies, crash | Operations serialize under the directory lock. Lost acknowledgement is not rollback. Errors after replacement require authoritative fetch/retry. No distributed side effect is included. |
| Transport, liveness, clock and retention | Authenticate the administrative channel and owner pin. Faulty clock or premature deletion of closures breaks expiry or historical assurance. A historical open inventory cannot prove freshness. No availability guarantee. |
| Privacy | Grant identities, times, signed integer, object state, key correlations and termination are visible to evidence recipients. The resource adds no confidential storage or general information-flow guarantee. |

### Acceptance crosswalk

| Original isolated cases | Concrete Rust checks and independent observation |
|---|---|
| Authorized, closed, late new operation | Fetch and verify owner snapshot after append; repeat close byte-for-byte; reject a fresh signed request. A competing close and append must yield exactly one legal serialization. |
| Missing supervisor terminal | Two-guest fixture withholds governor certificate and witness receipt. Resource commit and reviewed closure still verify; joint completion remains incomplete. |
| Denied verb, wrong run, wrong policy | Rust test signs a forbidden verb with the legitimate holder key. CLI tests submit another grant's request, alter the signed scope commitment, and substitute the expected grant. No client-supplied policy can override owner state. |
| Closed zero | Close unused and revoked grants. The owner-authenticated closed inventory has no item; an unused grant cannot append after closure. |
| Crash between writes, rollback visible | SIGKILL of a test writer after preparing the mutation but before saving; a new process reads the old empty generation. No consumption is independently visible. |
| Lost acknowledgement, survived commit, recover receipt, conflicting retry | SIGKILL after durable save but before reply. Reopen the store and recover the original transaction even at expiry. Changed payload under the same request ID fails. |
| Concurrent quota | Two independently signed intents race in separate OS processes; compare successful receipt against the recovered outcome. |
| Forbidden effect, missing receipt | Rust test signs two contradictory inventories with the real fixture owner key: consumption after revocation and an actual item with its receipt missing. The validating read rejects both despite genuine signatures. |

Additional tests cover a stale prior epoch of the same run/object, current store permissions, key separation, wrong observer, expiry, and missing independent inventory. A remote auditor cannot distinguish a dishonest owner that coherently rewrites both item and receipt from honest operation without additional independent continuity evidence.

[Replay a retained two-guest experiment offline](examples/resource-v1/README.md).
