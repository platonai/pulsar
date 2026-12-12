"use strict";

// The page loads this file from <head> (no `defer`), so this block runs before the
// first paint and the stored theme is applied without a flash.
(() => {
  const root = document.documentElement;
  let choice = 'auto';
  try { choice = localStorage.getItem('b4.showcase.theme') || localStorage.getItem('b4.agent.web.theme') || 'auto'; } catch (ignored) {}
  if (choice !== 'light' && choice !== 'dark') choice = 'auto';
  const prefersDark = !window.matchMedia || window.matchMedia('(prefers-color-scheme: dark)').matches;
  root.dataset.theme = choice === 'auto' ? (prefersDark ? 'dark' : 'light') : choice;
})();

const STORE_LANG = 'b4.showcase.lang';
/** The Agent console stores the same preference; honour it on a first visit here. */
const STORE_LANG_FALLBACK = 'b4.agent.web.lang';
const THEME_KEY = 'b4.showcase.theme';
/** Case data lives in its own JSON file; category and case counts are read from it at runtime. */
const CASES_URL = './showcase-cases.json';

/** Card element → case data, so the prompt dialog can read the full text. */
const exampleData = new WeakMap();

/**
 * Strings owned by the page shell. Per-case text (title / desc / tech) is part of the
 * case data instead, so adding a case never touches this dictionary.
 */
const I18N = {
  zh: {
    'page.title': 'Browser4 · 案例演示',
    'page.description': 'Browser4 案例演示：从网页浏览到数据提取，覆盖常见自动化需求的实战场景。',
    'header.title': 'Browser4 · 案例演示',
    'header.agent': '🤖 Agent 控制台',
    'header.pages': '📸 页面截图',
    'header.status': '📊 系统状态',
    'theme.title': '切换主题',
    'lang.title': '切换语言',
    'hero.title': '实战场景 · 案例集',
    'hero.desc': '从日常浏览到多浏览器并行,从简单点击到 Agent 自主调研——每个案例都附带一段大白话提示词,复制到任意智能体即可执行。',
    'hero.noticeTitle': '所有案例都是大白话提示词',
    'hero.noticeDesc': '不用写代码,也不用改脚本。复制任意案例的提示词,粘贴到你常用的任意 AI 智能体中即可执行;也可以点「🚀 去运行」,把提示词直接送进 Browser4 自带的 Agent 控制台。',
    'hero.noticeAnyAgent': '任意 AI 智能体:如 Claude、ChatGPT、Trae、WorkBuddy、Codex、OpenCode',
    'hero.noticeBuiltinAgent': 'Browser4 自带智能体:点「🚀 去运行」直接带过去',
    'hero.open': '🚀 打开 Agent 控制台',
    'hero.browse': '浏览全部案例',
    'nav.aria': '分类导航',
    'cat.badge': '{count} 个案例',
    'diff.easy': '入门',
    'diff.medium': '进阶',
    'diff.hard': '高级',
    'btn.copy': '📋 复制',
    'btn.run': '🚀 去运行',
    'btn.expand': '🔍 全文',
    'prompt.open': '点击查看完整提示词',
    'dialog.close': '关闭',
    'dialog.promptLabel': '提示词',
    'footer.line1': 'Browser4 — 在浏览器里跑 agent。<br>\n  每个案例都可以直接复制到 <code>browser4-cli agent run -i</code> 或\n  <a href="./agent.html" target="_blank" rel="noopener">Agent 控制台</a>运行。',
    'footer.line2': '\n    还想看 CLI 级别的命令?试试\n    <code><a href="./status.html" target="_blank" rel="noopener">status.html</a></code> 系统监控面板、\n    <code><a href="./pages.html" target="_blank" rel="noopener">pages.html</a></code> 页面截图面板。\n  ',
    'toast.copied': '已复制',
    'toast.copied.clipboard': '已复制到剪贴板',
    'toast.copy_failed': '复制失败: ',
    'load.error': '案例数据加载失败:{error}',
  },
  en: {
    'page.title': 'Browser4 · Showcase',
    'page.description': 'Browser4 showcase: from web browsing to data extraction, real-world scenarios covering common automation needs.',
    'header.title': 'Browser4 · Showcase',
    'header.agent': '🤖 Agent Console',
    'header.pages': '📸 Page Snapshots',
    'header.status': '📊 System Status',
    'theme.title': 'Toggle theme',
    'lang.title': 'Switch language',
    'hero.title': 'Real-World Scenarios · Case Library',
    'hero.desc': 'From everyday browsing to parallel browsers, from a simple click to autonomous agent research — every case ships a plain-language prompt you can copy into any agent.',
    'hero.noticeTitle': 'Every case is a plain-language prompt',
    'hero.noticeDesc': 'No code and no scripts to edit. Copy any prompt and paste it into any AI agent you already use — or hit "🚀 Run" to hand it straight to Browser4’s built-in Agent Console.',
    'hero.noticeAnyAgent': 'Any AI agent: Claude, ChatGPT, Trae, WorkBuddy, Codex, OpenCode',
    'hero.noticeBuiltinAgent': 'Browser4 built-in agent: "🚀 Run" carries the prompt over',
    'hero.open': '🚀 Open Agent Console',
    'hero.browse': 'Browse all cases',
    'nav.aria': 'Category navigation',
    'cat.badge': '{count} cases',
    'diff.easy': 'Easy',
    'diff.medium': 'Advanced',
    'diff.hard': 'Expert',
    'btn.copy': '📋 Copy',
    'btn.run': '🚀 Run',
    'btn.expand': '🔍 Full text',
    'prompt.open': 'Click to view the full prompt',
    'dialog.close': 'Close',
    'dialog.promptLabel': 'Prompt',
    'footer.line1': 'Browser4 — run agents in the browser.<br>\n  Every case can be copied straight into <code>browser4-cli agent run -i</code> or run from the\n  <a href="./agent.html" target="_blank" rel="noopener">Agent Console</a>.',
    'footer.line2': '\n    Want CLI-level commands too? Try the\n    <code><a href="./status.html" target="_blank" rel="noopener">status.html</a></code> system monitor and the\n    <code><a href="./pages.html" target="_blank" rel="noopener">pages.html</a></code> page snapshot panel.\n  ',
    'toast.copied': 'Copied',
    'toast.copied.clipboard': 'Copied to clipboard',
    'toast.copy_failed': 'Copy failed: ',
    'load.error': 'Failed to load case data: {error}',
  },
};

