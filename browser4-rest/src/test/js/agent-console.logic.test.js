'use strict';

/**
 * Behaviour tests for the pure helpers of the agent console page.
 *
 * Everything here runs against the page's own source in a `vm` context (see
 * `agent-console.harness.js`): no browser, no npm dependency, no copy of the
 * logic to drift. Functions that render (anything touching `document`) are out
 * of scope — the harness makes DOM access throw, so an accidental dependency
 * fails the test instead of passing silently.
 *
 * The page is loaded as English so the assertions can compare literal output;
 * one test checks that the language choice itself works.
 */

const test = require('node:test');
const assert = require('node:assert/strict');

const { loadConsole } = require('./agent-console.harness');

const page = loadConsole({ language: 'en-US', storage: { 'b4.agent.web.lang': 'en' } });
const call = (code) => page.evalIn(code);

test('t() substitutes parameters and falls back to the key', () => {
  assert.equal(call("t('duration.sec_fmt', { sec: 3 })"), '3s');
  assert.equal(call("t('duration.min_sec_fmt', { min: 1, sec: '05' })"), '1m 05s');
  assert.equal(call("t('no.such.key')"), 'no.such.key');
});

test('currentLang() prefers the stored choice, then the browser language', () => {
  assert.equal(call('currentLang()'), 'en');
  assert.equal(loadConsole({ language: 'zh-CN' }).evalIn('currentLang()'), 'zh');
  assert.equal(loadConsole({ language: 'fr-FR' }).evalIn('currentLang()'), 'en');
  assert.equal(
    loadConsole({ language: 'zh-CN', storage: { 'b4.agent.web.lang': 'en' } }).evalIn('currentLang()'),
    'en',
  );
});

test('statusText() maps every status word to its label', () => {
  for (const word of ['queued', 'running', 'done', 'failed', 'cancelled', 'notfound', 'unknown']) {
    assert.equal(call(`statusText('${word}')`), call(`t('status.${word}')`));
  }
  assert.equal(call("statusText('anything-else')"), call("t('status.idle')"));
});

test('shorten() collapses whitespace and ellipsizes past the limit', () => {
  assert.equal(call("shorten('  a   b  ', 10)"), 'a b');
  assert.equal(call("shorten('abcdefghij', 5)"), 'abcd…');
  assert.equal(call("shorten('abc', 10)"), 'abc');
  assert.equal(call("shorten('', 5)"), '');
  assert.equal(call("shorten(null, 5)"), '');
});

test('token counters use k/M suffixes', () => {
  assert.equal(call('fmtTokens(0)'), '0');
  assert.equal(call('fmtTokens(null)'), '0');
  assert.equal(call('fmtTokens(999)'), '999');
  assert.equal(call('fmtTokens(1500)'), '1.5k');
  assert.equal(call('fmtTokens(200000)'), '200k');
  assert.equal(call('fmtTokens(999999)'), '1000k');
  assert.equal(call('fmtTokens(1500000)'), '1.5M');
  assert.equal(call("fmtChars('abcdef')"), '6');
  assert.equal(call('fmtChars(null)'), '0');
});

test('durations switch from seconds to minutes', () => {
  assert.equal(call('fmtDuration(5000)'), '5s');
  assert.equal(call('fmtDuration(65000)'), '1m 05s');
  assert.equal(call('fmtDuration(-5)'), '0s');
  assert.equal(call('fmtElapsedLive(1500)'), '1.5s');
  assert.equal(call('fmtElapsedLive(65000)'), '1m 05.0s');
  assert.equal(call('fmtElapsedLive(601000)'), '10m 01s');
  assert.equal(call('fmtMs(500)'), '500ms');
  assert.equal(call('fmtMs(1500)'), '1.5s');
  assert.equal(call('fmtMs(65000)'), '1m 05s');
});

test('byte sizes and path leaf names', () => {
  assert.equal(call('formatBytes(0)'), '0 B');
  assert.equal(call('formatBytes(512)'), '512 B');
  assert.equal(call('formatBytes(2048)'), '2.0 KB');
  assert.equal(call('formatBytes(5242880)'), '5.0 MB');
  assert.equal(call("pathLeafName('C:\\\\work\\\\a b.txt')"), 'a b.txt');
  assert.equal(call("pathLeafName('/tmp/out/')"), 'out');
  assert.equal(call("pathLeafName('')"), '');
});

