# Witnessed governor runs, protocol v1

A supervisor attests to its observations. A separately administered witness attests to receiving a contiguous sequence of those claims. An offline auditor supplies the expected UUID, effective policy, pinned run signer, pinned witness, and a receipt obtained directly from that witness. These are distinct authorities. A valid signature alone establishes neither enforcement nor observation completeness.

## Trust and compromise

| Adversary or failure | Surviving evidence and limits |
|---|---|
| Compromised agent | With working OS isolation and a protected supervisor, the child cannot sign or replace receipts. Unobserved IPC, hostile local services and actions outside the monitored boundary remain possible. |
| Host compromised after execution | Independently retained final receipt commits to exact run, policy, termination and journal tip. Rewriting or truncating the supplied history fails verification. Deletion can destroy availability. |
| Host compromised during execution | A dishonest supervisor may omit events, misdescribe its binary, claim a stronger policy or fabricate observations. Earlier honest witness acknowledgements still bind the accepted prefix. This protocol provides no measured boot or remote hardware attestation. |
| Run signing key stolen | An attacker can start fabricated runs and extend unfinished runs. An honest witness refuses to replace an acknowledged prefix or append after finalization. |
| Witness compromised | A dishonest witness can withhold receipts, roll back its view or countersign forks. It cannot make new supervisor signatures. Detecting split views across independent auditors requires comparing retained receipts or another independent witness. |
| Both keys compromised | Independently retained historical bytes remain comparable. Fresh signatures from either compromised authority cease to be trustworthy. |
| Unavailable witness or crash | The start must be acknowledged before spawn. Subsequent observations synchronously checkpoint. Failure stops the session. A missing terminal acknowledgement leaves only a prefix. An acknowledged exit is a termination claim, including failure and interruption. |
| Substitution, downgrade or replay | Auditor-provided identity and policy pins disambiguate otherwise genuine runs. Each checkpoint binds the previous receipt, count, journal link and context. An exact delivery retry recovers the same durable receipt. Older authentic receipts describe prefixes and carry no freshness guarantee offline. |

## Wire and custody

A checkpoint header includes the run UUID, policy digest, implementation version, initial digest, artifact commitments, count, previous receipt digest, new tip and optional termination. Ed25519 signs a fixed versioned protocol domain, a zero byte, and Korg canonical JSON bytes. The witness signs its own protocol domain, a zero byte, and the entire canonical signed checkpoint. The terminal checkpoint is the minimal run certificate. Its predecessor reference transitively commits to earlier receipts; the final countersignature lives outside the certificate. This extends the signed-header design with a separate schema and leaves korgcert@v1 and korg-ledger@v1 untouched.

The witness accepts one signed observation per request and checks its canonical journal hash, sequence and predecessor against its durable head. It stores signed receipts, discarding observation bodies. Files are installed without replacement under a single writer lock and acknowledged only after syncing the file and containing directories. Use a local filesystem honoring atomic hard links, locks and fsync. Keep the witness state, backups and private key under an independent administrator. Read the latest receipt through that administrator's authenticated channel. A same-user local demonstration exercises the protocol only.

Signing material is provisioned into the supervisor through a consumed pipe descriptor before child launch. Do not leave the backing key, agent-accessible signer services, inherited duplicates, or witness credentials in the child's security domain. A Unix socket can be forwarded through authenticated SSH to a separately operated witness. Availability and socket access control are deployment responsibilities. Pin both public keys before the run; rotate between runs using an independent trust registry, retain historical pins, and reject mid-run key changes. No trusted wall-clock or retroactive compromise dating is inferred.

Only existing metadata is journaled. Default omission and producer-side redaction precede hashing. The witness transiently sees that metadata, including hosts or policy-related details. Receipts disclose identifiers, counters, linkage, artifact correlations and termination. Keep private policy documents with authorized auditors. Retain receipts independently for the audit period, preserve finalization tombstones for as long as run IDs are accepted, and treat missing history after restore as loss of continuity. Separately encrypted artifacts are opt-in; only ciphertext commitments belong in the public evidence. Decryption keys have independent custody and retention. No plaintext hash or decryption capability is needed to verify a ciphertext.