/** Case data, filled in by {@link loadCases}. */
let categories = null;

function readStore(key) {
  try { return localStorage.getItem(key); } catch (ignored) { return null; }
}
function writeStore(key, value) {
  try { localStorage.setItem(key, value); } catch (ignored) { /* memory-only session */ }
}

/** Current language: an explicit choice ('zh' | 'en'), else the browser's, else English. */
function currentLang() {
  const stored = readStore(STORE_LANG) || readStore(STORE_LANG_FALLBACK);
  if (stored === 'en' || stored === 'zh') return stored;
  // First visit: follow the browser. A Chinese browser gets Chinese, everything else English.
  const preferred = navigator.language || navigator.userLanguage || '';
  return /^zh/i.test(preferred) ? 'zh' : 'en';
}

/** Translate a key into the current language, with optional {placeholder} substitution. */
function t(key, params) {
  const dict = I18N[currentLang()] || I18N.zh;
  let str = dict[key] ?? I18N.zh[key] ?? key;
  if (params) {
    for (const [k, v] of Object.entries(params)) {
      str = str.replace(new RegExp('\\{' + k + '\\}', 'g'), String(v));
    }
  }
  return str;
}

/** Pick the current language out of a `{ zh, en }` pair carried by the case data. */
function text(pair) {
  return (pair && (pair[currentLang()] ?? pair.zh)) || '';
}

function make(tag, className, content) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (content != null) node.textContent = content;
  return node;
}

/** A category's nav entry, mirroring the `cat-<id>` colour hook the CSS expects. */
function buildNavLink(category) {
  const link = make('a', 'cat-' + category.id);
  link.href = '#cat-' + category.id;
  link.appendChild(make('span', 'cat-dot'));
  link.appendChild(make('span', null, text(category.nav)));
  return link;
}

