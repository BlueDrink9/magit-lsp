import {
  accessSync,
  closeSync,
  constants,
  existsSync,
  mkdtempSync,
  mkdirSync,
  openSync,
  readFileSync,
  readdirSync,
  realpathSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join } from "node:path";
import { execFileSync, spawnSync, spawn } from "node:child_process";
import { resolve } from "node:path";
import { createRequire } from "node:module";
import { createServer } from "node:net";
import { createHash } from "node:crypto";
import { resolveCommand } from "../../lib/version.js";

/**
 * Optional real-editor suite: launch a unique Extension Development Host and
 * run `suite.js` inside it. The suite is skipped, not failed, when no editor
 * binary or display is available, so `make vscode-test` stays portable.
 */
const root = resolve(import.meta.dirname, "../../../..");
const require = createRequire(import.meta.url);
const { selectSuiteMode, withSuiteMode } = require("./focused-mode.js");
const { failureText, waitForOwnedProcesses } = require("./launcher-result.js");
// This subprocess observes the isolated renderer; it never sets context keys or
// dispatches commands. Image capture methods are explicitly forbidden.
if (process.argv[2] === "--cdp") {
  const [, , , port, method, params] = process.argv;
  if (/image|screenshot|snapshot/i.test(method)) {
    throw new Error(`Image-related CDP method is forbidden: ${method}`);
  }
  const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
  const page = pages.find((entry) => entry.type === "page" && entry.url.includes("workbench"));
  if (!page) throw new Error("Isolated workbench CDP target not found");
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
  });
  const response = new Promise((resolve, reject) => {
    socket.onmessage = ({ data }) => {
      const message = JSON.parse(data);
      if (message.id === 1)
        message.error ? reject(new Error(JSON.stringify(message.error))) : resolve(message.result);
    };
  });
  socket.send(JSON.stringify({ id: 1, method, params: JSON.parse(params) }));
  const output = JSON.stringify(await response);
  await new Promise((resolve, reject) =>
    process.stdout.write(`${output}\n`, (error) => (error ? reject(error) : resolve())),
  );
  socket.close();
  process.exit(0);
}
const focusedArtifact = process.env.MAGIT_VSCODE_ARTIFACT_ONLY === "1";
const artifactPaths = focusedArtifact
  ? {
      executable: process.env.MAGIT_LSP_SERVER_PATH,
      archive: process.env.RELEASE_ARTIFACT,
      manifest: process.env.RELEASE_MANIFEST,
      vsix: process.env.RELEASE_VSIX,
    }
  : null;