## Operate and audit

Build with `cargo build --release --locked -p governor`. Place the resulting binary on the execution host, witness and auditor machines. On the witness host, create a private directory on durable storage, then provision and serve a key. The public run signer pin comes from the auditor's trust registry.

```sh
umask 077
mkdir witness-state
governor evidence keygen --output witness.key
governor evidence serve --store witness-state --socket "$PWD/witness.sock" \
  --witness-key witness.key --trusted-signer "$SIGNER_PIN"
```

Create the run key with `governor evidence keygen --output signer.key` under separate supervisor custody. Pin the returned public key and distribute the witness's public key separately. Establish a run UUID out of band before launch. On a trusted copy of the identical release for the target OS, export the policy with the same flags and extra CA bytes as the intended execution. Deliver this file directly to the auditor.

```sh
governor evidence policy --allow-host api.openai.com > expected-policy.json
```

Forward the private witness socket with authenticated SSH or equivalent transport. The following Bash invocation assumes a custody service that writes exactly 32 raw bytes to a pipe and closes it. Give the supervisor access to this service and isolate its authorization from the child. Shell environment variables holding private keys or reusable credentials are unsuitable for this interface.

```bash
governor run --run-id "$RUN_ID" --allow-host api.openai.com \
  --witness-socket "$FORWARDED_SOCKET" --trusted-witness "$WITNESS_PIN" \
  --signing-fd 3 --audit-dir "$AUDIT_DIR" -- codex 3< <(read-governor-seed)
```

Here `read-governor-seed` denotes the operator's provisioning command. The supplied journal commits to governor observations. Command arguments, the full process environment, third-party sandbox configuration, and application configuration are outside the policy digest. The supervisor's executable digest is a self-report compared against the auditor's expected binary digest. External sandbox mode requires independently enforced isolation.

Retrieve the receipt using a separate authenticated connection to the witness. Keep a journal copy under auditor custody for availability. The host certificate is optional when the auditor supplies a receipt containing that certificate.

```sh
ssh witness-host governor evidence fetch --store witness-state --run-id "$RUN_ID" > receipt.json
governor evidence audit --journal journal.jsonl --certificate certificate.json \
  --receipt receipt.json --run-id "$RUN_ID" --expected-policy expected-policy.json \
  --trusted-signer "$SIGNER_PIN" --trusted-witness "$WITNESS_PIN"
```

The audit returns JSON. Exit 0 means it verified a terminal receipt covering the supplied history, including when the child failed or was interrupted. Inspect the termination reason, wrapper status and child exit code or signal. Exit 2 means incomplete evidence or a verified prefix. Exit 1 means contradictory evidence, invalid input or an I/O error. A matching terminal receipt with missing rows authenticates a claim but cannot establish the contents of those rows. A prefix receipt can cover earlier rows when a later local certificate exists. Use `evidence fetch --count N` on the witness to authenticate a surviving prefix of N rows after local truncation. A stale receipt cannot establish that the witness still regards it as current.

If delivery fails, retain the session's `pending.json`. Resubmit it using `governor evidence retry --pending pending.json --socket "$FORWARDED_SOCKET" --trusted-witness "$WITNESS_PIN"`. Retrieve the receipt independently afterwards. Retrying a start never launches an agent. Resubmitting an already durable current head returns its receipt. A restarted witness should bind a fresh socket path, or its operator can remove a stale socket after checking that the prior listener has exited. A witness outage between events need only be detected at the next checkpoint. This mode incurs a synchronous round trip and durable write per observation.

