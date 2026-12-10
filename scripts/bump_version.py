#!/usr/bin/env python3
"""Bump the repository version in every place that currently declares it.

The workspace version in the root ``Cargo.toml`` is the single source; crate
members inherit it with ``version.workspace = true``. The root package keeps a
literal version only because the protected ``flake.nix`` reads it. A stable
``X.Y.Z`` target is validated with the release checker's pattern, every file is
read and checked before the first write, tracked worktree or index changes and
an existing ``refs/tags/vX.Y.Z`` are refused, and ``Cargo.lock`` is refreshed
with an offline Cargo invocation. The version-bearing example frames and the
derived schema references are regenerated with the existing Make generators; a
generator failure leaves no new commit or tag. The changed version files are
committed as ``Bump version to X.Y.Z``, changed generated references are
committed separately, and the annotated ``vX.Y.Z`` tag is created on the final
commit; nothing is pushed. Run by ``make bump-version X.Y.Z``.
"""

import re
import subprocess
import sys
from pathlib import Path
from typing import NoReturn

ROOT = Path(__file__).resolve().parent.parent
CARGO_MANIFEST = Path('Cargo.toml')
MEMBER_MANIFESTS = (
    Path('crates/patch/Cargo.toml'),
    Path('crates/quirks/Cargo.toml'),
    Path('crates/test-support/Cargo.toml'),
    Path('crates/wire/Cargo.toml'),
)
VSCODE_MANIFEST = Path('clients/vscode/package.json')
LUA_VERSION = Path('clients/neovim/lua/magit-lsp/version.lua')
MASON_PACKAGE = Path('clients/mason/package.yaml')
CARGO_LOCK = Path('Cargo.lock')
GENERATED_REFERENCE_MESSAGE = 'docs: regenerate version-bearing examples and schema'
GENERATE_TARGETS = ('update-examples', 'update-schema')
MANAGED_PATHS = frozenset(
    str(path)
    for path in (
        CARGO_MANIFEST,
        *MEMBER_MANIFESTS,
        VSCODE_MANIFEST,
        LUA_VERSION,
        MASON_PACKAGE,
        CARGO_LOCK,
    )
)
VERSION_PATTERN = r'(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)'
STABLE_VERSION = re.compile(VERSION_PATTERN)
PACKAGE_JSON_VERSION = re.compile(
    r'(?m)^(?P<prefix>  "version": ")(?P<version>[^"]+)(?P<suffix>",?)$'
)
LUA_VERSION_DECLARATION = re.compile(
    r'(?m)^(?P<prefix>local M = \{ version = ")(?P<version>[^"]+)(?P<suffix>" \})$'
)
MASON_PURL_VERSION = re.compile(
    r'(?m)^(?P<prefix>  id: pkg:github/BlueDrink9/magit-lsp@v)'
    rf'(?P<version>{VERSION_PATTERN})(?P<suffix>)$'
)
MASON_FILE_VERSION = re.compile(
    r'(?m)^(?P<prefix>      file: magit-lsp-v)'
    rf'(?P<version>{VERSION_PATTERN})'
    r'(?P<suffix>-x86_64-unknown-linux-gnu\.tar\.gz)$'
)
MASON_BIN_VERSION = re.compile(
    r'(?m)^(?P<prefix>      bin: magit-lsp-v)'
    rf'(?P<version>{VERSION_PATTERN})'
    r'(?P<suffix>-x86_64-unknown-linux-gnu/magit-lsp)$'
)


class BumpError(Exception):
    """One failed precondition, reported without a traceback."""


def fail(reason) -> NoReturn:
    raise BumpError(reason)


def read(path):
    try:
        return (ROOT / path).read_text(encoding='utf-8')
    except OSError as error:
        fail(f'cannot read {path}: {error}')


def write(path, text):
    try:
        (ROOT / path).write_text(text, encoding='utf-8')
    except OSError as error:
        fail(f'cannot write {path}: {error}')


def replace_once(text, pattern, replace, path, label):
    """Replace exactly one match, returning the new text and its old version."""
    matches = list(pattern.finditer(text))
    if len(matches) != 1:
        fail(f'{path}: expected exactly one {label}, found {len(matches)}')
    match = matches[0]
    old = match.group('version')
    replacement = f'{match.group("prefix")}{replace}{match.group("suffix")}'
    return text[:match.start()] + replacement + text[match.end():], old