function buildExample(example) {
  const article = make('article', 'example');

  const head = make('div', 'example-head');
  head.appendChild(make('span', 'example-emoji', example.emoji));
  const headText = make('div');
  headText.appendChild(make('h3', 'example-title', text(example.title)));
  const desc = make('p', 'example-desc');
  // A description is HTML only when the data says so (it may carry inline <code>).
  if (example.descHtml) desc.innerHTML = text(example.desc);
  else desc.textContent = text(example.desc);
  headText.appendChild(desc);
  head.appendChild(headText);
  article.appendChild(head);

  const promptText = text(example.prompt);
  const prompt = make('pre', 'prompt-box', promptText);
  // The card only shows a short preview; the dialog shows the whole prompt in a
  // comfortable reading size. Mouse users can click the preview itself.
  prompt.title = t('prompt.open');
  article.appendChild(prompt);

  const meta = make('div', 'example-meta');
  meta.appendChild(make('span', 'diff ' + example.difficulty, t('diff.' + example.difficulty)));
  meta.appendChild(make('span', null, text(example.tech)));
  article.appendChild(meta);

  const actions = make('div', 'example-actions');
  const expand = make('button', 'btn', t('btn.expand'));
  expand.type = 'button';
  expand.dataset.promptOpen = '';
  expand.setAttribute('aria-haspopup', 'dialog');
  actions.appendChild(expand);
  const copy = make('button', 'btn', t('btn.copy'));
  copy.type = 'button';
  copy.dataset.copy = '';
  actions.appendChild(copy);
  // Hand the prompt over in the URL so it lands in the composer of the Agent console.
  const run = make('a', 'btn primary', t('btn.run'));
  run.href = './agent.html?prompt=' + encodeURIComponent(promptText);
  run.target = '_blank';
  run.rel = 'noopener';
  actions.appendChild(run);
  article.appendChild(actions);

  exampleData.set(article, example);
  return article;
}

function buildCategory(category) {
  const section = make('section', 'category cat-' + category.id);
  section.id = 'cat-' + category.id;

  const head = make('div', 'cat-head');
  head.appendChild(make('div', 'cat-icon', category.icon));
  const headText = make('div');
  const title = make('h2', 'cat-title');
  if (category.titleHtml) title.innerHTML = text(category.title);
  else title.textContent = text(category.title);
  headText.appendChild(title);
  headText.appendChild(make('p', 'cat-desc', text(category.desc)));
  head.appendChild(headText);
  head.appendChild(make('span', 'cat-badge', t('cat.badge', { count: category.examples.length })));
  section.appendChild(head);

  const examples = make('div', 'examples');
  for (const example of category.examples) examples.appendChild(buildExample(example));
  section.appendChild(examples);

  return section;
}

/** Rebuild the data-driven parts (nav + cases) in the current language. */
function render() {
  if (!categories) return;
  document.getElementById('quickNav').replaceChildren(...categories.map(buildNavLink));
  document.getElementById('cases').replaceChildren(...categories.map(buildCategory));
}

/** Apply the current language to the shell, then rebuild the data-driven parts. */
function applyLanguage() {
  const lang = currentLang();
  document.documentElement.lang = lang === 'en' ? 'en' : 'zh-CN';

  document.querySelectorAll('[data-i18n]').forEach((el) => {
    if (el.dataset.i18nHtml) el.innerHTML = t(el.dataset.i18n);
    else el.textContent = t(el.dataset.i18n);
  });
  document.querySelectorAll('[data-i18n-title]').forEach((el) => {
    el.title = t(el.dataset.i18nTitle);
  });
  document.querySelectorAll('[data-i18n-aria]').forEach((el) => {
    el.setAttribute('aria-label', t(el.dataset.i18nAria));
  });
  document.querySelectorAll('[data-i18n-content]').forEach((el) => {
    el.setAttribute('content', t(el.dataset.i18nContent));
  });

  document.title = t('page.title');
  const metaDesc = document.querySelector('meta[name="description"]');
  if (metaDesc) metaDesc.content = t('page.description');

  updateLangToggle();
  render();
}

/** Set the language and persist it (shared key: this page wins from now on). */
function setLanguage(lang) {
  writeStore(STORE_LANG, lang);
  applyLanguage();
}

/** The toggle shows the *other* language so its action is obvious. */
function updateLangToggle() {
  const btn = document.getElementById('langToggle');
  if (!btn) return;
  btn.textContent = currentLang() === 'zh' ? '中文 / EN' : 'EN / 中文';
}

let toastTimer = null;
function showToast(msg, ok) {
  const toast = document.getElementById('toast');
  if (!toast) return;
  toast.textContent = msg;
  toast.classList.toggle('ok', !!ok);
  toast.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toast.classList.remove('show'), 1800);
}

/** Write text to the clipboard, falling back to a hidden textarea. */
function copyText(value) {
  navigator.clipboard.writeText(value).then(() => {
    showToast(t('toast.copied.clipboard'), true);
  }, () => {
    // Fallback: temp textarea
    const ta = document.createElement('textarea');
    ta.value = value;
    ta.className = 'copy-buffer';
    document.body.appendChild(ta);
    ta.select();
    try { document.execCommand('copy'); showToast(t('toast.copied'), true); }
    catch (err) { showToast(t('toast.copy_failed') + err.message, false); }
    document.body.removeChild(ta);
  });
}

