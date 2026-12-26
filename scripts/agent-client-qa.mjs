import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdir, readFile, realpath, writeFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, basename, dirname, delimiter, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { fixtureServer } from "../tests/e2e/native-upstream.mjs";

const root = fileURLToPath(new URL("..", import.meta.url));
const mode = process.argv[2];
const evidence = resolve(process.env.E || join(root, ".omo/evidence/agent-routing"));
const clients = process.env.TURBO_QA_BIN || join(process.env.CARGO_TARGET_DIR || "", "clients/node_modules");
async function cargo(args, env = {}) {
  const child = spawn(
    "cargo",
    ["test", "--locked", "--manifest-path", "src-tauri/Cargo.toml", "--lib", ...args],
    { cwd: root, stdio: "inherit", env: { ...process.env, E: evidence, ...env } },
  );
  const result = await new Promise((ok, fail) => {
    child.once("error", fail);
    child.once("close", ok);
  });
  if (result !== 0) process.exitCode = 1;
}
if (mode === "native-matrix") {
  if (process.platform !== "darwin")
    throw Error("Native clients require an isolated macOS runner with sandbox-exec.");
  for (const dialect of ["v1", "v2"]) {
    const dir = dialect === "v1" ? evidence : join(evidence, "opencode-v2");
    const observed = { plan: 0, build: 0, toolCall: 0, toolResult: 0 };
    const server = fixtureServer(observed);
    await new Promise((ok, fail) => server.once("error", fail).listen(0, "127.0.0.1", ok));
    console.log("OpenCode", dialect);
    try {
      await cargo(["native_client_matrix", "--", "--ignored", "--nocapture"], {
        E: dir,
        TURBO_QA_NODE: process.execPath,
        TURBO_QA_DIALECT: dialect,
        TURBO_QA_BIN: resolve(clients),
        TURBO_FIXTURE_UPSTREAM: "127.0.0.1:" + server.address().port,
      });
    } finally {
      server.close();
    }
    const revision = spawnSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" }).stdout?.trim();
    const dirty =
      spawnSync("git", ["status", "--porcelain"], { cwd: root, encoding: "utf8" }).stdout?.length > 0;
    await mkdir(join(dir, "22-native"), { recursive: true });
    await writeFile(
      join(dir, "22-native/run.json"),
      JSON.stringify(
        { platform: process.platform, arch: process.arch, revision, dirty, dialect, observed },
        null,
        2,
      ) + "\n",
    );
    if (!observed.plan || !observed.build || observed.toolCall !== 1 || observed.toolResult !== 1) {
      console.error("未验证角色或工具回合", observed);
      process.exitCode = 1;
    }
  }
} else if (mode === "isolation-faults") {
  await cargo([
    "--",
    "routing::",
    "observation_redacts_and_rejects_false_success",
    "managed_websocket_revocation",
    "legacy_codex_and_explicit_target",
    "active_ws_cancel_race",
    "does_not_replay",
    "occupied_proxy_port",
    "listener_without_codex",
  ]);
} else if (mode === "invoke-clients") {
  const home = await realpath(process.argv[3]);
  if (
    !basename(home).startsWith("turbo-clients-") ||
    dirname(home) !== (await realpath(tmpdir())) ||
    process.platform !== "darwin"
  )
    throw Error("An isolated client home is required");
  const work = join(home, "work");
  await mkdir(work);
  const read = async (path) => JSON.parse(await readFile(join(home, path), "utf8"));
  const pi = Object.keys((await read(".pi/agent/models.json")).providers)[0];
  const native = process.env.TURBO_QA_DIALECT === "v2";
  const op = Object.keys((await read(".config/opencode/opencode.json"))[native ? "providers" : "provider"]);
  const profile =
    '(version 1) (allow default) (deny network-outbound) (allow network-outbound (remote ip "localhost:*")) (deny file-read* file-write* (subpath "' +
    process.env.HOME +
    '/.codex") (subpath "' +
    process.env.HOME +
    '/.pi") (subpath "' +
    process.env.HOME +
    '/.claude") (subpath "' +
    process.env.HOME +
    '/.gemini") (subpath "' +
    process.env.HOME +
    '/.config/opencode"))';
  const env = {
    HOME: home,
    USERPROFILE: home,
    PWD: work,
    PATH: [dirname(process.execPath), "/bin", "/usr/bin", "/opt/homebrew/bin"].join(delimiter),
    TMPDIR: home,
    LANG: "en_US.UTF-8",
    TERM: "dumb",
    NO_COLOR: "1",
    XDG_CONFIG_HOME: join(home, ".config"),
    XDG_DATA_HOME: join(home, ".local/share"),
    XDG_CACHE_HOME: join(home, ".cache"),
    XDG_STATE_HOME: join(home, ".local/state"),
    CODEX_HOME: join(home, ".codex"),
    PI_CODING_AGENT_DIR: join(home, ".pi/agent"),
    PI_SKIP_VERSION_CHECK: "1",
    CLAUDE_CONFIG_DIR: join(home, ".claude"),
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
    DISABLE_AUTOUPDATER: "1",
    DISABLE_TELEMETRY: "1",
    GEMINI_CLI_HOME: home,
    GEMINI_CLI_NO_RELAUNCH: "1",
    OPENCODE_DISABLE_AUTOUPDATE: "1",
    OPENCODE_DISABLE_MODELS_FETCH: "1",
    OPENCODE_DISABLE_DEFAULT_PLUGINS: "1",
  };
  // Gemini reads the home .env only in a trusted workspace. This is an empty test-only directory.
  await writeFile(join(home, ".gemini/trustedFolders.json"), JSON.stringify({ [work]: "TRUST_FOLDER" }));
  const prompt = "Reply with a single short greeting. Do not call tools.";
  const opBin = join(
    clients,
    native ? "@opencode/cli-darwin-arm64/bin/opencode" : "opencode-darwin-arm64/bin/opencode",
  );
  const claude = join(clients, "@anthropic-ai/claude-code-darwin-arm64/claude");
  const gemini = join(clients, "@google/gemini-cli/bundle/gemini.js");
  const models = ["writer", "reviewer", "claude-sonnet-4-5", "gemini-2.5-flash"];
  const packages = ["-responses", "-chat", "-messages", "-gemini"];
  await writeFile(join(work, "probe.txt"), "LOCAL_TOOL_RESULT");
  const cases = [
    [
      "codex",
      process.env.TURBO_QA_CODEX || "/opt/homebrew/bin/codex",
      ["exec", "--ephemeral", "--skip-git-repo-check", prompt],
    ],
    ...models.map((model) => [
      "pi-" + model,
      process.env.TURBO_QA_PI || "/opt/homebrew/bin/pi",
      [
        "--no-session",
        "--no-extensions",
        "--no-skills",
        "--no-prompt-templates",
        "--no-themes",
        "--provider",
        pi,
        "--model",
        model,
        "-p",
        prompt,
      ],
    ]),
    ...models.map((model, i) => [
      "opencode-" + model,
      opBin,
      ["run", "--model", op.find((k) => native || k.endsWith(packages[i])) + "/" + model, prompt],
    ]),
    ["opencode-plan", opBin, ["run", "--agent", "plan", "LOCAL_AGENT_PLAN " + prompt]],
    ["opencode-build", opBin, ["run", "--agent", "build", "LOCAL_AGENT_BUILD " + prompt]],
    [
      "pi-tool",
      process.env.TURBO_QA_PI || "/opt/homebrew/bin/pi",
      [
        "--no-session",
        "--no-extensions",
        "--no-skills",
        "--no-prompt-templates",
        "--no-themes",
        "--provider",
        pi,
        "--model",
        "reviewer",
        "--tools",
        "read",
        "-p",
        "LOCAL_TOOL_PROBE read probe.txt using read.",
      ],
    ],
    ["claude", claude, ["-p", prompt, "--no-session-persistence", "--tools", ""]],
    ["gemini", process.execPath, [gemini, "-p", prompt]],
  ];
  const results = [];
  for (const [name, bin, args] of cases) {
    const binary = name === "gemini" ? gemini : bin;
    if (!existsSync(binary)) {
      results.push({ name, verified: false, reason: "missing" });
      continue;
    }
    const run = (argv) =>
      spawnSync("/usr/bin/sandbox-exec", ["-p", profile, bin, ...argv], {
        cwd: work,
        env,
        encoding: "utf8",
        timeout: 25000,
        killSignal: "SIGKILL",
      });
    const version = run(name === "gemini" ? [gemini, "--version"] : ["--version"]);
    const result = run(args);
    const verified =
      version.status === 0 &&
      /\d+\.\d+\.\d+/.test(version.stdout) &&
      result.status === 0 &&
      (result.stdout || "").includes("LOCAL_TURBO_OK");
    results.push({
      name,
      version: version.stdout?.trim().slice(0, 75),
      verified,
      code: result.status,
      sha256: createHash("sha256")
        .update(await readFile(binary))
        .digest("hex"),
    });
    console.log(name, results.at(-1).version, verified ? "pass" : "failed", result.status);
    if (!verified) {
      const problem = String(result.error?.code || result.stderr || result.stdout)
        .replace(/turbo_local_[\w-]+/g, "[redacted]")
        .replaceAll(home, "<temp>");
      console.log(problem.slice(-540));
    }
  }
  await mkdir(join(evidence, "22-native"), { recursive: true });
  await writeFile(join(evidence, "22-native/matrix.json"), JSON.stringify(results, null, 2) + "\n");
  if (!results.every((row) => row.verified)) process.exitCode = 1;
} else throw Error("Expected native-matrix or isolation-faults");
