"""Readable names for SGR escapes used in UI-test fixtures.

Every value emits byte-identical SGR to the literal it replaces. Decoder
wire coverage (`tests/ui/test_decoder.py`), the driver CSI presence probe
(`tests/ui/test_driver.py`), the tmux send-keys CSI-u/CSI builders
(`scripts/ui_lib/keys.py`) and the decoder CSI/OSC regexes
(`scripts/ui_lib/decoder.py`) intentionally keep their raw literals: those
are the protocol contract, a presence probe, exact wire encodings and
production parsing — never build them via this helper.
"""

from __future__ import annotations

RESET = "\x1b[0m"
BOLD = "\x1b[1m"
DIM = "\x1b[2m"
REVERSE_VIDEO = "\x1b[7m"
FG_RED = "\x1b[31m"
FG_GREEN = "\x1b[32m"
FG_BLUE = "\x1b[34m"
FG_CYAN = "\x1b[36m"
TRUECOLOR_RED_SEMI = "\x1b[38;2;255;0;0m"
TRUECOLOR_RED_COLON = "\x1b[38:2:255:0:0m"


def styled(text: str, start: str) -> str:
    """Wrap `text` in one SGR `start` sequence and a reset."""
    return f"{start}{text}{RESET}"
