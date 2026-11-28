# Verify a retained resource effect

This directory contains public evidence from the two-guest acceptance experiment. The executor powered off before the resource closed its epoch. The auditor retrieved evidence from the resource and the governor witness. The signed append contains the synthetic integer 17.

Build this branch with `cargo build --locked -p governor`. From this directory, run the following with jq installed.

```sh
gov=../../../../target/debug/governor
"$gov" evidence resource audit \
  --expected-grant grant.json --trusted-owner "$(jq -r .owner pins.json)" \
  --inventory inventory.json \
  --decision-observation observation.json --trusted-decision-witness "$(jq -r .observer pins.json)" \
  --journal journal.jsonl --certificate certificate.json --witness-receipt witness.json \
  --governor-policy policy.json --trusted-signer "$(jq -r .signer pins.json)" \
  --trusted-witness "$(jq -r .witness pins.json)" --local-coverage-review local-review.json
```

Compare the output with `audit.json`. Omit `--local-coverage-review local-review.json` to see the positive commit survive while writer coverage becomes unestablished and the command exits 2. The fixture pins and administrative review let you reproduce the experiment. An independent deployment must establish its own trusted keys, expected grant, policy, resource provenance and writer coverage.

[Protocol, assumptions and instructions to generate fresh evidence](../../resource.md)