test('session names shorten long ids and name the default pool', () => {
  assert.equal(call("shortSessionName('short-id')"), 'short-id');
  assert.equal(call(`shortSessionName('${'a'.repeat(22)}')`), 'a'.repeat(22));
  assert.equal(call(`shortSessionName('${'b'.repeat(30)}')`), `${'b'.repeat(12)}…bbbb`);
  assert.equal(call("sessionDisplayName('DEFAULT')"), call("t('session.default')"));
  assert.equal(call("sessionDisplayName('web-abc')"), 'web-abc');
});

test('taskWord() and taskBadgeKind() agree on the visible outcome', () => {
  assert.equal(call('taskWord(null)'), 'unknown');
  assert.equal(call("taskWord({ status: 'done', statusCode: 200 })"), 'done');
  assert.equal(call("taskWord({ status: 'done', statusCode: 500 })"), 'failed');
  assert.equal(call("taskWord({ status: 'done', cancelled: true, statusCode: 200 })"), 'cancelled');
  assert.equal(call("taskWord({ status: 'created' })"), 'queued');
  assert.equal(call("taskWord({ status: 'in_progress' })"), 'running');
  assert.equal(call("taskWord({ status: 'weird' })"), 'unknown');

  assert.equal(call("taskBadgeKind('done')"), 'ok');
  assert.equal(call("taskBadgeKind('failed')"), 'err');
  assert.equal(call("taskBadgeKind('running')"), 'busy');
  assert.equal(call("taskBadgeKind('cancelled')"), 'warn');
  assert.equal(call("taskBadgeKind('queued')"), '');
});

test('fileSafeTitle() strips what a file name cannot carry', () => {
  page.evalIn(`state.taskTitle = 'a/b:c*?"d'`);
  assert.equal(call('fileSafeTitle()'), 'a-b-c-d');
  page.evalIn("state.taskTitle = 'x'.repeat(60)");
  assert.equal(call('fileSafeTitle()').length, 48);
});

test('API paths encode the task and session ids', () => {
  page.evalIn("state.backend = 'http://127.0.0.1:18182/'");
  page.evalIn("state.taskId = 'a b'");
  page.evalIn("state.session = 's/1'");

  assert.equal(call("apiUrl('/status.html')"), 'http://127.0.0.1:18182/status.html');
  assert.equal(call('statusPath()'), '/api/commands/a%20b/status?sessionId=s%2F1');
  assert.equal(call('resultPath()'), '/api/commands/a%20b/result?sessionId=s%2F1');
  assert.equal(call('statsPath()'), '/api/commands/a%20b/stats?sessionId=s%2F1');
  assert.equal(call('cancelPath()'), '/api/commands/a%20b/cancel');
  assert.equal(call('inputPath()'), '/api/commands/a%20b/input');
  assert.equal(call('eventsPath(7)'), '/api/commands/a%20b/events?after=7&limit=200&sessionId=s%2F1');
  assert.equal(call('streamPath()'), '/api/commands/a%20b/events/stream?limit=200&sessionId=s%2F1');
});

test('extractMessage() reads the useful part of an error body', () => {
  assert.equal(call("extractMessage('')"), '');
  assert.equal(call("extractMessage('boom')"), 'boom');
  assert.equal(call("extractMessage({ message: 'm', error: 'e' })"), 'm');
  assert.equal(call("extractMessage({ error: 'e' })"), 'e');
  assert.equal(call("extractMessage({ detail: 'd' })"), 'd');
  assert.equal(call("extractMessage({ title: 't' })"), 't');
  assert.equal(call("extractMessage({}).length"), 0);
  assert.equal(call("extractMessage('x'.repeat(1000)).length"), 600);
});

test('friendlyError() names the failure instead of leaking fetch wording', () => {
  page.evalIn("state.backend = 'http://127.0.0.1:18182'");

  assert.equal(call("friendlyError({ name: 'AbortError' })"), call("t('error.timeout')"));
  assert.equal(call("friendlyError(new ApiError(404, { message: 'no task' }))"), 'HTTP 404 · no task');
  assert.equal(
    call("friendlyError(new Error('Failed to fetch'))"),
    call("t('error.no_backend')") + 'http://127.0.0.1:18182',
  );
  assert.equal(call("friendlyError(new Error('plain'))"), 'plain');
  assert.equal(call('friendlyError(null)'), call("t('error.unknown')"));
});