/** Copy a case's prompt (from the card or from the open dialog); delegated, so it survives every re-render. */
function onCopyClick(event) {
  const btn = event.target.closest('[data-copy]');
  if (!btn) return;
  const box = btn.closest('.example')?.querySelector('.prompt-box')
    || document.getElementById('promptDialogBody');
  if (!box) return;
  copyText(box.textContent.trim());
}

/** Fill the dialog with one case and open it as a modal. */
function openPromptDialog(article) {
  const example = exampleData.get(article);
  const dialog = document.getElementById('promptDialog');
  if (!example || !dialog) return;

  const promptText = text(example.prompt);
  document.getElementById('promptDialogEmoji').textContent = example.emoji || '';
  document.getElementById('promptDialogTitle').textContent = text(example.title);

  const desc = document.getElementById('promptDialogDesc');
  const descText = text(example.desc);
  if (example.descHtml) desc.innerHTML = descText;
  else desc.textContent = descText;
  desc.hidden = !descText;

  document.getElementById('promptDialogMeta').replaceChildren(
    make('span', 'diff ' + example.difficulty, t('diff.' + example.difficulty)),
    make('span', null, text(example.tech)),
  );
  document.getElementById('promptDialogBody').textContent = promptText;
  document.getElementById('promptDialogRun').href =
    './agent.html?prompt=' + encodeURIComponent(promptText);

  if (typeof dialog.showModal === 'function') dialog.showModal();
  else dialog.setAttribute('open', '');
}

function closePromptDialog() {
  const dialog = document.getElementById('promptDialog');
  if (!dialog) return;
  if (typeof dialog.close === 'function') dialog.close();
  else dialog.removeAttribute('open');
}

/** Open the dialog from the "full text" button or from a click on the prompt preview. */
function onPromptOpenClick(event) {
  const btn = event.target.closest('[data-prompt-open]');
  const box = btn ? null : event.target.closest('.prompt-box');
  if (!btn && !box) return;
  // Selecting text inside the preview should not pop the dialog open.
  const selection = box && window.getSelection ? window.getSelection() : null;
  if (selection && String(selection) && selection.anchorNode && box.contains(selection.anchorNode)) return;
  const article = (btn || box).closest('.example');
  if (article) openPromptDialog(article);
}

/** Backdrop clicks (outside the dialog box) dismiss the modal. */
function onDialogClick(event) {
  const dialog = event.target.closest('.prompt-dialog');
  if (!dialog || event.target !== dialog) return;
  const rect = dialog.getBoundingClientRect();
  const outside = event.clientX < rect.left || event.clientX > rect.right
    || event.clientY < rect.top || event.clientY > rect.bottom;
  if (outside) closePromptDialog();
}

/** Smooth scrolling for the category anchors (nav links and the hero button). */
function onAnchorClick(event) {
  const link = event.target.closest('a[href^="#cat-"]');
  if (!link) return;
  const id = link.getAttribute('href');
  const target = document.querySelector(id);
  if (!target) return;
  event.preventDefault();
  target.scrollIntoView({ behavior: 'smooth', block: 'start' });
  history.replaceState(null, '', id);
}

function loadCases() {
  fetch(CASES_URL, { cache: 'no-cache' })
    .then((res) => (res.ok ? res.json() : Promise.reject(new Error('HTTP ' + res.status))))
    .then((data) => {
      categories = data.categories || [];
      render();
    })
    .catch((err) => {
      document.getElementById('cases').replaceChildren(
        make('p', 'load-error', t('load.error', { error: err.message })));
    });
}

function init() {
  document.getElementById('langToggle').addEventListener('click', () => {
    setLanguage(currentLang() === 'zh' ? 'en' : 'zh');
  });
  document.getElementById('themeBtn').addEventListener('click', () => {
    const root = document.documentElement;
    const next = root.dataset.theme === 'dark' ? 'light' : 'dark';
    root.dataset.theme = next;
    writeStore(THEME_KEY, next);
  });
  document.addEventListener('click', onCopyClick);
  document.addEventListener('click', onAnchorClick);
  document.addEventListener('click', onPromptOpenClick);
  document.getElementById('promptDialog').addEventListener('click', onDialogClick);
  document.getElementById('promptDialogClose').addEventListener('click', closePromptDialog);

  // First paint in the stored language, then pull the case data in.
  applyLanguage();
  loadCases();
}

if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', init);
else init();
