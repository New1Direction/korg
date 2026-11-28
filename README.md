# Korg

An agent says it changed something. Can you check what happened after its working copy is gone?

**Try the existing public demo in your browser.** Open a six-event agent session, then open the edited copy. The verifier points to the changed tool call at event 4. [Original session](https://new1direction.github.io/korg/web/index.html?example=session) · [Edited session](https://new1direction.github.io/korg/web/index.html?example=tampered)

**Try the RC2 experimental preview on your machine.** A disposable agent gets permission to append 17 to one object. The demo discards the reply and deletes the agent’s execution copy. You recover the resource owner’s receipt and check what committed. This adds a witness and an owner receipt to the public journal example. All demo roles run under your administration. External developer acceptance is pending.

### First run

Use Apple Silicon macOS or x86-64 Linux with Python 3.11+, tar, loopback networking and OS sandbox support. Linux must permit unprivileged user namespaces. Allow a fresh directory for each run. No agent subscription or Rust installation is needed.

1. Download **korg-preview-1.0.0-rc.2.tar.gz** from the tagged preview. Check its SHA-256 against the digest in the release notes before extracting it. For independent verification, obtain the expected digest through a separately trusted channel. On macOS use `shasum -a 256 korg-preview-1.0.0-rc.2.tar.gz`. On Linux use `sha256sum korg-preview-1.0.0-rc.2.tar.gz`. [Tagged preview](https://github.com/New1Direction/korg/releases/tag/v1.0.0-rc.2)
2. In the download directory, run:

```sh
tar -xzf korg-preview-1.0.0-rc.2.tar.gz
cd korg-v1-review
python3 install-review.py --prefix "$PWD/tools"
python3 demo.py --governor "$PWD/tools/governor" --out first-run
./tools/governor-audit --bundle first-run/bundle --control first-run/control
```

3. Read `open_effect` for the recovered append and `closure` for the final inventory. `history` and `terminal` describe the journal and its witnessed termination. Removing the journal leaves the owner receipt usable. The audit reports administrator independence and continuous writer coverage as unestablished.

To uninstall the quickstart tools, run `rm -r ./tools` **from the extracted korg-v1-review directory**. Your evidence stays in `first-run`.

The public latest-release installer serves the stable release. Use the versioned combined kit for this preview. [Security guarantees and trust boundaries](docs/v1/OPERATIONS.md) · [Preview acceptance](docs/v1/REVIEW.md) · [Release notes](docs/v1/RELEASE.md)
