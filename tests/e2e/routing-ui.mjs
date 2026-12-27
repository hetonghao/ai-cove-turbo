import assert from "node:assert/strict";

// Only the desktop IPC boundary is simulated. No user files or remote credentials are used.
export function install(mode) {
  const row = (id, apiFormat) => ({
    candidateId: id,
    rawModelId: id,
    displayName: id,
    contextWindow: 128000,
    upstreamId: "ai-cove",
    apiFormat,
  });
  const catalog = {
    revision: 1,
    models: [row("writer", "openai_responses"), row("reviewer", "openai_chat")],
  };
  const clients = [
    ["claude", "Claude Code", ".claude/settings.json"],
    ["claude-desktop", "Claude Desktop", "Library/Application Support/Claude-3p/configLibrary/_meta.json"],
    ["codex", "Codex", ".codex/config.toml"],
    ["gemini", "Gemini CLI", ".gemini/settings.json"],
    ["grokbuild", "Grok Build", ".grok/config.toml"],
    ["opencode", "OpenCode", ".config/opencode/opencode.json"],
    ["openclaw", "OpenClaw", ".openclaw/openclaw.json"],
    ["hermes", "Hermes", ".hermes/config.yaml"],
    ["pi", "Pi", ".pi/agent/models.json"],
    ["mcode", "MiniMax Code", ".minimax/config.yaml"],
    ["kimi", "Kimi Code", ".kimi-code/config.toml"],
    ["dsh", "DeepSeek Harness", ".dsh/profiles/web/cordis.patch.yml"],
    ["agy", "Antigravity", ".gemini/config/config.json"],
    ["omp", "Oh My Pi", ".omp/agent/models.yml"],
    ["copilot", "Copilot CLI", ".copilot/providers.json"],
    ["workbuddy", "WorkBuddy", ".workbuddy/models.json"],
    ["codebuddy", "CodeBuddy CLI", ".codebuddy/models.json"],
    ["zcode", "ZCode", ".zcode/v2/provider_config.json"],
    ["qoder", "Qoder CLI", ".qoder/settings.json"],
  ];
  const installed = ["codex", "pi", "mcode", "dsh", "agy"];
  const paths = Object.fromEntries(clients.map(([id, , path]) => [id, ["~/" + path]]));
  const agents = clients.map(([id, name]) => ({
    id,
    name,
    paths: paths[id],
    installed: installed.includes(id),
    detected: installed.includes(id),
    visible: !["shell", "modes", "setup"].includes(mode) || installed.includes(id),
    icon: (id === "claude-desktop" ? "claude" : id) + (["hermes", "zcode"].includes(id) ? ".png" : ".svg"),
    formats: ["codex", "grokbuild"].includes(id)
      ? ["openai_responses"]
      : ["claude", "claude-desktop"].includes(id)
        ? ["anthropic"]
        : ["codebuddy", "workbuddy"].includes(id)
          ? ["openai_chat"]
          : id === "gemini"
            ? ["gemini_native"]
            : id === "agy"
              ? ["openai_chat", "gemini_native"]
              : [
                  "openai_responses",
                  "openai_chat",
                  "anthropic",
                  ...(["pi", "opencode", "openclaw", "kimi", "omp"].includes(id) ? ["gemini_native"] : []),
                ],
    allowsDefault: ![
      "mcode",
      "dsh",
      "omp",
      "copilot",
      "workbuddy",
      "codebuddy",
      "zcode",
      "hermes",
      "claude-desktop",
    ].includes(id),
    requiresDefault: ["gemini", "grokbuild", "agy"].includes(id),
  }));
  const routing = {
    catalog,
    agents,
    targets: [],
    problems: {},
    endpoint: "http://127.0.0.1:44175",
    globalKey: mode !== "setup",
    setupRequired: mode === "setup",
  };
  for (const app of agents) {
    app.keySource = routing.globalKey ? "global" : "none";
    const provider = (name, models, route = "turbo", profiles = []) => ({
      name,
      models: Object.keys(models),
      formats: models,
      profiles,
      route,
    });
    if (app.id === "agy") app.native = { officialLogin: true, providers: [] };
    if (mode !== "shell" && mode !== "modes") continue;
    if (app.id === "codex")
      app.native = {
        defaultModel: "gpt-6.3-astra",
        providers: [
          provider("AI Cove", {
            "gpt-6.3-astra": "openai_responses",
            "gpt-6.2-sol": "openai_responses",
            "gpt-6.1-terra": "openai_responses",
            "gpt-6-luna": "openai_responses",
          }),
        ],
      };
    if (app.id === "pi")
      app.native = {
        defaultModel: "writer",
        providers: [provider("AI Cove", { writer: "openai_responses", reviewer: "openai_chat" })],
      };
    if (app.id === "mcode") {
      app.keyImported = true;
      app.keySource = "agent";
      app.native = {
        defaultModel: "hy4-flash",
        providers: [
          provider(
            "AI Cove",
            { "hy4-flash": "openai_chat", "deepseek-v4.1-flash": "openai_responses" },
            "direct",
          ),
        ],
      };
    }
    if (app.id === "dsh")
      app.native = {
        providers: [
          provider("AI Cove", { writer: "openai_responses", reviewer: "openai_chat" }, "turbo", [
            "web",
            "desktop",
          ]),
          provider("AI Cove Anthropic", { "claude-sonnet-4-5": "anthropic" }, "turbo", ["web", "desktop"]),
          provider("Local", { writer: "openai_responses" }, "turbo", ["acp"]),
        ],
      };
  }
  const tickets = new Map();
  const calls = [];
  window.agentTest = { calls, routing };
  window.__TAURI__ = {
    core: {
      async invoke(command, args) {
        calls.push(command);
        if (command === "get_app_status")
          return {
            serviceHealthy: true,
            configState: "blocked",
            codexState: "unavailable",
            configMessage: "未检测到 Codex",
            endpoint: routing.endpoint + "/v1",
            upstream: "https://api.ai-cove.com/v1",
          };
        if (command === "get_skills") return { skills: [] };
        if (command === "get_routing_state") return structuredClone(routing);
        if (command === "set_agent_mode") {
          const client = agents.find((a) => a.id === args.agent);
          for (const row of client.native.providers) row.route = args.managed ? "turbo" : "direct";
          return;
        }
        if (command === "finish_setup") {
          routing.setupRequired = false;
          return;
        }
        if (command === "set_cove_key") {
          if (mode === "conflict") throw Error("系统凭据库不可用");
          if (args.agent) {
            const app = agents.find((a) => a.id === args.agent);
            app.keySource = args.apiKey ? "agent" : routing.globalKey ? "global" : "none";
            app.keyImported = false;
          } else {
            routing.globalKey = Boolean(args.apiKey);
            for (const app of agents.filter((a) => a.keySource !== "agent"))
              app.keySource = routing.globalKey ? "global" : "none";
          }
          return;
        }
        if (command === "save_visible_agents") {
          if (!Object.values(args.visible).some(Boolean)) throw Error("请至少保留一个智能体");
          for (const app of agents) app.visible = args.visible[app.id];
          return;
        }
        if (command === "discover_models")
          return { models: [row("editor", "openai_chat"), row("writer", "openai_chat")], truncated: false };
        if (command === "save_candidates") {
          catalog.revision++;
          catalog.models = args.models.map((m) => ({ ...m, candidateId: m.candidateId || m.rawModelId }));
          return;
        }
        if (command === "preview_application") {
          const r = args.request;
          if (r.agent === "codex") {
            window.agentTest.codex = r;
            if (
              r.modelIds.some(
                (id) => catalog.models.find((m) => m.candidateId === id)?.apiFormat !== "openai_responses",
              )
            )
              throw Error("Codex 不支持 Chat Completions");
          }
          const prior = routing.targets.find((t) => t.id === r.agent)?.selection.models || [];
          const retained = prior.filter(
            (m) => !r.modelIds.includes(m.candidateId) && !r.removeIds.includes(m.candidateId),
          );
          const models = [
            ...retained,
            ...catalog.models.filter((m) => r.modelIds.includes(m.candidateId)),
          ].map((m) => ({ ...m, apiFormat: r.overrides[m.candidateId] || m.apiFormat }));
          const preview = {
            ticket: r.agent,
            selection: { ...r, models },
            files: [{ path: paths[r.agent][0], fields: ["models", "defaultModel"] }],
            routes: models.map((m) => ({
              model: m.rawModelId,
              apiFormat: m.apiFormat,
              url:
                "https://api.ai-cove.com" +
                (m.apiFormat === "openai_responses" ? "/v1/responses" : "/v1/chat/completions"),
            })),
            warnings: [],
          };
          tickets.set(r.agent, preview);
          return preview;
        }
        if (command === "apply_application") {
          const v = tickets.get(args.ticket);
          if (mode === "conflict" && args.ticket === "pi") throw Error("文件在预览后被修改");
          routing.targets = routing.targets.filter((t) => t.id !== v.ticket);
          routing.targets.push({ id: v.ticket, version: "1", active: true, selection: v.selection });
          return v.ticket;
        }
        if (command === "release_target") {
          routing.targets = routing.targets.filter((t) => t.id !== args.id);
          return;
        }
        return {};
      },
    },
  };
}
export async function exercise(page, mode, snap) {
  const role = (role, name) => page.getByRole(role, { name, exact: true });
  const button = (name) => role("button", name);
  const dialog = page.getByRole("dialog");
  const noOverflow = async () =>
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  if (mode === "setup") {
    const setup = page.locator("[data-cove-setup]");
    await setup.waitFor();
    assert.equal(await page.locator("[data-config-view-panel]:visible").count(), 0);
    await noOverflow();
    await snap("first-run");
    await setup.locator("input").fill("mock-setup-only");
    await button("先用原生直连").click();
    await setup.waitFor({ state: "hidden" });
    assert.equal(await setup.locator("input").inputValue(), "");
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("set_cove_key")), false);
    await snap("preferences");
    await page.reload();
    await setup.waitFor();
    await setup.locator("input").fill("mock-setup-only");
    await button("保存并选择模型").click();
    await dialog.locator("[data-rt=fetch]").waitFor();
    assert.equal(await setup.locator("input").inputValue(), "");
    assert.equal(await page.evaluate(() => window.agentTest.routing.globalKey), true);
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("apply_application")), false);
    await button("获取列表").click();
    await dialog.locator("[name=incoming][value=editor]").check();
    await button("加入候选").click();
    await page.locator('[data-candidate="editor"]').waitFor();
    return;
  }
  if (mode === "modes") {
    assert.equal(await page.locator('[data-config-view="upstreams"]').count(), 0);
    await page.locator('[data-config-view="settings"][role=tab]').click();
    await button("设置 AI Cove 全局密钥").click();
    await snap("key");
    await dialog.locator("[name=apiKey]").fill("demo-global");
    await button("保存密钥").click();
    await dialog.waitFor({ state: "hidden" });
    await page.locator('[data-config-view="agents"][role=tab]').click();
    const agy = page.locator("[data-client=agy]");
    assert.match(await agy.innerText(), /Google 官方登录/);
    assert.equal(await agy.locator("[data-rt=direct]").getAttribute("aria-pressed"), "true");
    await agy.locator("[data-rt=managed]").click();
    await dialog.getByText(/Google 官方登录/).waitFor();
    await button("取消").click();
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("set_agent_mode")), false);
    const mcode = page.locator('[data-client="mcode"]');
    await mcode.locator("[data-rt=key]").click();
    await dialog.getByText(/迁入专属密钥/).waitFor();
    await snap("agent-key");
    await button("改用全局密钥").click();
    await button("改用全局密钥").click();
    await dialog.waitFor({ state: "hidden" });
    assert.equal(
      await page.evaluate(() => window.agentTest.routing.agents.find((a) => a.id === "mcode").keySource),
      "global",
    );
    await mcode.locator("[data-rt=key]").click();
    await dialog.locator("[name=apiKey]").fill("demo-per-agent");
    await button("保存密钥").click();
    await mcode.locator('[data-rt=key][aria-label*="专属密钥"]').waitFor();
    await mcode.locator("[data-rt=managed]").click();
    await button("开启 Turbo 接管").click();
    await mcode.locator('[data-rt=managed][aria-pressed="true"]').waitFor();
    await mcode.locator("[data-rt=direct]").click();
    await snap("direct");
    await button("切回原生直连").click();
    await mcode.locator('[data-rt=direct][aria-pressed="true"]').waitFor();
    await mcode.locator("[data-rt=providers]").click();
    await button("加入 2 个新候选").click();
    await dialog.waitFor({ state: "hidden" });
    await page.locator('[data-config-view="catalog"][role=tab]').click();
    const model = page.locator('[data-candidate="hy4-flash"]');
    await model.locator("[data-rt=edit]").click();
    assert.equal(await dialog.locator("[name=apiFormat]").inputValue(), "openai_chat");
    await dialog.locator('[data-model-context-preset="256000"]').click();
    await dialog.locator('[data-model-effort="high"]').check();
    await dialog.locator('[data-model-field="reasoning-effort"]').selectOption("high");
    await button("撤销修改").click();
    assert.equal(await dialog.locator("[name=contextWindow]").inputValue(), "");
    await dialog.locator("[name=contextWindow]").fill("64000");
    await dialog.locator('[data-model-effort="high"]').check();
    await dialog.locator('[data-model-field="reasoning-effort"]').selectOption("high");
    await noOverflow();
    await button("保存候选").click();
    await dialog.waitFor({ state: "hidden" });
    const edited = await page.evaluate(() =>
      window.agentTest.routing.catalog.models.find((m) => m.rawModelId === "hy4-flash"),
    );
    assert.equal(edited.contextWindow, 64000);
    assert.equal(edited.reasoning, "high");
    assert.deepEqual(edited.reasoningLevels, ["high"]);
    return;
  }
  await page.locator('[data-candidate="writer"]').waitFor();
  const catalog = page.locator("[data-routing-catalog]");
  const writer = catalog.locator('[data-candidate="writer"]');
  assert.ok(await writer.evaluate((row) => row.matches(".b-model-catalog__list > .b-model-row")));
  assert.equal(await catalog.locator("select, [data-model-visibility-toggle], [data-pick]").count(), 0);
  assert.ok(await writer.locator(".b-model-row__drag svg").isVisible());
  assert.ok(await writer.locator(".b-model-row__copy-action").isVisible());
  assert.ok(await writer.locator(".b-model-row__delete svg").isVisible());
  const editEndpoint = async (name, format) => {
    await button("编辑 " + name).click();
    await dialog.locator('[name="apiFormat"]').selectOption(format);
    await button("保存候选").click();
    await dialog.waitFor({ state: "hidden" });
  };
  await snap("catalog");
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
  if (mode === "shell") {
    await button("复制 writer").click();
    assert.equal(await dialog.locator('[name="apiFormat"]').inputValue(), "openai_responses");
    await dialog.locator('[name="rawModelId"]').fill("writer-copy");
    await dialog.locator('[name="displayName"]').fill("Copy");
    await button("保存候选").click();
    const copy = catalog.locator('[data-candidate="writer-copy"]');
    await copy.waitFor();
    await copy.locator("[data-move]").press("ArrowUp");
    await page.waitForFunction(() => window.agentTest.routing.catalog.models[1].rawModelId === "writer-copy");
    await button("移除 Copy").click();
    await button("移除候选").click();
    await copy.waitFor({ state: "detached" });
    await writer.locator("[data-move]").dragTo(catalog.locator('[data-candidate="reviewer"]'));
    await page.waitForFunction(() => window.agentTest.routing.catalog.models[0].rawModelId === "reviewer");
    await button("编辑 writer").click();
    await dialog.locator("[name=apiFormat]").selectOption("anthropic");
    await snap("edit");
    await button("取消").click();
    assert.equal(
      await page.evaluate(() => window.agentTest.routing.catalog.models[1].apiFormat),
      "openai_responses",
    );
    await page.locator('[data-config-view="catalog"][role=tab]').press("ArrowRight");
    await page.locator("[data-routing-agents] .rt-agent").first().waitFor();
    const list = page.locator("[data-routing-agents] .rt-agent");
    assert.deepEqual(await list.locator(".rt-name b").allTextContents(), [
      "Codex",
      "Pi",
      "MiniMax Code",
      "DeepSeek Harness",
      "Antigravity",
    ]);
    assert.equal(await list.locator("img").count(), 5);
    await list.locator("img").evaluateAll((images) => Promise.all(images.map((image) => image.decode())));
    await snap("agents");
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("list_client_providers")), false);
    await page.locator('[data-client="dsh"] [data-rt="providers"]').click();
    await dialog.getByText("AI Cove Anthropic", { exact: true }).waitFor();
    assert.equal(await dialog.locator(".rt-provider").count(), 3);
    await snap("providers");
    await dialog.getByRole("button", { name: "选择模型" }).click();
    await dialog.getByText("为 DeepSeek Harness 选择模型").waitFor();
    await page.keyboard.press("Escape");
    await button("管理智能体").click();
    const apps = dialog.locator("[data-visible-agent]");
    assert.equal(await apps.count(), 19);
    assert.equal(await dialog.locator("img").count(), 19);
    await dialog.locator("img").evaluateAll((images) => Promise.all(images.map((image) => image.decode())));
    await snap("app-picker");
    for (const id of ["codex", "pi", "mcode", "agy"])
      await dialog.locator(`[data-visible-agent="${id}"]`).uncheck();
    assert.ok(await dialog.locator('[data-visible-agent="dsh"]').isDisabled());
    await button("取消").click();
    assert.equal(await list.count(), 5);
    await page.evaluate(() => {
      window.agentTest.routing.agents.find((app) => app.id === "omp").installed = true;
    });
    await button("重新检测").click();
    await button("管理智能体").click();
    await button("全选").click();
    assert.equal(await dialog.locator("[data-visible-agent]:checked").count(), 19);
    await button("只选已检测").click();
    assert.equal(await dialog.locator("[data-visible-agent]:checked").count(), 6);
    await dialog.locator('[data-visible-agent="agy"]').uncheck();
    await button("保存选择").click();
    await dialog.waitFor({ state: "hidden" });
    await button("重新检测").click();
    assert.deepEqual(await list.locator(".rt-name b").allTextContents(), [
      "Codex",
      "Pi",
      "MiniMax Code",
      "DeepSeek Harness",
      "Oh My Pi",
    ]);
    assert.match(await list.last().innerText(), /已安装/);
    assert.equal(await page.locator("[data-live-agent] option[value=agy]").count(), 0);
    assert.equal(await page.locator('[data-filter="agent"] option[value=dsh]').count(), 1);
    await page.locator('[data-config-view="catalog"][role=tab]').click();
    await button("应用到智能体").click();
    await role("checkbox", "选择 reviewer").check();
    await button("下一步").click();
    assert.equal(await dialog.locator("[data-choose-agent]").count(), 5);
    assert.equal(await dialog.locator("[data-agent=agy]").count(), 0);
    await dialog.locator("[data-agent=dsh] [data-choose-agent]").check();
    assert.equal(await dialog.locator("[data-agent=dsh] [name=defaultId]").count(), 0);
    await button("预览变更").click();
    await dialog.getByText(/cordis.patch.yml/).waitFor();
    await page.keyboard.press("Escape");
    await page.locator('[data-config-view="agents"][role=tab]').click();
    await page.evaluate(() => {
      window.agentTest.routing.agents.find((a) => a.id === "codex").error = "Permission denied (os error 13)";
    });
    await button("重新检测").click();
    await page.getByText(/没有权限访问配置/).waitFor();
    const detail = page.locator("[data-routing-agents] details");
    assert.equal(await detail.locator("code").isVisible(), false);
    await detail.locator("summary").click();
    assert.equal(await detail.locator("code").innerText(), "Permission denied (os error 13)");
    return;
  }
  await button("从上游发现").click();
  await button("获取列表").click();
  await dialog.locator('[value="editor"]').check();
  await button("加入候选").click();
  await page.locator('[data-candidate="editor"]').waitFor();
  await editEndpoint("editor", "openai_responses");
  await page.waitForFunction(
    () => window.agentTest.routing.catalog.models[2].apiFormat === "openai_responses",
  );
  await button("应用到智能体").click();
  await role("checkbox", "选择 writer").check();
  await role("checkbox", "选择 editor").check();
  await button("下一步").click();
  const codex = dialog.locator("[data-agent=codex]");
  await codex.locator("[data-choose-agent]").check();
  await codex.locator("summary").click();
  await codex.locator("[data-model-id=writer] [data-visible-model]").uncheck();
  await codex.locator("[data-model-id=editor] [data-window]").fill("64000");
  await codex.locator("[data-model-id=editor] [data-up]").click();
  await snap("codex-options");
  await button("预览变更").click();
  await button("确认应用").waitFor();
  assert.deepEqual(await page.evaluate(() => window.agentTest.codex.catalogOptions), [
    { id: "editor", window: 64000, visible: true },
    { id: "writer", window: null, visible: false },
  ]);
  assert.match(await dialog.innerText(), /隐藏/);
  await page.keyboard.press("Escape");
  await role("checkbox", "选择 editor").uncheck();
  await role("checkbox", "选择 reviewer").check();
  await button("下一步").click();
  for (const id of ["opencode", "pi"])
    await dialog.locator(`[data-agent="${id}"] [data-choose-agent]`).check();
  await dialog.locator("[data-role=plan]").selectOption("writer");
  await dialog.locator("[data-role=build]").selectOption("reviewer");
  await snap("roles");
  await button("预览变更").click();
  await button("确认应用").waitFor();
  assert.match(await dialog.innerText(), /chat\/completions/);
  assert.match(await dialog.innerText(), /responses/);
  assert.ok(!(await page.evaluate(() => window.agentTest.calls.includes("apply_application"))));
  await snap("preview");
  await button("返回调整").click();
  assert.equal(await dialog.locator("[data-role=plan]").inputValue(), "writer");
  assert.equal(await dialog.locator("[data-role=build]").inputValue(), "reviewer");
  assert.ok(await dialog.locator("[data-agent=pi] [data-choose-agent]").isChecked());
  await button("预览变更").click();
  await button("确认应用").click();
  if (mode === "conflict") {
    await dialog.getByText("文件在预览后被修改", { exact: false }).waitFor();
    assert.equal(await page.evaluate(() => window.agentTest.routing.targets.length), 1);
    await snap("conflict");
    await page.keyboard.press("Escape");
    await page.locator('[data-config-view="settings"][role=tab]').click();
    await button("设置 AI Cove 全局密钥").click();
    await dialog.locator("[name=apiKey]").fill("mock-only");
    await button("保存密钥").click();
    await dialog.getByText(/系统凭据库不可用/).waitFor();
    assert.equal(await dialog.locator("[name=apiKey]").inputValue(), "");
    await snap("locked");
    return;
  }
  await page.locator('[data-verify="pi"]').waitFor();
  await snap("agents");
  await page.locator('[data-config-view="catalog"][role=tab]').click();
  await editEndpoint("writer", "openai_chat");
  await page.waitForFunction(() => window.agentTest.routing.catalog.models[0].apiFormat === "openai_chat");
  await button("应用到智能体").click();
  await role("checkbox", "选择 writer").check();
  await button("下一步").click();
  await dialog.locator("[data-agent=pi] [data-choose-agent]").check();
  await button("预览变更").click();
  await button("确认应用").waitFor();
  assert.doesNotMatch(await dialog.innerText(), /v1\/responses/);
  await snap("single-update");
  await button("确认应用").click();
  await page.locator('[data-verify="pi"]').waitFor();
  assert.deepEqual(
    await page.evaluate(() =>
      Object.fromEntries(
        window.agentTest.routing.targets.map((t) => [
          t.id,
          t.selection.models.find((m) => m.rawModelId === "writer").apiFormat,
        ]),
      ),
    ),
    { pi: "openai_chat", opencode: "openai_responses" },
  );
  await page.locator("[data-rt=configure][data-id=opencode]").click();
  assert.equal(await dialog.locator("[data-model-id=writer] select").inputValue(), "saved");
  await page.keyboard.press("Escape");
  await page.locator("[data-rt=select-agent][data-id=pi]").click();
  await dialog.locator("[name=chosen][value=editor]").check();
  await button("下一步").click();
  await button("预览变更").click();
  assert.match(await dialog.innerText(), /editor/);
  await page.keyboard.press("Escape");
  await page.locator("[data-rt=release][data-id=pi]").click();
  const confirm = dialog.getByRole("button", { name: "解除接入" });
  assert.equal(await confirm.evaluate((el) => getComputedStyle(el).backgroundColor), "rgb(255, 123, 116)");
  await confirm.click();
  await page.waitForFunction(() => window.agentTest.routing.targets.length === 1);
  assert.equal(await page.evaluate(() => window.agentTest.routing.targets[0].id), "opencode");
  await page.locator('[data-config-view="catalog"][role=tab]').click();
  assert.equal(await button("Codex 目录设置").count(), 0);
  assert.equal(await page.locator("[data-model-editor-form]").count(), 1);
  await page.locator('[data-candidate="writer"]').waitFor();
}
