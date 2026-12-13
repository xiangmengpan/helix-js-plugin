// dapui node tests (split): frames-bottom
'use strict';

const { test, beforeEach } = require('node:test');
const assert = require('node:assert/strict');
const { make_host, load, tick, type_into, press_enter, stopped } = require('./harness');

beforeEach(() => {
  delete global.helix;
});

// ── t / f：切线程与栈帧（只影响本面板的查看/求值） ──

test('展开非当前帧节点 ⇒ 用 scopes(frame) 取作用域(不是 variables)', async () => {
  const frames = [
    // 路径要在桩工作区 `/tmp/proj` 里（否则按"工作区外 = 系统帧"被折叠）
    { id: 11, name: 'main', source: '/tmp/proj/m.rs', line: 10, column: 0 },
    { id: 12, name: 'inner', source: '/tmp/proj/m.rs', line: 20, column: 0 },
  ];
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => frames,
    scopes: (frame) => (frame === 12 ? [{ name: 'Args', variablesReference: 200 }] : []),
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const node = api.T.nodes.find((n) => n.frame === 12);
  assert.ok(node, `应有内层帧节点: ${JSON.stringify(api.T.nodes.map((n) => n.label))}`);
  api.T.cursor = api.T.nodes.indexOf(node);
  calls.scopes.length = 0;
  api.key_tree({ name: 'l' });
  await tick();
  assert.deepEqual(calls.scopes, [12], '按帧 id 拉 scopes');
  assert.deepEqual(calls.variables, [], '不该去调 variables(帧没有 variablesReference)');
  assert.ok(api.T.nodes.some((n) => n.label === 'Args'), '作用域进了树');
});

test('Enter on frame: switch_frame + 跳源码 + 按新帧重建树', async () => {
  const frames = [
    { id: 11, name: 'main', source: '/tmp/proj/m.rs', line: 10, column: 2 },
    { id: 12, name: 'inner', source: '/tmp/proj/m.rs', line: 20, column: 4 },
  ];
  const { calls, api } = load({
    cfg: { open_on: 'off', max_depth: 0 },
    sessions: () => [stopped],
    frames: () => frames,
    scopes: (frame) => (frame === 12 ? [{ name: 'Args', variablesReference: 200 }] : []),
  });
  calls.handlers['dap-stopped']();
  await tick();
  await tick();
  const node = api.T.nodes.find((n) => n.frame === 12);
  assert.ok(node, '应有内层帧节点');
  api.T.cursor = api.T.nodes.indexOf(node);
  calls.frames_switched.length = 0;
  calls.opened.length = 0;
  calls.scopes.length = 0;
  api.key_tree({ name: 'Enter' });
  await tick();
  await tick();
  assert.deepEqual(calls.frames_switched, [12], 'Enter 应切换 active frame');
  assert.deepEqual(calls.opened[0], ['/tmp/proj/m.rs', { row: 20, col: 4 }]);
  assert.ok(calls.scopes.includes(12), '切换后应按新帧重建变量树');
});

test('既无 ref 也无 frame 的节点展开 ⇒ 变不可展开,不抛', () => {
  const { api } = load({ cfg: {}, sessions: () => [] });
  const node = { id: 'x', depth: 0, label: 'x', value: '', expandable: true, expanded: false };
  api.T.nodes = [node];
  api.expand_node(node, 0);
  assert.equal(node.expandable, false, '没有可展开内容 ⇒ 摘掉 expandable');
  assert.equal(node.loading, false, '不该停在 loading 态');
});

