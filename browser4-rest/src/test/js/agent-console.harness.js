'use strict';

/**
 * Test harness for the static agent console page.
 *
 * The console ships as three plain files that Spring Boot serves as they are —
 * `agent.html` (structure), `agent.css` (styles) and `agent.js` (the app) — with
 * no build step and no module system. This harness does the two things those
 * would otherwise provide:
 *
 *  1. It reads the page exactly as Spring Boot serves it (the same files Maven
 *     packages), asserts the shell references both siblings, and reads the app
 *     out of `agent.js`.
 *  2. It turns the application script into top-level declarations — stripping the
 *     `const boot = () => { … };` wrapper and the trailing `init();` call — and
 *     evaluates them in a `vm` context with a few browser globals stubbed.
 *
 * Tests then call the page's own helpers: the real source, not a copy of it.
 * Anything that needs a real DOM or a network stays out of scope here and is
 * covered by `AgentConsolePageTest` (packaging/contract) plus the browser runs
 * described in `docs-dev/copilot/20261122-agent-console-page.md`.
 */

const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const PAGE_PATH = path.resolve(
  __dirname, '..', '..', 'main', 'resources', 'static', 'agent.html',
);
const SCRIPT_PATH = path.resolve(
  __dirname, '..', '..', 'main', 'resources', 'static', 'agent.js',
);
const STYLE_PATH = path.resolve(
  __dirname, '..', '..', 'main', 'resources', 'static', 'agent.css',
);

/** Read the page from the packaged location. */
function readPage() {
  return fs.readFileSync(PAGE_PATH, 'utf8');
}

/** Read the console app (the sibling `agent.js` the shell loads). */
function readScript() {
  return fs.readFileSync(SCRIPT_PATH, 'utf8');
}

/** Read the console stylesheet (the sibling `agent.css` the shell loads). */
function readStyle() {
  return fs.readFileSync(STYLE_PATH, 'utf8');
}

/** Every inline `<script>` block, in document order. */
function extractInlineScripts(html) {
  const scripts = [];
  const pattern = /<script\b([^>]*)>([\s\S]*?)<\/script>/gi;
  let match;
  while ((match = pattern.exec(html)) !== null) {
    scripts.push({ attributes: match[1].trim(), source: match[2], index: match.index });
  }
  return scripts;
}

/**
 * Prepare the application script for evaluation: drop the `const boot = () => { … };`
 * wrapper and the `init();` call it starts with. Both markers are asserted, so a
 * structural change to the page fails loudly here instead of silently testing a
 * stale slice.
 */
function stripShell(source) {
  const trimmed = source.trim();
  const marker = 'const boot = () => {';
  const open = trimmed.indexOf(marker);
  const close = trimmed.lastIndexOf('\n};');
  if (!trimmed.startsWith('"use strict";') || open < 0 || close < open) {
    throw new Error('agent.js: expected a top-level "use strict" and one `const boot = () => { … };` wrapper');
  }
  const body = trimmed.slice(open + marker.length, close);
  const declarations = body.trimEnd();
  if (!declarations.endsWith('init();')) {
    throw new Error('agent.js: the application script is expected to end with one `init();` call');
  }
  return declarations.slice(0, -'init();'.length);
}

/** An in-memory `localStorage`/`sessionStorage` stand-in. */
function createStorage(initial) {
  const data = new Map(Object.entries(initial || {}));
  return {
    get length() { return data.size; },
    key: (index) => Array.from(data.keys())[index] ?? null,
    getItem: (key) => (data.has(String(key)) ? data.get(String(key)) : null),
    setItem: (key, value) => { data.set(String(key), String(value)); },
    removeItem: (key) => { data.delete(String(key)); },
    clear: () => { data.clear(); },
  };
}

/**
 * A `document` that fails loudly when a helper under test reaches for the DOM.
 * These tests cover pure logic; an unexpected `createElement` is a test bug, not
 * something to paper over with a mock element tree.
 */
function createDocumentStub() {
  const classList = { add() {}, remove() {}, toggle() {}, contains: () => false };
  return {
    title: '',
    documentElement: { lang: '', dataset: {}, classList },
    body: { classList },
    getElementById: () => null,
    querySelector: () => null,
    querySelectorAll: () => [],
    createElement: () => { throw new Error('document.createElement is not available in the logic harness'); },
    createTextNode: () => { throw new Error('document.createTextNode is not available in the logic harness'); },
    createDocumentFragment: () => { throw new Error('document.createDocumentFragment is not available in the logic harness'); },
    addEventListener() {},
    removeEventListener() {},
  };
}

