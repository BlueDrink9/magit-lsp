"""Unit tests for the deterministic fixtures (U0.3)."""

from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

from ui_lib import fixtures  # noqa: E402


def status(repo: Path, env: dict[str, str]) -> str:
    return fixtures.git(repo, env, "status", "--porcelain=v2", "--branch").stdout


def head(repo: Path, env: dict[str, str]) -> str:
    result = fixtures.git(repo, env, "rev-parse", "--verify", "HEAD", check=False)
    return result.stdout.strip() if result.returncode == 0 else ""


def entries(text: str) -> list[str]:
    return [line for line in text.splitlines() if not line.startswith("#")]


class FixtureTest(unittest.TestCase):
    def build(self, name: str):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        repo = fixtures.build(name, root / "repo", root / "home")
        env = fixtures.determinism_env(root / "home")
        return repo, env

    def test_fixture_list(self) -> None:
        self.assertEqual(
            set(fixtures.FIXTURES),
            {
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
                "in-progress-cherry-pick",
                "log-history",
                "paused-linear-rebase-todo",
                "linear-rebase-history",
                "readme-shot",
            },
        )

    def test_unknown_fixture_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(ValueError):
                fixtures.build("nope", Path(tmp) / "repo", Path(tmp) / "home")

    def test_non_empty_destination_is_rejected(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "repo"
            dest.mkdir()
            (dest / "leftover").write_text("x", encoding="utf-8")
            with self.assertRaises(ValueError):
                fixtures.build("clean", dest, Path(tmp) / "home")

    def test_fixtures_are_deterministic_across_runs(self) -> None:
        for name in fixtures.FIXTURES:
            with self.subTest(fixture=name):
                first_repo, first_env = self.build(name)
                first = (
                    head(first_repo, first_env),
                    status(first_repo, first_env),
                )
                second_repo, second_env = self.build(name)
                second = (
                    head(second_repo, second_env),
                    status(second_repo, second_env),
                )
                self.assertEqual(first, second)

    def test_clean_has_no_changes(self) -> None:
        repo, env = self.build("clean")
        self.assertEqual(entries(status(repo, env)), [])

    def test_log_history_has_commits_and_decorations(self) -> None:
        repo, env = self.build("log-history")
        self.assertEqual(fixtures.git(repo, env, "rev-list", "--count", "HEAD").stdout.strip(), "3")
        self.assertEqual(fixtures.git(repo, env, "tag", "--list").stdout.splitlines(), ["tag-only", "v1"])
        self.assertEqual(entries(status(repo, env)), [])

    def test_modified_two_files(self) -> None:
        repo, env = self.build("modified-two-files")
        changes = entries(status(repo, env))
        self.assertEqual(len(changes), 2)
        self.assertTrue(all(" .M " in line for line in changes))
        self.assertTrue(any(line.endswith("f.txt") for line in changes))
        self.assertTrue(any(line.endswith("g.txt") for line in changes))

    def test_two_hunk_siblings(self) -> None:
        repo, env = self.build("two-hunk-siblings")
        changes = entries(status(repo, env))
        self.assertEqual(len(changes), 2)
        self.assertTrue(any(" .M " in line and line.endswith("f.txt") for line in changes))
        self.assertTrue(any(" .M " in line and line.endswith("g.txt") for line in changes))
        diff = fixtures.git(repo, env, "diff", "--", "f.txt").stdout
        headers = [line[: line.index("@@", 2) + 2] for line in diff.splitlines() if line.startswith("@@")]
        self.assertEqual(headers, ["@@ -2,7 +2,7 @@", "@@ -32,7 +32,7 @@"])
        self.assertIn("+line5 CHANGED", diff)
        self.assertIn("+line35 CHANGED", diff)
        self.assertIn("+line2 CHANGED", fixtures.git(repo, env, "diff", "--", "g.txt").stdout)

    def test_staged_one_file(self) -> None:
        repo, env = self.build("staged-one-file")
        changes = entries(status(repo, env))
        self.assertEqual(len(changes), 1)
        self.assertIn(" M. ", changes[0])
        self.assertTrue(changes[0].endswith("f.txt"))

    def test_staged_and_unstaged(self) -> None:
        repo, env = self.build("staged-and-unstaged")
        changes = entries(status(repo, env))
        self.assertEqual(len(changes), 2)
        self.assertTrue(any(" M. " in line and line.endswith("f.txt") for line in changes))
        self.assertTrue(any(" .M " in line and line.endswith("g.txt") for line in changes))

    def test_untracked(self) -> None:
        repo, env = self.build("untracked")
        changes = entries(status(repo, env))
        self.assertEqual(changes, ["? new.txt"])

    def test_unborn(self) -> None:
        repo, env = self.build("unborn")
        self.assertEqual(head(repo, env), "")
        changes = entries(status(repo, env))
        self.assertEqual(len(changes), 1)
        self.assertTrue(changes[0].startswith("1 A. "))
        self.assertTrue(changes[0].endswith("f.txt"))

    def test_in_progress_rebase(self) -> None:
        repo, env = self.build("in-progress-rebase")
        self.assertTrue((repo / ".git" / "rebase-merge").is_dir())
        self.assertIn("u UU ", status(repo, env))

    def test_in_progress_cherry_pick(self) -> None:
        repo, env = self.build("in-progress-cherry-pick")
        self.assertTrue((repo / ".git" / "CHERRY_PICK_HEAD").is_file())
        self.assertIn("u UU ", status(repo, env))


class FirstStatusGateTest(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        self.repo = fixtures.build("clean", root / "repo", root / "home")
        self.env = fixtures.determinism_env(root / "home")
        self.root = root

    def gate(self, name: str = "gate") -> fixtures.FirstStatusGate:
        gate = fixtures.FirstStatusGate(self.root / name)
        self.env["PATH"] = gate.install(self.env["PATH"])
        return gate

    def run_status(self, gate: fixtures.FirstStatusGate) -> subprocess.CompletedProcess:
        return subprocess.run(
            [str(gate.wrapper_dir / "git"), "status", "--porcelain"],
            cwd=self.repo,
            env=self.env,
            capture_output=True,
            text=True,
            timeout=10,
        )

    def test_gate_holds_the_first_status_once_and_later_git_passes(self) -> None:
        gate = self.gate()
        process = subprocess.Popen(
            [str(gate.wrapper_dir / "git"), "status", "--porcelain"],
            cwd=self.repo,
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        self.addCleanup(process.kill)
        gate.wait_entered(timeout_ms=5000)
        self.assertTrue(gate.held)
        self.assertIsNone(process.poll())
        self.assertTrue(gate.release())
        self.assertFalse(gate.release())
        stdout, stderr = process.communicate(timeout=10)
        self.assertEqual(process.returncode, 0, stderr)
        self.assertTrue(gate.passed_path.exists())
        later = self.run_status(gate)
        self.assertEqual(later.returncode, 0, later.stderr)
        self.assertEqual(later.stdout, stdout)

    def test_cleanup_releases_a_held_status_subprocess(self) -> None:
        gate = self.gate("cleanup-gate")
        process = subprocess.Popen(
            [str(gate.wrapper_dir / "git"), "status", "--porcelain"],
            cwd=self.repo,
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        self.addCleanup(process.kill)
        gate.wait_entered(timeout_ms=5000)
        self.assertIsNone(process.poll())
        gate.cleanup()
        _, stderr = process.communicate(timeout=10)
        self.assertEqual(process.returncode, 0, stderr)
        self.assertTrue(gate.passed_path.exists())


if __name__ == "__main__":
    unittest.main()