def cargo_versions(text, path):
    """Return ``[workspace.package]`` and ``[package]`` versions from a manifest."""
    found = {}
    section = None
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith('[') and stripped.endswith(']'):
            section = stripped[1:-1].strip()
            continue
        if section in ('workspace.package', 'package'):
            match = re.fullmatch(r'version = "([^"]+)"', stripped)
            if match:
                if section in found:
                    fail(f'{path}: duplicate [{section}] version')
                found[section] = match.group(1)
    for section in ('workspace.package', 'package'):
        if section not in found:
            fail(f'{path}: missing [{section}] version')
    return found


def bump_cargo_manifest(text, path, target):
    """Return the root manifest with both literal versions replaced."""
    versions = cargo_versions(text, path)
    lines = text.splitlines(keepends=True)
    section = None
    seen = set()
    out = []
    for line in lines:
        stripped = line.strip()
        if stripped.startswith('[') and stripped.endswith(']'):
            section = stripped[1:-1].strip()
            out.append(line)
            continue
        if section in ('workspace.package', 'package') and re.fullmatch(
            r'version = "[^"]+"', stripped
        ):
            ending = '\n' if line.endswith('\n') else ''
            out.append(f'version = "{target}"{ending}')
            seen.add(section)
        else:
            out.append(line)
    if seen != {'workspace.package', 'package'}:
        fail(f'{path}: could not replace both versions')
    return ''.join(out), versions


def require_inheritance(text, path):
    """Require a member manifest to inherit the workspace version."""
    section = None
    inherited = False
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith('[') and stripped.endswith(']'):
            section = stripped[1:-1].strip()
            continue
        if section != 'package':
            continue
        if re.fullmatch(r'version\.workspace = true', stripped):
            inherited = True
        elif re.fullmatch(r'version = "[^"]+"', stripped):
            fail(f'{path}: [package] must use `version.workspace = true`')
    if not inherited:
        fail(f'{path}: [package] must use `version.workspace = true`')