test('sameAnswer() treats whitespace and containment as the same answer', () => {
  assert.equal(call("sameAnswer('hello world', 'hello  world')"), true);
  assert.equal(call("sameAnswer('prefix middle suffix', 'middle')"), true);
  assert.equal(call("sameAnswer('abc', 'xyz')"), false);
});

test('providerLabel() prefers a translated label, then the display name', () => {
  assert.equal(call("providerLabel('openrouter')"), call("t('provider.openrouter')"));
  assert.equal(call("providerLabel('mistral')"), 'Mistral');
  assert.equal(call("providerLabel('unknown-provider')"), 'unknown-provider');
});

test('sessionTaskLabel() names a session by its oldest titled task', () => {
  assert.equal(call(`sessionTaskLabel({
    tasks: [
      { title: 'newest', instruction: 'i0' },
      { title: '', instruction: 'i1' },
      { title: 'oldest', instruction: 'i2' },
    ],
  })`), 'oldest');

  assert.equal(call(`sessionTaskLabel({
    tasks: [
      { title: '', instruction: 'newest' },
      { title: '', instruction: 'oldest' },
    ],
  })`), 'oldest');

  assert.equal(call("sessionTaskLabel({ tasks: [], lastTask: { instruction: 'only' } })"), 'only');
  assert.equal(call('sessionTaskLabel({ tasks: [] })'), '');
  assert.equal(call('sessionTaskLabel(null)'), '');
});

test('getActiveSession() finds the session the page is showing', () => {
  page.evalIn("state.session = 'web-2'");
  page.evalIn(`state.sessionTree = {
    workspaces: [
      { id: 'w1', sessions: [{ sessionId: 'web-1' }, { sessionId: 'web-2' }] },
    ],
  }`);
  assert.equal(call('getActiveSession().sessionId'), 'web-2');
  page.evalIn("state.session = 'web-9'");
  assert.equal(call('getActiveSession()'), null);
});

test('a console URL without ?session= starts a new session and pins it in the address bar', () => {
  // The session is URL-scoped, never inherited from localStorage: a plain agent.html visit
  // (and the showcase's "去运行" handover) must open a fresh conversation.
  const fresh = loadConsole({ storage: { 'b4.agent.web.session': 'web-previous' } });
  const initial = fresh.evalIn('readInitialState()');
  assert.equal(initial.freshSession, true);
  assert.equal(initial.taskParam, null);
  assert.equal(initial.promptParam, null);
  const session = fresh.evalIn('state.session');
  assert.match(session, /^web-[0-9a-f]{8}$/);
  assert.notEqual(session, 'web-previous');
  // Refresh restores exactly this session because the generated id lands in the URL.
  assert.deepEqual(fresh.historyCalls, ['/agent.html?session=' + session]);
});

test('the showcase prompt link starts a new session and drops ?prompt= after prefilling', () => {
  const handover = loadConsole({ search: '?prompt=open%20the%20product%20page' });
  const initial = handover.evalIn('readInitialState()');
  assert.equal(initial.promptParam, 'open the product page');
  assert.equal(initial.freshSession, true);
  const session = handover.evalIn('state.session');
  assert.match(session, /^web-[0-9a-f]{8}$/);
  // A refresh keeps the session and the restored draft instead of resetting the prompt.
  assert.deepEqual(handover.historyCalls, ['/agent.html?session=' + session]);
});

test('an explicit ?session= / ?s= is restored as-is and the URL is left alone', () => {
  const resumed = loadConsole({ search: '?session=web-keep' });
  const initial = resumed.evalIn('readInitialState()');
  assert.equal(initial.freshSession, false);
  assert.equal(resumed.evalIn('state.session'), 'web-keep');
  assert.deepEqual(resumed.historyCalls, []);

  const short = loadConsole({ search: '?s=web-short' });
  assert.equal(short.evalIn('readInitialState().freshSession'), false);
  assert.equal(short.evalIn('state.session'), 'web-short');
  assert.deepEqual(short.historyCalls, []);
});
