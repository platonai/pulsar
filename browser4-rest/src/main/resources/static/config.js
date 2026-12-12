"use strict";

// Theme bootstrap. Loaded from <head>, so it runs before the stylesheet is parsed and the
// first paint already has the right palette instead of flashing dark on a light page.
(() => {
  const root = document.documentElement;
  let choice = 'auto';
  try { choice = localStorage.getItem('b4.agent.web.theme') || 'auto'; } catch (ignored) { /* file:// */ }
  if (choice !== 'light' && choice !== 'dark') choice = 'auto';
  const prefersDark = !window.matchMedia || window.matchMedia('(prefers-color-scheme: dark)').matches;
  root.dataset.theme = choice === 'auto' ? (prefersDark ? 'dark' : 'light') : choice;
  root.dataset.themeChoice = choice;
})();

/**
 * The page needs a parsed DOM, and this file is loaded from <head> so that the bootstrap
 * above beats the first paint; the app itself therefore waits for the document.
 */
const boot = () => {

  // ---------------------------------------------------------------------------
  // i18n — Chinese (default) and English dictionaries
  // ---------------------------------------------------------------------------
  const STORE_LANG = 'b4.agent.web.lang';
  const I18N = {
    zh: {
      'cfg.page.title': 'Browser4 · 系统配置',
      'cfg.page.heading': '系统配置',
      'cfg.page.description': 'Browser4 系统配置：查看系统信息，设置或清除运行时配置覆盖。',
      'cfg.lang.title': '切换语言',
      'cfg.refresh': '刷新',
      'cfg.back_to_agent': '返回 Agent 控制台',
      'cfg.health.checking': '检测中…',
      'cfg.health.ok': '后端已连接',
      'cfg.health.bad': '后端未连接',
      'cfg.system.title': '系统信息',
      'cfg.system.version': '版本',
      'cfg.system.commit': 'Git 提交',
      'cfg.system.branch': '分支',
      'cfg.system.build_time': '构建时间',
      'cfg.system.health': '服务状态',
      'cfg.group.llm': 'LLM 与模型',
      'cfg.group.llm.hint': '单次请求的模型配额',
      'cfg.group.agent': 'Agent 运行',
      'cfg.group.agent.hint': '单次 agent 运行的累计预算',
      'cfg.group.skill': '技能',
      'cfg.group.skill.hint': '任务成功后自动总结、注册或追加 SKILL 的相关设置',
      'cfg.group.other': '其他',
      'cfg.group.other.hint': '未归类的配置项',
      'cfg.runtime.title': '运行时配置',
      'cfg.runtime.note': '只有后端白名单内的配置项可以覆盖；覆盖值立即生效，只保存在内存中，重启后回落到配置文件的值。',
      'cfg.runtime.empty': '当前后端没有可覆盖的配置项。',
      'cfg.readonly.title': '只读配置',
      'cfg.readonly.note': '后端进程的当前值，仅供查看，不能在页面修改。',
      'cfg.readonly.group.service': '服务',
      'cfg.readonly.group.browser': '浏览器',
      'cfg.readonly.group.agent': '智能体',
      'cfg.readonly.group.storage': '存储',
      'cfg.readonly.group.runtime': '运行环境',
      'cfg.readonly.server_port': '服务端口',
      'cfg.readonly.server_servlet_context_path': '上下文路径',
      'cfg.readonly.browser4_async_timeout_seconds': '异步请求超时（秒）',
      'cfg.readonly.mcp_http_enabled': 'MCP over HTTP',
      'cfg.readonly.browser_display_mode': '浏览器显示模式',
      'cfg.readonly.browser_profile_mode': '浏览器 Profile 模式',
      'cfg.readonly.browser_stealth_enabled': '反检测注入',
      'cfg.readonly.browser_channels': '可用浏览器通道',
      'cfg.readonly.browser_behavior_stealth_provider': '生效的 Stealth Provider',
      'cfg.readonly.browser_behavior_humanization_provider': '生效的交互拟人化 Provider',
      'cfg.readonly.browser4_agent_sandbox': '沙箱后端',
      'cfg.readonly.browser4_agent_workspace_isolation': '工作区隔离',
      'cfg.readonly.browser4_agent_access': '默认访问级别',
      'cfg.readonly.data_dir': '数据目录',
      'cfg.readonly.java_version': 'Java 版本',
      'cfg.readonly.os': '操作系统',
      'cfg.readonly.jvm_max_heap': 'JVM 最大堆',
      'cfg.readonly.cpu_processors': 'CPU 核数',
      'cfg.readonly.file_encoding': '默认字符编码',
      'cfg.runtime.configured': '配置文件值',
      'cfg.runtime.default': '内置默认值',
      'cfg.runtime.override': '当前覆盖值',
      'cfg.runtime.effective': '生效值',
      'cfg.runtime.badge_override': '覆盖中',
      'cfg.runtime.badge_configured': '来自配置',
      'cfg.runtime.badge_default': '默认值',
      'cfg.runtime.value_label': '新的覆盖值',
      'cfg.runtime.value_placeholder': '非负整数，或 unlimited',
      'cfg.runtime.placeholder.boolean': 'true 或 false',
      'cfg.runtime.placeholder.mode': 'draft / auto / off',
      'cfg.runtime.placeholder.ratio': '0.0 – 1.0',
      'cfg.runtime.save': '保存覆盖',
      'cfg.runtime.clear': '清除覆盖',
      'cfg.runtime.saved': '已设置 {key} 的运行时覆盖',
      'cfg.runtime.cleared': '已清除 {key} 的运行时覆盖',
      'cfg.runtime.no_value': '请先填写一个覆盖值',
      'cfg.runtime.update_failed': '更新失败',
      'cfg.runtime.unlimited': '{value}（不限）',
      'cfg.runtime.load_failed': '读取配置失败',
      'cfg.updated_at': '更新于 {time}',
      'cfg.banner.unreachable': '连不上后端 {url}。确认后端已启动，或在地址栏用 ?backend=http://主机:端口 指定地址。',
      'cfg.footer': '覆盖值只保存在后端内存中，重启后自动清除；配置项由后端白名单决定。',
      'cfg.noscript': '这个页面需要启用 JavaScript 才能管理配置。',
      'cfg.missing': '—',
    },
    en: {
      'cfg.page.title': 'Browser4 · System Configuration',
      'cfg.page.heading': 'System Configuration',
      'cfg.page.description': 'Browser4 system configuration: inspect system info and set or clear runtime config overrides.',
      'cfg.lang.title': 'Switch language',
      'cfg.refresh': 'Refresh',
      'cfg.back_to_agent': 'Back to agent console',
      'cfg.health.checking': 'Checking…',
      'cfg.health.ok': 'Backend connected',
      'cfg.health.bad': 'Backend unreachable',
      'cfg.system.title': 'System info',
      'cfg.system.version': 'Version',
      'cfg.system.commit': 'Git commit',
      'cfg.system.branch': 'Branch',
      'cfg.system.build_time': 'Build time',
      'cfg.system.health': 'Service status',
      'cfg.group.llm': 'LLM & models',
      'cfg.group.llm.hint': 'Per-request model quota',
      'cfg.group.agent': 'Agent runs',
      'cfg.group.agent.hint': 'Cumulative budget of one agent run',
      'cfg.group.skill': 'Skills',
      'cfg.group.skill.hint': 'Auto-summarize, register, and append SKILLs after a successful task',
      'cfg.group.other': 'Other',
      'cfg.group.other.hint': 'Configuration that does not belong to a known group',
      'cfg.runtime.title': 'Runtime configuration',
      'cfg.runtime.note': 'Only backend-whitelisted keys can be overridden. An override is effective immediately, lives in memory only, and falls back to the configuration file after a restart.',
      'cfg.runtime.empty': 'This backend exposes no overridable configuration keys.',
      'cfg.readonly.title': 'Read-only configuration',
      'cfg.readonly.note': 'Current values of the backend process; shown for reference and cannot be edited here.',
      'cfg.readonly.group.service': 'Service',
      'cfg.readonly.group.browser': 'Browser',
      'cfg.readonly.group.agent': 'Agent',
      'cfg.readonly.group.storage': 'Storage',
      'cfg.readonly.group.runtime': 'Runtime',
      'cfg.readonly.server_port': 'Server port',
      'cfg.readonly.server_servlet_context_path': 'Context path',
      'cfg.readonly.browser4_async_timeout_seconds': 'Async request timeout (s)',
      'cfg.readonly.mcp_http_enabled': 'MCP over HTTP',
      'cfg.readonly.browser_display_mode': 'Browser display mode',
      'cfg.readonly.browser_profile_mode': 'Browser profile mode',
      'cfg.readonly.browser_stealth_enabled': 'Stealth injection',
      'cfg.readonly.browser_channels': 'Available browser channels',
      'cfg.readonly.browser_behavior_stealth_provider': 'Effective stealth provider',
      'cfg.readonly.browser_behavior_humanization_provider': 'Effective humanization provider',
      'cfg.readonly.browser4_agent_sandbox': 'Sandbox backend',
      'cfg.readonly.browser4_agent_workspace_isolation': 'Workspace isolation',
      'cfg.readonly.browser4_agent_access': 'Default access preset',
      'cfg.readonly.data_dir': 'Data directory',
      'cfg.readonly.java_version': 'Java version',
      'cfg.readonly.os': 'Operating system',
      'cfg.readonly.jvm_max_heap': 'JVM max heap',
      'cfg.readonly.cpu_processors': 'CPU processors',
      'cfg.readonly.file_encoding': 'Default file encoding',
      'cfg.runtime.configured': 'Configuration value',
      'cfg.runtime.default': 'Built-in default',
      'cfg.runtime.override': 'Current override',
      'cfg.runtime.effective': 'Effective value',
      'cfg.runtime.badge_override': 'Overridden',
      'cfg.runtime.badge_configured': 'From config',
      'cfg.runtime.badge_default': 'Default',
      'cfg.runtime.value_label': 'New override value',
      'cfg.runtime.value_placeholder': 'Non-negative integer, or unlimited',
      'cfg.runtime.placeholder.boolean': 'true or false',
      'cfg.runtime.placeholder.mode': 'draft / auto / off',
      'cfg.runtime.placeholder.ratio': '0.0 – 1.0',
      'cfg.runtime.save': 'Save override',
      'cfg.runtime.clear': 'Clear override',
      'cfg.runtime.saved': 'Runtime override set for {key}',
      'cfg.runtime.cleared': 'Runtime override cleared for {key}',
      'cfg.runtime.no_value': 'Enter an override value first',
      'cfg.runtime.update_failed': 'Update failed',
      'cfg.runtime.unlimited': '{value} (unlimited)',
      'cfg.runtime.load_failed': 'Could not load configuration',
      'cfg.updated_at': 'Updated at {time}',
      'cfg.banner.unreachable': 'Cannot reach backend {url}. Start it, or pass ?backend=http://host:port in the address bar.',
      'cfg.footer': 'Overrides live in the backend memory only and are cleared on restart; the backend whitelist decides which keys can be overridden.',
      'cfg.noscript': 'This page requires JavaScript to manage configuration.',
      'cfg.missing': '—',
    },
  };

  function currentLang() {
    let stored = null;
    try { stored = localStorage.getItem(STORE_LANG); } catch (ignored) { /* file:// */ }
    return stored === 'en' ? 'en' : 'zh';
  }

  function t(key) {
    const dict = I18N[currentLang()] || I18N.zh;
    return dict[key] || I18N.zh[key] || key;
  }

  function applyStaticText() {
    document.documentElement.lang = currentLang() === 'en' ? 'en' : 'zh-CN';
    document.querySelectorAll('[data-i18n]').forEach((el) => {
      if (el.dataset.i18nHtml) el.innerHTML = t(el.dataset.i18n);
      else el.textContent = t(el.dataset.i18n);
    });
    document.querySelectorAll('[data-i18n-title]').forEach((el) => {
      el.title = t(el.dataset.i18nTitle);
    });
    document.querySelectorAll('[data-i18n-content]').forEach((el) => {
      el.setAttribute('content', t(el.dataset.i18nContent));
    });
    document.title = t('cfg.page.title');
  }

  // ---------------------------------------------------------------------------
  // Backend resolution — same rules as agent.html
  // ---------------------------------------------------------------------------
  const SAME_ORIGIN = /^https?:$/.test(location.protocol);
  const DEFAULT_BACKEND = 'http://127.0.0.1:18182';
  const STORE_BACKEND = 'b4.agent.web.backend';
  const STORE_THEME = 'b4.agent.web.theme';

  function readStore(key) {
    try { return localStorage.getItem(key); } catch (ignored) { return null; }
  }

  function resolveBackend() {
    const params = new URLSearchParams(location.search);
    const stored = readStore(STORE_BACKEND);
    return (params.get('backend') || (SAME_ORIGIN ? location.origin : stored) || DEFAULT_BACKEND)
      .replace(/\/+$/, '');
  }

  const state = {
    backend: resolveBackend(),
    keys: [],
    readonly: [],
    build: null,
    health: null,
    healthUp: null,
    loaded: false,
    updatedAt: 0,
  };

  function $(id) { return document.getElementById(id); }

  function apiUrl(path) {
    return state.backend + path;
  }

  async function apiJson(path, options, timeoutMs) {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), timeoutMs || 20000);
    try {
      const response = await fetch(apiUrl(path), Object.assign({ cache: 'no-store', signal: controller.signal }, options || {}));
      const text = await response.text();
      let body = null;
      if (text) {
        try { body = JSON.parse(text); } catch (ignored) { body = text; }
      }
      if (!response.ok) {
        const detail = body && typeof body === 'object' ? (body.error || body.message) : body;
        const hint = body && typeof body === 'object' ? body.hint : null;
        const error = new Error([detail || ('HTTP ' + response.status), hint].filter(Boolean).join(' — '));
        error.status = response.status;
        throw error;
      }
      return body;
    } finally {
      clearTimeout(timer);
    }
  }

  // ---------------------------------------------------------------------------
  // Rendering
  // ---------------------------------------------------------------------------
  function missing() { return t('cfg.missing'); }

  function text(value) {
    return value === null || value === undefined || value === '' ? missing() : String(value);
  }

  function formatTime(value) {
    if (!value) return missing();
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return String(value);
    return date.toLocaleString();
  }

  function setHealth(up, detail) {
    const pill = $('healthPill');
    pill.className = 'pill ' + (up === true ? 'ok' : up === false ? 'bad' : '');
    pill.textContent = up === true ? t('cfg.health.ok') : up === false ? t('cfg.health.bad') : t('cfg.health.checking');
    pill.title = detail || state.backend;
  }

  function showBanner(message, ok) {
    const banner = $('banner');
    banner.textContent = message;
    banner.className = 'banner' + (ok ? ' ok' : '');
  }

  function hideBanner() {
    const banner = $('banner');
    banner.className = 'banner hidden';
    banner.textContent = '';
  }

  function setConfigMessage(message, kind) {
    const el = $('configMessage');
    el.textContent = message || '';
    el.className = 'message' + (kind ? ' ' + kind : '');
  }

  function addRow(dl, label, value) {
    const dt = document.createElement('dt');
    dt.textContent = label;
    const dd = document.createElement('dd');
    dd.textContent = value;
    dl.appendChild(dt);
    dl.appendChild(dd);
  }

  function renderSystemInfo() {
    const dl = $('systemInfo');
    dl.replaceChildren();
    const build = state.build || {};
    const health = state.health || {};
    addRow(dl, t('cfg.system.version'), text(build.version));
    const commit = build.gitCommitIdAbbrev || build.gitCommitId;
    addRow(dl, t('cfg.system.commit'), text(commit));
    addRow(dl, t('cfg.system.branch'), text(build.gitBranch));
    addRow(dl, t('cfg.system.build_time'), formatTime(build.buildTime));
    addRow(dl, t('cfg.system.health'), text(health.status));
  }

  function renderUpdated() {
    const el = $('configUpdated');
    el.textContent = state.updatedAt
      ? t('cfg.updated_at').replace('{time}', new Date(state.updatedAt).toLocaleTimeString())
      : '';
  }

  function badgeFor(item) {
    const badge = document.createElement('span');
    if (item.override !== null && item.override !== undefined) {
      badge.className = 'badge override';
      badge.textContent = t('cfg.runtime.badge_override');
    } else if (item.configured !== null && item.configured !== undefined) {
      badge.className = 'badge configured';
      badge.textContent = t('cfg.runtime.badge_configured');
    } else {
      badge.className = 'badge default';
      badge.textContent = t('cfg.runtime.badge_default');
    }
    return badge;
  }

  function effectiveText(item) {
    if (item.effective === null || item.effective === undefined) return missing();
    if (item.unlimited) return t('cfg.runtime.unlimited').replace('{value}', String(item.effective));
    return String(item.effective);
  }

  /** The expected value shape, inferred from the key namespace the registry exposes. */
  function placeholderFor(key) {
    if (key.endsWith('.enabled') || key.endsWith('Gate')) return t('cfg.runtime.placeholder.boolean');
    if (key.endsWith('.registerMode')) return t('cfg.runtime.placeholder.mode');
    if (key.endsWith('Similarity')) return t('cfg.runtime.placeholder.ratio');
    return t('cfg.runtime.value_placeholder');
  }

  function renderKeys() {
    const container = $('configKeys');
    container.replaceChildren();
    $('configEmpty').classList.toggle('hidden', state.keys.length > 0);

    groupKeys(state.keys).forEach(({ group, items }) => {
      const section = document.createElement('section');
      section.className = 'config-group';
      section.dataset.group = group;

      const head = document.createElement('div');
      head.className = 'group-head';
      const title = document.createElement('h3');
      title.textContent = t('cfg.group.' + group);
      const hint = document.createElement('span');
      hint.className = 'hint';
      hint.textContent = t('cfg.group.' + group + '.hint');
      head.appendChild(title);
      head.appendChild(hint);
      section.appendChild(head);

      const list = document.createElement('div');
      list.className = 'keys';
      items.forEach((item) => list.appendChild(renderKeyCard(item)));
      section.appendChild(list);
      container.appendChild(section);
    });
  }

  /** Localize a key through [id], falling back to [fallback] when the dictionary has no entry. */
  function i18nOrDefault(id, fallback) {
    const dict = I18N[currentLang()] || I18N.zh;
    return Object.prototype.hasOwnProperty.call(dict, id) ? dict[id] : fallback;
  }

  /** Localize a read-only key reported by the backend; unknown keys stay verbatim. */
  function readonlyLabel(key) {
    const id = 'cfg.readonly.' + String(key || '').replace(/[^A-Za-z0-9]+/g, '_').replace(/^_+|_+$/g, '');
    return i18nOrDefault(id, String(key || ''));
  }

  /** Read-only groups in display order; any group the backend adds later follows. */
  const READONLY_GROUPS = ['service', 'browser', 'agent', 'storage', 'runtime'];

  function renderReadonly() {
    const container = $('readonlyKeys');
    container.replaceChildren();

    const byGroup = new Map();
    state.readonly.forEach((item) => {
      const group = item.group || 'other';
      if (!byGroup.has(group)) byGroup.set(group, []);
      byGroup.get(group).push(item);
    });

    const order = READONLY_GROUPS.concat(
      [...byGroup.keys()].filter((group) => !READONLY_GROUPS.includes(group))
    );
    order.forEach((group) => {
      const items = byGroup.get(group);
      if (!items) return;
      const section = document.createElement('section');
      section.className = 'config-group';
      section.dataset.group = group;

      const head = document.createElement('div');
      head.className = 'group-head';
      const title = document.createElement('h3');
      title.textContent = i18nOrDefault('cfg.readonly.group.' + group, group);
      head.appendChild(title);
      section.appendChild(head);

      const dl = document.createElement('dl');
      dl.className = 'kv';
      items.forEach((item) => addRow(dl, readonlyLabel(item.key), text(item.value)));
      section.appendChild(dl);
      container.appendChild(section);
    });

    $('readonlyCard').classList.toggle('hidden', state.readonly.length === 0);
  }

  /** Groups the page knows how to title, in display order. */
  const KNOWN_GROUPS = ['llm', 'agent', 'skill'];

  /** Known group order first, then any group the backend adds later in first-seen order. */
  function groupKeys(keys) {
    const byGroup = new Map();
    keys.forEach((item) => {
      const group = groupOf(item);
      if (!byGroup.has(group)) byGroup.set(group, []);
      byGroup.get(group).push(item);
    });
    const ordered = [];
    KNOWN_GROUPS.forEach((group) => {
      if (byGroup.has(group)) ordered.push({ group, items: byGroup.get(group) });
    });
    byGroup.forEach((items, group) => {
      if (!KNOWN_GROUPS.includes(group)) ordered.push({ group, items });
    });
    return ordered;
  }

  /** Prefer the group the backend reports; fall back to the key namespace for older backends. */
  function groupOf(item) {
    const declared = (item.group || '').trim();
    if (declared) return KNOWN_GROUPS.includes(declared) ? declared : 'other';
    const key = item.key || '';
    if (key.includes('.skill.')) return 'skill';
    if (key.includes('.llm.')) return 'llm';
    if (key.startsWith('agent.')) return 'agent';
    return 'other';
  }

  function renderKeyCard(item) {
    const card = document.createElement('article');
    card.className = 'key-card';
    card.dataset.key = item.key;

    const head = document.createElement('div');
    head.className = 'key-head';
    const name = document.createElement('code');
    name.className = 'key-name';
    name.textContent = item.key;
    head.appendChild(name);
    head.appendChild(badgeFor(item));
    card.appendChild(head);

    if (item.description) {
      const desc = document.createElement('p');
      desc.className = 'key-desc';
      desc.textContent = item.description;
      card.appendChild(desc);
    }

    const values = document.createElement('dl');
    values.className = 'key-values';
    addRow(values, t('cfg.runtime.configured'), text(item.configured));
    addRow(values, t('cfg.runtime.default'), text(item.default));
    addRow(values, t('cfg.runtime.override'), text(item.override));
    addRow(values, t('cfg.runtime.effective'), effectiveText(item));
    card.appendChild(values);

    const actions = document.createElement('div');
    actions.className = 'key-actions';

    const inputId = 'cfg-value-' + item.key.replace(/[^A-Za-z0-9_-]+/g, '-');
    const field = document.createElement('label');
    field.className = 'field';
    field.htmlFor = inputId;
    const fieldLabel = document.createElement('span');
    fieldLabel.textContent = t('cfg.runtime.value_label');
    const input = document.createElement('input');
    input.type = 'text';
    input.id = inputId;
    input.autocomplete = 'off';
    input.spellcheck = false;
    input.placeholder = placeholderFor(item.key);
    input.value = item.override === null || item.override === undefined ? '' : String(item.override);
    field.appendChild(fieldLabel);
    field.appendChild(input);
    actions.appendChild(field);

    const save = document.createElement('button');
    save.type = 'button';
    save.className = 'btn primary';
    save.dataset.act = 'save';
    save.dataset.key = item.key;
    save.textContent = t('cfg.runtime.save');
    actions.appendChild(save);

    const clear = document.createElement('button');
    clear.type = 'button';
    clear.className = 'btn ghost';
    clear.dataset.act = 'clear';
    clear.dataset.key = item.key;
    clear.textContent = t('cfg.runtime.clear');
    clear.disabled = item.override === null || item.override === undefined;
    actions.appendChild(clear);

    const status = document.createElement('span');
    status.className = 'row-status';
    status.setAttribute('role', 'status');
    actions.appendChild(status);

    card.appendChild(actions);
    return card;
  }

  function setRowStatus(status, message, kind) {
    if (!status) return;
    status.textContent = message || '';
    status.className = 'row-status' + (kind ? ' ' + kind : '');
  }

  // ---------------------------------------------------------------------------
  // Data loading and mutations
  // ---------------------------------------------------------------------------
  async function loadConfig() {
    const payload = await apiJson('/api/config');
    state.keys = payload && Array.isArray(payload.keys) ? payload.keys : [];
    renderKeys();
  }

  async function loadAll() {
    hideBanner();
    state.healthUp = null;
    setHealth(null);
    setConfigMessage('', '');
    const refresh = $('refreshBtn');
    refresh.disabled = true;
    try {
      const [health, build, readonly] = await Promise.all([
        apiJson('/api/system/health'),
        apiJson('/api/system/build'),
        // Older backends do not expose the read-only view; the page still works.
        apiJson('/api/system/config').catch(() => null),
      ]);
      state.health = health;
      state.build = build;
      state.readonly = readonly && Array.isArray(readonly.items) ? readonly.items : [];
      state.healthUp = !!(health && health.status === 'healthy');
      renderSystemInfo();
      renderReadonly();
      await loadConfig();
      state.loaded = true;
      state.updatedAt = Date.now();
      renderUpdated();
      setHealth(state.healthUp, state.backend);
    } catch (error) {
      state.loaded = false;
      state.healthUp = false;
      state.readonly = [];
      renderReadonly();
      setHealth(false, error.message);
      showBanner(t('cfg.banner.unreachable').replace('{url}', state.backend) + ' ' + (error.message || ''));
      $('configEmpty').classList.add('hidden');
    } finally {
      refresh.disabled = false;
    }
  }

  async function applyAction(act, key, card) {
    const input = card.querySelector('input[type="text"]');
    const status = card.querySelector('.row-status');
    setRowStatus(status, '', '');
    setConfigMessage('', '');
    const buttons = Array.from(card.querySelectorAll('button'));
    buttons.forEach((button) => { button.disabled = true; });
    try {
      if (act === 'save') {
        const value = (input.value || '').trim();
        if (!value) {
          setRowStatus(status, t('cfg.runtime.no_value'), 'err');
          return;
        }
        await apiJson('/api/config/' + encodeURIComponent(key) + '?value=' + encodeURIComponent(value), { method: 'PUT' });
        setConfigMessage(t('cfg.runtime.saved').replace('{key}', key), 'ok');
      } else {
        await apiJson('/api/config/' + encodeURIComponent(key), { method: 'DELETE' });
        setConfigMessage(t('cfg.runtime.cleared').replace('{key}', key), 'ok');
      }
      await loadConfig();
      state.updatedAt = Date.now();
      renderUpdated();
    } catch (error) {
      setRowStatus(status, error.message || t('cfg.runtime.update_failed'), 'err');
    } finally {
      buttons.forEach((button) => { button.disabled = false; });
    }
  }

  // ---------------------------------------------------------------------------
  // Init
  // ---------------------------------------------------------------------------
  function bindEvents() {
    $('refreshBtn').addEventListener('click', () => { void loadAll(); });

    $('langToggle').addEventListener('click', () => {
      const next = currentLang() === 'en' ? 'zh' : 'en';
      try { localStorage.setItem(STORE_LANG, next); } catch (ignored) { /* file:// */ }
      applyStaticText();
      if (state.loaded) {
        renderSystemInfo();
        renderKeys();
        renderReadonly();
        renderUpdated();
      }
      setHealth(state.healthUp, state.backend);
    });

    $('configKeys').addEventListener('click', (event) => {
      const button = event.target.closest('button[data-act]');
      if (!button) return;
      const card = button.closest('.key-card');
      if (!card) return;
      void applyAction(button.dataset.act, button.dataset.key || card.dataset.key, card);
    });

    const preference = window.matchMedia ? window.matchMedia('(prefers-color-scheme: dark)') : null;
    const follow = () => {
      let choice = 'auto';
      try { choice = localStorage.getItem(STORE_THEME) || 'auto'; } catch (ignored) { /* file:// */ }
      if (choice !== 'light' && choice !== 'dark') choice = 'auto';
      if (choice !== 'auto') return;
      document.documentElement.dataset.theme =
        !preference || preference.matches ? 'dark' : 'light';
    };
    if (preference) {
      if (preference.addEventListener) preference.addEventListener('change', follow);
      else if (preference.addListener) preference.addListener(follow);
    }
  }

  function init() {
    $('backendChip').textContent = state.backend;
    applyStaticText();
    bindEvents();
    void loadAll();
  }

  init();
};

if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', boot);
else boot();
