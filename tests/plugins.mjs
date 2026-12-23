// Exercise native host callbacks with the real CLI, disposable homes and no model calls.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, realpathSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import piPlugin from '../plugins/pi/index.ts';
import { NolanMemories } from '../plugins/opencode/nolan.js';

function project(t) {
  const home = realpathSync(mkdtempSync(join(tmpdir(), 'nolan-test-')));
  const previous = process.env.HOME;
  process.env.HOME = home;
  t.after(() => {
    if (previous === undefined) delete process.env.HOME;
    else process.env.HOME = previous;
    rmSync(home, { recursive: true, force: true });
  });
  const cli = (...args) => execFileSync('nolan', args, { cwd: home, encoding: 'utf8' });
  // Permission is set once. Neither host needs a trust/link sequence per project.
  cli('access', 'project', 'read-write');
  cli('access', 'global', 'read');
  return { home, cli };
}

const topic = { scope: 'project', id: 'release' };
const save = { ...topic, action: 'save', text: 'Keep $(example) literal.\nA private detail.' };

// Count only prose supplied by Nolan, not the host's schema encoding.
function checkPrompt(tools) {
  const prose = Object.values(tools).flatMap(tool => [tool.description, ...(tool.promptGuidelines ?? [])]).join('\n');
  assert.ok(Buffer.byteLength(prose) <= 700);
  for (const rule of ['this project only', 'recurring personal preference', 'update matches', '≤120', 'permissions', 'reread on conflict']) {
    assert.ok(prose.includes(rule), rule);
  }
}

// Both native adapters must preserve the CLI's optimistic concurrency guarantees.
async function exercise(read, write) {
  await write(save);
  const list = await read({ scope: 'project' });
  assert.match(list, /Keep \$\(example\) literal/);
  assert.doesNotMatch(list, /private detail/);
  assert.match(await read({ scope: 'project', query: 'PRIVATE' }), /release/);
  const { version, body } = JSON.parse(await read(topic));
  assert.equal(body, save.text);
  await assert.rejects(write({ ...save, scope: 'global' }));
  await assert.rejects(write({ ...save, id: '../escape' }));
  await write({ ...save, text: 'Updated.', version });
  await assert.rejects(write({ ...topic, action: 'remove', version }));
  const current = JSON.parse(await read(topic));
  await write({ ...topic, action: 'remove', version: current.version });
  await assert.rejects(read(topic));
}

