(() => {
  "use strict";
  function requestsFor(rows, revision, targets) {
    if (!rows.length) throw new Error("请先选择一个模型。");
    const upstreamId = rows[0].upstreamId;
    if (rows.some((row) => row.upstreamId !== upstreamId))
      throw new Error("每次请选择同一上游的模型。不同上游可以分别应用。");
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
  if (typeof module !== "undefined") {
    module.exports = { requestsFor, verification };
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
  const title = (tag, name, note, actions = "") =>
    `<header class="rt-header"><div><span class="eyebrow">${tag}</span><h2>${name}</h2><p>${note}</p></div><div class="rt-actions">${actions}</div></header>`;
  const tag = (label, style = "") => `<span class="rt-tag ${style}">${esc(label)}</span>`;
  function bind({ invoke, navigate }) {
    const catalog = document.querySelector("[data-routing-catalog]");
    if (!catalog) return;
    const agents = document.querySelector("[data-routing-agents]");
    const upstreams = document.querySelector("[data-routing-upstreams]");
    const dialog = document.querySelector("#routing-dialog");
    const notice = document.querySelector("[data-routing-notice]");
    const codex = document.querySelector("[data-codex-catalog]");
    const checked = new Set();
    let state,
      recent = [],
      query = "",
      busy = false,
      dragId,
      onSubmit,
      requestVersion = 0,
      activeView;
    const selected = () => state.catalog.models.filter((row) => checked.has(row.candidateId));
    const find = (id) => state.catalog.models.find((row) => row.candidateId === id);
    const source = (id) => state.upstreams.find((item) => item.id === id);
    const sourceName = (id) => source(id)?.name || (id === "legacy" ? "待选上游" : "原上游已移除");
    const sources = (id) => state.upstreams.map((u) => option(u.id, u.name, id)).join("");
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
      dialog.innerHTML = `<form><header><div><h2 id="rt-form-heading">${esc(heading)}</h2><p>${esc(note)}</p></div><button class="rt-close" type="button" data-rt="close" aria-label="关闭">×</button></header>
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
    async function reload(message) {
      const data = await call("get_routing_state");
      state = data;
      for (const agent of state.agents) names[agent.id] = agent.name;
      const filter = document.querySelector('[data-filter="upstream"]');
      if (filter) filter.innerHTML = option("all", "全部上游", filter.value) + sources(filter.value);
      document.querySelector("[data-candidate-count]").textContent = data.catalog.models.length;
      for (const key of checked) if (!find(key)) checked.delete(key);
      renderCandidates();
      renderAgents();
      renderUpstreams();
      tell(
        message || Object.values(data.problems || {}).join(" · "),
        !message && Object.keys(data.problems || {}).length > 0,
      );
    }
    function modelRows() {
      const rows = state.catalog.models;
      const visible = rows.filter((m) =>
        [m.rawModelId, m.displayName, sourceName(m.upstreamId)]
          .join(" ")
          .toLowerCase()
          .includes(query.toLowerCase()),
      );
      const body = ui("[data-rows]", catalog);
      body.innerHTML =
        visible
          .map((m) => {
            const usages = list.usage(m, state.targets);
            const ref = usages.map((u) => names[u.agent] + (u.changed ? " · 有差异" : "")).join("、");
            const id = esc(m.candidateId);
            const position = rows.indexOf(m);
            return `<div class="rt-model" data-candidate="${id}">
          <input type="checkbox" data-pick="${id}" aria-label="选择 ${esc(m.rawModelId)}" ${checked.has(m.candidateId) ? "checked" : ""}>
          <button type="button" class="rt-move" draggable="true" aria-label="移动 ${esc(m.rawModelId)}" title="拖动排序，或使用上下方向键" data-move="${id}" data-index="${position}">⠿</button>
          <div class="rt-name"><b title="${esc(m.rawModelId)}">${esc(m.displayName || m.rawModelId)}</b><small>${esc(sourceName(m.upstreamId))}${m.source === "legacy" ? " · 旧版迁入" : m.source === "discovery" ? " · 上游发现" : ""}${m.displayName && m.displayName !== m.rawModelId ? " · " + esc(m.rawModelId) : ""}${m.contextWindow ? " · " + Number(m.contextWindow).toLocaleString("zh-CN") : ""}</small></div>
          <select aria-label="${esc(m.rawModelId)} 的 API 端点" data-endpoint="${id}">${formatOptions(m.apiFormat)}</select>
          <small class="rt-use" title="${esc(ref)}">${esc(ref || "尚未应用")}</small>
          <div class="rt-actions">${button("edit", "编辑", "", id)}${button("remove", "移除", "plain", id)}</div></div>`;
          })
          .join("") ||
        `<div class="rt-empty">${rows.length ? "没有匹配的候选。" : "从上游选择模型，或手动输入模型 ID。"}</div>`;
      ui("[data-count]", catalog).textContent = `${rows.length} 个候选 · 已选 ${checked.size} 个`;
      ui('[data-rt="assign"]', catalog).disabled = !checked.size;
      const all = ui('[data-rt="pick-all"]', catalog);
      all.textContent =
        visible.length && visible.every((row) => checked.has(row.candidateId)) ? "取消全选" : "全选";
      all.disabled = !visible.length;
    }
    function renderCandidates() {
      if (state.problems?.catalog) {
        catalog.innerHTML =
          title(
            "MODELS",
            "模型候选",
            "当前清单只读。请先检查目录，修复后重新加载。",
            button("reload", "重新加载"),
          ) +
          `<div class="rt-error">${problem(state.problems.catalog)}</div>` +
          button("codex", "Codex 目录设置", "plain");
        return;
      }
      catalog.innerHTML =
        title(
          "MODELS",
          "模型候选",
          "选择模型和 API 端点，再应用到智能体。",
          button("discover", "从上游发现") + button("add", "＋ 添加模型", "primary"),
        ) +
        `<div class="rt-toolbar"><input type="search" data-search placeholder="搜索模型或上游" aria-label="搜索模型或上游" value="${esc(query)}">${button("pick-all", "全选", "plain")}<small data-count></small>${button("assign", "应用到智能体", "primary")}</div>
      <div class="rt-rows" data-rows></div><footer class="rt-note">候选的改动只保存在 Turbo。已应用的设置可以单独更新或撤销。${button("codex", "Codex 目录设置", "plain")}</footer>`;
      modelRows();
    }
    async function save(rows, message) {
      await call("save_candidates", { revision: state.catalog.revision, models: rows });
      if (dialog.open) close();
      await reload(message);
    }
    function editor(item, copy = false) {
      const row = item || {};
      const id = copy ? null : row.candidateId;
      const origin = option("legacy", "稍后选择上游", row.upstreamId ?? "ai-cove");
      show(
        id ? "编辑候选" : copy ? "复制候选" : "添加模型",
        "选择实际使用的接口。窗口和推理能力不确定时可留空。",
        `<div class="rt-grid"><label>上游<select name="upstreamId">${sources(row.upstreamId ?? "ai-cove") + origin}</select></label>
        <label>API 端点<select name="apiFormat">${formatOptions(row.apiFormat)}</select></label>
        <label>模型 ID<input autofocus name="rawModelId" required value="${esc(copy ? "" : row.rawModelId)}" spellcheck="false"></label>
        <label>显示名称<input name="displayName" value="${esc(row.displayName)}" placeholder="默认使用模型 ID"></label>
        <label>上下文窗口<input name="contextWindow" type="number" min="1" step="1" value="${esc(row.contextWindow)}"></label>
        <label>默认推理档位<input name="reasoning" value="${esc(row.reasoning)}" placeholder="例如 high"></label>
        <label>推理档位<input name="reasoningLevels" value="${esc((row.reasoningLevels || []).join(", "))}" placeholder="用逗号分隔"></label>
        <label>输入类型<input name="inputs" value="${esc((row.inputModalities || []).join(", "))}" placeholder="text, image"></label></div>
        <p class="rt-note">上游声明的端点　${esc(row.advertisedFormats?.join("、") || "待确认")}</p>`,
        (id ? button("copy", "复制为新候选", "", id) : "") + submit("保存候选"),
        async (form) => {
          const values = Object.fromEntries(new FormData(form));
          const split = (value) =>
            value
              .split(/[,，]/)
              .map((t) => t.trim())
              .filter(Boolean);
          const next = {
            ...row,
            rawModelId: values.rawModelId.trim(),
            upstreamId: values.upstreamId,
            apiFormat: values.apiFormat || null,
            displayName: values.displayName.trim() || values.rawModelId.trim(),
            contextWindow: values.contextWindow ? Number(values.contextWindow) : null,
            reasoning: values.reasoning.trim() || null,
            reasoningLevels: split(values.reasoningLevels),
            inputModalities: split(values.inputs),
            source: "manual",
          };
          if (!list.same(row, next)) next.advertisedFormats = [];
          await save(list.edit(state.catalog.models, id, next), "候选已保存。");
        },
      );
    }

    function discovery() {
      let results = [];
      show(
        "从上游发现",
        "勾选需要的模型后加入候选。未勾选项会保留在这里。",
        `<div class="rt-toolbar"><select name="upstream" aria-label="发现模型的上游">${sources()}</select>${button("fetch", "获取列表")}<input type="search" placeholder="搜索模型" aria-label="筛选发现结果" data-find></div><div data-found></div>`,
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
      const select = ui('[name="upstream"]');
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
          const data = await call("discover_models", { id: select.value });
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
    function renderUpstreams() {
      upstreams.innerHTML =
        title(
          "UPSTREAMS",
          "上游",
          "每个地址单独授权。密钥保存在系统凭据库中。",
          button("new-source", "＋ 添加上游", "primary"),
        ) +
        state.upstreams
          .map(
            (
              u,
            ) => `<article class="rt-line"><div class="rt-name"><b>${esc(u.name)}</b><code>${esc(u.root)}</code></div>
          ${tag({ bearer: "Bearer", google: "Google API Key", anthropic: "Anthropic API Key" }[u.auth])}
          ${tag(u.credentialVersion ? "密钥已保存" : "待设置密钥", u.credentialVersion ? "ready" : "")}
          <div class="rt-actions">${button("set-source", u.credentialVersion ? "更换密钥" : "设置密钥", "", u.id)}${u.credentialVersion ? button("revoke", "撤销密钥", "plain", u.id) : ""}${u.id !== "ai-cove" ? button("remove-source", "删除", "plain", u.id) : ""}</div></article>`,
          )
          .join("") +
        '<footer class="rt-note">AI Cove 支持专用连接增强。自定义 HTTPS 上游默认按原生协议转发。</footer>';
    }
    function sourceEditor(u) {
      show(
        u ? "设置上游密钥" : "添加上游",
        "仅将密钥用于指定地址。更换地址或认证方式时请新建上游。",
        `<div class="rt-fields"><label>名称<input name="name" required value="${esc(u?.name)}" placeholder="用于区分同名模型"></label>
        <label>HTTPS 基址<input name="baseUrl" type="url" required value="${esc(u?.root)}" placeholder="https://gateway.example/v1" ${u ? "readonly" : ""}></label>
        <label>上游认证方式<select name="auth" ${u ? "disabled" : ""}>${option("bearer", "Authorization · Bearer", u?.auth)}${option("anthropic", "Anthropic · x-api-key", u?.auth)}${option("google", "Google · x-goog-api-key", u?.auth)}</select></label>
        <label>API 密钥<input required type="password" name="apiKey" autocomplete="new-password" placeholder="仅在输入时可见"></label></div>`,
        submit("保存并授权"),
        async (form) => {
          const input = Object.fromEntries(new FormData(form));
          input.id = u?.id ?? null;
          input.auth = u?.auth || input.auth;
          form.elements.apiKey.value = "";
          try {
            await call("save_upstream", { input });
          } finally {
            input.apiKey = "";
          }
          close();
          await reload(
            u?.credentialVersion ? "新凭据已保存，请在智能体页面重新应用。" : "已保存到系统凭据库。",
          );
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
    function renderAgents() {
      agents.innerHTML =
        title(
          "AGENTS",
          "智能体",
          "为每个客户端选择模型、默认项和角色。配置可以独立恢复。",
          button("reload", "重新检测"),
        ) +
        state.agents
          .map((agent) => {
            const targets = state.targets.filter((t) => t.selection.agent === agent.id);
            const items = targets
              .map(
                (
                  t,
                ) => `<div class="rt-target"><div class="rt-name"><b>${esc(sourceName(t.selection.upstreamId))} · ${t.selection.models.length} 个模型</b>
            <small>${esc(t.selection.models.map(appliedLabel).join("，"))}</small>
            ${t.selection.project ? `<small>${esc(t.selection.project)}</small>` : ""}
            ${t.problem ? `<div class="rt-error">${problem(t.problem)}</div>` : ""}</div>
            <span class="rt-tag" data-verify="${esc(t.id)}">${esc(verificationLabel(t))}</span>
            <div class="rt-actions">${t.problem ? button("retry", "重试", "", t.id) : ""}${button("configure", "调整", "", t.id)}${button("release", "解除接入", "plain", t.id)}</div></div>`,
              )
              .join("");
            return `<article class="rt-agent"><div class="rt-line"><span class="rt-monogram" aria-hidden="true">${esc(agent.name[0])}</span><div class="rt-name"><b>${esc(agent.name)}</b><div class="rt-location">${agent.error ? problem(agent.error) : `<small title="${esc(agent.paths.join(" · "))}">${esc(agent.paths.join(" · "))}</small>`}</div></div>
            ${tag(agent.detected ? "检测到配置" : "未找到配置")}
            <div class="rt-actions">${agent.id === "codex" ? button("codex", "目录设置", "plain") : ""}${button("select-agent", "选择模型", "", agent.id)}</div></div>${items}</article>`;
          })
          .join("") +
        `<footer class="rt-note">手工接入继续使用 <code>${esc(state.endpoint || "本机通道未启动")}</code>。由其他工具管理的配置可以仅导出。</footer>`;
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
      show(
        `为 ${names[agent]} 选择模型`,
        "本次未勾选的模型保留原有配置。",
        rows
          .map(
            (m) =>
              `<label class="rt-pick"><input type="checkbox" name="chosen" value="${esc(m.candidateId)}"><code>${esc(m.rawModelId)}</code><small>${esc(sourceName(m.upstreamId))}</small>${tag(list.formats[m.apiFormat] || "待选择")}</label>`,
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
      const discovered = state.agents.find((a) => a.id === agent)?.roles || [];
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
      return `<section class="rt-choice" data-agent="${agent}"><label class="rt-pick"><input type="checkbox" data-choose-agent ${preselect ? "checked" : ""}><b>${names[agent]}</b><small>${current ? "调整已应用版本" : ""}</small></label>
        <div class="rt-grid" ${preselect ? "" : "hidden"}>
        <label>默认模型<select name="defaultId">${defaults(prefs?.defaultId, agent === "gemini" ? "请选择默认模型" : "不指定默认项")}</select></label>${aliasInputs}${dialect}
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
              ...Object.entries(list.formats).map(([id, label]) => option(id, label)),
            ].join("");
            return `<div class="rt-override" data-model-id="${esc(m.candidateId)}"><code>${esc(m.rawModelId)}</code><select aria-label="${esc(m.rawModelId)} 的目标端点">${choices}</select>${saved ? '<label><input type="checkbox" data-remove> 移除</label>' : ""}${agent === "codex" ? codexOptions(m, prefs) : ""}</div>`;
          })
          .join("")}</details></div></section>`;
    }

    function assign(rows, agentId, binding) {
      const [base] = requestsFor(rows, state.catalog.revision, [{}]);
      if (!source(base.upstreamId)) throw new Error("请先编辑旧版候选，选择已授权的上游。");
      const apps = state.agents.filter((agent) => !agentId || agent.id === agentId);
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
          defaultId: ui('[name="defaultId"]', section).value,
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
                `<section class="rt-choice"><b>${names[request.agent]}</b>${error ? `<div class="rt-error">${problem(error)}</div>` : value.map((v) => `<p>${esc(v.path)}</p><pre>${esc(v.content)}</pre>${button("copy-text", "复制片段", "plain")}`).join("")}</section>`,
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
          const target = names[request.agent];
          if (error)
            return `<section class="rt-choice"><b>${target}</b><div class="rt-error">${problem(error)}</div></section>`;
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
          return `<section class="rt-choice" data-preview="${index}"><label class="rt-pick"><input type="checkbox" name="apply" value="${index}" ${value.warnings.length ? "" : "checked"}><b>${target}</b>${tag(value.unchanged ? "无变化" : value.warnings.length ? "需确认" : "待应用")}</label>
          <div class="rt-list">${changes}${catalogOptions}</div>
          <p>默认模型　${esc(defaults || "保留原设置")}　${esc(roles.join(" · "))}</p>
          ${value.routes.map((route) => `<div class="rt-route"><b>${esc(route.model)}</b><small>${esc(list.formats[route.apiFormat] || "")} · ${esc(route.transport || "HTTP")}</small><code>${esc(route.url)}</code></div>`).join("")}
          ${value.files.map((file) => `<details><summary>${esc(file.path)}</summary><code>${esc(file.fields.join(" · "))}</code></details>`).join("")}
          ${value.warnings.map((w) => `<p class="rt-error">${esc(w)}</p>`).join("")}<div role="status" data-outcome></div></section>`;
        })
        .join("");
      show(
        "确认配置变更",
        "请勾选确认的目标。写入后重载对应客户端，实际请求只验证模型和端点，无法区分角色。",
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
    function showCodex(open) {
      if (open && state.targets.some((t) => t.selection.agent === "codex" && t.active)) {
        navigate("agents");
        tell("Codex 目录由智能体配置管理。请在下方调整，或解除接入后编辑原目录。");
        return;
      }
      catalog.hidden = open;
      codex.hidden = !open;
      navigate("catalog");
    }
    async function act(control) {
      const { rt: action, id } = control.dataset;
      const item = find(id);
      const target = state.targets.find((t) => t.id === id);
      switch (action) {
        case "close":
          close();
          break;
        case "reload":
          await reload();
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
        case "codex":
          showCodex(true);
          break;
        case "all-models":
          showCodex(false);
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
        case "new-source":
          sourceEditor();
          break;
        case "set-source":
          sourceEditor(source(id));
          break;
        case "remove-source": {
          const models = state.catalog.models.filter((m) => m.upstreamId === id).map((m) => m.rawModelId);
          const apps = state.targets
            .filter((t) => t.selection.upstreamId === id)
            .map((t) => names[t.selection.agent]);
          if (models.length || apps.length) {
            show(
              "上游仍在使用",
              "请先解除对应接入，再移除该上游的候选。",
              `<p>智能体　${esc(apps.join("、") || "无")}</p><p>模型候选　${esc(models.join("、") || "无")}</p>`,
              button("close", "知道了", "primary"),
            );
            break;
          }
          confirmAction(
            "删除 " + sourceName(id),
            "删除该上游并撤销保存在本机的密钥。",
            "确认删除",
            async () => {
              await call("remove_upstream", { id });
              close();
              await reload("已移除上游。");
            },
          );
          break;
        }
        case "revoke": {
          const users = state.targets
            .filter((t) => t.selection.upstreamId === id)
            .map((t) => names[t.selection.agent]);
          confirmAction(
            "撤销上游密钥",
            users.length ? `下列智能体将停止使用此密钥　${users.join("、")}。` : "该密钥将从本机凭据库删除。",
            "确认撤销",
            async () => {
              await call("revoke_credential", { id });
              close();
              await reload("已撤销密钥。");
            },
          );
          break;
        }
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
      const { pick, endpoint } = field.dataset;
      if (pick) {
        if (field.checked) checked.add(pick);
        else checked.delete(pick);
        modelRows();
        ui(`[data-pick="${pick}"]`, catalog)?.focus();
      }
      if (endpoint) {
        const previous = find(endpoint);
        const next = { ...previous, apiFormat: field.value || null, source: "manual" };
        field.value = previous.apiFormat || "";
        void run(async () => {
          await save(
            list.edit(state.catalog.models, endpoint, next),
            "端点已保存。需要更新的智能体可单独应用。",
          );
          ui(`[data-endpoint="${endpoint}"]`, catalog)?.focus();
        });
      }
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
      reorder(move, state.catalog.models[Number(index) + (event.key === "ArrowUp" ? -1 : 1)]?.candidateId);
    });
    catalog.addEventListener("dragstart", (event) => {
      dragId = event.target.dataset.move;
      if (dragId) event.dataTransfer.setData("text/plain", dragId);
    });
    catalog.addEventListener("dragover", (event) => {
      if (dragId) event.preventDefault();
    });
    catalog.addEventListener("drop", (event) => {
      if (!dragId) return;
      event.preventDefault();
      reorder(dragId, event.target.closest("[data-candidate]")?.dataset.candidate);
      dragId = null;
    });
    catalog.addEventListener("dragend", () => {
      dragId = null;
    });
    return {
      sourceName: (id) => (state ? sourceName(id) : id),
      activate(view) {
        if (view === activeView && state) return;
        activeView = view;
        if (view !== "catalog") {
          catalog.hidden = false;
          codex.hidden = true;
        }
        if ((!state || ["agents", "upstreams", "catalog"].includes(view)) && !busy && !dialog.open)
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
