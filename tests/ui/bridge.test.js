// The page's window.rgb, checked against a stand-in for Tauri.
//   node --test tests/ui/bridge.test.js
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const path = require('path');

const ROOT = path.join(__dirname, '../..');
const SOURCE = fs.readFileSync(path.join(ROOT, 'ui/bridge.js'), 'utf8');
const ALLOWED = JSON.parse(fs.readFileSync(path.join(ROOT, 'app/capabilities/main.json'), 'utf8')).permissions
  .filter((p) => p.startsWith('allow-'))
  .map((p) => p.slice('allow-'.length).replace(/-/g, '_'));

// `answer(cmd, args)` gives a call's reply; what it throws rejects the call.
function load(answer = () => null) {
  const calls = [];
  const listeners = {};
  const window = {
    __TAURI__: {
      core: {
        invoke: async (cmd, args) => {
          // Tauri sends JSON, right away.
          const sent = JSON.parse(JSON.stringify(args ?? {}));
          calls.push([cmd, sent]);
          return answer(cmd, sent);
        },
        convertFileSrc: (file) => 'http://asset.localhost/' + encodeURIComponent(file),
      },
      event: {
        listen: async (name, cb) => { listeners[name] = cb; return () => {}; },
      },
    },
  };
  new Function('window', SOURCE)(window);
  return { rgb: window.rgb, calls, listeners };
}

// An `answer` that waits: `next()` answers the oldest open call.
function slow() {
  const open = [];
  const answer = (cmd, args) => new Promise((resolve, reject) => { open.push({ cmd, args, resolve, reject }); });
  const next = async (value = { ok: true }) => {
    const call = open.shift();
    if (value instanceof Error) call.reject(value.message); else call.resolve(value);
    await settle();
    return call;
  };
  return { answer, next, open };
}
const settle = () => new Promise((resolve) => setImmediate(resolve));

const at = (rgb, name) => name.split('.').reduce((o, key) => o[key], rgb);
const mouse = { dpis: [800], defaultIndex: 0 };

