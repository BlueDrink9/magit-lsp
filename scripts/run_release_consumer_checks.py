#!/usr/bin/env python3
"""Run one release consumer step as named, individually reported phases.

Each subcommand replaces one inline workflow shell block with the same
contract: ``native-check`` probes an immutable candidate's ABI and functional
behaviour, ``functional`` runs the artifact-backed Rust and Neovim suites
against the exact uploaded executable, and ``vscode-acceptance`` installs the
exact uploaded VSIX against that executable. Every phase is a function and
reports its name plus the failing exit code; the evidence JSON keeps the key
sets and byte layout the evidence downloaders read.
"""
from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

from scripts import check_native_artifact as native

NATIVE_PLACEHOLDER = '{"ok":false,"error":"native check did not run"}\n'
FUNCTIONAL_PLACEHOLDER = '{"ok":false,"phase":"rust-functional"}\n'
VSCODE_PLACEHOLDER = '{"ok":false,"phase":"not-run"}\n'
FUNCTIONAL_EVIDENCE = (
    '{"ok":true,"target":"%s","executable_sha256":"%s","before_sha256":"%s",'
    '"after_sha256":"%s","rust_suites":["server_async","editor_bridge",'
    '"rebase_interactive"],"neovim_scenarios":["status-basics.scn",'
    '"commit-message-editor.scn"],"cleanup":"make targets completed"}\n')
VSCODE_EVIDENCE = (
    '{"ok":true,"target":"%s","native_before":"%s","native_after":"%s","vsix_before":"%s",'
    '"vsix_after":"%s","cleanup":"target completed"}\n')
RUST_FILTER = 'FILTER=--test server_async --test editor_bridge --test rebase_interactive'
SKIP_PATTERN = re.compile(r'([0-9]+ ignored|skipped)')


class PhaseError(Exception):
    """One named phase failed; the message is the workflow error annotation."""

    def __init__(self, label, phase, code, detail=None):
        self.phase = phase
        self.code = code
        self.annotation = detail or f'{label} phase {phase} failed with exit code {code}'
        super().__init__(self.annotation)


class Phases:
    """Run named phases and turn the first failure into a workflow annotation."""

    def __init__(self, label):
        self.label = label

    def run(self, phase, action):
        """Run one phase, naming it with its exit code if it fails."""
        try:
            return action()
        except PhaseError:
            raise
        except subprocess.CalledProcessError as error:
            raise PhaseError(self.label, phase, error.returncode) from error
        except (KeyError, OSError, ValueError, native.InspectionError) as error:
            raise PhaseError(self.label, phase, 1) from error


def read_json(path):
    """Load one handoff or manifest JSON document."""
    return json.loads(Path(path).read_text(encoding='utf-8'))


def extract_candidate(archive, destination):
    """Extract one immutable candidate archive and return its executable."""
    archive = Path(archive)
    return native.safe_extract(archive, destination, archive.name.removesuffix('.tar.gz'))


def make_binary():
    """Return the make executable the artifact targets must run."""
    path = shutil.which('make')
    if path is None:
        raise OSError('make is not on PATH')
    return path


def run_logged(argv, log):
    """Run one command with its combined output kept in the named log file."""
    Path(log).parent.mkdir(parents=True, exist_ok=True)
    with Path(log).open('wb') as stream:
        subprocess.run(argv, check=True, stdout=stream, stderr=subprocess.STDOUT)


def candidate_version():
    """Return the validated release version shared with the VSIX candidate."""
    from scripts.check_release_automation import release_versions
    return release_versions()


def run_native_check(args):
    """Probe one immutable candidate's ABI and functional contract."""
    phases = Phases('native-check')
    evidence = Path(args.evidence)
    evidence.write_text(NATIVE_PLACEHOLDER, encoding='utf-8')
    state = {}

    def prepare():
        state['archive'] = Path(read_json(args.handoff)['archive'])

    def inspection():
        result = native.inspect(state['archive'], functional=True)
        evidence.write_text(json.dumps(result, sort_keys=True) + '\n', encoding='utf-8')
        state['ok'] = result['ok']

    phases.run('prepare', prepare)
    phases.run('inspect', inspection)
    return 0 if state['ok'] else 1


