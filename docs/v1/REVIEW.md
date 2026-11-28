# Try the preview on your machine

Independent developer acceptance is pending. An unfamiliar developer can test this preview on a supported machine they control. Follow the first-run instructions in index.html. Then run the following command from the extracted kit.

```sh
python3 accept.py --report preview-result.json
```

The command uses a temporary home, installs the tools, runs a disposable agent, recovers its receipt, removes selected evidence and checks the remaining verdicts. A successful run prints “Local workflow passed.” Record the archive digest, time to first verified effect, any command that required help and what the owner receipt established. Review the report before sharing feedback. Omit keys, raw evidence, personal identifiers and local paths.

One developer can assess usability. Testing separately administered enforcement also needs distinct operators, independently enrolled keys, controlled writers and separate evidence custody. This demonstration uses one administrator.