if (focusedArtifact) {
  for (const [name, file] of Object.entries(artifactPaths)) {
    if (!file || !isAbsolute(file) || !existsSync(file) || !statSync(file).isFile()) {
      console.error(`FAIL e2e: ${name} must be an existing absolute file`);
      process.exit(1);
    }
  }
  try {
    accessSync(artifactPaths.executable, constants.X_OK);
  } catch {
    console.error("FAIL e2e: supplied server executable is not executable");
    process.exit(1);
  }
}
const hashFile = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");
const candidates = [
  process.env.MAGIT_VSCODE_BIN,
  resolveCommand("codium"),
  resolveCommand("code"),
].filter(Boolean);
const editor = candidates.find((candidate) => existsSync(candidate));
if (process.argv[2] === "--select-editor") {
  console.log(editor || "");
  process.exit(editor ? 0 : 1);
}
const suiteMode = focusedArtifact ? "vsix-install" : selectSuiteMode(process.env);
const focusedEdit = suiteMode === "edit";
const focusedHead = suiteMode === "head";
const focusedVersion = suiteMode === "version";
const focusedF5 = suiteMode === "f5";
const focusedTabFold = suiteMode === "tab-fold";
const focusedDownload = suiteMode === "download";
const focusedVsix = suiteMode === "vsix-install";
const focusedCommands = suiteMode === "server-commands";
const focusedSemanticRoles = suiteMode === "semantic-roles";
const debugBinary = join(
  root,
  "target",
  "debug",
  `magit-lsp${process.platform === "win32" ? ".exe" : ""}`,
);
const selectedServer = process.env.MAGIT_LSP_SERVER_PATH || debugBinary;
function executableServer(command) {
  if (!isAbsolute(command)) return false;
  try {
    accessSync(command, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}
if (process.env.MAGIT_LSP_SERVER_PATH && !executableServer(process.env.MAGIT_LSP_SERVER_PATH)) {
  console.error(
    `FAIL e2e: MAGIT_LSP_SERVER_PATH must be an absolute executable file: ${process.env.MAGIT_LSP_SERVER_PATH}`,
  );
  process.exit(1);
}
const strictFocused =
  focusedEdit ||
  focusedHead ||
  focusedVersion ||
  focusedF5 ||
  focusedTabFold ||
  focusedDownload ||
  focusedVsix ||
  focusedCommands ||
  focusedSemanticRoles ||
  ["A06", "A29", "A33", "A34"].some((id) => process.env[`MAGIT_VSCODE_${id}_ONLY`] === "1");
if (!editor) {
  console.log(
    `${strictFocused ? "FAIL" : "skip"} e2e: no \`code\`/\`codium\` binary found (set MAGIT_VSCODE_BIN to run it)`,
  );
  process.exit(strictFocused ? 1 : 0);
}
if (process.platform === "linux" && !process.env.DISPLAY) {
  console.log(
    `${strictFocused ? "FAIL" : "skip"} e2e: DISPLAY is required for the real-editor keyboard checks`,
  );
  process.exit(strictFocused ? 1 : 0);
}
if (!process.env.MAGIT_LSP_SERVER_PATH && !existsSync(debugBinary)) {
  console.log(
    `${strictFocused ? "FAIL" : "skip"} e2e: missing target/debug/magit-lsp; run cargo build first`,
  );
  process.exit(strictFocused ? 1 : 0);
}
// resolveCommand returns the bare command name when lookup fails, so require an
// absolute resolved path that is executable before accepting the prerequisite.
function resolvedExecutable(command) {
  if (!isAbsolute(command)) return false;
  try {
    accessSync(command, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}
if (
  (focusedF5 ||
    focusedTabFold ||
    focusedSemanticRoles ||
    process.env.MAGIT_VSCODE_A06_ONLY === "1") &&
  !resolvedExecutable(resolveCommand("xdotool"))
) {
  console.log(
    "FAIL e2e: xdotool is required for the physical refresh checks; install it or add it to PATH",
  );
  process.exit(1);
}

// Launch an isolated real editor; never reuse or close the user's instance.
const directory = mkdtempSync(join(tmpdir(), "vscode-review-"));
const repo = `${directory}/repo`;
const mirror = require("../../lib/foldkeys.js").mapFoldKeys([
  { key: "ctrl+alt+]", command: "editor.toggleFold" },
]);
mkdirSync(`${directory}/user/User`, { recursive: true });
// XTEST sends keysyms, while this desktop may use Colemak (KeyT maps to G in
// VSCode's scan-code dispatcher). Resolve the actual keyCode in this isolated
// profile, without changing the user's XKB layout or any Magit context/binding.
writeFileSync(
  `${directory}/user/User/settings.json`,
  JSON.stringify({
    "keyboard.dispatch": "keyCode",
    "window.dialogStyle": "custom",
    // Server source and path are machine-scoped, so only user settings apply.
    // The automatic download case forces managed source so PATH discovery cannot
    // pick a host binary; it resolves the seeded pinned release from the cache.
    ...(focusedDownload || focusedVsix || focusedCommands
      ? { "magit-lsp.server.source": "managed" }
      : { "magit-lsp.server.path": selectedServer }),
  }),
);
writeFileSync(`${directory}/user/User/keybindings.json`, JSON.stringify(mirror, null, 2));
writeFileSync(`${directory}/mirrored-bindings.json`, JSON.stringify(mirror, null, 2));
mkdirSync(`${repo}/.vscode`, { recursive: true });
execFileSync("git", ["init", "-q", repo]);
writeFileSync(`${repo}/tracked.txt`, "original\n");
execFileSync("git", ["-C", repo, "add", "."]);
execFileSync("git", [
  "-C",
  repo,
  "-c",
  "user.name=Test",
  "-c",
  "user.email=test@example.com",
  "commit",
  "-qm",
  "initial",
]);
writeFileSync(`${repo}/tracked.txt`, "replacement\n");
writeFileSync(
  `${repo}/.vscode/settings.json`,
  JSON.stringify({
    ...(process.env.MAGIT_VSCODE_A33_ONLY === "1" ? { "magit-lsp.profile": "vim" } : {}),
    "security.workspace.trust.enabled": false,
    "workbench.colorTheme": "Default Dark Modern",
    "window.zoomLevel": 0,
    "window.title": directory,
  }),
);
// Keep editor subprocesses free of giant inherited shell/function variables.
const env = Object.fromEntries(
  [
    "HOME",
    "PATH",
    "DISPLAY",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_RUNTIME_DIR",
    "LANG",
    "USER",
    "SHELL",
  ]
    .filter((key) => process.env[key])
    .map((key) => [key, process.env[key]]),
);
if (process.env.MAGIT_LSP_WIRELOG) env.MAGIT_LSP_WIRELOG = process.env.MAGIT_LSP_WIRELOG;
if (process.env.MAGIT_LSP_SERVER_PATH) env.MAGIT_LSP_SERVER_PATH = selectedServer;
if (process.env.MAGIT_VSCODE_A06_ONLY === "1") env.MAGIT_VSCODE_A06_ONLY = "1";
if (process.env.MAGIT_VSCODE_A29_ONLY === "1") env.MAGIT_VSCODE_A29_ONLY = "1";
if (process.env.MAGIT_VSCODE_A33_ONLY === "1") env.MAGIT_VSCODE_A33_ONLY = "1";
if (process.env.MAGIT_VSCODE_A34_ONLY === "1") env.MAGIT_VSCODE_A34_ONLY = "1";
if (focusedEdit) env.MAGIT_VSCODE_EDIT_ONLY = "1";
Object.assign(env, withSuiteMode(process.env));
if (focusedArtifact) env.MAGIT_VSCODE_SUITE_MODE = "vsix-install";
env.MAGIT_VSCODE_EVIDENCE = directory;
const artifactHashesBefore = focusedArtifact
  ? Object.fromEntries(Object.entries(artifactPaths).map(([name, file]) => [name, hashFile(file)]))
  : null;
const listener = createServer();
await new Promise((resolve) => listener.listen(0, "127.0.0.1", resolve));
env.MAGIT_VSCODE_CDP_PORT = String(listener.address().port);
await new Promise((resolve) => listener.close(resolve));

// Seed the isolated profile's exact-version cache through the production
// resolver, then let the real extension find it with managed source configured.
let downloadFixture;
if (focusedDownload || focusedVsix || focusedCommands) {
  downloadFixture = await require("./download-startup.js").prepareDownloadCache({
    directory,
    binary: selectedServer,
    artifact: process.env.RELEASE_ARTIFACT,
    manifest: process.env.RELEASE_MANIFEST,
    sidecar: process.env.RELEASE_SIDECAR,
  });
  env.MAGIT_VSCODE_DOWNLOAD_EXPECTED = downloadFixture.executable;
  env.MAGIT_VSCODE_DOWNLOAD_CACHE = downloadFixture.cacheRoot;
  if (downloadFixture.archiveHash) env.MAGIT_VSCODE_ARCHIVE_SHA256 = downloadFixture.archiveHash;
  if (downloadFixture.executableHash)
    env.MAGIT_VSCODE_CACHE_EXECUTABLE_SHA256 = downloadFixture.executableHash;
}

/**
 * PIDs whose command line names this run's unique directory.
 *
 * `ps` is used instead of `pgrep`, which this environment does not provide.
 * The match sees only processes launched with the isolated profile/workspace
 * paths in their command line. A server started from the shared repository
 * build (`${root}/target/debug/magit-lsp`, no arguments) or an extension host
 * without those paths is invisible here, so this is not a whole-run sweep.
 *
 * @param {string} base
 * @returns {number[]}
 */
function ownedPids(base) {
  try {
    return execFileSync("ps", ["-ww", "-eo", "pid=,args="])
      .toString()
      .split("\n")
      .map((line) => line.trim())
      .filter((line) => line.includes(`${base}/`))
      .map((line) => Number.parseInt(line, 10))
      .filter((pid) => Number.isInteger(pid) && pid > 0);
  } catch {
    return [];
  }
}

/** Terminate only editor processes launched by this script. */
function stopOwned(base) {
  for (const pid of ownedPids(base)) {
    try {
      process.kill(pid, "SIGKILL");
    } catch {
      // Already gone.
    }
  }
}

// Extension test hosts suppress native dirty-close dialogs. A tiny normal-host
// launcher runs the same production suite without extensionTestsPath instead.
let versionFixture;
if (focusedVersion) {
  versionFixture = require("./version-fixture.js").createVersionFixture(directory);
  env.MAGIT_VSCODE_VERSION_FIXTURE = versionFixture.extensionPath;
}
// The VSIX mode may not use a development path, so its launcher and the real
// installed extension both live in the isolated extensions directory.
const launcherDirectory = focusedVsix
  ? `${directory}/extensions/test.vsix-launcher-1.0.0`
  : `${directory}/launcher`;
if (
  focusedEdit ||
  focusedHead ||
  focusedVersion ||
  focusedDownload ||
  focusedVsix ||
  focusedCommands
) {
  mkdirSync(launcherDirectory, { recursive: true });
  writeFileSync(
    `${launcherDirectory}/package.json`,
    JSON.stringify({
      publisher: "test",
      name: "native-edit-launcher",
      version: "1.0.0",
      engines: { vscode: "^1.85.0" },
      main: "./launcher.js",
      activationEvents: ["*"],
    }),
  );
  writeFileSync(
    `${launcherDirectory}/launcher.js`,
    `
    /** Run production acceptance in a normal extension host. */
    exports.activate = function () {
      process.env.MAGIT_VSCODE_SUITE_MODE = ${JSON.stringify(suiteMode)};
      process.env.MAGIT_VSCODE_VERSION_ONLY = ${JSON.stringify(focusedVersion ? "1" : "")};
      process.env.MAGIT_VSCODE_VERSION_FIXTURE = ${JSON.stringify(versionFixture?.extensionPath || "")};
      setImmediate(async () => {
        let result;
        try { await require(${JSON.stringify(`${root}/clients/vscode/test/e2e/suite.js`)}).run(); result = { status: 0, error: null }; }
        catch (error) { result = require(${JSON.stringify(`${root}/clients/vscode/test/e2e/launcher-result.js`)}).suiteResult(error); }
        require('node:fs').writeFileSync(${JSON.stringify(`${directory}/native-complete.json`)}, JSON.stringify(result));
      });
    };
  `,
  );
}
// Install the real packaged archive into the isolated profile. The VSIX mode
// must load this installed copy, so it is installed before any editor launch.
let vsixPath;
if (focusedVsix) {
  if (focusedArtifact) {
    vsixPath = artifactPaths.vsix;
  } else {
    const version = JSON.parse(readFileSync(`${root}/clients/vscode/package.json`, "utf8")).version;
    vsixPath = `${root}/build/vscode/magit-lsp-${version}.vsix`;
  }
  if (!existsSync(vsixPath)) {
    console.log(`FAIL e2e: missing packaged VSIX ${vsixPath}`);
    process.exit(1);
  }
  try {
    execFileSync(
      editor,
      [
        "--install-extension",
        vsixPath,
        "--force",
        "--extensions-dir",
        `${directory}/extensions`,
        "--user-data-dir",
        `${directory}/user`,
      ],
      { stdio: "inherit" },
    );
  } catch (error) {
    console.log(`FAIL e2e: installing ${vsixPath} failed: ${error.message}`);
    process.exit(1);
  }
  env.MAGIT_VSCODE_VSIX_PATH = vsixPath;
}
if (focusedHead) env.MAGIT_VSCODE_HEAD_ONLY = "1";
if (focusedVersion) env.MAGIT_VSCODE_VERSION_ONLY = "1";

/** Whether `file` is a regular file this user may execute. */
function isExecutableFile(file) {
  try {
    if (!statSync(file).isFile()) return false;
    accessSync(file, constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

/**
 * The `Contents/MacOS` directory of the app bundle containing `file`, if any.
 *
 * The CLI may sit anywhere inside the bundle, including a symlinked
 * `Contents/Resources/app/bin/code`, so every ancestor is considered.
 *
 * @param {string} file
 * @returns {string | null}
 */
function findMacosDir(file) {
  let current = resolve(file);
  for (;;) {
    const macos = join(current, "Contents", "MacOS");
    if (existsSync(macos)) return macos;
    const parent = dirname(current);
    if (parent === current) return null;
    current = parent;
  }
}

/**
 * The Electron executable inside an app bundle's `Contents/MacOS` directory.
 *
 * `Info.plist` names it authoritatively; the fixed list covers bundles whose
 * plist cannot be read, and any executable file is the last resort.
 *
 * @param {string} macosDir
 * @returns {string | null}
 */
function bundleExecutable(macosDir) {
  const plist = join(macosDir, "..", "Info.plist");
  if (existsSync(plist)) {
    const match = /<key>CFBundleExecutable<\/key>\s*<string>([^<]+)<\/string>/.exec(
      readFileSync(plist, "utf8"),
    );
    if (match && isExecutableFile(join(macosDir, match[1]))) return join(macosDir, match[1]);
  }
  for (const name of ["Electron", "Code", "Code - Insiders", "VSCodium"]) {
    const candidate = join(macosDir, name);
    if (isExecutableFile(candidate)) return candidate;
  }
  return (
    readdirSync(macosDir)
      .map((name) => join(macosDir, name))
      .find(isExecutableFile) ?? null
  );
}

/**
 * The darwin Electron executable for the resolved editor CLI.
 *
 * The CLI is often a symlink (`/usr/local/bin/code`) into
 * `<bundle>/Contents/Resources/app/bin/code`, so the bundle is found from its
 * real path. Never fall back to the CLI: on darwin it does not start the app in
 * this process, which is the stall this launch path exists to expose.
 *
 * @param {string} cli resolved editor CLI path
 * @returns {string}
 */
function darwinExecutable(cli) {
  const paths = [cli];
  try {
    const real = realpathSync(cli);
    if (real !== cli) paths.unshift(real);
  } catch {
    // Keep the unresolved path as the only candidate.
  }
  for (const path of paths) {
    const macos = findMacosDir(path);
    const executable = macos ? bundleExecutable(macos) : null;
    if (executable) return executable;
  }
  console.error(
    `FAIL e2e: no electron executable found in the app bundle for ${cli} (point MAGIT_VSCODE_BIN at the bundle or its CLI)`,
  );
  process.exit(1);
}

/**
 * The executable, leading arguments and environment that start the editor GUI.
 *
 * Linux and Windows keep the resolved CLI plus `--wait` exactly as before. On
 * darwin the `code` CLI hands delivery to LaunchServices and only blocks on a
 * marker file, so a stalled app start leaves no editor output and no main.log;
 * spawn the Electron executable inside the bundle directly instead, as
 * `@vscode/test-electron` does, with crash and log directories under the
 * evidence directory. `--wait` exists only on the CLI path, and the focused
 * launch already waits on `native-complete.json`, the child exit and 180s.
 *
 * @param {string} cli resolved editor CLI path
 * @returns {{ command: string, args: string[], env: NodeJS.ProcessEnv }}
 */
function resolveEditorLaunch(cli) {
  if (process.platform !== "darwin") return { command: cli, args: ["--wait"], env };
  const crashReporterDirectory = `${directory}/crash-reports`;
  const logsPath = `${directory}/logs`;
  mkdirSync(crashReporterDirectory, { recursive: true });
  mkdirSync(logsPath, { recursive: true });
  // An Electron binary with ELECTRON_RUN_AS_NODE set is a plain Node process.
  const launchEnv = { ...env };
  delete launchEnv.ELECTRON_RUN_AS_NODE;
  return {
    command: darwinExecutable(cli),
    args: [`--crash-reporter-directory=${crashReporterDirectory}`, `--logsPath=${logsPath}`],
    env: launchEnv,
  };
}

const launch = resolveEditorLaunch(editor);
// A direct darwin spawn starts the app itself; record which executable ran.
if (launch.command !== editor) console.log(`VSCode editor executable: ${launch.command}`);
const args = [
  ...launch.args,
  "--verbose",
  "--no-sandbox",
  "--disable-gpu",
  "--skip-welcome",
  "--skip-release-notes",
  `--remote-debugging-port=${env.MAGIT_VSCODE_CDP_PORT}`,
  "--disable-workspace-trust",
  "--user-data-dir",
  `${directory}/user`,
  "--extensions-dir",
  `${directory}/extensions`,
  ...(focusedVsix ? [] : [`--extensionDevelopmentPath=${root}/clients/vscode`]),
  ...(focusedVersion ? [`--extensionDevelopmentPath=${versionFixture.extensionPath}`] : []),
  ...(focusedEdit ||
  focusedHead ||
  focusedVersion ||
  focusedDownload ||
  focusedVsix ||
  focusedCommands
    ? focusedVsix
      ? []
      : [`--extensionDevelopmentPath=${directory}/launcher`]
    : [`--extensionTestsPath=${root}/clients/vscode/test/e2e/suite.js`]),
  repo,
];
let result;
if (
  focusedEdit ||
  focusedHead ||
  focusedVersion ||
  focusedDownload ||
  focusedVsix ||
  focusedCommands
) {
  const launchLog = `${directory}/editor-launch.log`;
  const launchLogFd = openSync(launchLog, "w");
  const child = spawn(launch.command, args, {
    env: launch.env,
    stdio: ["inherit", launchLogFd, launchLogFd],
  });
  let launchError;
  let launchExit = null;
  child.on("error", (error) => {
    launchError = error;
  });
  child.on("exit", (code, signal) => {
    launchExit = { code, signal };
  });
  const deadline = Date.now() + 180000;
  let launchTimedOut = false;
  await new Promise((resolve) => {
    const timer = setInterval(() => {
      if (
        launchError ||
        child.exitCode !== null ||
        existsSync(`${directory}/native-complete.json`) ||
        Date.now() > deadline
      ) {
        launchTimedOut = Date.now() > deadline && !existsSync(`${directory}/native-complete.json`);
        clearInterval(timer);
        resolve();
      }
    }, 30);
  });
  closeSync(launchLogFd);
  // An editor that never starts otherwise leaves no trace in the uploaded
  // evidence: the focused spawn's output goes only to the runner's make log.
  // Record the launch's stdout/stderr, exit and deadline outcome next to the
  // suite evidence so a failed start is diagnosable from the artifact alone.
  writeFileSync(
    `${directory}/editor-launch-evidence.json`,
    JSON.stringify(
      {
        exitCode: launchExit?.code ?? child.exitCode ?? null,
        signal: launchExit?.signal ?? null,
        launchError: launchError ? String(launchError.message ?? launchError) : null,
        deadlineExpired: launchTimedOut,
        deadlineMs: 180000,
        log: launchLog,
      },
      null,
      2,
    ),
  );
  result = {
    status: existsSync(`${directory}/native-complete.json`)
      ? JSON.parse((await import("node:fs")).readFileSync(`${directory}/native-complete.json`))
          .status
      : 1,
    suiteError: existsSync(`${directory}/native-complete.json`)
      ? JSON.parse((await import("node:fs")).readFileSync(`${directory}/native-complete.json`))
          .error
      : null,
    error: launchError,
  };
} else {
  result = spawnSync(launch.command, args, {
    env: launch.env,
    stdio: "inherit",
    timeout: 180000,
  });
}
stopOwned(directory);
const remainingOwnedPids = focusedArtifact
  ? await waitForOwnedProcesses(() => ownedPids(directory))
  : [];
versionFixture?.cleanup();
// Check the focused semantic run against what `ownedPids` can observe:
// processes launched with this run's isolated profile/workspace paths. The
// shared-build server and an extension host without those paths are outside
// this check. `stopOwned` signals the observed processes; give them a bounded
// moment to disappear.
let semanticOrphans = [];
if (focusedSemanticRoles) {
  const orphanDeadline = Date.now() + 2000;
  while (ownedPids(directory).length && Date.now() < orphanDeadline) {
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  semanticOrphans = ownedPids(directory);
  console.log(
    semanticOrphans.length
      ? `FAIL e2e: processes launched with the isolated profile/workspace paths survived cleanup: ${semanticOrphans.join(", ")}`
      : "PASS e2e: no processes launched with the isolated profile/workspace paths remain",
  );
}
console.log(`VSCode text evidence: ${directory}`);
if (result.error) console.error(result.error);
if (result.suiteError) console.error(failureText({ error: result.suiteError }));
if (existsSync(`${directory}/failure.txt`)) {
  console.error(
    await (await import("node:fs/promises")).readFile(`${directory}/failure.txt`, "utf8"),
  );
}
// Some editor CLIs return zero even if the test host failed to start. The
// R-VS-2, R-VS-3, R-VS-4 and R-VS-5 gates must all have written their evidence.
const headEvidence =
  focusedHead && existsSync(`${directory}/head-operations-evidence.json`)
    ? JSON.parse(readFileSync(`${directory}/head-operations-evidence.json`, "utf8"))
    : null;
// The F5 evidence records failures too, so readiness requires an explicit pass.
const f5Evidence =
  focusedF5 && existsSync(`${directory}/f5-evidence.json`)
    ? JSON.parse(readFileSync(`${directory}/f5-evidence.json`, "utf8"))
    : null;
// The Tab-fold evidence records failures too, so readiness requires a pass.
const tabFoldEvidence =
  focusedTabFold && existsSync(`${directory}/tab-fold-evidence.json`)
    ? JSON.parse(readFileSync(`${directory}/tab-fold-evidence.json`, "utf8"))
    : null;
// The download evidence records failures too, so readiness requires a pass.
const downloadEvidence =
  focusedDownload && existsSync(`${directory}/download-startup-evidence.json`)
    ? JSON.parse(readFileSync(`${directory}/download-startup-evidence.json`, "utf8"))
    : null;
// The VSIX evidence records failures too, so readiness requires a pass.
const vsixEvidence =
  focusedVsix && existsSync(`${directory}/vsix-install-evidence.json`)
    ? JSON.parse(readFileSync(`${directory}/vsix-install-evidence.json`, "utf8"))
    : null;
let artifactEvidence;
if (focusedArtifact) {
  const hashesAfter = Object.fromEntries(
    Object.entries(artifactPaths).map(([name, file]) => [name, hashFile(file)]),
  );
  const seededExecutable = downloadFixture?.executable;
  const seededExecutableHash = seededExecutable ? hashFile(seededExecutable) : null;
  const unchanged =
    JSON.stringify(artifactHashesBefore) === JSON.stringify(hashesAfter) &&
    seededExecutableHash === downloadFixture?.executableHash;
  const gitStatus = execFileSync("git", ["-C", repo, "status", "--short"], {
    encoding: "utf8",
  }).trim();
  artifactEvidence = {
    status:
      vsixEvidence?.status === "pass" &&
      unchanged &&
      remainingOwnedPids.length === 0 &&
      gitStatus.includes("tracked.txt")
        ? "pass"
        : "fail",
    hashes: {
      before: artifactHashesBefore,
      after: hashesAfter,
      seededExecutable: seededExecutableHash,
      unchanged,
    },
    installedOrigin: vsixEvidence?.install ?? null,
    extensionActive: vsixEvidence?.extensionActive ?? false,
    statusText: vsixEvidence?.statusText ?? null,
    gitStatus,
    launchedProcessCommand: vsixEvidence?.launchedProcessCommand ?? null,
    cleanup: { remainingOwnedPids, verified: remainingOwnedPids.length === 0 },
  };
  writeFileSync(
    `${directory}/native-vscode-artifact-evidence.json`,
    JSON.stringify(artifactEvidence, null, 2),
  );
}
// The command evidence records failures too, so readiness requires a pass.
const commandEvidence =
  focusedCommands && existsSync(`${directory}/server-commands-evidence.json`)
    ? JSON.parse(readFileSync(`${directory}/server-commands-evidence.json`, "utf8"))
    : null;
// The semantic-role evidence is written only after the focused assertions pass.
const semanticEvidence =
  focusedSemanticRoles && existsSync(`${directory}/t028-semantic-roles-evidence.json`)
    ? JSON.parse(readFileSync(`${directory}/t028-semantic-roles-evidence.json`, "utf8"))
    : null;
const evidenceReady = focusedVersion
  ? existsSync(`${directory}/version-warning-evidence.json`)
  : focusedCommands
    ? commandEvidence?.status === "pass"
    : focusedDownload
      ? downloadEvidence?.status === "pass"
      : focusedVsix
        ? vsixEvidence?.status === "pass" &&
          (!focusedArtifact || artifactEvidence?.status === "pass")
        : focusedSemanticRoles
          ? semanticEvidence?.status === "pass" && semanticOrphans.length === 0
          : focusedHead
            ? headEvidence?.status === "pass" && headEvidence.cases?.length === 8
            : focusedEdit
              ? existsSync(`${directory}/real-file-native-evidence.json`)
              : focusedF5
                ? f5Evidence?.status === "pass"
                : focusedTabFold
                  ? tabFoldEvidence?.status === "pass"
                  : process.env.MAGIT_VSCODE_A34_ONLY === "1"
                    ? existsSync(`${directory}/a34-evidence.json`)
                    : process.env.MAGIT_VSCODE_A33_ONLY === "1"
                      ? existsSync(`${directory}/a33-evidence.json`)
                      : process.env.MAGIT_VSCODE_A29_ONLY === "1"
                        ? existsSync(`${directory}/a29-evidence.json`)
                        : process.env.MAGIT_VSCODE_A06_ONLY === "1"
                          ? existsSync(`${directory}/a06-evidence.json`)
                          : existsSync(`${directory}/r-vs-2-evidence.json`) &&
                            existsSync(`${directory}/r-vs-3-evidence.json`) &&
                            existsSync(`${directory}/r-vs-4-evidence.json`) &&
                            existsSync(`${directory}/r-vs-5-evidence.json`) &&
                            existsSync(`${directory}/a06-evidence.json`);
if (!evidenceReady) {
  console.error(
    focusedHead
      ? "Missing complete native HEAD operations evidence; see the isolated evidence directory above."
      : focusedEdit
        ? "Missing production real-file native evidence; see the isolated evidence directory above."
        : focusedF5
          ? "Missing native F5 evidence; see the isolated evidence directory above."
          : focusedTabFold
            ? "Missing native Tab-fold evidence; see the isolated evidence directory above."
            : focusedDownload
              ? "Missing native automatic cached-server startup evidence; see the isolated evidence directory above."
              : focusedVsix
                ? "Missing native VSIX install evidence; see the isolated evidence directory above."
                : focusedCommands
                  ? "Missing native server management command evidence; see the isolated evidence directory above."
                  : focusedSemanticRoles
                    ? "Missing complete native T028 semantic-role evidence or isolated-path processes survived; see the isolated evidence directory above."
                    : process.env.MAGIT_VSCODE_A34_ONLY === "1"
                      ? "Missing A34 evidence; see the isolated evidence directory above."
                      : process.env.MAGIT_VSCODE_A33_ONLY === "1"
                        ? "Missing A33 evidence; see the isolated evidence directory above."
                        : process.env.MAGIT_VSCODE_A29_ONLY === "1"
                          ? "Missing A29 evidence; see the isolated evidence directory above."
                          : process.env.MAGIT_VSCODE_A06_ONLY === "1"
                            ? "Missing A06 evidence; see the isolated evidence directory above."
                            : focusedVersion
                              ? "Missing native version-warning evidence; see the isolated evidence directory above."
                              : "Missing R-VS-2/R-VS-3/R-VS-4/R-VS-5/A06 evidence; see the isolated evidence directory above.",
  );
}
process.exit(result.status === 0 && evidenceReady ? 0 : 1);