// [function, arguments, command, what is sent]. The ones with `ok` in their
// reply come first.
const WITH_OK = [
  ['connect', ['127.0.0.1', 6742], 'openrgb_connect', {}],
  ['refresh', [], 'openrgb_refresh', {}],
  ['setDeviceState', [3, { enabled: true }], 'device_set_state', { deviceId: 3, partial: { enabled: true } }],
  ['resizeZone', [3, 1, 24], 'device_resize_zone', { deviceId: 3, zoneId: 1, size: 24 }],
  ['autoSetZones', ['detected'], 'zones_auto_set', { mode: 'detected' }],
  ['setZoneFormat', [3, 1, 'rgbw', 29], 'zone_set_format', { deviceId: 3, zoneId: 1, format: 'rgbw', physical: 29 }],
  ['applyAll', [{ params: { speed: 4 } }], 'device_apply_all', { partial: { params: { speed: 4 } } }],
  ['periph.scan', [], 'periph_scan', {}],
  ['periph.saveMouse', ['c1-1', mouse], 'periph_save_mouse', { id: 'c1-1', cfg: mouse }],
  ['periph.restoreMouse', ['c1-1'], 'periph_restore_mouse', { id: 'c1-1' }],
  ['periph.liveDpi', ['c1-1', 1600], 'periph_live_dpi', { id: 'c1-1', dpi: 1600 }],
  ['periph.battery', ['u1'], 'periph_mouse_battery', { id: 'u1' }],
  ['periph.kbScan', [], 'periph_kb_scan', {}],
  ['periph.kbSave', [{ keys: {} }], 'periph_kb_save', { want: { keys: {} } }],
  ['periph.kbRestore', [], 'periph_kb_restore', {}],
  ['periph.pickApp', [], 'periph_pick_app', {}],
  ['periph.runAction', [{ id: 'a1' }], 'periph_run_action', { act: { id: 'a1' } }],
  ['setSettings', [{ theme: 'kara' }], 'settings_set', { partial: { theme: 'kara' } }],
  ['giphyDownload', ['https://media.giphy.com/x.gif', 'x'], 'giphy_download', { url: 'https://media.giphy.com/x.gif', id: 'x' }],
  ['saveProfile', ['Night'], 'profiles_save', { name: 'Night' }],
  ['applyProfile', ['Night'], 'profiles_apply', { name: 'Night' }],
  ['lcd.init', [], 'lcd_init', {}],
  ['lcd.status', [], 'lcd_status', {}],
  ['lcd.liquid', [], 'lcd_liquid', {}],
  ['lcd.brightness', [80], 'lcd_brightness', { pct: 80 }],
  ['lcd.orientation', [90], 'lcd_orientation', { deg: 90 }],
  ['lcd.pickImage', [], 'lcd_pick_image', {}],
  ['lcd.sendGif', ['C:\\a.gif'], 'lcd_gif', { path: 'C:\\a.gif' }],
  ['lcd.sendImage', ['C:\\a.png'], 'lcd_image', { path: 'C:\\a.png' }],
  ['lcd.pushFrame', ['data:image/png;base64,AA=='], 'lcd_push_frame', { dataUrl: 'data:image/png;base64,AA==' }],
  ['lcd.ring', ['fixed', ['#ff0000'], 2], 'lcd_ring', { mode: 'fixed', colors: ['#ff0000'], speed: 2 }],
  ['lcd.info', [], 'lcd_info', {}],
  ['lcd.overlayGet', [], 'lcd_overlay_get', {}],
  ['lcd.overlaySet', [{ layout: { elements: [] }, intervalMs: 2000 }], 'lcd_overlay_set', { layout: { elements: [] }, showMedia: null, intervalMs: 2000 }],
  ['lcd.overlayRun', [true], 'lcd_overlay_run', { on: true }],
  ['wallpapers.get', [], 'wallpapers_get', {}],
  ['wallpapers.scan', [], 'wallpapers_scan', {}],
  ['wallpapers.set', [{ volume: 20 }], 'wallpapers_set', { partial: { volume: 20 } }],
  ['wallpapers.pick', ['m1', 'D:\\a.mp4'], 'wallpapers_pick', { monitorId: 'm1', path: 'D:\\a.mp4' }],
  ['wallpapers.add', [], 'wallpapers_add', {}],
  ['wallpapers.remove', ['D:\\a.mp4'], 'wallpapers_remove', { path: 'D:\\a.mp4' }],
  ['wallpapers.look', ['D:\\a.mp4'], 'wallpapers_look', { path: 'D:\\a.mp4' }],
  ['wallpapers.setLook', ['D:\\a.mp4', { own: { big: true }, picture: { hue: 5 } }], 'wallpapers_set_look',
    { path: 'D:\\a.mp4', change: { own: { big: true }, picture: { hue: 5 } } }],
  ['wallpapers.resetLook', ['D:\\a.mp4', 'own'], 'wallpapers_reset_look', { path: 'D:\\a.mp4', what: 'own' }],
  ['wallpapers.browse', [{ search: 'rain', page: 2, ratings: [], genres: { wanted: ['Anime'], hidden: [] } }], 'workshop_browse',
    { query: { search: 'rain', page: 2, ratings: [], genres: { wanted: ['Anime'], hidden: [] } } }],
  ['wallpapers.openInSteam', ['1234567'], 'workshop_open', { id: '1234567' }],
  ['wallpapers.subscribe', ['1234567'], 'workshop_subscribe', { id: '1234567' }],
  ['wallpapers.unsubscribe', ['1234567'], 'workshop_unsubscribe', { id: '1234567' }],
];
const WITHOUT_OK = [
  ['listEffects', [], 'effects_list', {}],
  ['sensors', [], 'sensors_get', {}],
  ['hw', [], 'hw_get', {}],
  ['openPawnio', [], 'app_open_pawnio', {}],
  ['periph.integrations', [], 'periph_integrations', {}],
  ['appInfo', [], 'app_info', {}],
  ['update.status', [], 'update_status', {}],
  ['update.check', [], 'update_check', {}],
  ['update.install', [], 'update_install', {}],
  ['setTitleBar', ['#0b0b10'], 'app_titlebar', { bg: '#0b0b10' }],
  ['openLogs', [], 'app_open_logs', {}],
  ['getSettings', [], 'settings_get', {}],
  ['loadProfiles', [], 'profiles_load', {}],
  ['attach', [], 'app_attach', {}],
  ['win.minimize', [], 'window_minimize', {}],
  ['win.toggleMaximize', [], 'window_toggle_maximize', {}],
  ['win.hide', [], 'window_hide', {}],
  ['win.keepPage', [true], 'window_keep_page', { keep: true }],
];
const EVENTS = [
  ['onDevicesUpdated', 'devices-updated'],
  ['onConnLost', 'conn-lost'],
  ['onConnRestored', 'conn-restored'],
  ['onRingSynced', 'ring-synced'],
  ['onRingSyncFailed', 'ring-sync-failed'],
  ['onHwChanged', 'hw-changed'],
  ['update.onStatus', 'update-status'],
  ['lcd.onOverlay', 'lcd-overlay'],
  ['lcd.onRestore', 'lcd-restore'],
  ['wallpapers.onStatus', 'wallpapers-status'],
  ['wallpapers.onMonitors', 'wallpapers-monitors'],
  ['wallpapers.onArrived', 'workshop-arrived'],
  ['wallpapers.onProgress', 'workshop-progress'],
];

