# VSCode consumer evidence fixture

The uploaded-bytes consumer test's expected evidence bytes omitted the `target`
field. The release consumer producer writes the handoff target immediately
after `ok`, so the stale fixture failed its exact-byte assertion even though
the producer contract was correct. The fixture now includes that field without
relaxing the assertion.

Verification: `make release-contract-check` exited 0 (`ok:
release-contract-check`); its log reports 64 tests passed, with 1 skipped.

Hosted release proof is deferred; this fixture change does not diagnose or
repair missing native VSIX launcher evidence.