def run_functional(args):
    """Run the artifact-backed Rust and Neovim suites on one candidate."""
    phases = Phases('functional')
    state = {}
    evidence = Path(args.evidence)
    rust_log = Path(args.rust_log)
    neovim_log = Path(args.neovim_log)

    def prepare():
        handoff = read_json(args.handoff)
        state['target'] = handoff['target']
        state['binary'] = extract_candidate(handoff['archive'], args.binary_dir)
        state['expected'] = read_json(handoff['manifest'])['executable_sha256']

    def sha_precheck():
        state['before'] = native.digest(state['binary'])
        if state['before'] != state['expected']:
            raise PhaseError('functional', 'sha-precheck', 1)
        evidence.write_text(FUNCTIONAL_PLACEHOLDER, encoding='utf-8')

    def rust_suites():
        run_logged(['nix', 'develop', '--no-update-lock-file', '.#release-native',
                    '-c', make_binary(), 'test-rust-artifact',
                    f'MAGIT_LSP_BIN={state["binary"]}', RUST_FILTER], rust_log)

    def neovim_scenarios():
        run_logged(['nix', 'develop', '--no-update-lock-file', '.#release-acceptance',
                    '-c', make_binary(), 'native-neovim-artifact-check',
                    f'MAGIT_LSP_BIN={state["binary"]}'], neovim_log)

    def sha_recheck():
        state['after'] = native.digest(state['binary'])
        if state['after'] != state['expected']:
            raise PhaseError('functional', 'sha-recheck', 1)

    def skip_grep():
        for log in (rust_log, neovim_log):
            for line in log.read_text(encoding='utf-8', errors='replace').splitlines():
                if SKIP_PATTERN.search(line):
                    print(line)
                    raise PhaseError(
                        'functional', 'skip-grep', 1,
                        'functional phase skip-grep found ignored or skipped suites')

    def write_evidence():
        evidence.write_text(FUNCTIONAL_EVIDENCE % (
            state['target'], state['expected'], state['before'], state['after']),
            encoding='utf-8')

    for phase, action in (('prepare', prepare), ('sha-precheck', sha_precheck),
                          ('rust-suites', rust_suites),
                          ('neovim-scenarios', neovim_scenarios),
                          ('sha-recheck', sha_recheck), ('skip-grep', skip_grep),
                          ('evidence', write_evidence)):
        phases.run(phase, action)
    return 0


def run_vscode_acceptance(args):
    """Run installed-VSIX acceptance against the exact uploaded candidate."""
    phases = Phases('vscode-acceptance')
    state = {}
    evidence = Path(args.evidence)

    def prepare():
        handoff = read_json(args.handoff)
        state['target'] = handoff['target']
        state['archive'] = Path(handoff['archive'])
        state['manifest'] = Path(handoff['manifest'])
        state['binary'] = extract_candidate(state['archive'], args.binary_dir)
        state['vsix'] = Path(args.vsix_dir) / f'magit-lsp-{candidate_version()}.vsix'
        evidence.write_text(VSCODE_PLACEHOLDER, encoding='utf-8')

    def sha_precheck():
        state['native_before'] = native.digest(state['binary'])
        state['vsix_before'] = native.digest(state['vsix'])

    def acceptance():
        argv = ['xvfb-run', '-a'] if os.environ.get('RUNNER_OS') == 'Linux' else []
        argv += [make_binary(), 'native-vscode-artifact-check',
                 f'MAGIT_LSP_SERVER_PATH={state["binary"].resolve()}',
                 f'RELEASE_ARTIFACT={state["archive"].resolve()}',
                 f'RELEASE_MANIFEST={state["manifest"].resolve()}',
                 f'RELEASE_VSIX={state["vsix"].resolve()}']
        subprocess.run(argv, check=True)

    def sha_recheck():
        state['native_after'] = native.digest(state['binary'])
        state['vsix_after'] = native.digest(state['vsix'])
        if (state['native_before'] != state['native_after']
                or state['vsix_before'] != state['vsix_after']):
            raise PhaseError('vscode-acceptance', 'sha-recheck', 1)

    def write_evidence():
        evidence.write_text(VSCODE_EVIDENCE % (
            state['target'], state['native_before'], state['native_after'],
            state['vsix_before'], state['vsix_after']), encoding='utf-8')

    for phase, action in (('prepare', prepare), ('sha-precheck', sha_precheck),
                          ('acceptance', acceptance), ('sha-recheck', sha_recheck),
                          ('evidence', write_evidence)):
        phases.run(phase, action)
    return 0


def build_parser():
    """Build the subcommand parser for the three consumer steps."""
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)

    check = commands.add_parser('native-check', help='run the candidate ABI and functional probe')
    check.add_argument('--handoff', required=True)
    check.add_argument('--evidence', required=True)
    check.set_defaults(handler=run_native_check)

    functional = commands.add_parser('functional', help='run the artifact-backed functional suites')
    for name in ('handoff', 'evidence', 'rust-log', 'neovim-log', 'binary-dir'):
        functional.add_argument('--' + name, required=True)
    functional.set_defaults(handler=run_functional)

    vscode = commands.add_parser('vscode-acceptance', help='run installed-VSIX acceptance')
    for name in ('handoff', 'evidence', 'vsix-dir', 'binary-dir'):
        vscode.add_argument('--' + name, required=True)
    vscode.set_defaults(handler=run_vscode_acceptance)
    return parser


def main(argv=None):
    args = build_parser().parse_args(argv)
    try:
        return args.handler(args)
    except PhaseError as error:
        print(f'::error::{error.annotation}')
        return error.code or 1


if __name__ == '__main__':
    raise SystemExit(main())