test('every function calls its command with named arguments and passes the reply on', async () => {
  for (const [name, args, cmd, sent] of [...WITH_OK, ...WITHOUT_OK]) {
    const reply = { from: cmd };
    const { rgb, calls } = load(() => reply);
    assert.equal(await at(rgb, name)(...args), reply, name);
    assert.deepEqual(calls, [[cmd, sent]], name);
  }
});

test('there is nothing in window.rgb that these tests do not know', () => {
  const names = (o, before = '') => Object.entries(o)
    .flatMap(([key, v]) => (typeof v === 'function' ? before + key : names(v, before + key + '.')));
  const known = [...WITH_OK, ...WITHOUT_OK, ...EVENTS].map(([name]) => name).concat('fileUrl');
  assert.deepEqual(names(load().rgb).sort(), known.sort());
});

test('the app allows exactly the commands the bridge calls', () => {
  const called = [...WITH_OK, ...WITHOUT_OK].map(([, , cmd]) => cmd);
  assert.deepEqual(called.sort(), [...ALLOWED].sort());
});

test('events hand over their payload only', async () => {
  for (const [name, event] of EVENTS) {
    const { rgb, listeners } = load();
    const got = [];
    at(rgb, name)((...args) => got.push(args));
    listeners[event]({ event, id: 7, payload: { a: 1 } });
    assert.deepEqual(got, [[{ a: 1 }]], name);
  }
});

test('a rejected call becomes {ok:false} only where the reply has an ok', async () => {
  for (const [name, args] of WITH_OK) {
    const { rgb } = load(() => { throw 'not allowed'; });
    assert.deepEqual(await at(rgb, name)(...args), { ok: false, error: 'not allowed' }, name);
  }
  for (const [name, args] of WITHOUT_OK) {
    const { rgb } = load(() => { throw 'not allowed'; });
    await assert.rejects(async () => at(rgb, name)(...args), (e) => e === 'not allowed', name);
  }
  const { rgb } = load(() => { throw new Error('broken'); });
  assert.deepEqual(await rgb.refresh(), { ok: false, error: 'broken' });
});

test('an argument that is left out is sent as null, never missing', async () => {
  for (const [name, args, cmd, sent] of [...WITH_OK, ...WITHOUT_OK]) {
    if (!args.length || name === 'connect') continue;
    const { rgb, calls } = load();
    await at(rgb, name)();
    assert.deepEqual(Object.keys(calls[0][1]).sort(), Object.keys(sent).sort(), name);
    if (cmd === 'lcd_overlay_run') assert.equal(calls[0][1].on, false);
  }
});