test('Pi: tool lifecycle, transient prefix, plan/review, menu and live revocation', async t => {
  const { home, cli } = project(t);
  const events = {}, tools = {}, commands = {}, branch = [];
  let active = ['read'], restrict, status, trusted = false;
  piPlugin({
    getSettings: () => ({}), getActiveTools: () => active, setActiveTools: next => { active = next; },
    on: (name, handler) => { events[name] = handler; },
    events: { on: (_, handler) => { restrict = handler; return () => { restrict = undefined; }; } },
    registerTool: tool => { tools[tool.name] = tool; },
    registerCommand: (name, command) => { commands[name] = command; },
  });
  const ctx = {
    cwd: home, hasUI: true, isIdle: () => true, isProjectTrusted: () => trusted,
    sessionManager: { getSessionId: () => 'main', getBranch: () => branch },
    ui: { setStatus: (_, value) => { status = value; }, notify() {} },
  };
  const call = name => async input => (await tools[name].execute('id', input, undefined, undefined, ctx)).content[0].text;
  const read = call('memory_read'), write = call('memory_write');
  await events.session_start({}, ctx);
  assert.deepEqual(active, ['read']);
  trusted = true;
  await events.session_start({}, ctx);
  assert.equal(status, 'Mem G:ON P:ON');
  assert.deepEqual(active, ['read', 'memory_read', 'memory_write']);
  checkPrompt(tools);
  const original = { messages: [{ role: 'system' }, { role: 'user' }] };
  assert.deepEqual(await events.context_with_system(original, ctx), original);
  await exercise(read, write);
  await write(save);
  const projected = await events.context_with_system(original, ctx);
  assert.equal(original.messages.length, 2);
  assert.equal(projected.messages[1].display, false);
  assert.match(projected.messages[1].content, /release/);
  assert.equal(projected.messages[1].content, JSON.parse(cli('context', '--json')).context);
  assert.ok(Buffer.byteLength(projected.messages[1].content) <= 1024);
  assert.deepEqual(await events.context_with_system(projected, ctx), projected);
  // An external client edits a second note without changing the permission switches.
  const other = { scope: 'project', id: 'outside', action: 'save', text: 'External correction' };
  const { binding } = JSON.parse(cli('context', '--json'));
  execFileSync('nolan', ['tool', 'memory_write', '--binding', binding], { cwd: home, input: JSON.stringify(other) });
  await events.before_agent_start({}, ctx);
  const fresh = await events.context_with_system(projected, ctx);
  assert.equal(fresh.messages.length, 3);
  assert.match(fresh.messages[1].content, /External correction/);
  assert.equal(fresh.messages[1].content, JSON.parse(cli('context', '--json')).context);
  restrict({ source: 'plan', active: false, mode: 'full' });
  restrict({ source: 'review', active: true });
  restrict({ source: 'plan', active: false });
  assert.deepEqual(active, ['read', 'memory_read']);
  assert.equal(JSON.parse(await read(topic)).metadata.read_count, 0, 'review is strictly read-only');
  await assert.rejects(write({ ...save, id: 'blocked' }));
  restrict({ source: 'review', active: false });
  branch.push({ type: 'custom', customType: 'pi-plan', data: { enabled: true } });
  await events.session_tree({}, ctx);
  assert.deepEqual(active, ['read', 'memory_read']);
  branch.pop();
  await events.session_tree({}, ctx);
  active = ['read'];
  assert.deepEqual((await events.context_with_system(projected, ctx)).messages, original.messages);
  assert.deepEqual(active, ['read']);
  await events.session_tree({}, ctx);
  cli('link', 'other');
  await assert.rejects(write({ ...save, id: 'wrong-project' }));
  await events.before_agent_start({}, ctx);
  assert.deepEqual(active, ['read']);
  cli('link');
  cli('suspend');
  assert.deepEqual((await events.context_with_system(projected, ctx)).messages, original.messages);
  assert.equal(status, 'Mem G:OFF P:OFF');
  cli('resume');
  await events.before_agent_start({}, ctx);
  const menu = ['Browse project', 'release: Keep $(example) literal.'];
  const notices = [];
  const screens = [];
  ctx.ui.select = async (_, choices) => {
    screens.push(choices);
    const choice = menu.shift();
    if (choice) assert.ok(choices.includes(choice));
    return choice;
  };
  ctx.ui.notify = message => notices.push(message);
  await commands.memory.handler('', ctx);
  assert.deepEqual(notices, [save.text]);
  const inventory = JSON.parse(cli('list', '--scope', 'project', '--json'));
  assert.equal(inventory.find(n => n.slug === topic.id).metadata.read_count, 1, 'browsing opens the selected note once');
  assert.equal(inventory.find(n => n.slug === other.id).metadata.read_count, 0, 'refreshing the prefix is not a recall');
  assert.deepEqual(screens[0], ['Disable global', 'Disable project', 'Browse global', 'Browse project']);
  menu.push('Disable project');
  await commands.memory.handler('', ctx);
  assert.equal(status, 'Mem G:ON P:OFF');
  assert.deepEqual(screens.at(-1), ['Disable global', 'Enable project', 'Browse global']);
  menu.push('Enable project');
  await commands.memory.handler('', ctx);
  assert.equal(status, 'Mem G:ON P:ON');
  await commands.memory.handler('off', ctx);
  assert.equal(status, 'Mem G:OFF P:OFF');
  assert.deepEqual(active, ['read']);
  cli('access', 'project', 'read');
  assert.match(cli('read', 'release'), /literal/);
  await events.session_shutdown({}, ctx);
  assert.equal(status, undefined);
  assert.equal(restrict, undefined);
});

test('OpenCode: main session only, native tools, Build permissions and revocation', async t => {
  const { home, cli } = project(t);
  const session = { id: 'main', directory: home };
  const plugin = await NolanMemories({ directory: home, client: { session: { get: async () => ({ data: session }) } } });
  const ctx = { sessionID: session.id, directory: home, agent: 'build', ask: async req => assert.equal(req.permission, 'memory_write') };
  checkPrompt(plugin.tool);
  const system = [];
  const projectContext = async () => {
    await plugin['experimental.chat.system.transform'](ctx, { system });
    return system.join('');
  };
  const read = args => plugin.tool.memory_read.execute(args, ctx);
  const write = args => plugin.tool.memory_write.execute(args, ctx);
  assert.equal(await projectContext(), '', 'empty notebook keeps its tools without a prefix');
  await exercise(read, write);
  await write(save);
  assert.match(await projectContext(), /release/);
  assert.equal(await projectContext(), JSON.parse(cli('context', '--json')).context);
  assert.equal(system.length, 1);
  assert.ok(Buffer.byteLength(system[0]) <= 1024);
  ctx.agent = 'plan';
  await assert.rejects(write({ ...save, id: 'blocked' }));
  assert.equal(JSON.parse(await read(topic)).metadata.read_count, 0, 'plan cannot update usage');
  ctx.agent = 'build';
  assert.equal(JSON.parse(await read(topic)).metadata.read_count, 1);
  session.parentID = 'parent';
  assert.equal(await projectContext(), '');
  await assert.rejects(read(topic));
  delete session.parentID;
  cli('off');
  assert.equal(await projectContext(), '');
  await assert.rejects(read(topic));
});
