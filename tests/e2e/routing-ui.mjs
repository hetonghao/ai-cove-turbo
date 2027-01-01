import assert from "node:assert/strict";

// Only the desktop IPC boundary is simulated. No user files or remote credentials are used.
export function install(mode) {
  const references = mode === "references";
  const controls = mode === "controls" || mode === "batch" || references;
  const layout = mode === "layout" || controls;
  if (layout) mode = "traffic";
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
    visible: !["shell", "modes", "setup", "states", "actions"].includes(mode) || installed.includes(id),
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
    privateKeyFile: mode === "vault" || mode === "setup",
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
    if (!["shell", "modes", "states", "traffic", "actions", "transport", "efforts"].includes(mode)) continue;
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
        defaultModel: "gpt-6.2-sol",
        providers: [
          provider("AI Cove", {
            writer: "openai_responses",
            "gpt-6.2-sol": "openai_responses",
            "gpt-6.3-astra": "openai_responses",
            "gpt-6-luna": "openai_responses",
            "deepseek-v4.1-flash": "openai_chat",
            "hy4-flash": "openai_chat",
            "claude-sonnet-4-5": "anthropic",
          }),
        ],
      };
    if (app.id === "mcode") {
      app.keyImported = true;
      app.keySource = "agent";
      if (mode === "modes") {
        app.modeProblem =
          "MiniMax Code　~/.minimax/config.yaml　当前 YAML 使用了无法无损修改的结构，请保留原配置并使用仅导出";
        routing.problems["mcode-native"] = app.modeProblem;
      }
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
  if (mode === "efforts") {
    const id = "kimi-k3.2-flash";
    const pi = agents.find((app) => app.id === "pi").native.providers[0];
    pi.models.push(id);
    pi.formats[id] = "openai_chat";
    pi.reasoningByModel = { [id]: { reasoningLevels: ["minimal", "low", "medium", "high"], reasoning: null } };
    catalog.models.push({ ...row(id, "openai_chat"), source: "client", reasoningLevels: [], reasoning: null });
    const mcode = agents.find((app) => app.id === "mcode").native.providers[0];
    mcode.reasoningByModel = { "hy4-flash": { reasoningLevels: ["low", "high"], reasoning: "high" } };
  }
  if (mode === "states") {
    catalog.models[0].inputModalities = ["video", "text", "audio"];
    const mcode = agents.find((app) => app.id === "mcode").native.providers[0];
    for (let i = 1; i <= 12; i++) {
      const id = i === 12 ? "long-" + "model-".repeat(20) + "v2" : `model-${i}`;
      mcode.models.push(id);
      mcode.formats[id] = "openai_chat";
    }
    agents.find((app) => app.id === "agy").keySource = "agent";
  }
  const tickets = new Map();
  const calls = [];
  window.agentTest = { calls, routing };
  if (mode === "setup" && location.search.includes("saved=1")) {
    for (const id of ["pi", "codex", "agy", "gemini"]) {
      const client = agents.find((app) => app.id === id);
      client.keySource = "agent";
      client.keyImported = id === "pi";
    }
    agents.find((app) => app.id === "pi").native = { providers: [{ route: "turbo", models: ["writer"] }] };
  }
  const status = {};
  if (mode === "vault") {
    routing.vaultIssue = "migration";
    routing.migrationPending = 0;
    routing.endpoint = null;
    Object.assign(status, { serviceHealthy: false, vaultIssue: "migration" });
    window.agentTest.status = status;
    window.agentTest.deny = true;
  }
  if (mode === "actions") {
    routing.targets.push({
      id: "pi-user", version: "1", active: true,
      selection: { agent: "pi", upstreamId: "ai-cove", models: structuredClone(catalog.models), roles: {} },
    });
    Object.assign(status, { configState: "managed", codexState: "assigned" });
    window.agentTest.status = status;
  }
  let inventory;
  if (mode === "traffic") {
    // Hold the inventory until after the first traffic snapshot.
    inventory = new Promise((resolve) => {
      window.agentTest.showAgents = resolve;
    });
    const codex = ["gpt-6-luna", "gpt-6.2-sol", "gpt-6.3-astra", "gpt-6.1-terra"];
    catalog.models = [
      row(codex[0], "openai_responses"),
      row("deepseek-v4.1-flash", "openai_chat"),
      row("claude-sonnet-4-5", "anthropic"),
      row("gemini-2.5-flash", "gemini_native"),
      row("gpt-6.2-astra", "openai_responses"),
      row(codex[1], "openai_responses"),
      row("gpt-6.1-sol", "openai_responses"),
      row(codex[2], "openai_responses"),
      row(codex[3], "openai_responses"),
      row("gpt-6-sol", "openai_responses"),
      row("no-endpoint", null),
      row("blocked", "openai_responses"),
    ];
    const pi = { agent: "pi", apiFormat: "openai_chat", upstreamId: "ai-cove" };
    const common = {
      status: 200,
      path: "/v1/chat/completions",
      transport: "HTTP",
      route: "directHttp",
      result: "success",
      model: "deepseek-v4.1-flash",
      rawBytes: 2210000,
      sentBytes: 520000,
      reasoningEffort: "max",
      firstFrameMs: 430,
      durationMs: 2750,
    };
    Object.assign(status, {
      configState: "managed",
      codexState: "active",
      compressionEnabled: true,
      compressionVerified: true,
      provider: "ai-cove",
      directHttp: 5,
      hybridCapabilityHttp: 1,
      transportCapabilities: {
        "gpt-6.3-astra": { allowed: true, transport: "websocket", reasonCode: "ok" },
        "deepseek-v4.1-flash": { allowed: true, transport: "websocket", reasonCode: "ok" },
        blocked: { allowed: false, reasonCode: "model_not_allowed" },
      },
      recentRequests: [
        { origin: pi, compressed: true },
        {
          agent: "codex",
          path: "/v1/responses",
          model: "gpt-6.3-astra",
          compressed: true,
          route: "hybridCapabilityHttp",
        },
        { origin: pi, bodyBytes: 2210000 },
        { origin: { ...pi, agent: "dsh" }, compressed: false, rawBytes: 420, sentBytes: 420 },
        { origin: pi, status: 499, result: "error", compressed: true, failureStage: "clientClosed" },
        { model: "gpt-6.3-astra", compressed: false, rawBytes: 480, sentBytes: 480 },
      ].map((entry, i) => ({ ...common, ...entry, id: i + 1, timestampMs: Date.now() - 8000 * (6 - i) })),
    });
    window.agentTest.status = status;
  }
  if (layout) {
    Object.assign(status, { dockControlAvailable: true, codexState: "waiting_start" });
    for (const app of agents) {
      app.visible = app.installed;
      if (app.id === "mcode") app.native.providers[0].route = "turbo";
    }
    window.agentTest.showAgents();
  }
  if (controls) {
    status.catalog = { state: "owned", models: [], differenceCounts: { alpha: 1, beta: 1 } };
    window.agentTest.found = ["zeta", "gpt-10", "alpha-2", "deepseek-v4.1-flash", "gpt-6.2-sol", "gpt-5.2", "deepseek-v3", "alpha-11"];
  }
  for (const app of agents) {
    if (app.native && app.allowsDefault) {
      app.native.defaultChoices = [...new Set(app.native.providers.flatMap((provider) => provider.models))];
    }
  }
  if (references) {
    const pi = agents.find((app) => app.id === "pi").native;
    pi.missingDefault = true;
    pi.providers[0].models = ["gpt-6-luna", "deepseek-v4.1-flash", "hy4-flash", "writer"];
    pi.defaultChoices = [...pi.providers[0].models];
    agents.find((app) => app.id === "codex").native.review = "gpt-6.3-astra";
  }
  const referenceRows = (app, ids) => {
    if (!references) return [];
    const native = app.native;
    // The desktop command returns eligible options in candidate order.
    const choices = app.id === "codex" ? ["gpt-6-luna", "gpt-6.1-terra"]
      : native.providers[0].models.filter((id) => !ids.includes(id));
    const items = [["defaultModel", "默认模型"], ["review", "审查模型"]];
    return items.filter(([key]) => ids.includes(native[key])).map(([key, label]) => ({
      key: app.id + "-" + key, label, modelId: native[key], choices,
      missing: key === "defaultModel" && !!native.missingDefault, scope: "客户端原有配置",
    }));
  };
  function changeReferences(app, replacements) {
    for (const field of ["defaultModel", "review"]) {
      const replacement = replacements?.[app.id + "-" + field];
      if (replacement) app.native[field] = replacement;
    }
    if (replacements?.[app.id + "-defaultModel"]) app.native.missingDefault = false;
  }
  window.__TAURI__ = {
    core: {
      async invoke(command, args) {
        calls.push(command);
        if (controls && command === "check_for_updates") {
          if (window.agentTest.offerUpdate) Object.assign(status, { updateState: "available", updateMessage: "可以更新到 Turbo 2.5.0" });
          return structuredClone(status);
        }
        if (controls && command === "get_catalog_differences") {
          const difference = [{ field: "display_name", local: "显示名称", codex: "新名称" }];
          return { revision: "fixture", rootAvailable: true, models: { alpha: difference, beta: difference } };
        }
        if (command === "get_app_status")
          return {
            serviceHealthy: true,
            configState: "blocked",
            codexState: "unavailable",
            configMessage: "未检测到 Codex",
            endpoint: routing.endpoint + "/v1",
            upstream: "https://api.ai-cove.com/v1",
            ...structuredClone(status),
          };
        if (command === "choose_context_window" && mode === "actions") {
          if (args.expectedWindow !== status.catalog.context.globalWindow) throw Error("窗口已变化");
          status.catalog.context = args.perModel ? { mode: "perModel" } : { mode: "global", globalWindow: args.expectedWindow };
          if (args.perModel) status.catalog.state = "owned";
          status.catalog.restartRequired = args.perModel;
          return structuredClone(status.catalog);
        }
        if (command === "codex_desktop_running") return Boolean(window.agentTest.desktopRunning);
        if (command === "restart_codex") {
          if (!window.agentTest.desktopRunning) throw Error("Codex 桌面端未运行，未执行重启。");
          if (window.agentTest.restartFails) throw Error("Codex Desktop 未能退出，请稍后重试");
          return;
        }
        if (command === "get_skills") return { skills: [], catalogState: "fresh" };
        if (command === "unlock_routing_vault") {
          if (window.agentTest.deny) throw Error("已取消钥匙串授权");
          if (routing.vaultIssue === "migration" && routing.migrationPending === 0) {
            routing.migrationPending = 2;
            return;
          }
          if (routing.vaultIssue === "migration" && --routing.migrationPending > 0) return;
          routing.endpoint = "http://127.0.0.1:44175";
          routing.vaultIssue = null;
          Object.assign(status, { vaultIssue: null, serviceHealthy: true, configState: "managed" });
          return;
        }
        if (command === "get_routing_state") {
          if (inventory) await inventory;
          if (args?.rescan) window.agentTest.rescans = (window.agentTest.rescans || 0) + 1;
          return structuredClone(routing);
        }
        if (command === "set_agent_mode") {
          const client = agents.find((a) => a.id === args.agent);
          if (args.managed && client.modeProblem) throw Error(client.modeProblem);
          delete client.modeProblem;
          delete routing.problems[args.agent + "-native"];
          for (const row of client.native.providers) row.route = args.managed ? "turbo" : "direct";
          return;
        }
        if (command === "export_application") {
          window.agentTest.export = args;
          return [
            {
              path: paths[args.request.agent][0],
              content:
                "custom_provider:\n  turbo-chat:\n    options:\n      baseURL: http://127.0.0.1:44175/v1\n      apiKey: YOUR_API_KEY\n    models: { hy4-flash: {} }\n",
            },
          ];
        }
        if (command === "finish_setup") {
          routing.setupRequired = false;
          return;
        }
        if (command === "setup_and_discover") {
          if (window.agentTest.locked) throw Error("系统凭据库不可用，请解锁后重试");
          if (args.agent ? args.apiKey !== null : args.apiKey !== "mock-setup-only") throw Error("密钥来源错误");
          window.agentTest.setupAgent = args.agent;
          routing.globalKey = true;
          routing.setupRequired = false;
          return window.agentTest.discoveryFails
            ? { discovery: null, error: "上游暂时不可用" }
            : { discovery: { models: [row("editor", "openai_chat")], truncated: false }, error: null };
        }
        if (command === "use_agent_key_as_global") {
          window.agentTest.copied = args;
          if (window.agentTest.locked) throw Error("系统凭据库不可用，请解锁后重试");
          routing.globalKey = true;
          routing.setupRequired = false;
          return;
        }
        if (command === "set_cove_key") {
          if (mode === "conflict") throw Error("系统凭据库不可用");
          if (args.agent) {
            const app = agents.find((a) => a.id === args.agent);
            app.keySource = args.apiKey ? "agent" : routing.globalKey ? "global" : "none";
            app.keyImported = false;
            if (app.id === "codex") app.nativeVersion = args.apiKey ? "dedicated" : "global";
          } else {
            routing.globalKey = Boolean(args.apiKey);
            if (routing.globalKey) routing.setupRequired = false;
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
        if (command === "discover_models") {
          if (args?.agent || !routing.globalKey) throw Error("只允许使用全局密钥");
          window.agentTest.discovery = args;
          if (args?.authorize) window.agentTest.authorizations = (window.agentTest.authorizations || 0) + 1;
          if (window.agentTest.requiresAccess) {
            if (!args?.authorize || window.agentTest.deny) throw "GLOBAL_KEY_ACCESS_REQUIRED";
            window.agentTest.requiresAccess = false;
          }
          if (controls) return { models: window.agentTest.found.map((id) => row(id, id.startsWith("gpt") ? "openai_responses" : "openai_chat")) };
          return { models: [row("editor", "openai_chat"), row("writer", "openai_chat")], truncated: false };
        }
        if (command === "save_candidates") {
          catalog.revision++;
          catalog.models = args.models.map((m) => ({ ...m, candidateId: m.candidateId || m.rawModelId }));
          return;
        }
        if (command === "preview_candidate_removal") {
          const ticket = String(calls.length);
          const changes = {};
          for (const app of agents) {
            const linked = args.candidateIds.filter((id) => app.native?.providers.some((p) => p.models.includes(id)) ||
              (references && app.native?.defaultModel === id));
            if (!linked.length) continue;
            if (window.agentTest.previewIssue === app.id) {
              changes[app.id] = { models: [], blocked: {}, files: [], issue: "YAML 配置格式不兼容，已保留原文件" };
              continue;
            }
            const refs = referenceRows(app, args.candidateIds);
            const protectedIds = references ? refs.filter((r) => !args.replacements?.[r.key]).map((r) => r.modelId) : [app.native.defaultModel];
            const models = linked.filter((id) => !protectedIds.includes(id));
            const blocked = Object.fromEntries(linked.filter((id) => protectedIds.includes(id)).map((id) => [id, "默认模型或角色仍在使用这个模型。"]));
            changes[app.id] = { models, blocked, references: refs, client: Boolean(models.length), release: false, files: models.length ? app.paths : [] };
          }
          tickets.set(ticket, { ...args, changes });
          return { ticket, agents: changes };
        }
        if (command === "apply_candidate_removal") {
          const pending = tickets.get(args.ticket);
          tickets.delete(args.ticket);
          if (catalog.revision !== pending.revision) throw "预览后配置已变化，请重新预览。";
          window.agentTest.syncedAgents = args.agents;
          for (const id of args.agents) {
            const { models } = pending.changes[id];
            changeReferences(agents.find((a) => a.id === id), pending.replacements);
            for (const p of agents.find((a) => a.id === id).native.providers)
              p.models = p.models.filter((model) => !models.includes(model));
          }
          catalog.models = catalog.models.filter((row) => !pending.candidateIds.includes(row.candidateId));
          catalog.revision++;
          return;
        }
        if (command === "preview_default_model") {
          const ticket = String(calls.length);
          tickets.set(ticket, args);
          return { ticket, files: ["~/.pi/agent/settings.json"], previousDefault: agents.find((a) => a.id === args.agent).native?.defaultModel };
        }
        if (command === "apply_default_model") {
          const { agent, modelId } = tickets.get(args.ticket);
          tickets.delete(args.ticket);
          Object.assign(agents.find((a) => a.id === agent).native, { defaultModel: modelId, missingDefault: false });
          return;
        }
        if (command === "preview_model_removal") {
          const { agent, modelId, targetId } = args;
          const client = agents.find((a) => a.id === agent);
          const selection = routing.targets.find((t) => t.id === targetId)?.selection;
          const refs = referenceRows(client, [modelId]);
          if (refs.some((r) => !args.replacements?.[r.key]))
            return { ticket: "", references: refs, files: [], entries: 0, release: false };
          if (!references && !selection && client.native.defaultModel === modelId)
            throw Error("默认模型或角色仍在使用这个模型。请先在客户端更换引用，再重新检测。");
          const ticket = String(calls.length);
          tickets.set(ticket, args);
          const repair = references && client.native.missingDefault && modelId === client.native.defaultModel;
          return { ticket, references: refs, files: repair ? ["~/.pi/agent/settings.json"] : paths[agent], entries: repair ? 0 : 1, release: selection?.models.length === 1 };
        }
        if (command === "apply_model_removal") {
          const { agent, modelId, targetId, replacements } = tickets.get(args.ticket);
          tickets.delete(args.ticket);
          if (window.agentTest.stale) throw Error("预览后配置已变化，请重新预览。");
          changeReferences(agents.find((a) => a.id === agent), replacements);
          if (targetId) {
            const selection = routing.targets.find((t) => t.id === targetId).selection;
            selection.models = selection.models.filter((m) => m.rawModelId !== modelId);
            routing.targets = routing.targets.filter((t) => t.selection.models.length);
          } else {
            for (const p of agents.find((a) => a.id === agent).native.providers)
              p.models = p.models.filter((id) => id !== modelId);
          }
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
  const rescan = async () => {
    await button("管理智能体").click();
    await button("重新检测").click();
    await button("取消").click();
  };
  const manage = (id) => page.locator(`[data-client="${id}"] [data-rt=manage]`).click();
  const noOverflow = async () => {
    const overflow = await page.evaluate(() =>
      [
        document.documentElement,
        ...document.querySelectorAll(
          "dialog[open], dialog[open] .rt-body, dialog[open] [role=tabpanel], dialog[open] .b-model-editor__body, [data-routing-agents], [data-routing-notice], [data-routing-catalog] .b-model-catalog__toolbar, [data-candidate]",
        ),
      ]
        .filter((el) => el.clientWidth && el.scrollWidth > el.clientWidth + 1)
        .map((el) => [el.dataset.candidate || el.className || el.tagName, el.scrollWidth, el.clientWidth]),
    );
    assert.deepEqual(overflow, []);
  };
  if (mode === "vault") {
    const panel = page.locator("[data-vault-access]");
    const calls = () => page.evaluate(() => window.agentTest.calls.filter((c) => c === "unlock_routing_vault").length);
    await panel.getByText("迁移旧版密钥").waitFor();
    await panel.getByText(/迁移旧版主密钥/).waitFor();
    await noOverflow();
    await snap("migration");
    assert.equal(await calls(), 0);
    await button("授权迁移").click();
    await page.getByText("已取消钥匙串授权").waitFor();
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    assert.equal(await calls(), 1);
    await page.evaluate(() => { window.agentTest.deny = false; });
    await button("授权迁移").click();
    await panel.getByText(/还有 2 项/).waitFor();
    assert.equal(await calls(), 2);
    await button("授权迁移一项").click();
    await panel.getByText(/还有 1 项/).waitFor();
    assert.equal(await calls(), 3);
    await button("授权迁移一项").click();
    await panel.waitFor({ state: "hidden" });
    await page.evaluate(() => {
      window.agentTest.status.vaultIssue = "invalid";
      window.agentTest.routing.vaultIssue = "invalid";
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await button("重试读取").waitFor();
    assert.doesNotMatch(await panel.innerText(), /钥匙串|解锁|授权/);
    await noOverflow();
    await snap("invalid");
    assert.equal(await calls(), 4);
    await button("重试读取").click();
    await panel.waitFor({ state: "hidden" });
    assert.equal(await calls(), 5);
    await page.locator('[data-config-view="catalog"][role=tab]').click();
    await page.evaluate(() => { window.agentTest.requiresAccess = true; });
    await button("从上游发现").click();
    await dialog.getByText("未能读取全局密钥。").waitFor();
    assert.doesNotMatch(await dialog.innerText(), /钥匙串|授权读取|解锁/);
    await page.evaluate(() => { window.agentTest.requiresAccess = false; });
    await button("重试读取").click();
    await dialog.locator("[data-found] .rt-pick").first().waitFor();
    assert.equal(await page.evaluate(() => window.agentTest.authorizations), undefined);
    assert.equal(await calls(), 5);
    return;
  }
  if (mode === "efforts") {
    const id = "kimi-k3.2-flash";
    const levels = ["minimal", "low", "medium", "high"];
    const checkEditor = async (name, expected, preferred) => {
      await button("编辑 " + name).click();
      const inputs = dialog.locator("[data-model-effort]:checked");
      assert.deepEqual(await inputs.evaluateAll((rows) => rows.map((el) => el.dataset.modelEffort)), expected);
      assert.equal(await dialog.locator('[data-model-field="reasoning-effort"]').inputValue(), preferred);
      assert.equal(await dialog.locator("[name=apiFormat]").inputValue(), "openai_chat");
      await noOverflow();
    };
    await checkEditor(id, levels, "");
    await snap("existing-pi");
    await button("取消").click();
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("save_candidates")), false);
    await page.evaluate(() => { window.agentTest.routing.catalog.models.pop(); });
    await page.locator('[data-config-view="agents"][role=tab]').click();
    await manage("pi");
    await button("将 " + id + " 加入候选").click();
    await dialog.locator('[data-configured-model="kimi-k3.2-flash"] .rt-added').waitFor();
    await button("完成").click();
    await manage("mcode");
    await button("加入 2 个新候选").click();
    await dialog.locator(".rt-added").first().waitFor();
    await button("完成").click();
    await page.locator('[data-config-view="catalog"][role=tab]').click();
    await checkEditor(id, levels, "");
    await snap("new-pi");
    await button("保存候选").click();
    await checkEditor(id, levels, "");
    await button("取消").click();
    await checkEditor("hy4-flash", ["low", "high"], "high");
    await snap("bulk-minimax");
    await button("保存候选").click();
    await checkEditor("hy4-flash", ["low", "high"], "high");
    return;
  }
  const selectAgent = async (select, value) => {
    await page.mouse.move(0, 0);
    const trigger = select.locator("+ .rt-agent-filter");
    await trigger.click();
    const options = page.locator("#rt-agent-options");
    const text = await select.locator('option[value="' + value + '"]').textContent();
    await options.getByRole("option", { name: text, exact: true }).click();
    assert.equal(await select.inputValue(), value);
    assert.equal(await trigger.innerText(), text);
    assert.equal(await trigger.getAttribute("aria-expanded"), "false");
    if (value && !["all", "unused"].includes(value)) {
      assert.equal(await trigger.locator("img").getAttribute("data-brand"), value);
    }
  };
  if (mode === "traffic") {
    const requests = page.locator("[data-request-stream] tr");
    const filter = page.locator("[data-live-agent]");
    await requests.nth(5).waitFor();
    await page.evaluate(() => window.agentTest.showAgents());
    await requests.first().locator('img[data-brand="pi"]').waitFor();
    assert.equal(await requests.nth(1).locator("img").getAttribute("alt"), "Codex");
    assert.equal(await requests.nth(5).locator("svg[aria-label=来源未识别]").count(), 1);
    assert.equal(await requests.first().locator("td").nth(2).innerText(), "deepseek-v4.1-flash · max");
    assert.deepEqual(await requests.locator(".c-transport > .c-transport__detail").allInnerTexts(), [
      "压缩 HTTP",
      "压缩 HTTP",
      "压缩 HTTP",
      "HTTP",
      "压缩 HTTP · 请求已取消",
      "HTTP",
    ]);
    await noOverflow();
    await snap("live");
    assert.equal(await page.locator('[data-state="provider"]').innerText(), "AI Cove");
    const liveFilter = role("combobox", "筛选实时智能体");
    assert.equal(await liveFilter.innerText(), "全部智能体");
    assert.equal(await filter.locator('option[value="manual"]').count(), 0);
    await liveFilter.press("ArrowDown");
    const menu = page.locator("#rt-agent-options");
    await menu.waitFor();
    assert.equal(await menu.locator("img").count(), 14);
    assert.ok(await menu.evaluate((node) => {
      const box = node.getBoundingClientRect();
      return box.left >= 0 && box.right <= innerWidth && box.top >= 0 && box.bottom <= innerHeight;
    }));
    await snap("live-picker");
    await liveFilter.press("End");
    await liveFilter.press("Escape");
    assert.equal(await filter.inputValue(), "all");
    await liveFilter.press("Enter");
    await liveFilter.press("ArrowDown");
    await liveFilter.press("Enter");
    assert.equal(await filter.inputValue(), "codex");
    assert.equal(await requests.count(), 1);
    for (const [agent, count] of [
      ["codex", 1],
      ["pi", 3],
      ["all", 6],
    ]) {
      await selectAgent(filter, agent);
      assert.equal(await requests.count(), count);
    }
    await requests.first().locator(".c-request-model").focus();
    await page.locator("#request-detail-1").getByText("Pi", { exact: true }).waitFor();
    await page.keyboard.press("Escape");
    await page.evaluate(() => {
      const recent = window.agentTest.status.recentRequests;
      recent.push({
        ...recent[1], id: 7, timestampMs: Date.now(), status: 502, result: "error",
        failureStage: "write", firstFrameMs: null, durationMs: 41900,
      });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await requests.getByText("压缩 HTTP · 网络异常", { exact: true }).focus();
    const networkDetail = page.locator("#request-detail-7");
    await networkDetail.waitFor();
    const detailBox = await networkDetail.boundingBox();
    const viewport = page.viewportSize();
    assert.ok(detailBox.width >= 280 && detailBox.x >= 0 && detailBox.x + detailBox.width <= viewport.width);
    assert.ok(detailBox.y >= 0 && detailBox.y + detailBox.height <= viewport.height);
    assert.match(await networkDetail.innerText(), /请求体已压缩。发送请求或等待响应时出错/);
    assert.doesNotMatch(await networkDetail.innerText(), /上游返回状态码/);
    await noOverflow();
    await snap("codex-network");
    await page.keyboard.press("Escape");
    await page.locator('[data-tab="statistics"]').click();
    const stats = page.locator('[data-filter="agent"]');
    await selectAgent(stats, "dsh");
    await role("combobox", "筛选统计智能体").click();
    await snap("statistics-picker");
    await page.locator("#panel-statistics h1").click();
    await menu.waitFor({ state: "hidden" });
    await page.locator('[data-tab="config"]').click();
    await page.locator('[data-config-view="catalog"][role=tab]').click();
    const rowsInCatalog = page.locator("[data-candidate]");
    const endpoint = page.locator('[data-candidate-filter="endpoint"]');
    const agent = page.locator('[data-candidate-filter="agent"]');
    const search = page.locator("[data-search]");
    assert.equal(await agent.locator("option").last().innerText(), "未应用");
    const ids = () => rowsInCatalog.evaluateAll((rows) => rows.map((row) => row.dataset.candidate));
    await rowsInCatalog.first().waitFor();
    assert.equal(await rowsInCatalog.count(), 12);
    assert.equal(await rowsInCatalog.locator("[data-model-source]").count(), 0);
    assert.doesNotMatch((await rowsInCatalog.allInnerTexts()).join(" "), /AI Cove|HTTP/);
    assert.deepEqual(await rowsInCatalog.locator(".b-model-capability").evaluateAll((els) => els.map((el) => el.firstChild.textContent)), ["WS 可用", "不可用"]);
    assert.deepEqual(await rowsInCatalog.first().locator(".rt-used-by img").evaluateAll((els) => els.map((el) => el.alt)), ["Codex", "Pi"]);
    assert.equal(await rowsInCatalog.nth(1).locator(".rt-used-by img").count(), 2);
    await noOverflow();
    await snap("catalog");
    await rowsInCatalog.first().locator(".rt-used-by").focus();
    const usage = page.locator(".rt-usage-tooltip.is-visible");
    await usage.waitFor();
    assert.match(await usage.innerText(), /Codex、Pi/);
    await page.keyboard.press("Escape");
    await role("combobox", "按智能体筛选").click();
    await menu.waitFor();
    await snap("catalog-picker");
    await page.keyboard.press("Escape");
    await selectAgent(agent, "pi");
    await endpoint.selectOption("openai_responses");
    assert.deepEqual(await ids(), ["gpt-6-luna", "gpt-6.2-sol", "gpt-6.3-astra"]);
    await search.fill("6.2");
    assert.deepEqual(await ids(), ["gpt-6.2-sol"]);
    await noOverflow();
    await snap("filters");
    await button("批量操作").click();
    await button("全选").click();
    assert.equal(await page.locator("[data-pick]:checked").count(), 1);
    await button("取消").click();
    await endpoint.selectOption("gemini_native");
    assert.deepEqual(await ids(), []);
    await button("清除筛选").click();
    assert.equal(await rowsInCatalog.count(), 12);
    await selectAgent(agent, "unused");
    await endpoint.selectOption("unset");
    assert.deepEqual(await ids(), ["no-endpoint"]);
    await endpoint.selectOption("");
    await selectAgent(agent, "");
    await page.evaluate(() => {
      for (const app of window.agentTest.routing.agents.filter((a) => ["opencode", "openclaw", "grokbuild", "omp", "qoder"].includes(a.id))) {
        app.native = { providers: [{ models: ["gpt-6-luna"], route: "turbo" }] };
      }
    });
    await page.locator('[data-config-view="agents"][role=tab]').click();
    await page.locator('[data-config-view="catalog"][role=tab]').click();
    await rowsInCatalog.first().locator(".rt-more-4").waitFor({ state: "attached" });
    const iconCount = await rowsInCatalog.first().locator(".rt-used-by img:visible").count();
    assert.equal(await rowsInCatalog.first().locator('[class^="rt-more-"]:visible').innerText(), "+" + (6 - iconCount));
    await rowsInCatalog.first().locator(".rt-used-by").focus();
    await usage.waitFor();
    assert.match(await usage.innerText(), /OpenCode.*OpenClaw/);
    const modelBox = await rowsInCatalog.first().boundingBox();
    const namesBox = await usage.boundingBox();
    assert.ok(namesBox.y + namesBox.height <= modelBox.y || namesBox.y >= modelBox.y + modelBox.height);
    await noOverflow();
    await snap("usage");
    await page.keyboard.press("Escape");
    await page.locator('[data-config-view="agents"][role=tab]').click();
    assert.equal(await page.locator("[data-client]").count(), 14);
    assert.equal(await page.locator("[data-routing-agents] footer").count(), 0);
    const deferred = ["claude-desktop", "gemini", "copilot", "codebuddy", "qoder"];
    for (const id of deferred) {
      assert.equal(await page.locator('[data-client="' + id + '"], option[value="' + id + '"]').count(), 0);
    }
    await button("管理智能体").click();
    await button("保存选择").click();
    assert.equal(await page.evaluate((ids) => window.agentTest.routing.agents
      .filter((app) => ids.includes(app.id) && app.visible).length, deferred), 5);
    await manage("codex");
    const rows = (selector) => dialog.locator(selector + " code").allTextContents();
    const configured = await rows(".rt-configured");
    assert.deepEqual(configured, ["gpt-6-luna", "gpt-6.2-sol", "gpt-6.3-astra", "gpt-6.1-terra"]);
    await snap("codex");
    await dialog.locator("#rt-available-tab").click();
    const tabTop = async () => Math.round((await dialog.locator("#rt-available-tab").boundingBox()).y);
    const initialTop = await tabTop();
    const start = await rows("#rt-available");
    assert.equal(start.length, 8);
    assert.ok(start.every((id) => !configured.includes(id)));
    for (const id of ["gpt-6-sol", "gpt-6.2-astra"]) {
      await dialog.locator(`#rt-available input[value="${id}"]`).check();
    }
    const checkedModels = () =>
      dialog.locator("#rt-available input:checked").evaluateAll((boxes) => boxes.map((box) => box.value));
    assert.equal(await dialog.locator("[data-model-pane]").count(), 2);
    assert.deepEqual(await rows("#rt-available"), start);
    assert.deepEqual(await checkedModels(), ["gpt-6.2-astra", "gpt-6-sol"]);
    assert.equal(await dialog.locator("#rt-available-tab span").innerText(), "8");
    assert.ok(await button("下一步（2）").isEnabled());
    assert.equal(await tabTop(), initialTop);
    await noOverflow();
    await snap("available");
    await dialog.locator("#rt-available-tab").press("Home");
    assert.equal(await dialog.locator("#rt-configured-tab").getAttribute("aria-selected"), "true");
    assert.deepEqual(await rows(".rt-configured"), configured);
    await dialog.locator("#rt-configured-tab").press("End");
    assert.deepEqual(await checkedModels(), ["gpt-6.2-astra", "gpt-6-sol"]);
    await dialog.locator('#rt-available input[value="gpt-6.2-astra"]').uncheck();
    assert.deepEqual(await checkedModels(), ["gpt-6-sol"]);
    assert.ok(await button("下一步（1）").isEnabled());
    await dialog.locator('#rt-available input[value="gpt-6-sol"]').uncheck();
    assert.deepEqual(await rows("#rt-available"), start);
    assert.ok(await button("下一步").isDisabled());
    for (const id of ["gpt-6-sol", "gpt-6.2-astra"]) {
      await dialog.locator(`#rt-available input[value="${id}"]`).check();
    }
    await dialog.locator("[type=submit]").click();
    await dialog.getByText(/保留 Codex 已配置的模型/).waitFor();
    await button("预览变更").click();
    await button("确认应用").waitFor();
    const request = await page.evaluate(() => window.agentTest.codex);
    assert.equal(request.keepCodexModels, true);
    assert.deepEqual(request.modelIds, ["gpt-6.2-astra", "gpt-6-sol"]);
    return;
  }
  if (mode === "states") {
    const tab = (name) => page.locator(`[data-config-view="${name}"][role=tab]`).click();
    await button("编辑 writer").click();
    assert.equal(await dialog.locator("[name=inputs][value=video]").isChecked(), true);
    assert.equal(await dialog.locator("[name=inputs][value=image]").isChecked(), false);
    await noOverflow();
    await button("保存候选").click();
    await dialog.waitFor({ state: "hidden" });
    assert.deepEqual(await page.evaluate(() => window.agentTest.routing.catalog.models[0].inputModalities), [
      "video",
      "text",
      "audio",
    ]);
    const toast = page.locator("[data-routing-notice]");
    await toast.waitFor();
    await page.mouse.move(0, 0);
    await toast.waitFor({ state: "hidden", timeout: 7000 });
    await button("从上游发现").click();
    assert.equal(await dialog.locator("[name=credential]").count(), 0);
    await page.keyboard.press("Escape");
    await tab("agents");
    await manage("mcode");
    const rows = dialog.locator("[data-configured-model]");
    assert.equal(await rows.count(), 14);
    await noOverflow();
    await snap("minimax-14");
    await rows.last().locator('[data-rt="add-configured"]').click();
    assert.match(await rows.first().innerText(), /long-.*已在候选/s);
    await noOverflow();
    await dialog.getByText("配置来源与位置").click();
    await dialog.locator(".rt-provider").last().scrollIntoViewIfNeeded();
    await noOverflow();
    await snap("long-model");
    await button("完成").click();
    await page.evaluate(() => {
      window.agentTest.routing.catalog.models = [];
    });
    await rescan();
    await manage("pi");
    assert.equal(await rows.count(), 7);
    await dialog.locator("[data-model-pane=available]").click();
    await dialog.getByText(/添加模型候选后/).waitFor();
    await dialog.locator("[data-model-pane=available]").press("Home");
    await button("加入 7 个新候选").click();
    await dialog.locator(".rt-added").first().waitFor();
    assert.equal(await dialog.locator(".rt-added").count(), 7);
    assert.equal(await dialog.locator("[name=chosen]").count(), 0);
    await button("完成").click();
    await page.evaluate(() => {
      for (const app of window.agentTest.routing.agents) app.visible = app.id === "agy";
    });
    await tab("catalog");
    await button("批量操作").click();
    await role("checkbox", "选择 writer").check();
    await button("应用到智能体").click();
    await dialog.getByText("没有可分配的智能体").waitFor();
    await dialog.getByRole("button", { name: "管理智能体" }).click();
    assert.equal(await dialog.locator("[data-visible-agent]").count(), 14);
    assert.equal(
      await page.evaluate(() =>
        window.agentTest.calls.some((c) =>
          ["set_agent_mode", "set_cove_key", "apply_application"].includes(c),
        ),
      ),
      false,
    );
    return;
  }
  if (mode === "actions") {
    await page.locator('[data-config-view="settings"][role=tab]').click();
    assert.doesNotMatch(await page.locator('[data-config-view-panel="settings"]').innerText(), /重启|启动 Codex/);
    await page.locator('[data-tab="live"]').click();
    assert.doesNotMatch(await page.locator("#panel-live").innerText(), /重启|启动 Codex/);
    await page.locator('[data-tab="config"]').click();
    await page.locator('[data-config-view="agents"][role=tab]').click();
    const codexRow = page.locator('[data-client="codex"]');
    await codexRow.getByText("已接管", { exact: true }).waitFor();
    assert.doesNotMatch(await codexRow.innerText(), /重启|启动|HTTP/);
    await noOverflow();
    await snap("managed");
    await manage("codex");
    await dialog.getByText("尚未观察到当前接入的成功请求").waitFor();
    const restart = button("重启 Codex 桌面端");
    await page.waitForFunction(() => window.agentTest.calls.includes("codex_desktop_running"));
    assert.equal(await restart.count(), 0);
    await button("完成").click();
    await page.evaluate(() => {
      window.agentTest.desktopRunning = true;
      window.agentTest.restartFails = true;
      const now = Date.now();
      Object.assign(window.agentTest.status, { codexState: "active", websocketEnabled: true,
        recentRequests: [60, 50, 40, 30, 20, 10].map((age, id) => ({
          id, timestampMs: now - age * 1000, agent: "codex", path: "/v1/responses",
          route: "directHttp", model: "gpt-6.3-astra", result: "success", status: 200, transport: "HTTP",
        })),
      });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await manage("codex");
    await restart.waitFor();
    await dialog.getByText("已收到当前接入的成功请求").waitFor();
    assert.doesNotMatch(await codexRow.innerText(), /重启|启动|HTTP/);
    await noOverflow();
    await snap("desktop");
    await restart.click();
    await dialog.getByText(/未能退出/).waitFor();
    await page.evaluate(() => { window.agentTest.restartFails = false; });
    await restart.click();
    await dialog.getByText("Codex 桌面端已重启。").waitFor();
    await page.evaluate(() => { window.agentTest.desktopRunning = false; });
    await restart.click();
    await dialog.getByText(/桌面端未运行/).waitFor();
    await restart.waitFor({ state: "hidden" });
    await button("完成").click();
    assert.equal(await page.evaluate(() => window.agentTest.calls.filter((c) => c === "restart_codex").length), 3);
    await page.evaluate(() => {
      const request = { agent: "codex", path: "/v1/responses", route: "directHttp", timestampMs: Date.now(), model: "writer" };
      Object.assign(window.agentTest.status, { codexState: "active", recentRequests: [
        { ...request, id: 1, threadId: "desktop", status: 401, result: "error" },
        { ...request, id: 2, threadId: "t3", status: 200, result: "success" },
      ] });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    const codex = page.locator('[data-client="codex"]');
    await codex.getByText("认证失败", { exact: true }).waitFor();
    await codex.getByText(/401.*密钥/).waitFor();
    await noOverflow();
    await snap("codex-auth");
    await page.evaluate(() => {
      const recent = window.agentTest.status.recentRequests;
      recent.push({ ...recent[1], id: 3, threadId: "desktop", timestampMs: Date.now() });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await codex.getByText("已接管", { exact: true }).waitFor();
    const warning = codex.getByRole("button", { name: "Codex 上下文提示" });
    const panel = codex.getByRole("group", { name: "Codex 上下文设置" });
    await page.evaluate(() => {
      window.agentTest.status.catalog = {
        state: "external", context: { mode: "external", globalWindow: 600000 },
        models: [
          { slug: "another", contextWindow: 128000 },
          { slug: "gpt-6.3-astra", contextWindow: 872000, effectiveContextWindowPercent: 95 },
        ],
      };
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await warning.hover();
    await panel.waitFor();
    assert.match(await panel.innerText(), /872k.*600k/s);
    assert.match(await panel.innerText(), /828.4k.*570k/s);
    await noOverflow();
    await snap("context");
    await panel.getByRole("button", { name: "恢复按模型管理" }).click();
    await page.locator("[data-routing-notice]").getByText(/重新加载正在使用的 Codex 客户端/).waitFor();
    await codex.getByText("已接管", { exact: true }).waitFor();
    await panel.waitFor({ state: "hidden" });
    await warning.waitFor({ state: "hidden" });
    await page.evaluate(() => {
      const catalog = window.agentTest.status.catalog;
      catalog.context = { mode: "external", globalWindow: 400000 };
      catalog.models[1].effectiveContextWindowPercent = 90;
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await warning.focus();
    await panel.waitFor();
    await page.keyboard.press("Escape");
    await panel.waitFor({ state: "hidden" });
    await warning.hover();
    await panel.getByText(/784.8k.*360k/).waitFor();
    await panel.getByRole("button", { name: "保留全局设置" }).click();
    await warning.waitFor({ state: "hidden" });
    await page.evaluate(() => {
      window.agentTest.status.catalog.problem = { message: "已保留外部模型目录。", canRepair: false };
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await warning.hover();
    await panel.getByText("已保留外部模型目录。").waitFor();
    assert.equal(await panel.getByRole("button").count(), 0);
    await page.mouse.move(1, 1);
    await panel.waitFor({ state: "hidden" });
    await manage("codex");
    await dialog.locator("[data-rt=key]").click();
    await dialog.locator("[name=apiKey]").fill("mock-code-only");
    await button("保存密钥").click();
    const reloadNotice = page.locator("[data-routing-notice]").getByText(/重新加载正在使用的 Codex 客户端/);
    await reloadNotice.waitFor();
    await manage("codex");
    await dialog.locator("[data-rt=key]").click();
    await button("改用全局密钥").click();
    await button("改用全局密钥").click();
    await reloadNotice.waitFor();
    await page.evaluate(() => {
      window.agentTest.desktopRunning = true;
      window.agentTest.savedModels = window.agentTest.routing.catalog.models;
      window.agentTest.routing.catalog.models = [];
    });
    await rescan();
    await manage("codex");
    await restart.waitFor();
    await dialog.locator('[data-model-pane="available"]').click();
    await dialog.getByText("添加模型候选后，就能在这里选择。").waitFor();
    assert.equal(await restart.isVisible(), false);
    await dialog.locator('[data-model-pane="configured"]').click();
    await restart.waitFor();
    await button("完成").click();
    await page.evaluate(() => { window.agentTest.routing.catalog.models = window.agentTest.savedModels; });
    await rescan();
    await manage("pi");
    const removeDefault = button("从 Pi 移除 gpt-6.2-sol");
    await removeDefault.click();
    assert.equal(await page.locator("#routing-dialog[open][inert] [data-manager]").count(), 1);
    await dialog.getByText(/默认模型或角色仍在/).waitFor();
    assert.ok(await button("确认移除").isDisabled());
    await snap("protected");
    await page.keyboard.press("Escape");
    assert.ok(await removeDefault.evaluate((el) => el === document.activeElement));
    await button("从 Pi 移除 writer").click();
    await dialog.locator("[data-removal-preview] code").waitFor();
    assert.equal(await dialog.locator('[name=scope] option').count(), 2);
    await noOverflow();
    await snap("scope");
    const bubble = page.locator(".rt-removal-bubble");
    const checkBubble = async (id, placement) => {
      const layout = await bubble.evaluate((node, model) => {
        const r = node.getBoundingClientRect();
        const selector = '[data-rt="remove-configured"][data-id="' + model + '"]';
        const anchor = document.querySelector(selector).getBoundingClientRect();
        const tip = getComputedStyle(node, "::before");
        const above = node.dataset.placement === "above";
        return {
          width: r.width, height: r.height, placement: node.dataset.placement,
          fits: r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight,
          tip: tip.content !== "none" && parseFloat(tip.width) > 0,
          tipOffset: Math.abs(r.left + parseFloat(tip.left) - anchor.left - anchor.width / 2),
          gap: above ? anchor.top - r.bottom : r.top - anchor.bottom,
        };
      }, id);
      console.log("popconfirm", id, JSON.stringify(layout));
      assert.equal(layout.placement, placement);
      assert.ok(layout.fits && layout.tip && layout.tipOffset < 2 && layout.gap >= 8 && layout.gap <= 11);
      assert.ok(layout.width <= 300 && layout.height <= 220);
    };
    await checkBubble("writer", "below");
    await button("取消").click();
    const writer = button("从 Pi 移除 writer");
    assert.ok(await writer.evaluate((el) => el === document.activeElement));
    const key = await dialog.locator('[data-rt="key"]').boundingBox();
    await writer.click();
    await page.mouse.click(key.x + key.width / 2, key.y + key.height / 2);
    await bubble.waitFor({ state: "hidden" });
    assert.ok(await writer.evaluate((el) => el === document.activeElement));
    assert.equal(await page.locator(".rt-dialog[open]").count(), 1);
    const bottom = button("从 Pi 移除 claude-sonnet-4-5");
    await bottom.scrollIntoViewIfNeeded();
    const scroll = await dialog.locator("#rt-configured").evaluate((node) => node.scrollTop);
    await bottom.click();
    await bubble.locator("[data-removal-preview] code").waitFor();
    await snap("above");
    await checkBubble("claude-sonnet-4-5", "above");
    await page.keyboard.press("Escape");
    assert.equal(await dialog.locator("#rt-configured").evaluate((node) => node.scrollTop), scroll);
    assert.ok(await bottom.evaluate((el) => el === document.activeElement));
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("apply_model_removal")), false);
    await button("从 Pi 移除 writer").click();
    await dialog.locator("[name=scope]").selectOption("1");
    await page.evaluate(() => { window.agentTest.stale = true; });
    await button("确认移除").click();
    await dialog.getByText(/预览后配置已变化/).waitFor();
    await snap("stale");
    assert.ok(await button("确认移除").isDisabled());
    await page.evaluate(() => { window.agentTest.stale = false; });
    await button("重新预览").click();
    await button("确认移除").click();
    await button("从 Pi 移除 writer").waitFor();
    assert.equal(await page.evaluate(() => window.agentTest.routing.targets[0].selection.models.length), 2);
    await button("从 Pi 移除 writer").click();
    await dialog.getByText(/Turbo 手动分配/).waitFor();
    assert.equal(await dialog.locator('[name="scope"]').count(), 0);
    assert.equal(await page.locator('#routing-dialog [data-form-feedback]:visible').count(), 0);
    await snap("single");
    await checkBubble("writer", "below");
    await button("确认移除").click();
    await button("从 Pi 移除 reviewer").waitFor();
    assert.equal(await button("从 Pi 移除 writer").count(), 0);
    await dialog.locator("#rt-available-tab").click();
    await dialog.locator('[name="chosen"][value="writer"]').check();
    await dialog.locator("#rt-configured-tab").click();
    await button("从 Pi 移除 reviewer").click();
    await dialog.getByText(/最后一个模型/).waitFor();
    await page.keyboard.press("Escape");
    assert.equal(await dialog.locator('[name="chosen"][value="writer"]').isChecked(), true);
    await button("从 Pi 移除 reviewer").click();
    await dialog.getByText(/最后一个模型/).waitFor();
    await noOverflow();
    await snap("last-assignment");
    await checkBubble("reviewer", "below");
    await button("确认移除").click();
    await dialog.locator("#rt-available-tab").click();
    assert.equal(await dialog.locator('[name="chosen"][value="writer"]').isChecked(), true);
    assert.deepEqual(await dialog.locator("#rt-available code").allTextContents(), ["writer", "reviewer"]);
    assert.equal(await page.evaluate(() => window.agentTest.routing.targets.length), 0);
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("save_candidates")), false);
    await noOverflow();
    return;
  }
  if (mode === "setup") {
    const setup = page.locator("[data-cove-setup]");
    await setup.waitFor();
    assert.match(await setup.innerText(), /同一 macOS 用户下的程序可能读取主密钥/);
    assert.equal(await page.locator("[data-config-view-panel]:visible").count(), 0);
    await noOverflow();
    await snap("first-run");
    await setup.locator("input").fill("mock-setup-only");
    await button("先用原生直连").click();
    await setup.waitFor({ state: "hidden" });
    assert.equal(await setup.locator("input").inputValue(), "");
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("set_cove_key")), false);
    assert.ok(await page.locator("[data-routing-notice]").evaluate((notice) => {
      const bounds = notice.getBoundingClientRect();
      const controls = document.querySelectorAll(".b-version-bar__actions button, .b-config-view-tabs, .b-control");
      return [...controls].every((el) => {
        const r = el.getBoundingClientRect();
        return !r.width || r.right <= bounds.left || r.left >= bounds.right || r.bottom <= bounds.top || r.top >= bounds.bottom;
      });
    }));
    await snap("preferences");
    await page.reload();
    await setup.waitFor();
    await setup.locator("input").fill("mock-setup-only");
    await button("保存并选择模型").click();
    await dialog.locator("[data-rt=fetch]").waitFor();
    assert.equal(await setup.locator("input").inputValue(), "");
    assert.equal(await page.evaluate(() => window.agentTest.routing.globalKey), true);
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("apply_application")), false);
    await dialog.locator("[name=incoming][value=editor]").check();
    assert.equal(await page.evaluate(() => window.agentTest.setupAgent), null);
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("discover_models")), false);
    await button("加入候选").click();
    await page.locator('[data-candidate="editor"]').waitFor();
    await page.goto(new URL("/?tab=config&saved=1", page.url()).href);
    const source = setup.locator("[name=keySource]");
    await source.waitFor();
    assert.deepEqual(await source.locator("option").allTextContents(), ["手动填写", "Codex · 已保存", "Pi · 自动识别"]);
    await button("稍后设置").waitFor();
    await setup.locator("input").fill("mock-do-not-submit");
    await source.selectOption("pi");
    assert.equal(await setup.locator("input").inputValue(), "");
    assert.equal(await setup.locator("input").isDisabled(), true);
    await noOverflow();
    await snap("saved-keys");
    await page.evaluate(() => { window.agentTest.locked = true; });
    await button("保存并选择模型").click();
    await setup.getByText(/解锁后重试/).waitFor();
    assert.equal(await page.evaluate(() => window.agentTest.routing.globalKey), false);
    await page.evaluate(() => { window.agentTest.locked = false; });
    await button("保存并选择模型").click();
    await dialog.locator("[name=incoming]").first().waitFor();
    assert.equal(await page.evaluate(() => window.agentTest.setupAgent), "pi");
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("set_cove_key")), false);
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("discover_models")), false);
    await snap("global-discovery");
    assert.equal(await dialog.locator("[name=credential]").count(), 0);
    await button("获取列表").click();
    assert.equal(await page.evaluate(() => window.agentTest.discovery), undefined);
    await page.reload();
    await source.selectOption("codex");
    await page.evaluate(() => { window.agentTest.discoveryFails = true; });
    await button("保存并选择模型").click();
    await dialog.getByText(/全局密钥已保存.*上游暂时不可用/).waitFor();
    assert.equal(await page.evaluate(() => window.agentTest.setupAgent), "codex");
    assert.equal(await page.evaluate(() => window.agentTest.routing.globalKey), true);
    assert.deepEqual(await page.evaluate(() => window.agentTest.calls.filter((name) =>
      ["setup_and_discover", "use_agent_key_as_global", "set_cove_key", "discover_models"].includes(name))), ["setup_and_discover"]);
    await snap("discovery-retry");
    await button("获取列表").click();
    await dialog.locator("[name=incoming]").first().waitFor();
    assert.equal(await page.evaluate(() => window.agentTest.discovery), undefined);
    await button("取消").click();
    assert.equal(await setup.isVisible(), false);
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
    assert.match(await agy.innerText(), /已识别/);
    assert.doesNotMatch(await agy.innerText(), /已登录|官方登录|原生直连|密钥/);
    assert.equal(await agy.locator("button, a, input").count(), 0);
    assert.equal(
      await page.locator("[data-routing-agents] .rt-mode, [data-routing-agents] [data-rt=key]").count(),
      0,
    );
    const mcode = page.locator('[data-client="mcode"]');
    assert.match(await mcode.innerText(), /接管未完成/);
    assert.doesNotMatch(await mcode.innerText(), /登录|原生直连|YAML|config.yaml/);
    const previousNotice = page.locator("[data-routing-notice]");
    assert.ok(await previousNotice.evaluate((el) => el.hidden && el.inert));
    await previousNotice.waitFor({ state: "hidden", timeout: 1000 });
    await snap("minimax-list");
    await manage("mcode");
    await dialog.getByText("自动接管未完成").waitFor();
    assert.doesNotMatch(await dialog.innerText(), /已登录|原生直连|官方登录/);
    assert.equal(await dialog.locator(".rt-recovery details code").isVisible(), false);
    assert.equal(await dialog.locator("[data-configured-model]").count(), 2);
    await noOverflow();
    await snap("minimax-help");
    await button("重试接管").click();
    await button("开启 Turbo 接管").click();
    await dialog.getByText("自动接管未完成").waitFor();
    await dialog.getByRole("button", { name: "仅导出", exact: true }).click();
    await dialog
      .getByText(/YOUR_API_KEY/, { exact: false })
      .first()
      .waitFor();
    assert.equal(await page.evaluate(() => window.agentTest.export.fromClient), true);
    assert.match(await dialog.locator("pre").innerText(), /custom_provider/);
    await noOverflow();
    await snap("minimax-export");
    await button("返回").click();
    await dialog.locator(".rt-recovery summary").click();
    await button("复制配置路径").waitFor();
    await dialog.getByText("自动接管未完成").waitFor();
    assert.equal(
      await page.evaluate(() => window.agentTest.calls.filter((c) => c === "set_agent_mode").length),
      1,
    );
    assert.equal(
      await page.evaluate(() =>
        window.agentTest.calls.some((c) => ["save_candidates", "apply_application"].includes(c)),
      ),
      false,
    );
    await button("保留原配置").click();
    await button("保留原配置").click();
    await dialog.waitFor({ state: "hidden" });
    assert.match(await mcode.innerText(), /已检测到配置/);
    await manage("mcode");
    await dialog.locator("[data-rt=key]").click();
    await dialog.getByText(/迁入专属密钥/).waitFor();
    await snap("agent-key");
    await dialog.locator("[name=apiKey]").fill("mock-draft");
    await button("改用全局密钥").click();
    assert.equal(await page.locator(".rt-dialog[open]").count(), 3);
    await snap("clear-key");
    await page.keyboard.press("Escape");
    assert.equal(await dialog.locator("[name=apiKey]").inputValue(), "mock-draft");
    assert.ok(await button("改用全局密钥").evaluate((el) => el === document.activeElement));
    await button("改用全局密钥").click();
    await button("改用全局密钥").click();
    await dialog.waitFor({ state: "hidden" });
    assert.equal(
      await page.evaluate(() => window.agentTest.routing.agents.find((a) => a.id === "mcode").keySource),
      "global",
    );
    await manage("mcode");
    await dialog.locator("[data-rt=key]").click();
    await dialog.locator("[name=apiKey]").fill("demo-per-agent");
    await button("保存密钥").click();
    await manage("mcode");
    await dialog.locator('[data-rt=key][aria-label*="专属密钥"]').waitFor();
    await dialog.locator("[data-rt=managed]").click();
    await button("开启 Turbo 接管").click();
    await mcode.getByText("已接管").waitFor();
    await manage("mcode");
    await dialog.locator('[data-rt=managed][aria-pressed="true"]').waitFor();
    await dialog.locator("[data-rt=direct]").click();
    await snap("direct");
    await button("切回原生直连").click();
    await manage("mcode");
    await dialog.locator('[data-rt=direct][aria-pressed="true"]').waitFor();
    await button("加入 2 个新候选").click();
    await dialog.locator(".rt-added").first().waitFor();
    assert.equal(await dialog.locator(".rt-added").count(), 2);
    await button("完成").click();
    await page.locator('[data-config-view="catalog"][role=tab]').click();
    const model = page.locator('[data-candidate="hy4-flash"]');
    await model.locator("[data-rt=edit]").click();
    assert.equal(await dialog.locator("[name=apiFormat]").inputValue(), "openai_chat");
    const selectedTypes = () =>
      dialog.locator("[name=inputs]:checked").evaluateAll((items) => items.map((x) => x.value));
    assert.deepEqual(await selectedTypes(), ["text", "image"]);
    await dialog.locator("[name=inputs][value=audio]").check();
    await dialog.locator('[data-model-context-preset="256000"]').click();
    await dialog.locator('[data-model-effort="high"]').check();
    await dialog.locator('[data-model-field="reasoning-effort"]').selectOption("high");
    await button("撤销修改").click();
    assert.equal(await dialog.locator("[name=contextWindow]").inputValue(), "");
    assert.deepEqual(await selectedTypes(), ["text", "image"]);
    await dialog.locator("[name=inputs][value=image]").uncheck();
    await dialog.locator("[name=inputs][value=audio]").check();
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
    assert.deepEqual(edited.inputModalities, ["text", "audio"]);
    await model.locator("[data-rt=edit]").click();
    assert.deepEqual(await selectedTypes(), ["text", "audio"]);
    await button("取消").click();
    await button("添加模型").click();
    assert.deepEqual(await selectedTypes(), ["text", "image"]);
    await dialog.locator("[name=rawModelId]").fill("new-model");
    await dialog.locator("[name=inputs][value=image]").uncheck();
    await dialog.locator("[name=inputs][value=text]").uncheck();
    await button("保存候选").click();
    await dialog.getByText(/至少勾选一种输入类型/).waitFor();
    await page.keyboard.press("Space");
    assert.deepEqual(await selectedTypes(), ["text"]);
    await button("取消").click();
    await button("批量操作").click();
    await role("checkbox", "选择 writer").check();
    await button("应用到智能体").click();
    assert.equal(await dialog.locator("[data-agent=agy]").count(), 0);
    assert.equal(await dialog.locator("[data-agent=pi]").count(), 1);
    return;
  }
  await page.locator('[data-candidate="writer"]').waitFor();
  const catalog = page.locator("[data-routing-catalog]");
  const writer = catalog.locator('[data-candidate="writer"]');
  assert.ok(await writer.evaluate((row) => row.matches(".b-model-catalog__list > .b-model-row")));
  assert.equal(await catalog.locator("[data-candidate] select, [data-model-visibility-toggle], [data-pick]").count(), 0);
  assert.equal(await catalog.locator("[data-candidate-filter]").count(), 2);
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
    // The catalog tilts with the mouse. Check layout outside that transform.
    const panelTop = () => page.locator("#config-view-panel-catalog").evaluate((el) => el.offsetTop);
    const oldTop = await panelTop();
    await button("复制 writer").click();
    assert.equal(await dialog.locator('[name="apiFormat"]').inputValue(), "openai_responses");
    await dialog.locator('[name="rawModelId"]').fill("writer-copy");
    await dialog.locator('[name="displayName"]').fill("Copy");
    await button("保存候选").click();
    const copy = catalog.locator('[data-candidate="writer-copy"]');
    await copy.waitFor();
    const toast = page.locator("[data-routing-notice]");
    await toast.getByText(/已保存候选 writer-copy/).waitFor();
    assert.equal(await toast.evaluate((n) => getComputedStyle(n).position), "fixed");
    assert.equal(await panelTop(), oldTop);
    await snap("saved");
    await button("关闭提示").click();
    await toast.waitFor({ state: "hidden" });
    assert.equal(await panelTop(), oldTop);
    await copy.locator("[data-move]").press("ArrowUp");
    await page.waitForFunction(() => window.agentTest.routing.catalog.models[1].rawModelId === "writer-copy");
    await button("移除 Copy").click();
    await button("确认删除").click();
    await copy.waitFor({ state: "detached" });
    await writer.locator("[data-move]").dragTo(catalog.locator('[data-candidate="reviewer"]'));
    await page.waitForFunction(() => window.agentTest.routing.catalog.models[0].rawModelId === "reviewer");
    await button("编辑 writer").click();
    await dialog.locator("[name=apiFormat]").selectOption("anthropic");
    await dialog.locator('[data-model-effort="low"]').check();
    await dialog.locator('[data-model-effort="medium"]').check();
    await dialog.locator('[data-model-effort="high"]').check();
    await dialog.locator('[data-model-field="reasoning-effort"]').selectOption("medium");
    await noOverflow();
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
    assert.equal(
      await list
        .locator(
          ".rt-mode, [data-rt=direct], [data-rt=managed], [data-rt=key], [data-rt=select-agent], .rt-target",
        )
        .count(),
      0,
    );
    assert.equal(await list.locator("[data-rt=manage]").count(), 4);
    await noOverflow();
    await snap("agents");
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("list_client_providers")), false);
    await manage("pi");
    const configured = dialog.locator("[data-configured-model]");
    assert.equal(await configured.count(), 7);
    assert.match(await configured.first().innerText(), /writer/);
    assert.equal(await configured.nth(1).getAttribute("data-configured-model"), "gpt-6.2-sol");
    assert.ok(await configured.nth(1).getByText("默认", {exact:true}).isVisible());
    assert.equal(await configured.nth(1).locator('[data-rt="set-default"]').count(), 0);
    assert.equal(await dialog.locator("#rt-configured input[type=checkbox]").count(), 0);
    await dialog.locator("#rt-available").waitFor({ state: "hidden" });
    assert.equal(await dialog.locator("#rt-available").getAttribute("inert"), "");
    await noOverflow();
    await snap("pi-models");
    const tabY = async () =>
      Math.round((await dialog.locator("[data-model-pane=configured]").boundingBox()).y);
    const beforeSwitch = await tabY();
    await button("将 gpt-6.2-sol 加入候选").click();
    assert.match(await configured.nth(1).innerText(), /已在候选/);
    assert.equal(
      await page.evaluate(
        () => window.agentTest.routing.catalog.models.filter((m) => m.rawModelId === "gpt-6.2-sol").length,
      ),
      1,
    );
    assert.equal(await page.evaluate(() => window.agentTest.calls.includes("apply_application")), false);
    await dialog.locator("[data-model-pane=configured]").press("ArrowRight");
    assert.equal(await tabY(), beforeSwitch);
    await dialog.locator("#rt-configured").waitFor({ state: "hidden" });
    assert.equal(await dialog.locator("#rt-configured").getAttribute("inert"), "");
    assert.equal(await dialog.locator("[name=chosen]").count(), 1);
    assert.equal(await dialog.locator("[name=chosen]").getAttribute("value"), "reviewer");
    await dialog.locator("[name=chosen]").check();
    assert.equal(await dialog.locator("[data-model-pane]").count(), 2);
    assert.equal(await dialog.locator("#rt-available input:checked").count(), 1);
    assert.equal(await dialog.locator("#rt-available-tab").getAttribute("aria-selected"), "true");
    assert.equal(await dialog.locator("#rt-available-tab span").innerText(), "1");
    assert.ok(await button("下一步（1）").isEnabled());
    await noOverflow();
    await snap("pi-available");
    await dialog.locator("[type=submit]").click();
    assert.equal(await dialog.locator("[data-model-id]").count(), 1);
    await button("返回").click();
    assert.equal(await dialog.locator("[name=chosen]").isChecked(), true);
    await page.keyboard.press("Escape");
    await manage("dsh");
    assert.equal(await configured.count(), 3);
    await dialog.getByText("配置来源与位置").click();
    await dialog.getByText("AI Cove Anthropic", { exact: true }).waitFor();
    assert.equal(await dialog.locator(".rt-provider").count(), 3);
    await snap("providers");
    await page.keyboard.press("Escape");
    await button("管理智能体").click();
    const apps = dialog.locator("[data-visible-agent]");
    assert.equal(await apps.count(), 14);
    assert.equal(await dialog.locator("img").count(), 14);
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
    await button("管理智能体").click();
    await button("重新检测").click();
    await button("全选").click();
    assert.equal(await dialog.locator("[data-visible-agent]:checked").count(), 14);
    await button("只选已检测").click();
    assert.equal(await dialog.locator("[data-visible-agent]:checked").count(), 6);
    await dialog.locator('[data-visible-agent="agy"]').uncheck();
    await button("保存选择").click();
    await dialog.waitFor({ state: "hidden" });
    await rescan();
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
    await button("批量操作").click();
    await role("checkbox", "选择 reviewer").check();
    await button("应用到智能体").click();
    assert.equal(await dialog.locator("[data-choose-agent]").count(), 5);
    assert.equal(await dialog.locator("[data-agent=agy]").count(), 0);
    await dialog.locator("[data-agent=dsh] [data-choose-agent]").check();
    assert.equal(await dialog.locator("[data-agent=dsh] [name=defaultId]").count(), 0);
    await button("预览变更").click();
    await dialog.getByText(/cordis.patch.yml/).waitFor();
    await page.keyboard.press("Escape");
    await page.keyboard.press("Escape");
    await page.locator('[data-config-view="agents"][role=tab]').click();
    await page.evaluate(() => {
      window.agentTest.routing.agents.find((a) => a.id === "codex").error = "Permission denied (os error 13)";
    });
    await rescan();
    await manage("codex");
    await page.getByText(/没有权限访问配置/).waitFor();
    const detail = dialog.locator(".rt-recovery details");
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
  await button("批量操作").click();
  await role("checkbox", "选择 writer").check();
  await role("checkbox", "选择 editor").check();
  await button("应用到智能体").click();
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
  await page.keyboard.press("Escape");
  await role("checkbox", "选择 editor").uncheck();
  await role("checkbox", "选择 reviewer").check();
  await button("应用到智能体").click();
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
  await manage("pi");
  await dialog.locator('[data-verify="pi"]').waitFor();
  assert.equal(await dialog.locator("[data-configured-model]").count(), 2);
  await snap("agents");
  await button("完成").click();
  await page.locator('[data-config-view="catalog"][role=tab]').click();
  await editEndpoint("writer", "openai_chat");
  await page.waitForFunction(() => window.agentTest.routing.catalog.models[0].apiFormat === "openai_chat");
  await button("批量操作").click();
  await role("checkbox", "选择 writer").check();
  await button("应用到智能体").click();
  await dialog.locator("[data-agent=pi] [data-choose-agent]").check();
  await button("预览变更").click();
  await button("确认应用").waitFor();
  assert.doesNotMatch(await dialog.innerText(), /v1\/responses/);
  await snap("single-update");
  await button("确认应用").click();
  await page.locator('[data-client="pi"]').getByText("已接管").waitFor();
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
  await manage("opencode");
  await dialog.locator("[data-rt=configure][data-id=opencode]").click();
  assert.equal(await dialog.locator("[data-model-id=writer] select").inputValue(), "saved");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await manage("pi");
  await dialog.locator("[data-model-pane=available]").click();
  await dialog.locator("[name=chosen][value=editor]").check();
  await dialog.locator("[type=submit]").click();
  await button("预览变更").click();
  assert.match(await dialog.innerText(), /editor/);
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await manage("pi");
  await dialog.locator("[data-rt=release][data-id=pi]").click();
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