test('attach waits until every listener is there', async () => {
  const calls = [];
  let ready, refused;
  const waits = [new Promise((resolve) => { ready = resolve; }), new Promise((_, reject) => { refused = reject; })];
  const window = { __TAURI__: {
    core: { invoke: async (cmd) => { calls.push(cmd); return {}; } },
    event: { listen: () => waits.shift() },
  } };
  new Function('window', 'console', SOURCE)(window, { error: () => {} });
  window.rgb.onConnLost(() => {});
  window.rgb.onHwChanged(() => {});
  const attached = window.rgb.attach();
  ready(() => {});
  await settle();
  assert.deepEqual(calls, []);
  refused('no'); // the page is better off without one event than without its data
  await attached;
  assert.deepEqual(calls, ['app_attach']);
});

test('a picture on the disk gets an address of its own', () => {
  assert.equal(load().rgb.fileUrl('C:\\a b.png'), 'http://asset.localhost/C%3A%5Ca%20b.png');
});

// ---- one after the other ----

test('the five calls that change the look go one after the other, in order', async () => {
  const { answer, next, open } = slow();
  const { rgb, calls } = load(answer);
  const done = [];
  const all = [
    rgb.setDeviceState(1, { effectId: 'fire' }),
    rgb.applyAll({ effectId: 'static' }),
    rgb.setSettings({ theme: 'kara' }),
    rgb.saveProfile('A'),
    rgb.applyProfile('B'),
  ].map((p, i) => p.then(() => done.push(i)));
  const order = ['device_set_state', 'device_apply_all', 'settings_set', 'profiles_save', 'profiles_apply'];
  for (let i = 0; i < order.length; i++) {
    assert.deepEqual(calls.map(([cmd]) => cmd), order.slice(0, i + 1));
    assert.equal(open.length, 1);
    await next();
  }
  await Promise.all(all);
  assert.deepEqual(done, [0, 1, 2, 3, 4]);
});

test('other calls do not wait for them', async () => {
  const { answer } = slow();
  const { rgb, calls } = load(answer);
  rgb.applyAll({ params: { speed: 1 } });
  rgb.refresh();
  assert.deepEqual(calls.map(([cmd]) => cmd), ['device_apply_all', 'openrgb_refresh']);
});

test('a failed call does not stop the next one', async () => {
  const { answer, next } = slow();
  const { rgb, calls } = load(answer);
  const a = rgb.setDeviceState(1, { enabled: false });
  const b = rgb.setDeviceState(2, { enabled: false });
  await next(new Error('gone'));
  await next({ ok: true });
  assert.deepEqual([await a, await b], [{ ok: false, error: 'gone' }, { ok: true }]);
  assert.equal(calls.length, 2);
});

test('of a fast slider only the first and the newest value are sent, and all promises resolve', async () => {
  const { answer, next, open } = slow();
  const { rgb, calls } = load(answer);
  const all = [];
  for (let v = 0; v < 200; v++) all.push(rgb.applyAll({ params: { speed: v } }));
  await next();
  await next({ ok: true, last: true });
  assert.equal(open.length, 0);
  assert.deepEqual(calls.map(([, a]) => a.partial.params.speed), [0, 199]);
  const answers = await Promise.all(all);
  assert.equal(answers.length, 200);
  assert.ok(answers.slice(1).every((a) => a.last));
});

test('two sliders in turn do not build up a queue either', async () => {
  for (const two of [
    (rgb, v) => { rgb.applyAll({ params: { speed: v } }); rgb.applyAll({ params: { scale: v } }); },
    (rgb, v) => { rgb.setDeviceState(1, { fpsGap: v }); rgb.setDeviceState(2, { fpsGap: v }); },
  ]) {
    const { answer, next, open } = slow();
    const { rgb, calls } = load(answer);
    for (let v = 0; v < 50; v++) two(rgb, v);
    while (open.length) await next();
    assert.equal(calls.length, 3);
  }
});

