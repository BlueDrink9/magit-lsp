# 04:19Z release-readiness producer mismatch (Part 2)

The installed-VSIX evidence producer omitted `target`, while the readiness
collector requires exact family × native-target records. The supplied failure
reported an unknown target of `None` (`/tmp/fail10r.log:12`). The producer now
carries the target from the immutable candidate handoff into successful VSCode
evidence; the validator's identity, outcome, count, and hash-binding checks
remain strict.

Local verification: `make release-automation-check` → exit 0 (`ok:
release-automation-check`). Its self-tests execute successful VSCode evidence
production with external artifact/tool boundaries stubbed, collect a complete
downloaded-layout set, and reject missing targets/records, duplicate identity,
and unexpected targets.

Hosted release-run proof remains deferred. Windows and macOS hosted proof is
also deferred; this local check is not a claim of native artifact execution or
publication.
