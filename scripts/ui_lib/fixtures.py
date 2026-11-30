"""Deterministic Git repositories for the real-UI tests.

The environment mirrors `crates/test-support/src/lib.rs`: a throwaway `HOME` and
`XDG_CONFIG_HOME`, no system config, `LC_ALL=C`, a fixed identity and fixed
author/committer dates. Repositories built by the same script therefore have
the same commit hashes on every machine and every run.
"""

from __future__ import annotations

import os
import shutil
import subprocess
import time
from pathlib import Path

FIXED_NAME = "Test User"
FIXED_EMAIL = "test@example.com"
FIXED_DATE = "2000-01-01T00:00:00+0000"


class FirstStatusGate:
    """Hold exactly the first Git `status` subprocess until released."""

    def __init__(self, directory: Path):
        self.directory = directory
        self.wrapper_dir = directory / "git-bin"
        self.claim_path = directory / "first-status.claimed"
        self.entered_path = directory / "first-status.entered"
        self.release_path = directory / "first-status.release"
        self.passed_path = directory / "first-status.passed"

    @property
    def entered(self) -> bool:
        """Whether the first status subprocess reached the hold point."""
        return self.entered_path.exists()

    @property
    def held(self) -> bool:
        """Whether the gate has entered and has not been released."""
        return self.entered and not self.release_path.exists()

    def install(self, path: str) -> str:
        """Prepend a Git wrapper that gates only the first `status` call."""
        real_git = shutil.which("git")
        if real_git is None:
            raise RuntimeError("git is required to install the first-status gate")
        self.wrapper_dir.mkdir(parents=True, exist_ok=True)
        wrapper = self.wrapper_dir / "git"
        wrapper.write_text(
            "#!/usr/bin/env python3\n"
            "import os, sys, time\n"
            f"claim = {str(self.claim_path)!r}\n"
            f"entered = {str(self.entered_path)!r}\n"
            f"release = {str(self.release_path)!r}\n"
            f"passed = {str(self.passed_path)!r}\n"
            f"real_git = {real_git!r}\n"
            "if 'status' in sys.argv[1:]:\n"
            "    try:\n"
            "        fd = os.open(claim, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)\n"
            "    except FileExistsError:\n"
            "        pass\n"
            "    else:\n"
            "        os.close(fd)\n"
            "        open(entered, 'w').close()\n"
            "        while not os.path.exists(release):\n"
            "            time.sleep(0.01)\n"
            "        open(passed, 'w').close()\n"
            "os.execv(real_git, [real_git, *sys.argv[1:]])\n",
            encoding="utf-8",
        )
        wrapper.chmod(0o755)
        return os.pathsep.join((str(self.wrapper_dir), path))

    def wait_entered(self, timeout_ms: int = 20000) -> None:
        """Wait for the explicit entered marker, failing if it never appears."""
        deadline = time.monotonic() + timeout_ms / 1000
        while not self.entered:
            if time.monotonic() >= deadline:
                raise RuntimeError("first-status Git gate was not entered")
            time.sleep(0.01)

    def release(self) -> bool:
        """Release the gate once; return false when it was already released."""
        try:
            fd = os.open(self.release_path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
        except FileExistsError:
            return False
        os.close(fd)
        return True

    def cleanup(self) -> None:
        """Release a held subprocess and wait briefly for its handoff marker."""
        self.release()
        if not self.entered:
            return
        deadline = time.monotonic() + 2
        while not self.passed_path.exists() and time.monotonic() < deadline:
            time.sleep(0.01)



TEN_LINES = "".join(f"line{number}\n" for number in range(1, 11))

STANDARD_CHANGES = "".join(
    f"{line}\n"
    for line in (
        "line1",
        "line2",
        "line3 CHANGED",
        "line4",
        "line5",
        "NEW line",
        "line6",
        "line7",
        "line8",
        "line10",
    )
)

SECOND_FILE_CHANGES = "".join(
    f"{line}\n"
    for line in (
        "line1",
        "line2 CHANGED",
        "line3",
        "line4",
        "line5",
        "line6",
        "line7",
        "line8",
        "line9",
        "line10",
    )
)

TWO_HUNK_BASE = "".join(f"line{number}\n" for number in range(1, 41))

TWO_HUNK_CHANGES = "".join(
    f"line{number} CHANGED\n" if number in (5, 35) else f"line{number}\n"
    for number in range(1, 41)
)

FIXTURES = (
    "clean",
    "modified-two-files",
    "two-hunk-siblings",
    "staged-one-file",
    "staged-and-unstaged",
    "staged-failing-hook",
    "staged-slow-hook",
    "untracked",
    "unborn",
    "in-progress-rebase",
    "paused-linear-rebase-todo",
    "linear-rebase-history",
    "in-progress-cherry-pick",
    "log-history",
    "readme-shot",
)


def determinism_env(home: Path) -> dict[str, str]:
    """Return a git environment with fixed identity and isolated config."""
    env = {
        key: value
        for key, value in os.environ.items()
        if key
        not in (
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_PREFIX",
            "GIT_CONFIG_COUNT",
        )
    }
    (home / "config").mkdir(parents=True, exist_ok=True)
    env.update(
        {
            "HOME": str(home),
            "XDG_CONFIG_HOME": str(home / "config"),
            "GIT_CONFIG_NOSYSTEM": "1",
            "LC_ALL": "C",
            "LANG": "C",
            "TZ": "UTC",
            "GIT_AUTHOR_NAME": FIXED_NAME,
            "GIT_AUTHOR_EMAIL": FIXED_EMAIL,
            "GIT_COMMITTER_NAME": FIXED_NAME,
            "GIT_COMMITTER_EMAIL": FIXED_EMAIL,
            "GIT_AUTHOR_DATE": FIXED_DATE,
            "GIT_COMMITTER_DATE": FIXED_DATE,
            "GIT_EDITOR": "true",
            "GIT_SEQUENCE_EDITOR": "true",
            "GIT_MERGE_AUTOEDIT": "no",
            "GIT_TERMINAL_PROMPT": "0",
        }
    )
    return env


def git(
    repo: Path,
    env: dict[str, str],
    *args: str,
    check: bool = True,
) -> subprocess.CompletedProcess:
    """Run git in `repo`; raise with stderr when `check` is true."""
    result = subprocess.run(
        ["git", *args],
        cwd=repo,
        env=env,
        capture_output=True,
        text=True,
    )
    if check and result.returncode != 0:
        raise RuntimeError(
            f"git {' '.join(args)} failed in {repo}: {result.stderr.strip()}"
        )
    return result


def write(path: Path, content: str) -> None:
    """Write `content`, creating parent directories."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")


def commit(repo: Path, env: dict[str, str], message: str, files: dict[str, str]) -> str:
    """Commit `files` and return the new HEAD hash."""
    for name, content in files.items():
        write(repo / name, content)
    git(repo, env, "add", "-A")
    git(repo, env, "commit", "-q", "-m", message)
    return git(repo, env, "rev-parse", "HEAD").stdout.strip()


def _init(repo: Path, env: dict[str, str]) -> None:
    git(repo, env, "init", "-q", "-b", "main")


def _clean(repo: Path, env: dict[str, str]) -> None:
    commit(repo, env, "initial", {"f.txt": TEN_LINES})


def _modified_two_files(repo: Path, env: dict[str, str]) -> None:
    commit(repo, env, "initial", {"f.txt": TEN_LINES, "g.txt": TEN_LINES})
    write(repo / "f.txt", STANDARD_CHANGES)
    write(repo / "g.txt", SECOND_FILE_CHANGES)


def _two_hunk_siblings(repo: Path, env: dict[str, str]) -> None:
    """Two f.txt hunks plus an independently modified g.txt.

    Everything is written before the client starts, so a scenario that only
    folds and refreshes sees no out-of-band repository mutation (and therefore
    no watcher refresh) while it presses keys.
    """
    commit(repo, env, "two-hunk base", {"f.txt": TWO_HUNK_BASE, "g.txt": TEN_LINES})
    write(repo / "f.txt", TWO_HUNK_CHANGES)
    write(repo / "g.txt", SECOND_FILE_CHANGES)


def _staged_one_file(repo: Path, env: dict[str, str]) -> None:
    commit(repo, env, "initial", {"f.txt": TEN_LINES})
    write(repo / "f.txt", STANDARD_CHANGES)
    git(repo, env, "add", "f.txt")


def _staged_and_unstaged(repo: Path, env: dict[str, str]) -> None:
    commit(repo, env, "initial", {"f.txt": TEN_LINES, "g.txt": TEN_LINES})
    write(repo / "f.txt", STANDARD_CHANGES)
    git(repo, env, "add", "f.txt")
    write(repo / "g.txt", SECOND_FILE_CHANGES)


def _staged_failing_hook(repo: Path, env: dict[str, str]) -> None:
    """A staged change whose `pre-commit` hook always rejects the commit.

    Git runs the hook before it opens the editor, so the commit fails without
    an `editDocument` effect: the client must still get an error message.
    """
    commit(repo, env, "initial", {"f.txt": TEN_LINES})
    write(repo / "f.txt", STANDARD_CHANGES)
    git(repo, env, "add", "f.txt")
    hook = repo / ".git" / "hooks" / "pre-commit"
    write(hook, "#!/bin/sh\necho 'pre-commit hook failed: commit blocked' >&2\nexit 1\n")
    hook.chmod(0o755)


def _staged_slow_hook(repo: Path, env: dict[str, str]) -> None:
    """A staged change whose `pre-commit` hook is slow, then rejects the commit.

    The delay keeps the commit outstanding long enough for `ui-stays-responsive`
    to press keys while it runs. The failure means Git never opens an editor,
    so the commit ends by itself and the client becomes idle again.
    """
    commit(repo, env, "initial", {"f.txt": TEN_LINES})
    write(repo / "f.txt", STANDARD_CHANGES)
    git(repo, env, "add", "f.txt")
    hook = repo / ".git" / "hooks" / "pre-commit"
    write(
        hook,
        "#!/bin/sh\nsleep 1\necho 'slow pre-commit hook: commit blocked' >&2\nexit 1\n",
    )
    hook.chmod(0o755)


def _untracked(repo: Path, env: dict[str, str]) -> None:
    commit(repo, env, "initial", {"f.txt": TEN_LINES})
    write(repo / "new.txt", "brand new\n")


def _unborn(repo: Path, env: dict[str, str]) -> None:
    write(repo / "f.txt", TEN_LINES)
    git(repo, env, "add", "f.txt")


def _in_progress_rebase(repo: Path, env: dict[str, str]) -> None:
    commit(repo, env, "initial", {"f.txt": "one\ntwo\nthree\n"})
    git(repo, env, "checkout", "-q", "-b", "topic")
    commit(repo, env, "topic change", {"f.txt": "one\ntwo topic\nthree\n"})
    git(repo, env, "checkout", "-q", "main")
    commit(repo, env, "main change", {"f.txt": "one\ntwo main\nthree\n"})
    git(repo, env, "checkout", "-q", "topic")
    result = git(repo, env, "rebase", "main", check=False)
    if result.returncode == 0:
        raise RuntimeError("rebase fixture did not conflict")
    if not (repo / ".git" / "rebase-merge").is_dir():
        raise RuntimeError("rebase fixture left no rebase state")


def _paused_linear_rebase_todo(repo: Path, env: dict[str, str]) -> None:
    commit(repo, env, "initial", {"f.txt": "one\n"})
    git(repo, env, "checkout", "-q", "-b", "topic")
    for message in ("first todo entry", "second todo entry", "third todo entry", "fourth todo entry"):
        commit(repo, env, message, {"f.txt": f"{message}\n"})
    env = {**env, "GIT_SEQUENCE_EDITOR": "sed -i.bak '1s/^pick /edit /'"}
    result = git(repo, env, "rebase", "-i", "HEAD~4", check=False)
    if result.returncode != 0:
        raise RuntimeError(f"paused linear rebase fixture failed: {result.stderr.strip()}")
    todo = repo / ".git" / "rebase-merge" / "git-rebase-todo"
    contents = todo.read_text(encoding="utf-8") if todo.is_file() else "<missing>"
    if not todo.is_file() or len(contents.splitlines()) != 3 or not (repo / ".git" / "rebase-merge").is_dir():
        raise RuntimeError(f"paused linear rebase fixture did not retain pending todo: {contents!r}")


def _linear_rebase_history(repo: Path, env: dict[str, str]) -> None:
    commit(repo, env, "base", {"base": "base\n"})
    for message, name in (("one", "one"), ("two", "two"), ("three", "three")):
        commit(repo, env, message, {name: f"{message}\n"})


def _instant_rebase_history(repo: Path, env: dict[str, str]) -> None:
    _linear_rebase_history(repo, env)
    write(repo / "two", "two\nstaged sentinel\n")
    git(repo, env, "add", "two")


def _in_progress_cherry_pick(repo: Path, env: dict[str, str]) -> None:
    commit(repo, env, "initial", {"f.txt": "one\ntwo\nthree\n"})
    git(repo, env, "checkout", "-q", "-b", "side")
    picked = commit(repo, env, "side change", {"f.txt": "one\ntwo side\nthree\n"})
    git(repo, env, "checkout", "-q", "main")
    commit(repo, env, "main change", {"f.txt": "one\ntwo main\nthree\n"})
    result = git(repo, env, "cherry-pick", picked, check=False)
    if result.returncode == 0:
        raise RuntimeError("cherry-pick fixture did not conflict")
    if not (repo / ".git" / "CHERRY_PICK_HEAD").is_file():
        raise RuntimeError("cherry-pick fixture left no cherry-pick state")


def _log_history(repo: Path, env: dict[str, str]) -> None:
    """Create decorated history and distinct local, remote and tag-only tips."""
    commit(repo, env, "old searchable subject", {"f.txt": "old\n"})
    commit(repo, env, "middle graph subject", {"f.txt": "middle\n"})
    commit(repo, env, "latest decorated subject", {"f.txt": "latest\n"})
    git(repo, env, "tag", "v1", "HEAD~1")
    later = {**env, "GIT_AUTHOR_DATE": "2001-01-01T00:00:00+0000",
             "GIT_COMMITTER_DATE": "2001-01-01T00:00:00+0000"}
    git(repo, env, "checkout", "-q", "-b", "topic")
    commit(repo, later, "local-only subject", {"local.txt": "local\n"})
    git(repo, env, "checkout", "-q", "-b", "scratch", "main")
    remote = commit(repo, later, "remote-only subject", {"remote.txt": "remote\n"})
    git(repo, env, "update-ref", "refs/remotes/origin/topic", remote)
    git(repo, env, "checkout", "-q", "--detach", "main")
    commit(repo, later, "tag-only subject", {"tag.txt": "tag\n"})
    git(repo, env, "tag", "tag-only")
    git(repo, env, "checkout", "-q", "main")
    git(repo, env, "branch", "-D", "scratch")


def _readme_shot(repo: Path, env: dict[str, str]) -> None:
    """Story commits plus a three-hunk worktree for the README shots.

    The middle commit tunes the retry backoff, so the worktree hunk that
    revisits that line has an evident fixup target. Shared by the Neovim
    hero shot (Part 1/2) and the VSCode log scene (Part 2/2): no duplicate.
    """
    base = "".join(
        "retry_backoff_ms = 200\n" if number == 20 else f"line{number}\n"
        for number in range(1, 41)
    )
    commit(repo, env, "Route requests through the new handler table", {"f.txt": base})
    tuned = base.replace("retry_backoff_ms = 200", "retry_backoff_ms = 500")
    commit(repo, env, "Tune retry backoff for slow upstreams", {"f.txt": tuned})
    commit(
        repo,
        env,
        "Add metrics endpoint for handler table",
        {"metrics.txt": "handler_requests_total\n"},
    )
    worktree = "".join(
        "retry_backoff_ms = 750\n"
        if number == 20
        else f"line{number} CHANGED\n"
        if number in (5, 35)
        else f"line{number}\n"
        for number in range(1, 41)
    )
    write(repo / "f.txt", worktree)


_BUILDERS = {
    "clean": _clean,
    "modified-two-files": _modified_two_files,
    "two-hunk-siblings": _two_hunk_siblings,
    "staged-one-file": _staged_one_file,
    "staged-and-unstaged": _staged_and_unstaged,
    "staged-failing-hook": _staged_failing_hook,
    "staged-slow-hook": _staged_slow_hook,
    "untracked": _untracked,
    "unborn": _unborn,
    "in-progress-rebase": _in_progress_rebase,
    "paused-linear-rebase-todo": _paused_linear_rebase_todo,
    "linear-rebase-history": _linear_rebase_history,
    "instant-rebase-history": _instant_rebase_history,
    "in-progress-cherry-pick": _in_progress_cherry_pick,
    "log-history": _log_history,
    "readme-shot": _readme_shot,
}


def build(name: str, dest: Path, home: Path | None = None) -> Path:
    """Create fixture `name` in the empty directory `dest`.

    `home` is the throwaway HOME used for git; it defaults to a sibling of
    `dest`. Returns `dest`.
    """
    builder = _BUILDERS.get(name)
    if builder is None:
        known = ", ".join(FIXTURES)
        raise ValueError(f"unknown fixture `{name}`; expected one of {known}")
    dest = Path(dest)
    if dest.exists() and any(dest.iterdir()):
        raise ValueError(f"fixture destination is not empty: {dest}")
    dest.mkdir(parents=True, exist_ok=True)
    home = Path(home) if home is not None else dest.parent / "home"
    env = determinism_env(home)
    _init(dest, env)
    builder(dest, env)
    return dest