test('a value is sent as it was when the call was made', async () => {
  const { answer, next } = slow();
  const { rgb, calls } = load(answer);
  const list = [{ id: 1 }];
  rgb.saveProfile('A');
  rgb.setSettings({ periphMacros: list });
  list.push({ id: 2 });
  await next();
  assert.deepEqual(calls[1][1], { partial: { periphMacros: [{ id: 1 }] } });
});

test('a profile is saved with the values from before it, not with later ones', async () => {
  const { answer, next } = slow();
  const { rgb, calls } = load(answer);
  rgb.applyAll({ params: { speed: 1 } });
  rgb.applyAll({ params: { speed: 2 } });
  rgb.saveProfile('A');
  rgb.applyAll({ params: { speed: 3 } });
  rgb.applyAll({ params: { speed: 4 } });
  for (let i = 0; i < 4; i++) await next();
  assert.deepEqual(calls.map(([cmd, a]) => (cmd === 'profiles_save' ? a.name : a.partial.params.speed)), [1, 2, 'A', 4]);
});

// The app's rules for these calls, in short (crates/core/src/engine/looks.rs).
function app() {
  const states = {};
  for (const id of [1, 2, 3]) states[id] = { effectId: 'e0', enabled: true, params: { speed: 50, scale: 50 } };
  const kept = { lastLook: null, forAbsent: { params: {} }, profiles: {} };
  return {
    states, kept,
    take(cmd, a) {
      if (cmd === 'device_set_state') Object.assign(states[a.deviceId], structuredClone(a.partial));
      if (cmd === 'device_apply_all') {
        for (const st of [...Object.values(states), kept.forAbsent]) {
          if (a.partial.effectId != null) st.effectId = a.partial.effectId;
          if (a.partial.params) st.params = { ...st.params, ...a.partial.params };
        }
        kept.lastLook = structuredClone({ effectId: states[1].effectId, params: states[1].params });
      }
      if (cmd === 'profiles_save') kept.profiles[a.name] = structuredClone(states);
      if (cmd === 'profiles_apply' && kept.profiles[a.name]) Object.assign(states, structuredClone(kept.profiles[a.name]));
    },
  };
}

test('leaving values out never changes the result', async () => {
  let seed = 1;
  const pick = (n) => { seed = (seed * 48271) % 2147483647; return seed % n; };
  let left = 0;
  for (let round = 0; round < 300; round++) {
    const { answer, next, open } = slow();
    const { rgb, calls } = load(answer);
    const all = app(), sent = app();
    const promises = [];
    const count = 5 + pick(40);
    for (let i = 0; i < count; i++) {
      const v = pick(100), id = 1 + pick(3), name = 'P' + pick(2);
      const [cmd, args, call] = [
        () => ['device_apply_all', { partial: { params: { speed: v } } }, (a) => rgb.applyAll(a.partial)],
        () => ['device_apply_all', { partial: { params: { scale: v } } }, (a) => rgb.applyAll(a.partial)],
        () => ['device_apply_all', { partial: { effectId: 'e' + v, params: { speed: v, scale: v } } }, (a) => rgb.applyAll(a.partial)],
        () => ['device_apply_all', { partial: { effectId: pick(2) ? 'e' + v : null } }, (a) => rgb.applyAll(a.partial)],
        () => ['device_set_state', { deviceId: id, partial: { effectId: 'e' + v } }, (a) => rgb.setDeviceState(a.deviceId, a.partial)],
        () => ['device_set_state', { deviceId: id, partial: { params: { speed: v } } }, (a) => rgb.setDeviceState(a.deviceId, a.partial)],
        () => ['device_set_state', { deviceId: id, partial: { enabled: !!pick(2) } }, (a) => rgb.setDeviceState(a.deviceId, a.partial)],
        () => ['profiles_save', { name }, (a) => rgb.saveProfile(a.name)],
        () => ['profiles_apply', { name }, (a) => rgb.applyProfile(a.name)],
      ][pick(9)]();
      all.take(cmd, args);
      promises.push(call(args));
      if (!pick(4) && open.length) await next();
    }
    while (open.length) await next();
    await Promise.all(promises);
    for (const [cmd, args] of calls) sent.take(cmd, args);
    assert.deepEqual([sent.states, sent.kept], [all.states, all.kept], 'round ' + round);
    left += count - calls.length;
  }
  assert.ok(left > 100, 'some values were left out');
});

