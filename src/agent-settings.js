(() => {
  "use strict";
  function requestsFor(rows, revision, targets) {
    if (!rows.length) throw new Error("请先选择一个模型。");
    const upstreamId = "ai-cove";
    if (rows.some((row) => row.upstreamId !== upstreamId)) throw new Error("只能应用 AI Cove 的模型。");
    return targets.map((target) => ({
      ...target,
      upstreamId,
      revision,
      modelIds: rows.map((row) => row.candidateId),
    }));
  }
  function matchedOperation(event, model) {
    const path = event.path;
    switch (model.apiFormat) {
      case "openai_responses":
        return ["/v1/responses", "/codex/responses", "/v1/codex/responses"].includes(path);
      case "openai_chat":
        return path === "/v1/chat/completions";
      case "anthropic":
        return path === "/v1/messages";
      case "gemini_native":
        return ["generateContent", "streamGenerateContent"].some(
          (op) => path === "/v1beta/models/" + model.rawModelId + ":" + op,
        );
      default:
        return false;
    }
  }
  function verification(target, events) {
    const models = target.selection.models;
    const matched = models.filter(
      (m) =>
        target.active &&
        events.some((event) => {
          const source = event.origin;
          return (
            source?.targetId === target.id &&
            source.version === target.version &&
            source.agent === target.selection.agent &&
            event.model === m.rawModelId &&
            source.apiFormat === m.apiFormat &&
            matchedOperation(event, m) &&
            ["success", "fallback"].includes(event.result) &&
            ((event.status >= 200 && event.status < 300) ||
              (event.status === 101 &&
                event.transport === "WS" &&
                event.route === "hybridWs" &&
                event.result === "success"))
          );
        }),
    ).length;
    return { matched, total: models.length };
  }
  function isManaged(app, targets) {
    return Boolean(
      app &&
        (app.native?.providers?.some((row) => row.route === "turbo") ||
          targets.some((t) => t.selection.agent === app.id && (t.active || t.attached))),
    );
  }
  function nativeModels(app) {
    const models = new Map();
    for (const provider of app.native?.providers || []) {
      for (const id of provider.models) {
        const api = Object.hasOwn(provider.formats || {}, id) ? provider.formats[id] : null;
        const saved = models.get(id);
        if (saved && saved.apiFormat !== api) saved.apiFormat = null;
        else if (!saved)
          models.set(id, {
            rawModelId: id,
            displayName: id,
            apiFormat: api,
            upstreamId: "ai-cove",
            source: "client",
          });
      }
    }
    return [...models.values()];
  }
  if (typeof module !== "undefined") {
    module.exports = { requestsFor, verification, isManaged, nativeModels };
    return;
  }
  const list = window.TurboCandidates;
  const names = Object.create(null);
  const roles = {
    codex: { review: "审查", subagent: "子智能体" },
    opencode: { plan: "Plan", build: "Build" },
    claude: { sonnet: "Sonnet", haiku: "Haiku", opus: "Opus", fable: "Fable", subagent: "子智能体" },
  };
  const esc = (text) =>
    String(text ?? "").replace(
      /[&<>"']/g,
      (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c],
    );
  const button = (action, label, kind = "", id = "") =>
    `<button type="button" class="rt-button ${kind}" data-rt="${action}" data-id="${esc(id)}">${esc(label)}</button>`;
  const option = (id, label, current) =>
    `<option value="${esc(id)}"${current === id ? " selected" : ""}>${esc(label)}</option>`;
  const formatOptions = (current, empty = "待选择") =>
    option("", empty, current) +
    Object.entries(list.formats)
      .map(([id, label]) => option(id, label, current))
      .join("");
  const submit = (label, style = "primary") =>
    `<button class="rt-button ${style}" type="submit">${esc(label)}</button>`;
  const title = (name, note, actions = "") =>
    `<header class="rt-header"><div><h2>${name}</h2><p>${note}</p></div><div class="rt-actions">${actions}</div></header>`;
  const tag = (label, style = "") => `<span class="rt-tag ${style}">${esc(label)}</span>`;
  function bind({ invoke, candidateRow, openModelEditor, navigate }) {
    const catalog = document.querySelector("[data-routing-catalog]");
    if (!catalog) return;
    const agents = document.querySelector("[data-routing-agents]");
    const setup = document.querySelector("[data-cove-setup]");
    const dialog = document.querySelector("#routing-dialog");
    const notice = document.querySelector("[data-routing-notice]");
    const modelEditor = document.querySelector("[data-model-editor]");
    modelEditor.querySelector('[name="apiFormat"]').innerHTML = formatOptions(null);
    const checked = new Set();
    let state,
      recent = [],
      query = "",
      busy = false,
      selecting = false,
      onSubmit,
      requestVersion = 0,
      activeView;
    const selected = () => state.catalog.models.filter((row) => checked.has(row.candidateId));
    const client = (id) => state.agents.find((a) => a.id === id);
    const connected = (id) => isManaged(client(id), state.targets);
    const detected = (app) => app.installed || app.detected;
    const visibleAgents = () =>
      state.agents
        .filter((app) => app.visible !== false)
        .sort(
          (a, b) =>
            Number(Boolean(detected(b) || connected(b.id))) - Number(Boolean(detected(a) || connected(a.id))),
        );
    const icon = (app) =>
      `<img class="rt-agent-icon" data-brand="${esc(app.id)}" alt="" width="24" height="24" src="./assets/agents/${esc(app.icon)}">`;
    const appTitle = (app) => `<span class="rt-app-title">${icon(app)}<b>${esc(app.name)}</b></span>`;
    const find = (id) => state.catalog.models.find((row) => row.candidateId === id);
    const sourceName = (id) => (id === "ai-cove" ? "AI Cove" : "旧版配置");
    const ui = (selector, root = dialog) => root.querySelector(selector);
    const fields = (selector, root = dialog) => Array.from(root.querySelectorAll(selector));
    const call = async (command, args) => {
      if (!invoke) throw new Error("请在 Turbo 桌面应用中管理本机配置。");
      return invoke(command, args);
    };
    function problem(error) {
      const message = String(error?.message ?? error).replace(/^Error: /, "");
      const code = message.match(/os error (\d+)/i)?.[1];
      if (!code && /[㐀-鿿]/.test(message)) return esc(message);
      const note =
        /permission|access.*denied|not permitted/i.test(message) || ["1", "5", "13"].includes(code)
          ? "没有权限访问配置。请检查文件权限和系统授权后重试。"
          : /not found|no such file/i.test(message)
            ? "找不到配置位置。请检查目录后重新检测。"
            : "操作未完成。请检查配置路径和磁盘空间后重试。";
      return `<span>${note}</span><details><summary>技术详情</summary><code>${esc(message)}</code></details>`;
    }
    function tell(message, error = false) {
      const node = dialog.open ? ui("[data-form-feedback]") : notice;
      if (!node) return;
      if (error) node.innerHTML = problem(message);
      else node.textContent = message || "";
      node.dataset.error = String(error);
      node.hidden = !message;
    }
    function close() {
      ++requestVersion;
      dialog.close();
      dialog.replaceChildren();
      onSubmit = undefined;
    }
    function show(heading, note, body, actions, save) {
      ++requestVersion;
      dialog.innerHTML = `<form><header><div><h2 id="rt-form-heading">${esc(heading)}</h2><p>${esc(note)}</p></div><button class="rt-close" type="button" data-rt="close" aria-label="关闭"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 6 12 12M6 18 18 6"/></svg></button></header>
        <div class="rt-body">${body}</div><div role="alert" data-form-feedback hidden></div>
        <footer>${button("close", "取消")}${actions}</footer></form>`;
      onSubmit = save;
      if (!dialog.open) dialog.showModal();
      ui("[autofocus]")?.focus();
    }
    function confirmAction(heading, note, label, action) {
      show(heading, note, "", submit(label, "danger"), action);
    }
    async function run(action) {
      if (busy) return;
      busy = true;
      const form = ui("form");
      if (form) form.setAttribute("aria-busy", "true");
      try {
        await action();
      } catch (error) {
        tell(error?.message || String(error), true);
      } finally {
        busy = false;
        form?.removeAttribute("aria-busy");
      }
    }
    async function reload(message, rescan = false) {
      const data = await call("get_routing_state", { rescan });
      state = data;
      for (const agent of state.agents) names[agent.id] = agent.name;
      for (const filter of fields('[data-live-agent], [data-filter="agent"]', document)) {
        const before = filter.value;
        filter.innerHTML =
          option("all", "全部应用", before) +
          visibleAgents()
            .map((app) => option(app.id, app.name, before))
            .join("") +
          option("manual", "手工与旧版", before);
        if (filter.value !== before) filter.dispatchEvent(new Event("change", { bubbles: true }));
      }
      document.querySelector("[data-candidate-count]").textContent = data.catalog.models.length;
      for (const key of checked) if (!find(key)) checked.delete(key);
      renderCandidates();
      renderAgents();
      renderSetup();
      const alerts = Object.entries(data.problems || {})
        .filter(
          ([key]) => !data.agents.some((app) => app.modeProblem && app.modeProblem === data.problems[key]),
        )
        .map(([, value]) => value);
      tell(message || alerts.join(" · "), !message && alerts.length > 0);
    }
    function usageLabel(item) {
      return list
        .usage(item, state.targets)
        .map((u) => names[u.agent] + (u.changed ? " · 有差异" : ""))
        .join("、");
    }
    function modelRows() {
      const rows = state.catalog.models;
      const term = query.toLowerCase();
      const body = ui("[data-rows]", catalog);
      const visible = rows.filter((m) =>
        [m.rawModelId, m.displayName].join(" ").toLowerCase().includes(term),
      );
      const scroll = body.scrollTop;
      body.innerHTML =
        visible
          .map((item, position) =>
            candidateRow({
              item,
              position,
              source: sourceName(item.upstreamId),
              usage: usageLabel(item),
              pick: selecting
                ? `<input type="checkbox" data-pick="${esc(item.candidateId)}" aria-label="选择 ${esc(item.rawModelId)}" ${checked.has(item.candidateId) ? "checked" : ""}>`
                : "",
            }),
          )
          .join("") ||
        `<p class="b-model-catalog__message">${rows.length ? "没有匹配的候选。" : "从 AI Cove 获取模型，或手动输入模型 ID。"}</p>`;
      body.scrollTop = scroll;
      const count = ui("[data-count]", catalog);
      count.textContent = selecting ? `已选 ${checked.size} 个` : `${rows.length} 个候选`;
      if (!selecting) return;
      ui('[data-rt="assign"]', catalog).disabled = !checked.size;
      const all = ui('[data-rt="pick-all"]', catalog);
      all.textContent =
        visible.length && visible.every((row) => checked.has(row.candidateId)) ? "取消全选" : "全选";
      all.disabled = !visible.length;
    }
    function renderCandidates() {
      if (state.problems?.catalog) {
        catalog.innerHTML =
          title("模型候选", "当前清单只读。请先检查目录，修复后重新加载。", button("reload", "重新加载")) +
          `<div class="rt-error">${problem(state.problems.catalog)}</div>`;
        return;
      }
      const scroll = ui("[data-rows]", catalog)?.scrollTop || 0;
      catalog.innerHTML = `<header class="b-config-heading b-config-heading--catalog">
        <div><h2>模型候选</h2><p>${selecting ? "勾选模型，再选择要应用的智能体。" : "拖动调整优先级，在编辑中设置 API 端点。"}</p></div>
        <div class="b-catalog-review-actions">${
          selecting
            ? '<button type="button" class="b-catalog-review-open" data-rt="cancel-pick">取消</button><button type="button" class="b-catalog-review-open" data-rt="assign">下一步</button>'
            : `<button type="button" class="b-catalog-review-open" data-rt="start-pick" ${!state.catalog.models.length ? "disabled" : ""}>应用到智能体</button>`
        }
        </div></header>
        <div class="b-model-catalog__toolbar">
          <span data-count></span><input type="search" data-search placeholder="搜索模型" aria-label="搜索模型" value="${esc(query)}">
          <div class="b-model-catalog__toolbar-actions">${
            selecting
              ? '<button type="button" data-rt="pick-all">全选</button>'
              : `<button type="button" data-rt="discover" aria-haspopup="dialog"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m12 12 6-6M12 7a5 5 0 1 0 5 5"/></svg>从上游发现</button>
              <button type="button" data-rt="add" aria-haspopup="dialog"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>添加模型</button>`
          }
          </div>
        </div>
        <div class="b-model-catalog__list" data-rows aria-live="polite"></div>`;
      modelRows();
      ui("[data-rows]", catalog).scrollTop = scroll;
    }
    async function save(rows, message) {
      await call("save_candidates", { revision: state.catalog.revision, models: rows });
      if (dialog.open) close();
      await reload(message);
    }
    function editor(item, copy = false) {
      const row = item || {};
      const id = copy ? null : row.candidateId;
      const model = {
        slug: copy ? "" : row.rawModelId || "",
        displayName: row.displayName || "",
        description: row.description || "",
        contextWindow: row.contextWindow ?? null,
        apiFormat: row.apiFormat || "",
        inputModalities: row.inputModalities || [],
        supportedReasoningLevels: (row.reasoningLevels || []).map((effort) => ({ effort })),
        defaultReasoningLevel: row.reasoning || null,
      };
      const revision = state.catalog.revision;
      openModelEditor(model, copy ? "copy" : id ? "edit" : "create", row.candidateId, async (draft) => {
        const next = {
          ...row,
          rawModelId: draft.slug,
          displayName: draft.displayName,
          description: draft.description,
          upstreamId: "ai-cove",
          apiFormat: draft.apiFormat,
          contextWindow: draft.contextWindow,
          reasoning: draft.defaultReasoningLevel,
          reasoningLevels: draft.supportedReasoningLevels.map((level) => level.effort),
          inputModalities: draft.inputModalities,
          source: "manual",
        };
        if (!list.same(row, next)) {
          delete next.candidateId;
          next.advertisedFormats = [];
        }
        const models = list.edit(state.catalog.models, id, next);
        await call("save_candidates", { revision, models });
        await reload("候选已保存。已应用的智能体配置保持不变。");
      });
    }

    function discovery() {
      let results = [];
      const keys = visibleAgents().filter((app) => app.keySource === "agent");
      if (!state.globalKey && !keys.length) {
        keyEditor(null, true);
        return;
      }
      const choices =
        (state.globalKey ? option("", "全局密钥", "") : "") +
        keys.map((app) => option(app.id, app.name + " 专属密钥")).join("");
      show(
        "从上游发现",
        "使用所选密钥获取 AI Cove 可用的模型。只加入勾选的模型。",
        `<div class="rt-toolbar"><select name="credential" aria-label="获取模型使用的密钥">${choices}</select>${button("fetch", "获取列表")}<input type="search" placeholder="搜索模型" aria-label="筛选发现结果" data-find></div><div data-found></div>`,
        submit("加入候选"),
        async (form) => {
          const ids = new Set(new FormData(form).getAll("incoming"));
          if (!ids.size) throw new Error("请勾选需要添加的模型。");
          await save(
            list.add(
              state.catalog.models,
              results.filter((m) => ids.has(m.candidateId)),
            ),
            "已加入模型候选。",
          );
        },
      );
      const fetch = ui('[data-rt="fetch"]');
      const select = ui('[name="credential"]');
      const found = ui("[data-found]");
      select.onchange = () => {
        ++requestVersion;
        results = [];
        found.replaceChildren();
        tell("");
      };
      ui("[data-find]").oninput = (event) => {
        const term = event.target.value.trim().toLowerCase();
        for (const label of fields("label", found))
          label.hidden = !label.textContent.toLowerCase().includes(term);
      };
      fetch.onclick = async (event) => {
        event.stopPropagation();
        const version = ++requestVersion;
        fetch.disabled = true;
        found.replaceChildren();
        tell("正在读取模型列表…");
        try {
          const data = await call("discover_models", { agent: select.value || null });
          if (version !== requestVersion) return;
          results = data.models;
          found.innerHTML = results
            .map((m) => {
              const exists = state.catalog.models.some((row) => list.same(row, m));
              return `<label class="rt-pick"><input type="checkbox" name="incoming" value="${esc(m.candidateId)}" ${exists ? "disabled" : ""}><code>${esc(m.rawModelId)}</code>${tag(exists ? "已在清单" : list.formats[m.apiFormat] || "待选择")}</label>`;
            })
            .join("");
          tell(
            `找到 ${results.length} 个模型。${data.truncated ? "上游还有下一页，未显示的模型可手动添加。" : ""}`,
          );
        } catch (error) {
          if (version === requestVersion) tell(String(error), true);
        } finally {
          fetch.disabled = false;
        }
      };
    }
    function renderSetup() {
      const badge = document.querySelector("[data-global-key-status]");
      badge.textContent = state.globalKey ? "全局密钥 · 已设置" : "设置全局密钥";
      if (!state.setupRequired || !setup.hidden || dialog.open || modelEditor.open) return;
      const installed = visibleAgents().filter(detected);
      const preview = ui("[data-setup-clients]", setup);
      preview.innerHTML = installed.length
        ? `<div>${installed.slice(0, 6).map(icon).join("")}</div><span>检测到 ${installed.length} 个智能体。应用模型前保留原生直连。</span>`
        : "稍后可在「智能体」中选择要接入的应用。";
      setup.hidden = false;
      navigate("settings");
      ui("[name=apiKey]", setup).focus();
    }
    async function saveSecret(form, agent) {
      const field = form.elements.apiKey;
      const input = { agent, apiKey: field.value.trim() };
      field.value = "";
      try {
        await call("set_cove_key", input);
      } finally {
        input.apiKey = "";
      }
    }
    async function completeSetup(useKey) {
      const form = ui("form", setup);
      const error = ui("[data-setup-error]", setup);
      error.hidden = true;
      form.setAttribute("aria-busy", "true");
      for (const button of fields("button", form)) button.disabled = true;
      try {
        if (useKey) await saveSecret(form, null);
        else form.elements.apiKey.value = "";
        await call("finish_setup");
        setup.hidden = true;
        navigate(useKey ? "catalog" : "settings");
        await reload(useKey ? "全局密钥已保存。选择模型后，可应用到智能体。" : "已保留原生直连。");
        if (useKey) discovery();
      } catch (e) {
        if (setup.hidden) throw e;
        error.innerHTML = problem(e);
        error.hidden = false;
        form.elements.apiKey.focus();
      } finally {
        form.removeAttribute("aria-busy");
        for (const button of fields("button", form)) button.disabled = false;
      }
    }
    ui("form", setup).addEventListener("submit", (event) => {
      event.preventDefault();
      void run(() => completeSetup(true));
    });
    function keyEffect(agent) {
      const affected = new Set(
        state.targets
          .filter(
            (target) =>
              target.active &&
              (agent
                ? target.selection.agent === agent
                : client(target.selection.agent)?.keySource !== "agent"),
          )
          .map((t) => names[t.selection.agent]),
      );
      return affected.size ? `更改后需重新确认 ${[...affected].join("、")} 已分配的模型。` : "";
    }
    function keyEditor(agent, discoverAfter = false) {
      const app = agent && client(agent);
      const saved = app ? app.keySource === "agent" : state.globalKey;
      const note = app
        ? app.keyImported
          ? "已从 AI Cove 配置迁入专属密钥。"
          : app.keyNotice || "专属密钥只用于这个智能体的 AI Cove 请求。"
        : "未单独设置密钥的智能体共用这把密钥。";
      const reset = app && state.globalKey ? "改用全局密钥" : "移除密钥";
      const canReset = saved || (app && app.keyNotice && state.globalKey);
      show(
        app ? app.name + " 专属密钥" : "AI Cove 全局密钥",
        note + keyEffect(agent),
        `<div class="rt-fields"><label>${saved ? "新密钥" : "API 密钥"}<input autofocus required name="apiKey" type="password" autocomplete="new-password" spellcheck="false" placeholder="粘贴 AI Cove 密钥"></label>
        <small>密钥保存在系统凭据库中。${app && !connected(agent) ? "使用原生直连时，仍由客户端认证。" : ""}</small></div>`,
        (canReset ? button("clear-key", reset, "plain", agent) : "") +
          submit(discoverAfter ? "保存并选择模型" : "保存密钥"),
        async (form) => {
          await saveSecret(form, agent);
          close();
          await reload("密钥已保存。" + keyEffect(agent));
          if (discoverAfter) discovery();
        },
      );
    }
    function clearKey(agent) {
      const fallback = agent && state.globalKey;
      const label = fallback ? "改用全局密钥" : "移除密钥";
      confirmAction(
        (agent ? names[agent] : "AI Cove 全局密钥") + " · " + label,
        (fallback
          ? "移除专属密钥，后续接管使用全局密钥。"
          : "只移除 Turbo 保存的密钥，客户端原有认证保持不变。") + keyEffect(agent),
        label,
        async () => {
          await call("set_cove_key", { agent, apiKey: null });
          close();
          await reload(fallback ? "已切换到全局密钥。" : "已移除密钥。");
        },
      );
    }

    function verificationLabel(target) {
      if (!target.active) return target.problem ? "需要处理" : "等待接入";
      const { matched, total } = verification(target, recent);
      return matched ? `本次配置已验证 ${matched}/${total}` : "已写入 · 待重载和请求验证";
    }
    function appliedLabel(model) {
      const candidate = find(model.candidateId);
      const status = !candidate ? " · 已从候选移除" : list.differs(model, candidate) ? " · 与候选有差异" : "";
      return model.rawModelId + " · " + list.formats[model.apiFormat] + status;
    }
    function detectionLabel(app) {
      if (app.error) return "检测失败";
      if (app.detected) return "已有配置";
      return app.installed ? "已安装 · 待配置" : "未检测到";
    }
    function changeMode(agent, managed) {
      const app = client(agent);
      if (managed && !app.native?.providers.length) {
        pickForAgent(agent);
        return;
      }
      const manual = !managed && app.native?.providers.some((row) => row.route === "turbo");
      const action = managed ? "开启 Turbo 接管" : "切回原生直连";
      const note = managed
        ? "将已识别的 AI Cove 地址切到本机通道，保留现有模型和默认项。"
        : "恢复接管前的配置，移除 Turbo 追加的模型。" +
          (manual ? "原先手动填写的 Turbo 本机地址将恢复为 AI Cove 直连地址。" : "") +
          "下次启动仍使用原生直连。";
      show(
        app.name + " · " + action,
        note,
        `<div class="rt-fields">${app.paths.map((path) => `<code>${esc(path)}</code>`).join("")}</div>`,
        submit(action),
        async () => {
          await call("set_agent_mode", { agent, managed });
          close();
          await reload(`${app.name} 已${managed ? "切换到 Turbo 接管" : "切回原生直连"}。请重新加载客户端。`);
        },
      );
    }
    function viewProviders(agent) {
      const app = client(agent);
      const providers = app.native?.providers || [];
      const profiles = { web: "Web", desktop: "Desktop", headless: "Headless", acp: "ACP" };
      const models = nativeModels(app);
      const additions = models.filter((item) => !state.catalog.models.some((row) => list.same(row, item)));
      const rows = providers
        .map((provider) => {
          const scopes = provider.profiles.map((key) => profiles[key] || key).join(" · ");
          const route = provider.route === "turbo" ? "Turbo 接管" : "原生直连";
          const items = provider.models
            .map((id) => {
              const format = list.formats[provider.formats?.[id]];
              const primary = id === app.native.defaultModel ? tag("默认", "ready") : "";
              return `<div class="rt-model-detail"><code>${esc(id)}</code>${primary}<small>${esc(format || "由客户端决定")}</small></div>`;
            })
            .join("");
          return `<article class="rt-provider"><header><b>${esc(provider.name)}</b><small>${esc([scopes, route].filter(Boolean).join(" · "))}</small></header>
          ${items || "<small>模型由客户端动态获取</small>"}</article>`;
        })
        .join("");
      const paths = app.paths.map((path) => `<code>${esc(path)}</code>`).join("");
      show(
        app.name + " 的模型",
        app.native?.defaultModel
          ? "默认模型　" + app.native.defaultModel
          : "显示客户端配置中已声明的 AI Cove 模型。",
        rows + `<details class="rt-paths"><summary>配置位置</summary>${paths}</details>`,
        (additions.length ? submit(`加入 ${additions.length} 个新候选`, "") : "") +
          button("select-agent", "选择模型", "primary", agent),
        () =>
          save(
            list.add(state.catalog.models, additions),
            `已加入 ${additions.length} 个模型，已有候选保持不变。`,
          ),
      );
    }
    function manageAgents() {
      const apps = state.agents;
      const body = apps
        .map(
          (app) =>
            `<label class="rt-app-toggle">
          ${icon(app)}<span><b>${esc(app.name)}</b><small>${esc(detectionLabel(app))}${connected(app.id) ? " · 已接入" : ""}</small></span>
          <input type="checkbox" aria-label="显示 ${esc(app.name)}" data-visible-agent="${esc(app.id)}" ${app.visible !== false ? "checked" : ""}>
        </label>`,
        )
        .join("");
      show(
        "管理智能体",
        "勾选要使用的智能体。取消勾选会隐藏入口，已接入的配置继续生效。",
        `<div class="rt-picker-actions"><span data-visible-count></span>${button("select-detected", "只选已检测", "plain")}${button("show-all", "全选", "plain")}</div>
        <div class="rt-app-grid">${body}</div>`,
        submit("保存选择"),
        async () => {
          const visible = Object.fromEntries(boxes.map((box) => [box.dataset.visibleAgent, box.checked]));
          await call("save_visible_agents", { visible });
          close();
          await reload("已保存智能体选择。");
        },
      );
      const boxes = fields("[data-visible-agent]");
      const sync = () => {
        const count = boxes.filter((box) => box.checked).length;
        ui("[data-visible-count]").textContent = `已选 ${count} / ${boxes.length}`;
        for (const box of boxes) box.disabled = count === 1 && box.checked;
        ui('[type="submit"]').disabled = count === 0;
      };
      for (const box of boxes) box.onchange = sync;
      const pickDetected = ui('[data-rt="select-detected"]');
      pickDetected.disabled = !apps.some(detected);
      for (const control of [pickDetected, ui('[data-rt="show-all"]')]) {
        control.onclick = (event) => {
          event.stopPropagation();
          for (const box of boxes)
            box.checked = control !== pickDetected || detected(client(box.dataset.visibleAgent));
          sync();
        };
      }
      sync();
    }
    function modeSwitch(agent, managed) {
      const choice = (action, label, pressed) =>
        `<button type="button" data-rt="${action}" data-id="${esc(agent.id)}" aria-pressed="${pressed}" ${pressed || agent.error ? "disabled" : ""}>${label}</button>`;
      return `<div class="rt-mode" role="group" aria-label="${esc(agent.name)} 连接方式">${choice("direct", "原生直连", !managed)}${choice("managed", "Turbo 接管", managed)}</div>`;
    }
    function agentKey(app) {
      const label =
        app.keySource === "agent"
          ? "专属密钥"
          : app.keyNotice
            ? "客户端密钥"
            : !connected(app.id)
              ? "设置密钥"
              : app.keySource === "global"
                ? "全局密钥"
                : "设置密钥";
      const text = esc(app.name + " · " + label);
      return `<button type="button" class="rt-button plain rt-key" data-rt="key" data-id="${esc(app.id)}" aria-label="${text}" title="${text}" aria-haspopup="dialog">
        <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="8" cy="8" r="5"/><path d="m12 12 9 9m-5-5 3-3m-1 5 3-3"/></svg><span>${label}</span></button>`;
    }
    function modelSummary(app, targets) {
      if (app.error || app.modeProblem)
        return `<div class="rt-error">${problem(app.error || app.modeProblem)}</div>`;
      const models = nativeModels(app);
      const count = models.length;
      const defaultModel = app.native?.defaultModel;
      if (app.native?.providers.length) {
        const detail = defaultModel
          ? "默认 " + defaultModel
          : models
              .slice(0, 2)
              .map((item) => item.rawModelId)
              .join("、");
        const label = count ? `AI Cove · ${count} 个模型` : "AI Cove · 客户端选模";
        return `<button class="rt-model-summary" type="button" data-rt="providers" data-id="${esc(app.id)}" aria-haspopup="dialog" aria-label="查看 ${esc(app.name)} 的模型与配置位置"><span>${esc(label)}</span>
          <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m6 4 4 4-4 4"/></svg>${detail ? `<small title="${esc(detail)}">${esc(detail)}</small>` : ""}</button>`;
      }
      if (targets.length) {
        const models = targets.flatMap((t) => t.selection.models);
        const first =
          models.find((m) => targets.some((t) => t.selection.defaultId === m.candidateId)) || models[0];
        return `<small>AI Cove · ${models.length} 个模型　${esc(first?.rawModelId)}</small>`;
      }
      if (app.native?.officialLogin) return "<small>Google 官方登录 · 模型由客户端选择</small>";
      return `<small title="${esc(app.paths.join(" · "))}">${app.detected ? "使用智能体原有配置" : app.installed ? "已安装，尚未配置模型" : "未检测到客户端"}</small>`;
    }
    function targetRow(target) {
      const models = target.selection.models.map(appliedLabel).join("，");
      const actions =
        (target.problem ? button("retry", "重试", "", target.id) : "") +
        (target.selection.upstreamId === "ai-cove" ? button("configure", "调整", "", target.id) : "") +
        button("release", "解除接入", "plain", target.id);
      return `<div class="rt-target"><div class="rt-name">
        <small title="${esc(models)}">${esc(models)}</small>
        ${target.selection.project ? `<small>${esc(target.selection.project)}</small>` : ""}
        <small data-verify="${esc(target.id)}">${esc(verificationLabel(target))}</small>
        ${target.problem ? `<div class="rt-error">${problem(target.problem)}</div>` : ""}</div>
        <div class="rt-actions">${actions}</div></div>`;
    }
    function renderAgents() {
      const visible = visibleAgents();
      const hiddenActive = state.agents.filter((app) => app.visible === false && connected(app.id));
      const heading = title(
        "智能体",
        `已选 ${visible.length} / ${state.agents.length}，本机已检测到 ${state.agents.filter(detected).length} 个。`,
        button("reload", "重新检测", "plain") + button("manage-agents", "管理智能体"),
      );
      const rows = visible
        .map((agent) => {
          const targets = state.targets.filter((t) => t.selection.agent === agent.id);
          const managed = connected(agent.id);
          return `<article class="rt-agent" data-client="${esc(agent.id)}"><div class="rt-line">
          ${icon(agent)}<div class="rt-name"><b>${esc(agent.name)}</b>${modelSummary(agent, targets)}</div>
          <div class="rt-actions">${modeSwitch(agent, managed)}${agentKey(agent)}${button("select-agent", "选择模型", "", agent.id)}</div>
          </div>${targets.map(targetRow).join("")}</article>`;
        })
        .join("");
      agents.innerHTML =
        heading +
        rows +
        (hiddenActive.length
          ? `<p class="rt-note">${esc(hiddenActive.map((app) => app.name).join("、"))} 的接入仍保留。重新勾选后可以调整。</p>`
          : "") +
        `<footer class="rt-note"><span>手动接入　<code>${esc(state.endpoint || "本机通道未启动")}</code></span><span>原生直连沿用客户端自己的设置。</span></footer>`;
    }
    function pickForAgent(agent) {
      const rows = state.catalog.models;
      if (state.problems?.catalog) {
        navigate("catalog");
        return;
      }
      if (!rows.length) {
        navigate("catalog");
        tell("请先从上游添加模型，或手动输入模型 ID。");
        return;
      }
      const configured = new Set(
        [
          ...nativeModels(client(agent)),
          ...state.targets.filter((t) => t.selection.agent === agent).flatMap((t) => t.selection.models),
        ].map((model) => model.rawModelId),
      );
      show(
        `为 ${names[agent]} 选择模型`,
        client(agent)?.native?.officialLogin
          ? "当前使用 Google 官方登录。确认应用后才会切换到 AI Cove，切回原生直连可恢复原设置。"
          : "确认应用后由 Turbo 接管。未勾选的模型保留原有配置。",
        rows
          .map(
            (m) =>
              `<label class="rt-pick"><input type="checkbox" name="chosen" value="${esc(m.candidateId)}"><code>${esc(m.rawModelId)}</code>${configured.has(m.rawModelId) ? tag("已配置", "ready") : ""}${tag(list.formats[m.apiFormat] || "待选择")}</label>`,
          )
          .join(""),
        submit("下一步"),
        (form) => {
          const ids = new Set(new FormData(form).getAll("chosen"));
          assign(
            rows.filter((m) => ids.has(m.candidateId)),
            agent,
          );
        },
      );
    }
    function codexOptions(model, selection) {
      const option = selection?.catalogOptions?.find((row) => row.id === model.candidateId);
      const name = esc(model.rawModelId);
      return `<div class="rt-codex-options">
          <label><input type="checkbox" aria-label="显示 ${name}" data-visible-model ${option?.visible === false ? "" : "checked"}>显示</label>
          <label>上下文<input type="number" min="1" step="1" data-window aria-label="${name} 的 Codex 上下文" placeholder="${esc(model.contextWindow || "跟随候选")}" value="${esc(option?.window)}"></label>
          <button type="button" class="rt-button" aria-label="上移 ${name}" data-up>↑</button>
          <button type="button" class="rt-button" aria-label="下移 ${name}" data-down>↓</button>
        </div>`;
    }
    function targetForm(agent, items, current, preselect, refreshIds) {
      const defaults = (id, none = "保留原设置") =>
        option("", id ? "恢复接入前的设置" : none, id) +
        items.map((m) => option(m.candidateId, m.rawModelId, id)).join("");
      const prefs = current?.selection;
      const app = client(agent);
      const discovered = app.roles || [];
      const custom = discovered.map((role) => [role, role]);
      const aliasInputs = [...Object.entries(roles[agent] || {}), ...custom]
        .map(
          ([role, label]) =>
            `<label>${esc(label)}<select data-role="${esc(role)}">${defaults(prefs?.roles[role])}</select></label>`,
        )
        .join("");
      const dialect =
        agent === "opencode"
          ? `<label>配置格式<select name="dialect">${option("auto", "自动识别", prefs?.dialect)}${option("v1", "OpenCode V1", prefs?.dialect)}${option("v2", "OpenCode V2", prefs?.dialect)}</select></label><label class="rt-wide">项目目录（可选）<input name="project" value="${esc(prefs?.project)}" placeholder="仅写入项目模型偏好，密钥留在用户配置" ${prefs?.project ? "readonly" : ""}></label>`
          : "";
      return `<section class="rt-choice" data-agent="${agent}"><label class="rt-pick"><input type="checkbox" data-choose-agent ${preselect ? "checked" : ""}>${appTitle(app)}<small>${current ? "调整已应用版本" : esc((app.formats || []).map((f) => list.formats[f]).join(" · "))}</small></label>
        <div class="rt-grid" ${preselect ? "" : "hidden"}>
        ${
          app.allowsDefault === false
            ? `<p class="rt-wide rt-note">默认模型由 ${esc(app.name)} 管理。</p>`
            : `<label>默认模型<select name="defaultId">${defaults(prefs?.defaultId, app.requiresDefault ? "请选择默认模型" : "不指定默认项")}</select></label>`
        }${aliasInputs}${dialect}
        ${agent === "agy" ? '<p class="rt-wide rt-note">CLI 和桌面版共用网关，所选模型需使用同一种协议。</p>' : ""}
        ${agent === "dsh" ? '<p class="rt-wide rt-note">Web 和 Desktop 共用供应商。已初始化的 Headless 和 ACP 也会同步。</p>' : ""}
        ${agent === "claude-desktop" ? '<p class="rt-wide rt-note">切换到 Turbo 网关配置档案，重启 Claude Desktop 后生效。</p>' : ""}
        ${agent === "gemini" ? '<p class="rt-wide rt-note">确认应用会改用 Gemini API Key 方式，原登录会保留。</p>' : ""}
        <details class="rt-wide"><summary>${agent === "codex" ? "端点、显示顺序与上下文" : "逐模型端点与移除设置"}</summary>${items
          .map((m) => {
            const saved = prefs?.models.find((o) => o.candidateId === m.candidateId);
            const candidate = find(m.candidateId);
            const restore = saved && !refreshIds.has(m.candidateId);
            const choices = [
              saved
                ? option("saved", "保持已应用 · " + list.formats[saved.apiFormat], restore ? "saved" : "")
                : "",
              candidate
                ? option(
                    "",
                    "使用候选 · " + (list.formats[candidate.apiFormat] || "待选择"),
                    restore ? "saved" : "",
                  )
                : "",
              ...Object.entries(list.formats)
                .filter(([id]) => !app.formats || app.formats.includes(id))
                .map(([id, label]) => option(id, label)),
            ].join("");
            return `<div class="rt-override" data-model-id="${esc(m.candidateId)}"><code>${esc(m.rawModelId)}</code><select aria-label="${esc(m.rawModelId)} 的目标端点">${choices}</select>${saved ? '<label><input type="checkbox" data-remove> 移除</label>' : ""}${agent === "codex" ? codexOptions(m, prefs) : ""}</div>`;
          })
          .join("")}</details></div></section>`;
    }

    function assign(rows, agentId, binding) {
      const [base] = requestsFor(rows, state.catalog.revision, [{}]);
      const apps = visibleAgents().filter((agent) => !agentId || agent.id === agentId);
      const refreshIds = new Set(binding ? [] : base.modelIds);
      const forms = apps
        .map(({ id }) => {
          const current =
            binding ||
            state.targets.find(
              (t) =>
                t.selection.agent === id &&
                t.selection.upstreamId === base.upstreamId &&
                !t.selection.project,
            );
          const items = list.add(current?.selection.models || [], rows);
          return targetForm(id, items, current, id === agentId, refreshIds);
        })
        .join("");
      show(
        "应用到智能体",
        `${sourceName(base.upstreamId)} · ${rows.length} 个模型。先预览，再确认写入。`,
        `<div class="rt-list">${rows.map((m) => tag(m.rawModelId)).join("")}</div>${forms}`,
        button("export", "仅导出") + submit("预览变更"),
        () => preview(false),
      );
      for (const choice of fields("[data-choose-agent]"))
        choice.onchange = () => {
          ui(".rt-grid", choice.closest("section")).hidden = !choice.checked;
        };
      for (const control of fields("[data-up],[data-down]"))
        control.onclick = () => {
          const model = control.closest("[data-model-id]");
          const up = control.hasAttribute("data-up");
          const other = up ? model.previousElementSibling : model.nextElementSibling;
          if (!other?.hasAttribute("data-model-id")) return;
          if (up) other.before(model);
          else other.after(model);
          control.focus();
        };
      function read(section) {
        const agent = section.dataset.agent;
        const roles = Object.fromEntries(
          fields("[data-role]", section).map((field) => [field.dataset.role, field.value]),
        );
        const overrides = {},
          removeIds = [],
          modelIds = [];
        for (const line of fields("[data-model-id]", section)) {
          const id = line.dataset.modelId;
          if (ui("[data-remove]", line)?.checked) removeIds.push(id);
          else {
            const value = ui("select", line).value;
            if (value === "saved") continue;
            if (find(id) && (!value || refreshIds.has(id))) modelIds.push(id);
            if (value) overrides[id] = value;
          }
        }
        return {
          ...base,
          catalogOptions:
            agent === "codex"
              ? fields("[data-model-id]", section)
                  .filter((el) => !removeIds.includes(el.dataset.modelId))
                  .map((el) => ({
                    id: el.dataset.modelId,
                    visible: ui("[data-visible-model]", el).checked,
                    window: Number(ui("[data-window]", el).value) || null,
                  }))
              : null,
          modelIds,
          agent,
          removeIds,
          overrides,
          roles,
          defaultId: ui('[name="defaultId"]', section)?.value || "",
          project: ui('[name="project"]', section)?.value.trim() || null,
          dialect: ui('[name="dialect"]', section)?.value || "auto",
        };
      }
      async function preview(exportOnly) {
        const specs = fields("[data-agent]")
          .filter((section) => ui("[data-choose-agent]", section).checked)
          .map(read);
        if (!specs.length) throw new Error("请选择要应用的智能体。");
        const results = [];
        for (const request of specs) {
          try {
            const value = await call(exportOnly ? "export_application" : "preview_application", { request });
            results.push({ request, value });
          } catch (error) {
            results.push({ request, error: String(error) });
          }
        }
        if (exportOnly) {
          const content = results
            .map(
              ({ request, value, error }) =>
                `<section class="rt-choice">${appTitle(client(request.agent))}${error ? `<div class="rt-error">${problem(error)}</div>` : value.map((v) => `<p>${esc(v.path)}</p><pre>${esc(v.content)}</pre>${button("copy-text", "复制片段", "plain")}`).join("")}</section>`,
            )
            .join("");
          show(
            "导出配置",
            "仅合并所需字段。请在目标工具填写自己的密钥，撤销时恢复原值。",
            content,
            button("close", "完成", "primary"),
          );
          return;
        }
        const original = ui("form");
        const save = onSubmit;
        showPreview(results, () => {
          dialog.replaceChildren(original);
          onSubmit = save;
          ui("[data-choose-agent]:checked")?.focus();
        });
      }
      ui('[data-rt="export"]').onclick = (event) => {
        event.stopPropagation();
        void run(() => preview(true));
      };
    }
    function showPreview(results, back) {
      const content = results
        .map(({ request, value, error }, index) => {
          const target = appTitle(client(request.agent));
          if (error)
            return `<section class="rt-choice">${target}<div class="rt-error">${problem(error)}</div></section>`;
          const defaults = value.selection.models.find(
            (m) => m.candidateId === value.selection.defaultId,
          )?.rawModelId;
          const groups = { added: "新增", updated: "更新", retained: "保留", removed: "移除" };
          const changes = Object.entries(value.changes || {})
            .filter(([, ids]) => ids.length)
            .map(([key, ids]) => tag(groups[key] + " " + ids.join("、")))
            .join("");
          const catalogOptions = (value.selection.catalogOptions ?? [])
            .map((row, i) => {
              const id = value.selection.models.find((m) => m.candidateId === row.id)?.rawModelId;
              return tag(
                `${i + 1}. ${id} · ${row.visible ? "显示" : "隐藏"} · ${row.window ? Number(row.window).toLocaleString("zh-CN") : "跟随候选"}`,
              );
            })
            .join("");
          const roles = Object.entries(value.selection.roles).map(
            ([role, id]) =>
              role + " → " + value.selection.models.find((m) => m.candidateId === id)?.rawModelId,
          );
          return `<section class="rt-choice" data-preview="${index}"><label class="rt-pick"><input type="checkbox" name="apply" value="${index}" ${value.warnings.length ? "" : "checked"}>${target}${tag(value.unchanged ? "无变化" : value.warnings.length ? "需确认" : "待应用")}</label>
          <div class="rt-list">${changes}${catalogOptions}</div>
          <p>默认模型　${esc(defaults || "保留原设置")}　${esc(roles.join(" · "))}</p>
          ${value.routes.map((route) => `<div class="rt-route"><b>${esc(route.model)}</b><small>${esc(list.formats[route.apiFormat] || "")} · ${esc(route.transport || "HTTP")}</small><code>${esc(route.url)}</code></div>`).join("")}
          ${value.files.map((file) => `<details><summary>${esc(file.path)}</summary><code>${esc(file.fields.join(" · "))}</code></details>`).join("")}
          ${value.warnings.map((w) => `<p class="rt-error">${esc(w)}</p>`).join("")}<div role="status" data-outcome></div></section>`;
        })
        .join("");
      show(
        "确认配置变更",
        "勾选要由 Turbo 接管的智能体。确认后请重新加载对应客户端。",
        content,
        button("back", "返回调整") + (results.some((r) => r.value) ? submit("确认应用") : ""),
        async (form) => {
          const chosen = new FormData(form).getAll("apply");
          if (!chosen.length) throw new Error("没有选中可以应用的目标。");
          let count = 0;
          for (const i of chosen) {
            const section = ui(`[data-preview="${i}"]`);
            const row = results[i];
            const box = ui("input", section);
            const outcome = ui("[data-outcome]", section);
            box.disabled = true;
            try {
              await call("apply_application", { ticket: row.value.ticket });
              outcome.textContent = "已写入，等待请求验证。";
              count++;
            } catch (error) {
              outcome.className = "rt-error";
              outcome.innerHTML = problem(error);
              const retry = document.createElement("button");
              retry.className = "rt-button";
              retry.type = "button";
              retry.textContent = "重新预览此项";
              retry.onclick = () =>
                run(async () => {
                  const request = { ...row.request, revision: state.catalog.revision };
                  const value = await call("preview_application", { request });
                  showPreview([{ request, value }], back);
                });
              section.append(retry);
            }
          }
          if (count === chosen.length) {
            checked.clear();
            selecting = false;
            close();
            navigate("agents");
          }
          await reload(
            `已应用 ${count} 个目标。${count === chosen.length ? "请重载对应客户端。" : "未成功的目标可单独重试。"}`,
          );
        },
      );
      ui('[data-rt="back"]').onclick = (event) => {
        event.stopPropagation();
        back();
      };
    }
    async function act(control) {
      const { rt: action, id } = control.dataset;
      if (!state) await reload();
      const item = find(id);
      const target = state.targets.find((t) => t.id === id);
      switch (action) {
        case "close":
          close();
          break;
        case "providers":
          viewProviders(id);
          break;
        case "manage-agents":
          manageAgents();
          break;
        case "reload":
          await reload("", true);
          break;
        case "add":
          editor();
          break;
        case "edit":
          editor(item);
          break;
        case "copy":
          editor(item, true);
          break;
        case "copy-text":
          await navigator.clipboard.writeText(control.previousElementSibling.textContent);
          control.textContent = "已复制";
          break;
        case "remove":
          confirmAction(
            `移除 ${item.rawModelId}`,
            "只从候选清单移除。各智能体已应用的配置会保留。",
            "移除候选",
            () => save(list.remove(state.catalog.models, id), "已移除候选。"),
          );
          break;
        case "start-pick":
        case "cancel-pick":
          checked.clear();
          selecting = action === "start-pick";
          renderCandidates();
          ui(selecting ? "[data-pick]" : '[data-rt="start-pick"]', catalog)?.focus({ preventScroll: true });
          break;
        case "pick-all": {
          const boxes = fields("[data-pick]", catalog);
          const clear = boxes.every((b) => b.checked);
          for (const box of boxes)
            if (clear) checked.delete(box.dataset.pick);
            else checked.add(box.dataset.pick);
          modelRows();
          break;
        }
        case "assign":
          assign(selected());
          break;
        case "select-agent":
          if (dialog.open) close();
          pickForAgent(id);
          break;
        case "configure":
          assign(
            target.selection.models.map((m) => find(m.candidateId) || m),
            target.selection.agent,
            target,
          );
          break;
        case "release":
          confirmAction(
            `解除 ${names[target.selection.agent]} 接入`,
            "恢复由 Turbo 写入且未被外部修改的字段。其他智能体和候选清单保持不变。",
            "解除接入",
            async () => {
              await call("release_target", { id });
              close();
              await reload("已解除接入。");
            },
          );
          break;
        case "retry":
          await call("retry_target", { id });
          await reload("已重试，请重载对应客户端。");
          break;
        case "key":
          keyEditor(id || null);
          break;
        case "clear-key":
          clearKey(id || null);
          break;
        case "skip-setup":
          await completeSetup(false);
          break;
        case "direct":
        case "managed":
          changeMode(id, action === "managed");
          break;
        case "discover":
          discovery();
          break;
      }
    }
    dialog.addEventListener("cancel", (e) => {
      e.preventDefault();
      if (!busy) close();
    });
    dialog.addEventListener("submit", (event) => {
      event.preventDefault();
      if (onSubmit) void run(() => onSubmit(event.target));
    });
    document.addEventListener("click", (event) => {
      const action = event.target.closest("[data-rt]");
      if (action) void run(() => act(action));
    });
    catalog.addEventListener("input", (event) => {
      if (event.target.hasAttribute("data-search")) {
        query = event.target.value;
        modelRows();
      }
    });
    catalog.addEventListener("change", (event) => {
      const field = event.target;
      const { pick } = field.dataset;
      if (!pick) return;
      if (field.checked) checked.add(pick);
      else checked.delete(pick);
      modelRows();
      ui(`[data-pick="${pick}"]`, catalog)?.focus({ preventScroll: true });
    });
    function reorder(id, before) {
      if (!before || id === before) return;
      void run(async () => {
        await save(list.move(state.catalog.models, id, before), "候选顺序已保存。");
        ui(`[data-move="${id}"]`, catalog)?.focus();
      });
    }
    catalog.addEventListener("keydown", (event) => {
      const { move, index } = event.target.dataset;
      if (!move || !["ArrowUp", "ArrowDown"].includes(event.key)) return;
      event.preventDefault();
      const handles = fields("[data-move]", catalog);
      reorder(move, handles[Number(index) + (event.key === "ArrowUp" ? -1 : 1)]?.dataset.move);
    });
    return {
      reorder,
      sourceName,
      canMaintainCodex: () =>
        Boolean(
          state &&
            client("codex")?.visible !== false &&
            connected("codex") &&
            !state.targets.some((t) => t.selection.agent === "codex"),
        ),
      activate(view) {
        if (view === activeView && state) return;
        activeView = view;
        if (
          (!state || ["agents", "settings", "catalog"].includes(view)) &&
          !busy &&
          !dialog.open &&
          !modelEditor.open
        )
          void run(() => reload());
      },
      observe(events, ready) {
        if (ready && state && !state.endpoint && !dialog.open && !busy) void run(() => reload());
        recent = events || [];
        if (state)
          for (const target of state.targets) {
            const node = fields("[data-verify]", agents).find((n) => n.dataset.verify === target.id);
            if (node) node.textContent = verificationLabel(target);
          }
      },
    };
  }
  window.TurboAgents = { bind, names };
})();