def git_dirty_paths():
    result = subprocess.run(
        ['git', 'status', '--porcelain', '--untracked-files=no'],
        cwd=ROOT,
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        detail = (result.stderr or result.stdout).strip().splitlines()
        fail('git status failed: ' + (' | '.join(detail[-4:]) or 'no output'))
    paths = set()
    for line in result.stdout.splitlines():
        if len(line) < 4:
            continue
        path = line[3:]
        if ' -> ' in path:
            path = path.split(' -> ', 1)[1]
        paths.add(path.strip('"'))
    return paths


def refresh_lock():
    """Rewrite ``Cargo.lock`` for the new manifest versions, offline only."""
    result = subprocess.run(
        ['cargo', 'update', '--offline', '--workspace'],
        cwd=ROOT,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
    )
    if result.returncode != 0:
        detail = result.stderr.strip().splitlines()
        fail(
            'cargo update --offline --workspace failed: '
            + (' | '.join(detail[-6:]) or 'no output')
        )


def tag_exists(target):
    """Return whether ``refs/tags/vX.Y.Z`` already exists, failing on Git errors."""
    tag = f'v{target}'
    result = subprocess.run(
        ['git', 'show-ref', '--verify', '--quiet', f'refs/tags/{tag}'],
        cwd=ROOT,
    )
    if result.returncode not in (0, 1):
        fail(f'git show-ref failed for refs/tags/{tag}')
    return result.returncode == 0


def git_detail(result):
    """Return the last few diagnostic lines of a failed Git invocation."""
    detail = (result.stderr or result.stdout).strip().splitlines()
    return ' | '.join(detail[-4:]) or 'no output'


def head_commit():
    """Return the current ``HEAD`` hash, failing on Git errors."""
    commit = subprocess.run(
        ['git', 'rev-parse', 'HEAD'],
        cwd=ROOT,
        capture_output=True,
        text=True,
    )
    if commit.returncode != 0:
        fail('git rev-parse HEAD failed: ' + git_detail(commit))
    return commit.stdout.strip()


def commit_paths(message, paths):
    """Commit exactly ``paths``; return the new commit hash."""
    result = subprocess.run(
        ['git', 'commit', '--message', message, '--', *sorted(paths)],
        cwd=ROOT,
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        fail(f'git commit {message!r} failed: ' + git_detail(result))
    return head_commit()


def regenerate_references():
    """Regenerate version-bearing examples then schema, failing closed."""
    try:
        result = subprocess.run(
            ['make', *GENERATE_TARGETS],
            cwd=ROOT,
            capture_output=True,
            text=True,
        )
    except OSError as error:
        fail(f'cannot run reference generators: {error}')
    if result.returncode != 0:
        detail = (result.stderr or result.stdout).strip().splitlines()
        fail(
            'reference regeneration failed: '
            + (' | '.join(detail[-10:]) or 'no output')
            + ' (version files are written but nothing was committed or tagged)'
        )


def commit_and_tag(target):
    """Commit version files and regenerated references, then tag final HEAD."""
    version_paths = sorted(MANAGED_PATHS)
    try:
        version_commit = commit_paths(f'Bump version to {target}', version_paths)
    except BumpError as error:
        fail(f'{error} (version files are written but nothing was committed)')
    generated = sorted(git_dirty_paths() - MANAGED_PATHS)
    if generated:
        try:
            commit_paths(GENERATED_REFERENCE_MESSAGE, generated)
        except BumpError as error:
            fail(
                f'{error} (version commit {version_commit} was created but the '
                'generated references were not committed)'
            )
    commit_sha = head_commit()
    tag = f'v{target}'
    result = subprocess.run(
        ['git', 'tag', '--annotate', tag, '--message', f'Release {tag}'],
        cwd=ROOT,
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        fail(
            'git tag failed: ' + git_detail(result)
            + f' (commit {commit_sha} was created but {tag} was not)'
        )
    return commit_sha, tag


def bump(args):
    if len(args) != 1:
        fail(
            'expected exactly one stable X.Y.Z version argument '
            '(make bump-version X.Y.Z)'
        )
    target = args[0]
    if not STABLE_VERSION.fullmatch(target):
        fail(f'version {target!r} is not a stable X.Y.Z version')

    cargo_text = read(CARGO_MANIFEST)
    member_texts = {path: read(path) for path in MEMBER_MANIFESTS}
    vscode_text = read(VSCODE_MANIFEST)
    lua_text = read(LUA_VERSION)
    mason_text = read(MASON_PACKAGE)

    new_cargo, cargo = bump_cargo_manifest(cargo_text, CARGO_MANIFEST, target)
    for path, text in member_texts.items():
        require_inheritance(text, path)
    new_vscode, vscode = replace_once(
        vscode_text, PACKAGE_JSON_VERSION, target, VSCODE_MANIFEST, 'version field'
    )
    new_lua, lua = replace_once(
        lua_text, LUA_VERSION_DECLARATION, target, LUA_VERSION, 'version declaration'
    )
    new_mason, purl = replace_once(
        mason_text, MASON_PURL_VERSION, target, MASON_PACKAGE, 'source.id version'
    )
    new_mason, asset = replace_once(
        new_mason, MASON_FILE_VERSION, target, MASON_PACKAGE, 'asset filename version'
    )
    new_mason, binary = replace_once(
        new_mason, MASON_BIN_VERSION, target, MASON_PACKAGE, 'asset bin version'
    )

    current = cargo['workspace.package']
    declared = {
        str(CARGO_MANIFEST): cargo['package'],
        str(VSCODE_MANIFEST): vscode,
        str(LUA_VERSION): lua,
        f'{MASON_PACKAGE} source.id': purl,
        f'{MASON_PACKAGE} asset file': asset,
        f'{MASON_PACKAGE} asset bin': binary,
    }
    mismatched = {
        path: value for path, value in declared.items() if value != current
    }
    if mismatched:
        fail(
            f'declared versions disagree with {current}: '
            + ', '.join(f'{path}={value}' for path, value in sorted(mismatched.items()))
        )

    if current == target:
        print(f'bump-version: already at {target}')
        return

    dirty = git_dirty_paths()
    if dirty:
        fail(
            'refusing to bump with tracked worktree or index changes: '
            + ', '.join(sorted(dirty))
        )
    if tag_exists(target):
        fail(f'refusing to bump: refs/tags/v{target} already exists')

    write(CARGO_MANIFEST, new_cargo)
    write(VSCODE_MANIFEST, new_vscode)
    write(LUA_VERSION, new_lua)
    write(MASON_PACKAGE, new_mason)
    try:
        refresh_lock()
    except BumpError as error:
        fail(f'{error} (version files are written but nothing was committed)')
    regenerate_references()
    commit, tag = commit_and_tag(target)
    print(f'bump-version: {current} -> {target} (commit {commit}, tag {tag})')


def main(argv):
    try:
        bump(argv[1:])
    except BumpError as error:
        print(f'FAILED: bump-version: {error}', file=sys.stderr)
        return 1
    return 0


if __name__ == '__main__':
    sys.exit(main(sys.argv))