test('the overlay settings, its switch, brightness and orientation each keep their own order', async () => {
  const { answer, next, open } = slow();
  const { rgb, calls } = load(answer);
  for (let v = 1; v <= 20; v++) {
    rgb.lcd.overlaySet({ layout: { elements: [{ x: v }] } });
    rgb.lcd.brightness(v);
    rgb.lcd.orientation(v);
    rgb.setTitleBar('#0000' + String(v).padStart(2, '0'));
  }
  rgb.lcd.overlaySet({ intervalMs: 5000 });
  rgb.lcd.overlayRun(true);
  rgb.lcd.overlayRun(false);
  while (open.length) await next();
  const of = (cmd) => calls.filter(([c]) => c === cmd).map(([, a]) => a);
  assert.deepEqual(of('lcd_brightness').map((a) => a.pct), [1, 20]);
  assert.deepEqual(of('lcd_orientation').map((a) => a.deg), [1, 20]);
  assert.deepEqual(of('app_titlebar').map((a) => a.bg), ['#000001', '#000020']);
  assert.deepEqual(of('lcd_overlay_set').map((a) => a.layout?.elements[0].x ?? a.intervalMs), [1, 20, 5000]);
  assert.deepEqual(of('lcd_overlay_run').map((a) => a.on), [true, false]);
});

test('the last picked wallpaper wins, and sliders do not wait for it', async () => {
  const { answer, next, open } = slow();
  const { rgb, calls } = load(answer);
  rgb.wallpapers.pick(null, 'a.mp4');
  rgb.wallpapers.pick('m1', 'b.mp4');
  rgb.wallpapers.remove('a.mp4');
  for (let v = 1; v <= 20; v++) rgb.wallpapers.set({ volume: v });
  rgb.wallpapers.set({ muted: false });
  assert.deepEqual(calls.map(([cmd]) => cmd), ['wallpapers_pick', 'wallpapers_set']);
  while (open.length) await next();
  const of = (cmd) => calls.filter(([c]) => c === cmd).map(([, a]) => a);
  assert.deepEqual(of('wallpapers_pick'), [{ monitorId: null, path: 'a.mp4' }, { monitorId: 'm1', path: 'b.mp4' }]);
  assert.deepEqual(of('wallpapers_set').map((a) => a.partial), [{ volume: 1 }, { volume: 20 }, { muted: false }]);
  const last = calls.map(([cmd]) => cmd).filter((cmd) => cmd !== 'wallpapers_set').pop();
  assert.equal(last, 'wallpapers_remove');
});

test('of a dragged look only the last values wait, and none is lost', async () => {
  const { answer, next, open } = slow();
  const { rgb, calls } = load(answer);
  for (let v = 1; v <= 20; v++) rgb.wallpapers.setLook('a', { own: { size: v } });
  for (let v = 1; v <= 20; v++) rgb.wallpapers.setLook('a', { picture: { size: v } });
  for (let v = 1; v <= 20; v++) rgb.wallpapers.setLook('b', { own: { size: v } });
  rgb.wallpapers.setLook('a', { own: { size: 21, big: true } });
  rgb.wallpapers.resetLook('a', 'own');
  rgb.wallpapers.setLook('a', { own: { size: 22 } }); // in place of the 20
  rgb.wallpapers.look('a');
  while (open.length) await next();
  assert.deepEqual(calls.map(([, a]) => [a.path, a.what || a.change]), [
    ['a', { own: { size: 1 } }],
    ['a', { picture: { size: 20 } }],
    ['b', { own: { size: 20 } }],
    ['a', { own: { size: 21, big: true } }],
    ['a', 'own'],
    ['a', { own: { size: 22 } }],
    ['a', undefined], // not before what it has to tell
  ]);
});
