"""Validate durable progress evidence for the owned-hook cancellation scenario."""

import json
import sys
from collections import Counter
from pathlib import Path


def main() -> int:
    trace_path, evidence_path, counts_path, token = sys.argv[1:]
    events = [json.loads(line) for line in Path(trace_path).read_text().splitlines()]
    progress = [
        event["detail"]
        for event in events
        if event.get("event") == "progress"
        and event.get("detail", {}).get("token") == token
    ]
    counts = Counter(event.get("kind") for event in progress)
    report = [event for event in progress if event.get("kind") == "report"]
    if counts != Counter({"begin": 1, "report": 1, "end": 1}):
        raise AssertionError(f"token {token} progress counts: {dict(counts)}")
    if report[0].get("message") != "Cancelling…" or report[0].get("cancellable") is not False:
        raise AssertionError(f"token {token} cancellation report: {report[0]}")
    feedback = [
        event["detail"]
        for event in events
        if event.get("event") == "cancel_feedback_checked"
        and event.get("detail", {}).get("token") == token
    ]
    if len(feedback) != 1 or not any(
        "`git commit` failed." in message for message in feedback[0].get("notifications", [])
    ):
        raise AssertionError(f"token {token} lacks readable Git failure feedback")
    Path(evidence_path).write_text(Path(trace_path).read_text())
    Path(counts_path).write_text(
        f"token={token} begin={counts['begin']} report={counts['report']} end={counts['end']}\n"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
