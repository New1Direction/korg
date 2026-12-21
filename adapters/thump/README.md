# Thump adapter

[Thumper](https://github.com/New1Direction/korg/tree/c2adf65ba989410b29a3f8cf9de89f953cd4c799/thump) maintains the Python harness used to run Bun commands and stream structured events. Korg uses its released implementation. The Rust execution runtime remains in [korg-runtime](../../crates/korg-runtime/src/execution/).

## Install the optional Python adapter

From the Korg root, use a Python 3.9 or newer environment with Git available.

```sh
python -m pip install -r adapters/thump/requirements.txt
python -m thump --help
```

If you used to add `adapters/` to `PYTHONPATH`, install the package in that same Python environment. Existing imports such as `from thump import Operation` keep working. The Rust `thump` executable is distributed separately.

For offline use, prepare a wheel on a connected machine and transfer it to the target environment.

```sh
python -m pip wheel -r adapters/thump/requirements.txt --wheel-dir wheels
python -m pip install --no-index --find-links wheels thump==0.2.0
```

When updating the revision, compare the structured event output with the [runtime types](../../crates/korg-runtime/src/execution/events.rs) and run the [upstream tests](https://github.com/New1Direction/korg/tree/c2adf65ba989410b29a3f8cf9de89f953cd4c799/tests).
