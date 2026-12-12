"""Phase tests for the release consumer step runner and its workflow calls."""
from contextlib import redirect_stdout
import hashlib
import io
import json
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from unittest import mock

from scripts import run_release_consumer_checks as consumer

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = ROOT / '.github' / 'workflows' / 'release.yml'
TARGET = 'x86_64-unknown-linux-gnu'
VERSION = '1.2.3'
STEM = f'magit-lsp-v{VERSION}-{TARGET}'
BINARY = b'native-binary-bytes'
DIGEST = hashlib.sha256(BINARY).hexdigest()


def functional_evidence(target, executable, before, after):
    """Return the exact functional evidence bytes the downloaders consume."""
    return ('{"ok":true,"target":"%s","executable_sha256":"%s","before_sha256":"%s",'
            '"after_sha256":"%s","rust_suites":["server_async","editor_bridge",'
            '"rebase_interactive"],"neovim_scenarios":["status-basics.scn",'
            '"commit-message-editor.scn"],"cleanup":"make targets completed"}\n'
            % (target, executable, before, after)).encode()


def vscode_evidence(native_before, native_after, vsix_before, vsix_after):
    """Return the exact installed-VSIX evidence bytes the downloaders consume."""
    return ('{"ok":true,"target":"%s","native_before":"%s","native_after":"%s","vsix_before":"%s",'
            '"vsix_after":"%s","cleanup":"target completed"}\n'
            % (TARGET, native_before, native_after, vsix_before, vsix_after)).encode()


def step_blocks(text):
    """Split workflow text into job step blocks (six-space list items)."""
    blocks = []
    current = None
    for line in text.splitlines():
        if line.startswith('      - '):
            if current is not None:
                blocks.append('\n'.join(current))
            current = [line]
        elif current is not None:
            current.append(line)
    if current is not None:
        blocks.append('\n'.join(current))
    return blocks


class ConsumerCheckTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.archive = self.root / f'{STEM}.tar.gz'
        with tarfile.open(self.archive, 'w:gz') as tar:
            for name, content in [('magit-lsp', BINARY), ('LICENSE', b'a'),
                                  ('LICENSE-APACHE', b'b'), ('INSTALL.md', b'n')]:
                info = tarfile.TarInfo(STEM + '/' + name)
                info.size = len(content)
                info.mode = 0o755 if name == 'magit-lsp' else 0o644
                tar.addfile(info, io.BytesIO(content))
        self.manifest = self.root / 'release-manifest.json'
        self.manifest.write_text(json.dumps(
            {'version': VERSION, 'target': TARGET, 'executable_sha256': DIGEST}))
        self.handoff = self.root / 'native-candidate.json'
        self.handoff.write_text(json.dumps(
            {'target': TARGET, 'archive': str(self.archive),
             'manifest': str(self.manifest), 'executable_sha256': DIGEST}))
        self.evidence = self.root / 'evidence.json'
        self.rust_log = self.root / 'rust.log'
        self.neovim_log = self.root / 'neovim.log'
        self.binary_dir = self.root / 'bin'
        self.binary = self.binary_dir / STEM / 'magit-lsp'

    def reset_binary_dir(self):
        self.binary_dir = self.root / f'bin-{len(list(self.root.glob("bin-*")))}'
        self.binary = self.binary_dir / STEM / 'magit-lsp'

    def run_functional(self, run):
        self.reset_binary_dir()
        argv = ['functional', '--handoff', str(self.handoff),
                '--evidence', str(self.evidence), '--rust-log', str(self.rust_log),
                '--neovim-log', str(self.neovim_log), '--binary-dir', str(self.binary_dir)]
        with mock.patch.object(consumer.subprocess, 'run', side_effect=run), \
                mock.patch.object(consumer.shutil, 'which', return_value='/usr/bin/make'), \
                redirect_stdout(io.StringIO()) as output:
            status = consumer.main(argv)
        return status, output.getvalue()

    def test_functional_runs_both_artifact_targets_and_writes_evidence(self):
        calls = []

        def run(argv, check=True, stdout=None, stderr=None):
            calls.append(argv)
            stdout.write(b'ran\n')

        status, _ = self.run_functional(run)
        self.assertEqual(status, 0)
        self.assertEqual(self.binary.read_bytes(), BINARY)
        self.assertEqual(calls, [
            ['nix', 'develop', '--no-update-lock-file', '.#release-native', '-c',
             '/usr/bin/make', 'test-rust-artifact', f'MAGIT_LSP_BIN={self.binary}',
             consumer.RUST_FILTER],
            ['nix', 'develop', '--no-update-lock-file', '.#release-acceptance', '-c',
             '/usr/bin/make', 'native-neovim-artifact-check',
             f'MAGIT_LSP_BIN={self.binary}'],
        ])
        self.assertEqual(self.evidence.read_bytes(),
                         functional_evidence(TARGET, DIGEST, DIGEST, DIGEST))
        self.assertEqual(self.rust_log.read_bytes(), b'ran\n')
        self.assertEqual(self.neovim_log.read_bytes(), b'ran\n')

    def test_functional_reads_target_from_handoff_and_hash_from_manifest(self):
        handoff = json.loads(self.handoff.read_text())
        handoff['target'] = 'aarch64-apple-darwin'
        self.handoff.write_text(json.dumps(handoff))

        status, _ = self.run_functional(lambda argv, **kwargs: None)
        self.assertEqual(status, 0)
        self.assertEqual(
            self.evidence.read_bytes(),
            functional_evidence('aarch64-apple-darwin', DIGEST, DIGEST, DIGEST))

    def test_functional_precheck_rejects_a_candidate_before_running_targets(self):
        self.manifest.write_text(json.dumps(
            {'version': VERSION, 'target': TARGET, 'executable_sha256': 'f' * 64}))
        calls = []
        status, output = self.run_functional(
            lambda argv, **kwargs: calls.append(argv))
        self.assertEqual(status, 1)
        self.assertEqual(calls, [])
        self.assertIn(
            '::error::functional phase sha-precheck failed with exit code 1', output)
        self.assertFalse(self.evidence.exists())

    def test_functional_reports_the_failing_suite_phase_by_name(self):
        def fail_rust(argv, **kwargs):
            raise subprocess.CalledProcessError(2, argv)

        status, output = self.run_functional(fail_rust)
        self.assertEqual(status, 2)
        self.assertIn(
            '::error::functional phase rust-suites failed with exit code 2', output)

        def fail_neovim(argv, **kwargs):
            if 'native-neovim-artifact-check' in argv:
                raise subprocess.CalledProcessError(3, argv)

        status, output = self.run_functional(fail_neovim)
        self.assertEqual(status, 3)
        self.assertIn(
            '::error::functional phase neovim-scenarios failed with exit code 3', output)

    def test_functional_recheck_rejects_a_mutated_executable(self):
        def mutate(argv, **kwargs):
            if 'test-rust-artifact' in argv:
                self.binary.write_bytes(b'mutated')

        status, output = self.run_functional(mutate)
        self.assertEqual(status, 1)
        self.assertIn(
            '::error::functional phase sha-recheck failed with exit code 1', output)

    def test_functional_fails_on_ignored_or_skipped_suites(self):
        def skipped(argv, **kwargs):
            flag = '2 ignored' if 'test-rust-artifact' in argv else 'no skips'
            Path(self.rust_log if 'test-rust-artifact' in argv
                 else self.neovim_log).write_text(flag + '\n')

        status, output = self.run_functional(skipped)
        self.assertEqual(status, 1)
        self.assertIn('2 ignored', output)
        self.assertIn(
            '::error::functional phase skip-grep found ignored or skipped suites', output)

    def test_native_check_writes_the_inspection_evidence(self):
        result = {'ok': True, 'target': TARGET, 'executable_sha256': DIGEST}
        with mock.patch.object(consumer.native, 'inspect', return_value=result):
            status = consumer.main(['native-check', '--handoff', str(self.handoff),
                                    '--evidence', str(self.evidence)])
        self.assertEqual(status, 0)
        self.assertEqual(self.evidence.read_bytes(),
                         (json.dumps(result, sort_keys=True) + '\n').encode())

        broken = dict(result, ok=False, error='bad archive')
        with mock.patch.object(consumer.native, 'inspect', return_value=broken):
            status = consumer.main(['native-check', '--handoff', str(self.handoff),
                                    '--evidence', str(self.evidence)])
        self.assertEqual(status, 1)
        self.assertEqual(self.evidence.read_bytes(),
                         (json.dumps(broken, sort_keys=True) + '\n').encode())

    def test_native_check_names_a_failed_phase_and_keeps_placeholder_evidence(self):
        with mock.patch.object(consumer.native, 'inspect',
                               side_effect=consumer.native.InspectionError('boom')), \
                redirect_stdout(io.StringIO()) as output:
            status = consumer.main(['native-check', '--handoff', str(self.handoff),
                                    '--evidence', str(self.evidence)])
        self.assertEqual(status, 1)
        self.assertIn(
            '::error::native-check phase inspect failed with exit code 1', output.getvalue())
        self.assertEqual(self.evidence.read_text(), consumer.NATIVE_PLACEHOLDER)

    def run_vscode(self, run, runner_os='Linux'):
        self.reset_binary_dir()
        vsix_dir = self.root / 'vsix'
        vsix_dir.mkdir(exist_ok=True)
        vsix = vsix_dir / f'magit-lsp-{VERSION}.vsix'
        vsix.write_bytes(b'vsix-bytes')
        argv = ['vscode-acceptance', '--handoff', str(self.handoff),
                '--vsix-dir', str(vsix_dir), '--binary-dir', str(self.binary_dir),
                '--evidence', str(self.evidence)]
        with mock.patch.object(consumer.subprocess, 'run', side_effect=run), \
                mock.patch.object(consumer.shutil, 'which', return_value='/usr/bin/make'), \
                mock.patch.object(consumer, 'candidate_version', return_value=VERSION), \
                mock.patch.dict(consumer.os.environ, {'RUNNER_OS': runner_os}), \
                redirect_stdout(io.StringIO()) as output:
            status = consumer.main(argv)
        return status, output.getvalue()

    def test_vscode_acceptance_runs_the_target_against_the_uploaded_bytes(self):
        calls = []
        status, _ = self.run_vscode(lambda argv, **kwargs: calls.append(argv))
        self.assertEqual(status, 0)
        self.assertEqual(calls, [[
            'xvfb-run', '-a', '/usr/bin/make', 'native-vscode-artifact-check',
            f'MAGIT_LSP_SERVER_PATH={self.binary.resolve()}',
            f'RELEASE_ARTIFACT={self.archive.resolve()}',
            f'RELEASE_MANIFEST={self.manifest.resolve()}',
            f'RELEASE_VSIX={(self.root / "vsix" / f"magit-lsp-{VERSION}.vsix").resolve()}',
        ]])
        vsix_digest = hashlib.sha256(b'vsix-bytes').hexdigest()
        self.assertEqual(self.evidence.read_bytes(),
                         vscode_evidence(DIGEST, DIGEST, vsix_digest, vsix_digest))

    def test_vscode_acceptance_skips_xvfb_off_linux_and_rejects_mutation(self):
        calls = []
        status, _ = self.run_vscode(
            lambda argv, **kwargs: calls.append(argv), runner_os='macOS')
        self.assertEqual(status, 0)
        self.assertEqual(calls[0][0], '/usr/bin/make')

        def mutate(argv, **kwargs):
            (self.root / 'vsix' / f'magit-lsp-{VERSION}.vsix').write_bytes(b'changed')

        status, output = self.run_vscode(mutate)
        self.assertEqual(status, 1)
        self.assertIn(
            '::error::vscode-acceptance phase sha-recheck failed with exit code 1', output)

    def test_consumer_steps_are_short_module_calls_without_inline_pipelines(self):
        blocks = [block for block in step_blocks(WORKFLOW.read_text())
                  if 'run_release_consumer_checks' in block]
        self.assertEqual(len(blocks), 3)
        for command in ('native-check', 'functional', 'vscode-acceptance'):
            self.assertTrue(any(
                f'python3 -m scripts.run_release_consumer_checks {command}' in block
                for block in blocks), command)
        for block in blocks:
            script = [line for line in block.splitlines()
                      if line.strip() and not line.strip().startswith('#')]
            self.assertLessEqual(len(script), 10, block)
            for forbidden in ('python3 -c', 'shasum', 'awk', 'find ', 'tar -x',
                              'print -quit', 'printf', '$(command -v'):
                self.assertNotIn(forbidden, block)


if __name__ == '__main__':
    unittest.main()