/** Copy a vm-realm object into a host object so `assert.deepEqual` sees real prototypes. */
function toPlainObject(value) {
  const copy = {};
  for (const [key, entry] of Object.entries(value)) copy[key] = entry;
  return copy;
}

/**
 * Load the page's script once and return handles for the tests.
 *
 * @param {object} [options]
 * @param {Record<string, string>} [options.storage] seeded `localStorage` entries
 * @param {string} [options.language] `navigator.language` (default `zh-CN`)
 * @param {string} [options.protocol] `location.protocol` (default `http:`)
 * @param {string} [options.search] `location.search` (default empty)
 */
function loadConsole(options = {}) {
  const html = readPage();
  const tags = extractInlineScripts(html);
  const external = tags.find((tag) => /\bsrc\s*=\s*"\.\/agent\.js"/.test(tag.attributes));
  if (!external) {
    throw new Error('agent.html: expected the shell to load <script src="./agent.js">');
  }
  if (tags.some((tag) => tag.source.trim())) {
    throw new Error('agent.html: expected no inline script bodies — the app lives in agent.js');
  }
  if (!/<link\b[^>]*href="\.\/agent\.css"/.test(html)) {
    throw new Error('agent.html: expected the shell to load <link rel="stylesheet" href="./agent.css">');
  }
  const source = readScript();
  const style = readStyle();
  const scripts = [{ attributes: external.attributes, source }];

  // Record address-bar rewrites: the console stamps the session it resolved into the URL,
  // so tests need to see what it wrote, not just that it called replaceState.
  const historyCalls = [];
  const sandbox = {
    console,
    location: {
      protocol: options.protocol || 'http:',
      origin: 'http://127.0.0.1:18182',
      host: '127.0.0.1:18182',
      hostname: '127.0.0.1',
      port: '18182',
      pathname: '/agent.html',
      search: options.search || '',
      href: 'http://127.0.0.1:18182/agent.html' + (options.search || ''),
    },
    navigator: { language: options.language || 'zh-CN', userAgent: 'node' },
    document: createDocumentStub(),
    localStorage: createStorage(options.storage),
    sessionStorage: createStorage(),
    history: {
      replaceState(state, title, url) { historyCalls.push(url); },
      pushState(state, title, url) { historyCalls.push(url); },
    },
    matchMedia: () => ({ matches: false, addEventListener() {}, addListener() {}, removeEventListener() {} }),
    fetch: () => Promise.reject(new Error('network is not available in the logic harness')),
    EventSource: class EventSourceStub {
      constructor() {}
      addEventListener() {}
      close() {}
    },
    AbortController,
    URLSearchParams,
    setTimeout: () => 0,
    clearTimeout: () => {},
    setInterval: () => 0,
    clearInterval: () => {},
  };
  sandbox.window = sandbox;

  const context = vm.createContext(sandbox, { name: 'agent-console' });
  vm.runInContext(stripShell(source), context, { filename: 'agent.js#app' });

  /**
   * Evaluate an expression in the page's scope, e.g. `evalIn("fmtTokens(1500)")`.
   * Needed because `const`/`let` bindings do not become properties of the global
   * object — only `vm.runInContext` can reach them.
   */
  const evalIn = (code) => vm.runInContext(code, context, { filename: 'agent-console-eval' });

  return {
    html,
    style,
    scripts,
    source,
    context,
    evalIn,
    /** Every `history.replaceState`/`pushState` URL the page wrote, in order. */
    historyCalls,
    /** A top-level function of the page, so tests can call it directly. */
    fn(name) {
      const value = evalIn(`typeof ${name} === 'function' ? ${name} : undefined`);
      if (!value) throw new Error(`${name} is not declared at the top level of the console script`);
      return value;
    },
    /** The two translation dictionaries as host objects. */
    dictionaries() {
      return {
        zh: toPlainObject(evalIn('I18N.zh')),
        en: toPlainObject(evalIn('I18N.en')),
      };
    },
  };
}

module.exports = {
  PAGE_PATH,
  SCRIPT_PATH,
  STYLE_PATH,
  readPage,
  readScript,
  readStyle,
  extractInlineScripts,
  stripShell,
  loadConsole,
};