For an opt-in attachment, create a key with `evidence artifact-keygen --output artifact.key` and use `evidence encrypt --key artifact.key --input private-file --output file.enc` before the run. Pass `--artifacts file.enc` at launch and optionally `--artifact file.enc` to the auditor. The envelope uses AES-256-GCM with a random 96-bit nonce and authenticated format identifier, with a 16 MiB plaintext limit. Use a fresh artifact key per artifact. Destruction of that key can end decryptability while leaving the commitment verifiable. Re-encryption yields a new commitment. Verification reports how many supplied ciphertexts matched; the terminal history can be verified without disclosure of attachments. Homomorphic encryption and zero-knowledge proofs are outside v1.

## Reproduce the acceptance experiment

```sh
cargo build --locked -p governor
python3 crates/governor/tests/witness.py target/debug/governor "$(command -v lean)"
```

The fixture uses fresh disposable keys, a separate witness process and separate execution and auditor directories. It destroys the execution copy, retrieves the durable independent receipt, and audits the retained journal. It also generates conflicting signed checkpoints, tests lost acknowledgements and replay, exercises key rotation and interrupted runs, and feeds the Rust observations from each offline case into Lean against independently specified expected verdicts. The proof checks the acceptance decision and abstract witness transitions. Equivalence of the Rust parser, cryptographic implementation, OS isolation, filesystem durability and hardware to their assumptions remains outside those proofs. The fixture uses external-sandbox mode for portability and simulates separate administrators on one machine.

### Encoding and proof boundary

The checkpoint, witness signature, receipt ID and policy digest use the domains `korg/governor/checkpoint/v1`, `korg/governor/receipt/v1`, `korg/governor/receipt-id/v1` and `korg/governor/policy-digest/v1`, respectively. Signature inputs and domain-separated digest inputs use the UTF-8 domain, one NUL byte and Korg canonical JSON. Each JSON signer/verifier reconstructs the typed signed value, representing absent optional fields as null. Evidence JSON rejects duplicate keys, floats and integers outside the portable Korg range. Hex keys are pinned using their generated lowercase representation. The witness checks sequence numbers and hash links; an HLC value provides no external timestamp. Each transaction carries one JSON request and uses socket half-close as its frame boundary. A valid response contains the exact submitted certificate inside a witness-signed receipt.

The Lean theorem `accepted_history` relates the new acceptance decision to the existing ledger proof. Assume signature and receipt checks identify an honest witness's retained tip and the implementation correctly checks journal bytes. If the supplied and witnessed payload sequences differ despite acceptance, the proof derives a hash collision or an input hashing to genesis. Applying that reduction to SHA-256 assumes finding either is computationally infeasible. The proof needs no global injectivity axiom. This is a conditional result about evidence. On Linux with built-in containment, the supervised process is the namespace bootstrap; the reported child status is the wait status observed by the governor for that process.

### Repeat the OS-boundary experiment

The optional QEMU fixture puts the executor in an offline x86-64 Linux guest. The host holds the witness key and compares a separately retained journal with a receipt fetched after guest shutdown. The guest provisions a root-only test signing seed to an unprivileged supervisor by pipe. The child checks that it cannot open the root-owned seed. After exporting the journal, the guest overwrites its execution copy and powers off. The test leaves the public certificate, policy, journal, pins, receipt, console transcript and offline verdict in a new output directory. The hypervisor and witness share an administrator in this experiment.

Supply QEMU, cpio, gzip, a Linux bzImage with 8250 serial, namespaces and devtmpfs, a static Linux BusyBox with `su`, and an x86-64 musl compiler. The fixture uses two serial ports and disables networking. From the repository root run

```sh
x86_64-linux-musl-gcc -static -Os crates/governor/tests/witness_vm/relay.c -o /tmp/gov-serial
python3 crates/governor/tests/witness_vm/demo.py \
  /path/to/native/governor /path/to/linux-musl/governor \
  /path/to/bzImage /path/to/busybox.static /tmp/gov-serial public-vm-evidence
```
