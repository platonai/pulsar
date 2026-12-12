"use strict";

// Theme bootstrap. Loaded from <head>, so the stored palette is applied before the
// first paint instead of flashing the wrong theme.
(() => {
  const root = document.documentElement;
  let choice = 'auto';
  try { choice = localStorage.getItem('b4.agent.web.theme') || 'auto'; } catch (ignored) { /* file:// */ }
  if (choice !== 'light' && choice !== 'dark') choice = 'auto';
  const prefersDark = !window.matchMedia || window.matchMedia('(prefers-color-scheme: dark)').matches;
  root.dataset.theme = choice === 'auto' ? (prefersDark ? 'dark' : 'light') : choice;
})();

/**
 * The page needs a parsed DOM, and this file is loaded from <head> so the bootstrap
 * above beats the first paint; the app therefore waits for the document.
 */
const boot = () => {

  // ---------------------------------------------------------------------------
  // i18n — Chinese (default) and English dictionaries
  // ---------------------------------------------------------------------------
  const STORE_LANG = 'b4.agent.web.lang';
  const I18N = {
    zh: {
      'sk.page.title': 'Browser4 · 技能管理',
      'sk.page.heading': '技能管理',
      'sk.page.description': 'Browser4 技能管理：查看已注册技能、审阅自动生成的技能草稿、安装或卸载技能。',
      'sk.lang.title': '切换语言',
      'sk.health.checking': '检测中…',
      'sk.health.ok': '后端已连接',
      'sk.health.bad': '后端未连接',
      'sk.refresh': '刷新',
      'sk.system_config': '系统配置',
      'sk.back_to_agent': '返回 Agent 控制台',
      'sk.banner.unreachable': '连不上后端 {url}。确认后端已启动，或在地址栏用 ?backend=http://主机:端口 指定地址。',
      'sk.summary.title': '概览',
      'sk.summary.registered': '已注册技能',
      'sk.summary.drafts': '自动生成草稿',
      'sk.summary.pending': '待提升草稿',
      'sk.summary.backend': '后端',
      'sk.updated_at': '更新于 {time}',
      'sk.search.placeholder': '按名称、ID、标签搜索',
      'sk.tabs.aria': '技能分类',
      'sk.tabs.all': '全部',
      'sk.tabs.registered': '已注册',
      'sk.tabs.drafts': '自动生成',
      'sk.filter.count': '显示 {shown} / {total}',
      'sk.install.open': '＋ 安装技能',
      'sk.registered.title': '已注册技能',
      'sk.registered.count': '{n} 个',
      'sk.registered.empty': '还没有注册任何技能。',
      'sk.registered.nomatch': '没有匹配的已注册技能。',
      'sk.drafts.title': '自动生成的技能草稿',
      'sk.drafts.note': '任务成功后由 agent 自动总结生成，确认无误后可以提升为正式技能。',
      'sk.drafts.empty': '还没有自动生成的草稿。',
      'sk.drafts.nomatch': '没有匹配的草稿。',
      'sk.action.detail': '详情',
      'sk.action.reload': '重载',
      'sk.action.uninstall': '卸载',
      'sk.action.promote': '提升为正式技能',
      'sk.draft.status.registered': '已注册',
      'sk.draft.status.pending': '待提升',
      'sk.meta.name': '名称',
      'sk.meta.id': '技能 ID',
      'sk.meta.draft_id': '草稿 ID',
      'sk.meta.version': '版本',
      'sk.meta.author': '作者',
      'sk.meta.tags': '标签',
      'sk.meta.dependencies': '依赖',
      'sk.meta.scripts': '脚本目录',
      'sk.meta.references': '参考目录',
      'sk.meta.assets': '资产目录',
      'sk.meta.origin': '来源',
      'sk.meta.generated_at': '生成时间',
      'sk.meta.source_task': '来源任务',
      'sk.meta.status': '状态',
      'sk.detail.empty': '（这份技能没有可显示的 SKILL.md 内容）',
      'sk.dialog.close': '关闭',
      'sk.dialog.cancel': '取消',
      'sk.confirm.title': '确认',
      'sk.confirm.ok': '确认',
      'sk.uninstall.confirm.title': '卸载技能',
      'sk.uninstall.confirm.body': '确定要卸载技能“{id}”吗？它会从运行时注册表中移除。',
      'sk.uninstall.confirm.ok': '卸载',
      'sk.promote.confirm.title': '覆盖同名技能',
      'sk.promote.confirm.body': '技能“{id}”已经注册。继续提升会用草稿覆盖现有技能，确定吗？',
      'sk.promote.confirm.ok': '覆盖并提升',
      'sk.reload.running': '正在重载 {id}…',
      'sk.reload.done': '已重载技能“{id}”。',
      'sk.uninstall.done': '已卸载技能“{id}”。',
      'sk.promote.running': '正在提升 {id}…',
      'sk.promote.done': '已提升技能“{id}”。',
      'sk.action.failed': '操作失败',
      'sk.install.title': '安装技能',
      'sk.install.note': '从后端可访问的目录安装，或上传一个包含 SKILL.md 的 zip 包。二选一即可。',
      'sk.install.path_label': '服务器目录路径',
      'sk.install.path_placeholder': '/path/to/my-skill',
      'sk.install.file_label': '或上传 zip 包',
      'sk.install.overwrite': '覆盖同名技能',
      'sk.install.submit': '安装',
      'sk.install.need_source': '请填写服务器目录路径，或选择一个 zip 包。',
      'sk.install.running': '正在安装…',
      'sk.install.done': '技能“{id}”安装完成。',
      'sk.footer': '已注册技能来自后端技能注册表；草稿保存在应用数据目录的 agent/skills-drafts 下，提升后进入正式技能目录。接口：/api/skills、/api/skills/drafts。',
      'sk.noscript': '这个页面需要启用 JavaScript 才能管理技能。',
      'sk.missing': '—',
    },
    en: {
      'sk.page.title': 'Browser4 · Skills',
      'sk.page.heading': 'Skills',
      'sk.page.description': 'Browser4 skills: inspect registered skills, review auto-generated drafts, install or uninstall skills.',
      'sk.lang.title': 'Switch language',
      'sk.health.checking': 'Checking…',
      'sk.health.ok': 'Backend connected',
      'sk.health.bad': 'Backend unreachable',
      'sk.refresh': 'Refresh',
      'sk.system_config': 'System configuration',
      'sk.back_to_agent': 'Back to agent console',
      'sk.banner.unreachable': 'Cannot reach backend {url}. Start it, or pass ?backend=http://host:port in the address bar.',
      'sk.summary.title': 'Overview',
      'sk.summary.registered': 'Registered skills',
      'sk.summary.drafts': 'Auto-generated drafts',
      'sk.summary.pending': 'Drafts to promote',
      'sk.summary.backend': 'Backend',
      'sk.updated_at': 'Updated at {time}',
      'sk.search.placeholder': 'Search by name, ID or tag',
      'sk.tabs.aria': 'Skill categories',
      'sk.tabs.all': 'All',
      'sk.tabs.registered': 'Registered',
      'sk.tabs.drafts': 'Auto-generated',
      'sk.filter.count': 'Showing {shown} / {total}',
      'sk.install.open': '＋ Install skill',
      'sk.registered.title': 'Registered skills',
      'sk.registered.count': '{n} total',
      'sk.registered.empty': 'No skills are registered yet.',
      'sk.registered.nomatch': 'No registered skill matches the search.',
      'sk.drafts.title': 'Auto-generated skill drafts',
      'sk.drafts.note': 'Written by the agent after a successful task; promote a draft once it looks right.',
      'sk.drafts.empty': 'No auto-generated drafts yet.',
      'sk.drafts.nomatch': 'No draft matches the search.',
      'sk.action.detail': 'Details',
      'sk.action.reload': 'Reload',
      'sk.action.uninstall': 'Uninstall',
      'sk.action.promote': 'Promote to skill',
      'sk.draft.status.registered': 'Registered',
      'sk.draft.status.pending': 'Pending',
      'sk.meta.name': 'Name',
      'sk.meta.id': 'Skill ID',
      'sk.meta.draft_id': 'Draft ID',
      'sk.meta.version': 'Version',
      'sk.meta.author': 'Author',
      'sk.meta.tags': 'Tags',
      'sk.meta.dependencies': 'Dependencies',
      'sk.meta.scripts': 'Scripts',
      'sk.meta.references': 'References',
      'sk.meta.assets': 'Assets',
      'sk.meta.origin': 'Origin',
      'sk.meta.generated_at': 'Generated at',
      'sk.meta.source_task': 'Source task',
      'sk.meta.status': 'Status',
      'sk.detail.empty': '(This skill has no SKILL.md content to show)',
      'sk.dialog.close': 'Close',
      'sk.dialog.cancel': 'Cancel',
      'sk.confirm.title': 'Confirm',
      'sk.confirm.ok': 'Confirm',
      'sk.uninstall.confirm.title': 'Uninstall skill',
      'sk.uninstall.confirm.body': 'Uninstall “{id}”? It will be removed from the runtime registry.',
      'sk.uninstall.confirm.ok': 'Uninstall',
      'sk.promote.confirm.title': 'Overwrite registered skill',
      'sk.promote.confirm.body': '“{id}” is already registered. Promoting will overwrite it with the draft. Continue?',
      'sk.promote.confirm.ok': 'Overwrite and promote',
      'sk.reload.running': 'Reloading {id}…',
      'sk.reload.done': 'Reloaded “{id}”.',
      'sk.uninstall.done': 'Uninstalled “{id}”.',
      'sk.promote.running': 'Promoting {id}…',
      'sk.promote.done': 'Promoted “{id}”.',
      'sk.action.failed': 'Action failed',
      'sk.install.title': 'Install a skill',
      'sk.install.note': 'Install from a directory the backend can read, or upload a zip that contains SKILL.md. One of the two is enough.',
      'sk.install.path_label': 'Server directory path',
      'sk.install.path_placeholder': '/path/to/my-skill',
      'sk.install.file_label': 'Or upload a zip',
      'sk.install.overwrite': 'Overwrite a skill with the same ID',
      'sk.install.submit': 'Install',
      'sk.install.need_source': 'Enter a server directory path, or pick a zip file.',
      'sk.install.running': 'Installing…',
      'sk.install.done': 'Skill “{id}” installed.',
      'sk.footer': 'Registered skills come from the backend registry; drafts live under agent/skills-drafts in the app data directory and move into the skill directory when promoted. Endpoints: /api/skills, /api/skills/drafts.',
      'sk.noscript': 'This page requires JavaScript to manage skills.',
      'sk.missing': '—',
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

  function fill(template, values) {
    return Object.keys(values).reduce(
      (text, name) => text.split('{' + name + '}').join(String(values[name])),
      template,
    );
  }

  function applyStaticText() {
    document.documentElement.lang = currentLang() === 'en' ? 'en' : 'zh-CN';
    document.querySelectorAll('[data-i18n]').forEach((el) => {
      el.textContent = t(el.dataset.i18n);
    });
    document.querySelectorAll('[data-i18n-title]').forEach((el) => {
      el.title = t(el.dataset.i18nTitle);
    });
    document.querySelectorAll('[data-i18n-content]').forEach((el) => {
      el.setAttribute('content', t(el.dataset.i18nContent));
    });
    document.querySelectorAll('[data-i18n-placeholder]').forEach((el) => {
      el.placeholder = t(el.dataset.i18nPlaceholder);
    });
    document.querySelectorAll('[data-i18n-aria]').forEach((el) => {
      el.setAttribute('aria-label', t(el.dataset.i18nAria));
    });
    document.title = t('sk.page.title');
  }

  // ---------------------------------------------------------------------------
  // Backend resolution — same rules as agent.html / config.html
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
    skills: [],
    drafts: [],
    tab: 'all',
    query: '',
    healthUp: null,
    updatedAt: 0,
    /** { kind: 'skill'|'draft', id, detail } while the detail dialog is open. */
    detail: null,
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
  // Small render helpers
  // ---------------------------------------------------------------------------
  function missing() { return t('sk.missing'); }

  function text(value) {
    return value === null || value === undefined || value === '' ? missing() : String(value);
  }

  function formatTime(value) {
    if (value === null || value === undefined || value === '') return missing();
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return String(value);
    return date.toLocaleString();
  }

  function setHealth(up, detail) {
    state.healthUp = up;
    const pill = $('healthPill');
    pill.className = 'pill ' + (up === true ? 'ok' : up === false ? 'bad' : '');
    pill.textContent = up === true ? t('sk.health.ok') : up === false ? t('sk.health.bad') : t('sk.health.checking');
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

  function setPageMessage(message, kind) {
    const el = $('pageMessage');
    el.textContent = message || '';
    el.className = 'message' + (kind ? ' ' + kind : '');
  }

  function setInstallMessage(message, kind) {
    const el = $('installMessage');
    el.textContent = message || '';
    el.className = 'message' + (kind ? ' ' + kind : '');
  }

  function chip(label, value) {
    const el = document.createElement('span');
    el.className = 'chip';
    el.appendChild(document.createTextNode(label));
    if (value !== undefined) {
      const n = document.createElement('span');
      n.className = 'n';
      n.textContent = String(value);
      el.appendChild(n);
    }
    return el;
  }

  function button(label, act, cls) {
    const el = document.createElement('button');
    el.type = 'button';
    el.className = 'btn small' + (cls ? ' ' + cls : '');
    el.dataset.act = act;
    el.textContent = label;
    return el;
  }

  function badge(label, cls) {
    const el = document.createElement('span');
    el.className = 'badge' + (cls ? ' ' + cls : '');
    el.textContent = label;
    return el;
  }

  // ---------------------------------------------------------------------------
  // Lists
  // ---------------------------------------------------------------------------
  function matches(item) {
    const query = state.query;
    if (!query) return true;
    const haystack = [item.id, item.skillId, item.name, item.description]
      .concat(Array.isArray(item.tags) ? item.tags : [])
      .filter(Boolean)
      .join(' ')
      .toLowerCase();
    return haystack.includes(query);
  }

  function skillCard(skill) {
    const card = document.createElement('article');
    card.className = 'skill-card';
    card.dataset.skillId = skill.id;

    const head = document.createElement('div');
    head.className = 'skill-head';
    const title = document.createElement('div');
    title.className = 'skill-title';
    const name = document.createElement('h3');
    name.textContent = text(skill.name || skill.id);
    const id = document.createElement('code');
    id.className = 'skill-id';
    id.textContent = text(skill.id);
    title.appendChild(name);
    title.appendChild(id);
    head.appendChild(title);
    head.appendChild(badge('v' + text(skill.version)));
    card.appendChild(head);

    const desc = document.createElement('p');
    desc.className = 'skill-desc';
    desc.textContent = text(skill.description);
    card.appendChild(desc);

    const tags = Array.isArray(skill.tags) ? skill.tags : [];
    if (tags.length) {
      const chips = document.createElement('div');
      chips.className = 'chips';
      tags.forEach((tag) => {
        const el = document.createElement('span');
        el.className = 'chip';
        el.textContent = tag;
        chips.appendChild(el);
      });
      card.appendChild(chips);
    }

    const actions = document.createElement('div');
    actions.className = 'skill-actions';
    actions.appendChild(button(t('sk.action.detail'), 'detail'));
    actions.appendChild(button(t('sk.action.reload'), 'reload'));
    actions.appendChild(button(t('sk.action.uninstall'), 'uninstall', 'danger'));
    card.appendChild(actions);

    return card;
  }

  function draftCard(draft) {
    const card = document.createElement('article');
    card.className = 'skill-card';
    card.dataset.draftId = draft.id;

    const head = document.createElement('div');
    head.className = 'skill-head';
    const title = document.createElement('div');
    title.className = 'skill-title';
    const name = document.createElement('h3');
    name.textContent = text(draft.skillId);
    const id = document.createElement('code');
    id.className = 'skill-id';
    id.textContent = text(draft.id);
    title.appendChild(name);
    title.appendChild(id);
    head.appendChild(title);
    head.appendChild(badge(
      draft.registered ? t('sk.draft.status.registered') : t('sk.draft.status.pending'),
      draft.registered ? 'on' : 'draft',
    ));
    card.appendChild(head);

    const desc = document.createElement('p');
    desc.className = 'skill-desc';
    desc.textContent = text(draft.description);
    card.appendChild(desc);

    const meta = document.createElement('dl');
    meta.className = 'meta';
    addMeta(meta, t('sk.meta.version'), 'v' + text(draft.version));
    addMeta(meta, t('sk.meta.generated_at'), formatTime(draft.generatedAt));
    addMeta(meta, t('sk.meta.source_task'), text(draft.sourceTaskId));
    card.appendChild(meta);

    const actions = document.createElement('div');
    actions.className = 'skill-actions';
    actions.appendChild(button(t('sk.action.detail'), 'detail'));
    actions.appendChild(button(t('sk.action.promote'), 'promote', 'primary'));
    card.appendChild(actions);

    return card;
  }

  function addMeta(list, label, value) {
    const dt = document.createElement('dt');
    dt.textContent = label;
    const dd = document.createElement('dd');
    dd.textContent = value;
    list.appendChild(dt);
    list.appendChild(dd);
  }

  function renderRegistered() {
    const grid = $('skillGrid');
    grid.replaceChildren();
    const skills = state.skills
      .filter(matches)
      .slice()
      .sort((a, b) => String(a.name || a.id).localeCompare(String(b.name || b.id)));
    skills.forEach((skill) => grid.appendChild(skillCard(skill)));

    $('registeredCount').textContent = fill(t('sk.registered.count'), { n: state.skills.length });
    const empty = $('skillEmpty');
    empty.textContent = state.skills.length ? t('sk.registered.nomatch') : t('sk.registered.empty');
    empty.classList.toggle('hidden', skills.length > 0);
    return skills.length;
  }

  function renderDrafts() {
    const grid = $('draftGrid');
    grid.replaceChildren();
    const drafts = state.drafts.filter(matches);
    drafts.forEach((draft) => grid.appendChild(draftCard(draft)));

    const empty = $('draftEmpty');
    empty.textContent = state.drafts.length ? t('sk.drafts.nomatch') : t('sk.drafts.empty');
    empty.classList.toggle('hidden', drafts.length > 0);
    return drafts.length;
  }

  function renderSummary() {
    const chips = $('summaryChips');
    chips.replaceChildren();
    chips.appendChild(chip(t('sk.summary.registered'), state.skills.length));
    chips.appendChild(chip(t('sk.summary.drafts'), state.drafts.length));
    chips.appendChild(chip(t('sk.summary.pending'), state.drafts.filter((d) => !d.registered).length));
    chips.appendChild(chip(t('sk.summary.backend'), state.backend));
    $('summaryUpdated').textContent = state.updatedAt
      ? fill(t('sk.updated_at'), { time: new Date(state.updatedAt).toLocaleTimeString() })
      : '';
  }

  function renderAll() {
    // Hidden sections still render: the tab only toggles visibility, so switching back
    // never re-fetches and the search filter applies to both lists.
    const registeredVisible = renderRegistered();
    const draftsVisible = renderDrafts();
    renderSummary();
    const shown = state.tab === 'registered' ? registeredVisible
      : state.tab === 'drafts' ? draftsVisible
        : registeredVisible + draftsVisible;
    const total = state.skills.length + state.drafts.length;
    $('filterCount').textContent = fill(t('sk.filter.count'), { shown, total });
    applyTab();
  }

  function applyTab() {
    document.querySelectorAll('.tab').forEach((tab) => {
      const on = tab.dataset.tab === state.tab;
      tab.classList.toggle('on', on);
      tab.setAttribute('aria-selected', on ? 'true' : 'false');
    });
    $('registeredSection').classList.toggle('hidden', state.tab === 'drafts');
    $('draftsSection').classList.toggle('hidden', state.tab === 'registered');
  }

  // ---------------------------------------------------------------------------
  // Detail dialog
  // ---------------------------------------------------------------------------
  function addDetailMeta(list, label, value) {
    const dt = document.createElement('dt');
    dt.textContent = label;
    const dd = document.createElement('dd');
    dd.textContent = value;
    list.appendChild(dt);
    list.appendChild(dd);
  }

  function renderDetail() {
    if (!state.detail) return;
    const { kind, detail } = state.detail;
    const meta = $('detailMeta');
    meta.replaceChildren();
    const actions = $('detailActions');
    actions.replaceChildren();

    $('detailTitle').textContent = kind === 'draft'
      ? text(detail.skillId)
      : text(detail.name || detail.id);

    if (kind === 'draft') {
      addDetailMeta(meta, t('sk.meta.draft_id'), text(detail.id));
      addDetailMeta(meta, t('sk.meta.id'), text(detail.skillId));
      addDetailMeta(meta, t('sk.meta.version'), 'v' + text(detail.version));
      addDetailMeta(meta, t('sk.meta.generated_at'), formatTime(detail.generatedAt));
      addDetailMeta(meta, t('sk.meta.source_task'), text(detail.sourceTaskId));
      addDetailMeta(meta, t('sk.meta.status'), detail.registered
        ? t('sk.draft.status.registered')
        : t('sk.draft.status.pending'));

      const promote = button(t('sk.action.promote'), 'promote', 'primary');
      promote.dataset.draftId = detail.id;
      actions.appendChild(promote);
    } else {
      addDetailMeta(meta, t('sk.meta.name'), text(detail.name));
      addDetailMeta(meta, t('sk.meta.id'), text(detail.id));
      addDetailMeta(meta, t('sk.meta.version'), 'v' + text(detail.version));
      addDetailMeta(meta, t('sk.meta.author'), text(detail.author));
      addDetailMeta(meta, t('sk.meta.tags'), detail.tags && detail.tags.length ? detail.tags.join(', ') : missing());
      addDetailMeta(meta, t('sk.meta.dependencies'), detail.dependencies && detail.dependencies.length ? detail.dependencies.join(', ') : missing());
      addDetailMeta(meta, t('sk.meta.origin'), text(detail.origin));
      addDetailMeta(meta, t('sk.meta.scripts'), text(detail.scriptsPath));
      addDetailMeta(meta, t('sk.meta.references'), text(detail.referencesPath));
      addDetailMeta(meta, t('sk.meta.assets'), text(detail.assetsPath));

      const reload = button(t('sk.action.reload'), 'reload');
      reload.dataset.skillId = detail.id;
      const uninstall = button(t('sk.action.uninstall'), 'uninstall', 'danger');
      uninstall.dataset.skillId = detail.id;
      actions.appendChild(reload);
      actions.appendChild(uninstall);
    }

    $('detailBody').textContent = detail.skillMd ? detail.skillMd : t('sk.detail.empty');
  }

  async function openDetail(kind, id) {
    setPageMessage('', '');
    try {
      const path = kind === 'draft'
        ? '/api/skills/drafts/' + encodeURIComponent(id)
        : '/api/skills/' + encodeURIComponent(id);
      const detail = await apiJson(path);
      state.detail = { kind, id, detail: detail || {} };
      renderDetail();
      const dialog = $('detailDialog');
      if (!dialog.open) dialog.showModal();
    } catch (error) {
      setPageMessage(error.message || t('sk.action.failed'), 'err');
    }
  }

  function closeDetail() {
    state.detail = null;
    const dialog = $('detailDialog');
    if (dialog.open) dialog.close();
  }

  // ---------------------------------------------------------------------------
  // Mutations
  // ---------------------------------------------------------------------------
  let confirmResolve = null;

  function confirmAction(title, body, okLabel) {
    const dialog = $('confirmDialog');
    $('confirmTitle').textContent = title;
    $('confirmBody').textContent = body;
    $('confirmOk').textContent = okLabel || t('sk.confirm.ok');
    dialog.returnValue = '';
    dialog.showModal();
    return new Promise((resolve) => { confirmResolve = resolve; });
  }

  async function runAction(scope, fn) {
    const buttons = Array.from(scope.querySelectorAll('button'));
    buttons.forEach((el) => { el.disabled = true; });
    try {
      await fn();
      return true;
    } catch (error) {
      setPageMessage(error.message || t('sk.action.failed'), 'err');
      return false;
    } finally {
      buttons.forEach((el) => { el.disabled = false; });
    }
  }

  async function reloadSkill(id) {
    setPageMessage(fill(t('sk.reload.running'), { id }), '');
    const ok = await runAction($('detailActions'), async () => {
      const result = await apiJson('/api/skills/' + encodeURIComponent(id) + '/reload', { method: 'POST' });
      if (result && result.success === false) throw new Error(result.message || t('sk.action.failed'));
      setPageMessage(fill(t('sk.reload.done'), { id }), 'ok');
    });
    if (ok) {
      closeDetail();
      await loadAll();
    }
  }

  async function uninstallSkill(id) {
    const confirmed = await confirmAction(
      t('sk.uninstall.confirm.title'),
      fill(t('sk.uninstall.confirm.body'), { id }),
      t('sk.uninstall.confirm.ok'),
    );
    if (!confirmed) return;
    const ok = await runAction($('detailActions'), async () => {
      const result = await apiJson('/api/skills/' + encodeURIComponent(id), { method: 'DELETE' });
      if (result && result.success === false) throw new Error(result.message || t('sk.action.failed'));
      setPageMessage(fill(t('sk.uninstall.done'), { id }), 'ok');
    });
    if (ok) {
      closeDetail();
      await loadAll();
    }
  }

  async function promoteDraft(draftId, registeredSkillId) {
    let overwrite = false;
    if (registeredSkillId) {
      overwrite = await confirmAction(
        t('sk.promote.confirm.title'),
        fill(t('sk.promote.confirm.body'), { id: registeredSkillId }),
        t('sk.promote.confirm.ok'),
      );
      if (!overwrite) return;
    }
    setPageMessage(fill(t('sk.promote.running'), { id: draftId }), '');
    const ok = await runAction($('detailDialog'), async () => {
      const result = await apiJson(
        '/api/skills/drafts/' + encodeURIComponent(draftId) + '/promote' + (overwrite ? '?overwrite=true' : ''),
        { method: 'POST' },
      );
      if (result && result.success === false) throw new Error(result.message || t('sk.action.failed'));
      setPageMessage(fill(t('sk.promote.done'), { id: result && result.skillId ? result.skillId : draftId }), 'ok');
    });
    if (ok) {
      closeDetail();
      await loadAll();
    }
  }

  // ---------------------------------------------------------------------------
  // Install dialog
  // ---------------------------------------------------------------------------
  function openInstall() {
    $('installPath').value = '';
    $('installFile').value = '';
    $('installOverwrite').checked = false;
    setInstallMessage('', '');
    $('installDialog').showModal();
    $('installPath').focus();
  }

  function closeInstall() {
    const dialog = $('installDialog');
    if (dialog.open) dialog.close();
  }

  async function submitInstall() {
    const path = $('installPath').value.trim();
    const file = $('installFile').files && $('installFile').files[0];
    const overwrite = $('installOverwrite').checked;
    if (!path && !file) {
      setInstallMessage(t('sk.install.need_source'), 'err');
      return;
    }

    const form = new FormData();
    form.append('overwrite', String(overwrite));
    if (file) form.append('file', file);
    else form.append('path', path);

    setInstallMessage(t('sk.install.running'), '');
    const submit = $('installSubmit');
    submit.disabled = true;
    try {
      const result = await apiJson('/api/skills/install', { method: 'POST', body: form });
      if (result && result.success === false) throw new Error(result.message || t('sk.action.failed'));
      setInstallMessage(fill(t('sk.install.done'), { id: result && result.skillId ? result.skillId : path }), 'ok');
      closeInstall();
      setPageMessage(fill(t('sk.install.done'), { id: result && result.skillId ? result.skillId : path }), 'ok');
      await loadAll();
    } catch (error) {
      setInstallMessage(error.message || t('sk.action.failed'), 'err');
    } finally {
      submit.disabled = false;
    }
  }

  // ---------------------------------------------------------------------------
  // Data loading
  // ---------------------------------------------------------------------------
  async function loadAll() {
    hideBanner();
    setHealth(null);
    const refresh = $('refreshBtn');
    refresh.disabled = true;
    try {
      const [skills, drafts] = await Promise.all([
        apiJson('/api/skills'),
        apiJson('/api/skills/drafts'),
      ]);
      state.skills = Array.isArray(skills) ? skills : [];
      state.drafts = Array.isArray(drafts) ? drafts : [];
      state.updatedAt = Date.now();
      renderAll();
      setHealth(true, state.backend);
      const draft = state.detail && state.detail.kind === 'draft'
        ? state.drafts.find((item) => item.id === state.detail.id)
        : null;
      if (draft && state.detail) {
        // Keep the open draft review in step with its registered flag after a promote.
        state.detail.detail.registered = draft.registered;
        renderDetail();
      }
    } catch (error) {
      setHealth(false, error.message);
      showBanner(fill(t('sk.banner.unreachable'), { url: state.backend }) + ' ' + (error.message || ''));
    } finally {
      refresh.disabled = false;
    }
  }

  // ---------------------------------------------------------------------------
  // Events and init
  // ---------------------------------------------------------------------------
  function findDraft(id) {
    return state.drafts.find((item) => item.id === id) || null;
  }

  function bindGrid(grid, kind) {
    grid.addEventListener('click', (event) => {
      const buttonEl = event.target.closest('button[data-act]');
      if (!buttonEl) return;
      const card = buttonEl.closest('.skill-card');
      if (!card) return;
      const act = buttonEl.dataset.act;
      if (kind === 'skill') {
        const id = card.dataset.skillId;
        if (act === 'detail') void openDetail('skill', id);
        else if (act === 'reload') void reloadSkill(id);
        else if (act === 'uninstall') void uninstallSkill(id);
      } else {
        const draftId = card.dataset.draftId;
        if (act === 'detail') {
          void openDetail('draft', draftId);
        } else if (act === 'promote') {
          const draft = findDraft(draftId);
          void promoteDraft(draftId, draft && draft.registered ? draft.skillId : null);
        }
      }
    });
  }

  function bindEvents() {
    $('refreshBtn').addEventListener('click', () => { void loadAll(); });
    $('installOpenBtn').addEventListener('click', openInstall);

    $('searchInput').addEventListener('input', (event) => {
      state.query = (event.target.value || '').trim().toLowerCase();
      renderAll();
    });

    document.querySelectorAll('.tab').forEach((tab) => {
      tab.addEventListener('click', () => {
        state.tab = tab.dataset.tab;
        renderAll();
      });
    });

    bindGrid($('skillGrid'), 'skill');
    bindGrid($('draftGrid'), 'draft');

    $('detailClose').addEventListener('click', closeDetail);

    $('detailActions').addEventListener('click', (event) => {
      const buttonEl = event.target.closest('button[data-act]');
      if (!buttonEl) return;
      const act = buttonEl.dataset.act;
      if (act === 'reload') void reloadSkill(buttonEl.dataset.skillId);
      else if (act === 'uninstall') void uninstallSkill(buttonEl.dataset.skillId);
      else if (act === 'promote') {
        const id = buttonEl.dataset.draftId;
        const draft = findDraft(id);
        void promoteDraft(id, draft && draft.registered ? draft.skillId : null);
      }
    });

    $('installClose').addEventListener('click', closeInstall);
    $('installCancel').addEventListener('click', closeInstall);
    $('installSubmit').addEventListener('click', () => { void submitInstall(); });

    $('confirmCancel').addEventListener('click', () => { $('confirmDialog').close('cancel'); });
    $('confirmOk').addEventListener('click', () => { $('confirmDialog').close('ok'); });
    $('confirmDialog').addEventListener('close', () => {
      const resolve = confirmResolve;
      confirmResolve = null;
      if (resolve) resolve($('confirmDialog').returnValue === 'ok');
    });

    $('langToggle').addEventListener('click', () => {
      const next = currentLang() === 'en' ? 'zh' : 'en';
      try { localStorage.setItem(STORE_LANG, next); } catch (ignored) { /* file:// */ }
      applyStaticText();
      renderAll();
      if (state.detail) renderDetail();
      setHealth(state.healthUp, state.backend);
      if (state.healthUp === false) {
        showBanner(fill(t('sk.banner.unreachable'), { url: state.backend }));
      }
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
    applyStaticText();
    bindEvents();
    void loadAll();
  }

  init();
};

if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', boot);
else boot();
