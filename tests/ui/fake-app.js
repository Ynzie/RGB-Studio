// What the page tests need: ui/ served the way Tauri serves it, and an app that
// answers the page's calls without Windows, OpenRGB or any hardware.
const crypto = require('crypto');
const fs = require('fs');
const http = require('http');
const path = require('path');
const effects = require('../../ui/effects.js');

const ROOT = path.join(__dirname, '../..');
const UI = path.join(ROOT, 'ui');
const read = (file) => fs.readFileSync(path.join(ROOT, file), 'utf8');

// ---- The page's rights ----
const CONFIG = JSON.parse(read('app/tauri.conf.json'));
const PERMISSIONS = JSON.parse(read('app/capabilities/main.json')).permissions;

// Each command's arguments, read from its Rust function: { size: 'f64', ... }.
function commands() {
  const source = read('app/src/commands.rs');
  const camel = (name) => name.replace(/_([a-z])/g, (_, c) => c.toUpperCase());
  const all = {};
  for (const [, name, args] of source.matchAll(/#\[command\]\s*async fn (\w+)\(([\s\S]*?)\) *(?:->|\{)/g)) {
    all[name] = {};
    for (const arg of args.split(/,\s*(?![^<]*>)/)) {
      const [, key, type] = arg.match(/(\w+): (.+)/s) || [];
      if (key && type !== 'AppHandle') all[name][camel(key)] = type.trim();
    }
  }
  // These read their arguments themselves, and take what is there.
  const inOrder = source.match(/IN_ORDER: \[&str; \d+\] = \[([^\]]*)\]/)[1];
  for (const [name] of inOrder.matchAll(/\w+/g)) all[name] = {};
  const allowed = PERMISSIONS.filter((p) => p.startsWith('allow-')).map((p) => p.slice(6).replace(/-/g, '_'));
  return Object.fromEntries(Object.entries(all).filter(([name]) => allowed.includes(name)));
}

// ---- The server ----
const TYPES = { '.html': 'text/html', '.js': 'text/javascript', '.png': 'image/png' };

// Tauri allows a page's inline scripts by their hash (tauri-codegen,
// inject_script_hashes); files of its own are 'self'.
function policy(html) {
  const inline = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)]
    .map(([, code]) => `'sha256-${crypto.createHash('sha256').update(code).digest('base64')}'`);
  return CONFIG.app.security.csp.replace("script-src 'self'", ["script-src 'self'", ...inline].join(' '));
}

function serve() {
  const server = http.createServer((req, res) => {
    const name = req.url === '/' ? 'index.html' : req.url.slice(1);
    const file = path.join(UI, name);
    if (!TYPES[path.extname(name)] || !fs.existsSync(file)) { res.writeHead(404).end(); return; }
    const body = fs.readFileSync(file);
    const head = { 'Content-Type': TYPES[path.extname(name)] };
    if (name.endsWith('.html')) head['Content-Security-Policy'] = policy(body.toString());
    res.writeHead(200, head).end(body);
  });
  return new Promise((resolve) => server.listen(0, '127.0.0.1', () => {
    resolve({ url: `http://127.0.0.1:${server.address().port}/`, close: () => server.close() });
  }));
}

// ---- What the app knows ----
const zone = (id, name, ledsCount, more = {}) => (
  { id, name, start: 0, ledsCount, ledsMin: ledsCount, ledsMax: ledsCount, resizable: false, fmt: null, ...more });
const header = (id, name, ledsCount, more = {}) => zone(id, name, ledsCount, { ledsMin: 0, ledsMax: 240, resizable: true, ...more });
const device = (id, name, type, zones, more = {}) => ({
  id, name, type, location: 'loc-' + id, serial: 'ser-' + id, directModeIdx: 0,
  ledCount: zones.reduce((n, z) => n + z.ledsCount, 0), zones, ...more });

const KEY_NAMES = ['Esc', '`', 'Tab', 'Caps', 'LShf', 'LCtl', 'F1', '1', 'Q', 'A', '?', 'Win',
  'F2', '2', 'W', 'S', 'Z', 'LAlt', 'F3', '3', 'E', 'D', 'X', '?', 'F4', '4', 'R', 'F', 'C', '?', 'F5', '5', 'T', 'G', 'V', '?',
  'F6', '6', 'Y', 'H', 'B', 'Spc', 'F7', '7', 'U', 'J', 'N', '?', 'F8', '8', 'I', 'K', 'M', '?', 'F9', '9', 'O', 'L', ',', 'RAlt',
  'F10', '0', 'P', ';', '.', 'Fn', 'F11', '-', '[', "'", '/', 'RCtl', 'F12', '=', ']', '?', 'RShf', 'Left',
  'Del', 'Bksp', '\\', 'Ent', 'Up', 'Down', '?', 'Home', 'PgUp', 'PgDn', 'End', 'Right'];

function keyboard() {
  const keys = KEY_NAMES.map((name, pos) => {
    const fn = name === 'Fn';
    const orig = fn ? { kind: 'raw', raw: '0a010000' } : { kind: 'key', mod: 0, key: 4 + (pos % 90) };
    const wasd = ['W', 'A', 'S', 'D'].includes(name);
    return { pos, name, row: pos % 6, col: Math.floor(pos / 6), binding: name === 'Caps' ? { kind: 'media', usage: 0xE2 } : orig, orig, fn,
      rt: wasd, mode: 0, press: wasd ? 50 : 120, lift: wasd ? 50 : 120, rtPress: 15, rtLift: 15, bdz: 0, tdz: 0 };
  }).filter((k) => k.name !== '?');
  return { id: 'kb-1', name: 'Demo Board HE', profile: 0, factor: 100, firmware: 'v101', polling: 8000,
    pollRates: [8000, 4000, 2000, 1000, 500, 250, 125], keys, deadzones: true, macroRoom: 252 };
}

function mouse() {
  const b = (label, binding) => ({ ...binding, label, present: true, factory: binding });
  return { id: 'c0de-1', name: 'Demo Mouse Pro', dpi: { min: 100, max: 25600, step: 50 }, rates: [125, 250, 500, 1000],
    writable: true, macroRoom: 248, profile: { rateHz: 1000, defaultIndex: 1, shiftIndex: 0, dpis: [400, 800, 1600] },
    buttons: [b('Left button', { kind: 'mouse', btn: 1 }), b('Right button', { kind: 'mouse', btn: 2 }),
      b('Wheel click', { kind: 'mouse', btn: 3 }), b('Side button (back)', { kind: 'mouse', btn: 4 }),
      b('Side button (forward)', { kind: 'mouse', btn: 5 }), b('DPI button', { kind: 'special', code: 5 })] };
}

// One with profile format 7, as the driver reports it.
function newMouse() {
  const b = (label, btn) => ({ kind: 'mouse', btn, label, present: true, factory: { kind: 'mouse', btn } });
  const dpi = { min: 100, max: 44000, step: 1, parts: [[100, 200, 1], [200, 500, 2], [500, 1000, 5], [1000, 2000, 10],
    [2000, 5000, 20], [5000, 10000, 50], [10000, 20000, 100], [20000, 32000, 125], [32000, 44000, 200]] };
  const dpis = [800, 1200, 1600, 2400, 3200];
  return { id: 'u0123456789ab', name: 'Demo Superlight', dpi, dpiY: dpi, rates: [125, 250, 500, 1000],
    wirelessRates: [125, 250, 500, 1000, 2000, 4000, 8000], live: false, liftNames: [], canMacro: true,
    battery: { percent: 84, charging: false, full: false }, writable: true, macroRoom: 248,
    profile: { wirelessHz: 8000, cableHz: 1000, defaultIndex: 2, shiftIndex: 0, dpis, speeds: dpis.map((v) => ({ x: v, y: v, lift: 2 })) },
    buttons: [b('Left button', 1), b('Right button', 2), b('Wheel click', 3), b('Side button (back)', 4), b('Side button (forward)', 5)] };
}

const GIF = 'C:\\Pictures\\demo loop.gif';
const PICTURE = 'C:\\Pictures\\demo picture.png';
const LAYOUT = { elements: [
  { type: 'gauge', metric: 'liquid', x: 320, y: 320, size: 270, color: '#7c5cff', max: 60 },
  { type: 'metric', metric: 'liquid', x: 320, y: 350, size: 150, color: '#ffffff' },
  { type: 'text', text: 'LIQUID', x: 320, y: 440, size: 48, color: '#7c5cff' },
] };

// What the page can choose from, as the app has it (app/src/workshop.rs, filters()).
function filters() {
  const source = read('crates/core/src/wallpapers/workshop.rs');
  const texts = (part) => [...part.matchAll(/"([^"]*)"/g)].map(([, text]) => text);
  const list = (name) => texts(source.match(new RegExp(`const ${name}: \\[&str; \\d+\\] = \\[([^\\]]*)\\]`))[1]);
  const resolutions = [...source.matchAll(/name: "([^"]*)",\s*begins: "([^"]*)",\s*tags: &\[([^\]]*)\]/g)]
    .map(([, name, begins, tags]) => ({ name, tags: texts(tags).map((tag) => ({ tag, label: tag.slice(begins.length) })) }));
  return { only: list('ONLY'), types: list('TYPES'), categories: list('CATEGORIES'), ratings: list('RATINGS'), resolutions, genres: list('GENRES') };
}

const WORKSHOP = 'D:\\Steam\\steamapps\\workshop\\content\\431960\\';
const about = { tags: [], rating: null, customizable: false, added: null, updated: null, size: null, needs: null };
// An item of the Steam Workshop. Its folder's name is its Workshop id.
const workshop = (id, title, kind, more = {}) => (
  { path: WORKSHOP + id, title, kind, preview: WORKSHOP + id + '\\preview.jpg', workshop: true, finished: true, trouble: null, ...about, ...more });
const ownFile = (path, title, kind, more = {}) => ({ path, title, kind, preview: null, workshop: false, finished: false, trouble: null, ...about, ...more });
const monitor = (n, name, primary = false) => ({ id: `\\\\?\\DISPLAY#DEL40F${n}#5&1&0&UID25${n}#{e6f07b5f}`, name, primary });

function wallpapers() {
  const own = 'C:\\Videos\\Holiday & sea.mp4';
  return {
    age: 0, // seconds since the items were looked for
    engine: true, engineRunning: false, installed: true,
    // In the order the app has them: by title.
    items: [
      workshop('1004', 'Chess Game', 'application', { trouble: "This one is a program. RGB Studio doesn't run those." }),
      workshop('1001', 'Forest Rain', 'scene'),
      ownFile(own, 'Holiday & sea', 'video'),
      workshop('1005', 'Lost Harbor', 'scene', { finished: false, trouble: 'A part of this one is missing. Steam may still be downloading it.' }),
      workshop('1002', 'Neon Street', 'video'),
      workshop('1003', 'Star Clock', 'web', { preview: null }),
    ],
    monitors: [monitor(1, 'DELL U2720Q', true)],
    choice: { own: [own], monitors: {}, fps: 30, volume: 50, muted: true, pause: true, freeMemory: false, atStartup: true },
    status: { monitors: {} },
    filters: filters(),
    unreadable: null, // why the items can't be read
    found: null,  // the items the next scan finds, if they are others
    chosen: [],   // the files picked in the next dialog
    blank: ownFile('', '', 'video'), // what a new item is made of
    // The settings that the makers gave them, by path, and what was changed. `when`
    // names the switch that it needs.
    made: {
      [WORKSHOP + '1001']: { files: 0, own: [
        { key: 'schemecolor', label: 'Scheme color', kind: 'color', default: '#336699' },
        { key: 'rain', label: 'Rain', kind: 'switch', default: true },
        { key: 'amount', label: 'Amount', kind: 'slider', default: 0.5, min: 0, max: 2, step: 0.01, when: 'rain' },
      ] },
      [WORKSHOP + '1003']: { files: 2, own: [
        { key: 'looks', label: 'Looks', kind: 'heading' },
        { key: 'style', label: 'Style', kind: 'list', default: '1', options: [{ label: 'Round', value: '1' }, { label: 'Digital', value: '2' }] },
        { key: 'city', label: 'City', kind: 'text', default: '' },
      ] },
    },
    looks: {},
  };
}

// An item in Steam's own list, as the app hands it on. Only Steam sees its `tags`.
const TAGS = ['Everyone', 'Wallpaper', '1920 x 1080'];
const found = (id, title, kind, more = {}) => (
  { id, title, kind, picture: `https://images.steamusercontent.com/ugc/${id}/`, subscribers: 12345, size: 36 * 1048576, tags: TAGS, ...more });
const manyFound = (n) => Array.from({ length: n }, (_, i) => found(String(5001 + i), 'Item ' + (1001 + i), ['scene', 'video', 'web'][i % 3]));

function steam() {
  const items = manyFound(75);
  items[1] = found('1001', 'Forest Rain', 'scene'); // subscribed to
  items[2] = found('1005', 'Lost Harbor', 'scene'); // still on its way
  return {
    items,
    aPage: 30,
    sends: {},      // how many items a page really has, where it is fewer: { page: n }
    next: [],       // the next answers, if they are others: { ok: false, error, unreadable }
    noSteam: null,  // why Steam doesn't open
    going: {},      // what is being subscribed to or not any more: { id: { id, wish, state, done, of, why } }
  };
}

// Everything new for each page. `change` alters it before the page sees it.
function appData(change = () => {}) {
  const devices = [
    device(0, 'Aurora Z9 Motherboard', 0, [zone(0, 'Board Logo', 8), header(1, 'ARGB Header 1', 60), header(2, 'ARGB Header 2', 39, { fmt: { format: 'rgbw', physical: 29 } })]),
    device(1, 'Nimbus Memory', 1, [zone(0, 'Stick', 10)]),
    device(2, 'Comet 90 Graphics', 2, [zone(0, 'Backplate', 22)]),
    device(3, 'Zephyr Fan Hub', 3, [header(0, 'Channel 1', 0), header(1, 'Channel 2', 0)]),
    device(4, 'Glow Desk Strip', 4, [zone(0, 'Strip', 40)]),
    { id: 'kraken-ring', name: 'Kraken Elite \u2014 Pump Ring + Fans', type: 'AIO', location: 'kraken-usb-ring', serial: 'kraken-usb-ring', ledCount: 48, zones: [], kraken: true },
    { id: 'monsgeek-he', name: 'Demo Board HE', type: 'Keyboard', location: 'monsgeek-usb', serial: 'monsgeek-usb', ledCount: 0, zones: [], monsgeek: true },
  ];
  const look = (effectId, colors, more) => ({ enabled: true, effectId, params: { speed: 40, brightness: 90, scale: 30, colors }, ...more });
  const data = {
    version: '1.2.0', run: 'run 1', connected: true, error: null, devices,
    state: { 0: look('rainbowWave', ['#ff7ac8', '#7fd6ff']), 1: look('rainbowWave', ['#ff7ac8', '#7fd6ff']), 2: look('static', ['#3d7bff']), 3: look('rainbowWave', ['#ff7ac8']),
      4: look('rainbowWave', ['#ff7ac8', '#7fd6ff'], { enabled: false }), 'kraken-ring': look('rainbowWave', ['#ff7ac8', '#7fd6ff']), 'monsgeek-he': look('colorCycle', ['#ff7ac8', '#7fd6ff']) },
    settings: { theme: 'kara', autoStart: false, dramGapMs: 66, krakenRingMode: 'live', giphyKey: 'demo-key', autoUpdateCheck: true,
      recentGifs: [{ id: 'r1', title: 'Recent one', url: 'https://media.giphy.com/r1.gif', thumb: 'https://media.giphy.com/r1s.gif' }],
      periphMacros: [{ id: 'm1', name: 'Quick build', steps: [{ t: 'key', code: 4, down: true }, { t: 'delay', ms: 20 }, { t: 'key', code: 4, down: false }] }],
      periphActions: [{ id: 'a1', name: 'Demo Site', target: 'https://example.com', type: 'url', hotkey: { mod: 5, key: 0x68 } }] },
    hw: { kraken: true, krakenBootloader: false, monsgeek: true, pawnio: true },
    update: { state: 'none', current: '1.2.0' },
    kraken: { ring: 24, fans: 24 },
    lcd: { on: false, media: { type: 'gif', path: GIF }, showMedia: true, intervalMs: 3000 },
    layout: structuredClone(LAYOUT), brightness: 65, orientation: 90,
    profiles: { Night: {}, Gaming: {} },
    mice: [mouse()], keyboard: keyboard(), picks: PICTURE, wallpapers: wallpapers(), steam: steam(),
  };
  change(data);
  return { ...data, effects: effects.listEffects(), commands: commands(), permissions: PERMISSIONS };
}

// ---- The app itself. Runs in the page, before its own scripts. ----
function fakeTauri(d) {
  const app = window.app = { calls: [], wrong: [], rejects: {}, held: {}, late: {}, data: d };
  const copy = (v) => (v === undefined ? null : JSON.parse(JSON.stringify(v)));
  const listeners = {};
  app.emit = (event, payload) => (listeners[event] || []).forEach((cb) => cb({ event, id: 1, payload: copy(payload) }));
  app.count = (cmd) => app.calls.filter((c) => c.cmd === cmd).length;
  app.sent = (cmd) => app.calls.filter((c) => c.cmd === cmd).map((c) => c.args);
  // Lets a command wait for its answer until release().
  app.hold = (cmd) => { app.held[cmd] = app.held[cmd] || []; };
  app.release = (cmd) => { const waiting = app.held[cmd]; delete app.held[cmd]; (waiting || []).forEach((go) => go()); };

  // Carries a command out at once, but keeps its answer back until arrive().
  app.delay = (cmd) => { app.late[cmd] = app.late[cmd] || []; };
  app.arrive = (cmd) => { const waiting = app.late[cmd]; delete app.late[cmd]; (waiting || []).forEach((go) => go()); };

  const ok = (result) => ({ ok: true, result });
  const engine = () => ({ devices: d.devices, state: d.state });
  const changed = () => (d.connected ? { ok: true, ...engine() } : { ok: false, error: d.error || 'Not connected' });
  const info = () => ({ giphyKey: d.settings.giphyKey, version: d.version, logs: 'C:\\logs', kraken: d.kraken });
  const lcdStatus = () => d.lcd;
  const overlay = (on, error) => {
    d.lcd.on = on;
    if (error) d.lcd.error = error; else delete d.lcd.error;
    app.emit('lcd-overlay', error ? { on, error } : { on });
  };
  app.overlay = overlay;
  const send = (type, file) => {
    if (d.lcd.on) overlay(false);
    if (d.lcdError) return { ok: false, error: d.lcdError };
    d.lcd.media = { type, path: file };
    return ok(type === 'gif' ? 'GIF sent.' : 'Image sent.');
  };
  const zoneOf = (a) => d.devices.find((x) => x.id === a.deviceId).zones.find((z) => z.id === a.zoneId);

  const answers = {
    app_attach: () => ({ version: d.version, run: d.run, engine: { ...engine(), ok: d.connected, connected: d.connected, ...(d.error ? { error: d.error } : {}) },
      settings: d.settings, hw: d.hw, update: d.update, lcd: lcdStatus(), info: info() }),
    app_info: info, app_open_logs: () => null, app_open_pawnio: () => null, app_titlebar: () => null,
    window_minimize: () => null, window_hide: () => null, window_toggle_maximize: () => null,
    window_keep_page: (a) => { app.kept = a.keep; return null; },
    openrgb_connect: () => { if (d.reachable) { d.connected = true; d.error = null; } return changed(); },
    openrgb_refresh: changed,
    effects_list: () => d.effects,
    device_set_state: (a) => {
      if (!d.state[a.deviceId]) return { ok: false, error: 'Unknown device' };
      Object.assign(d.state[a.deviceId], a.partial);
      return { ok: true };
    },
    device_apply_all: (a) => {
      for (const st of Object.values(d.state)) {
        if (a.partial.effectId != null) st.effectId = a.partial.effectId;
        Object.assign(st.params, a.partial.params);
      }
      return { ok: true };
    },
    device_resize_zone: (a) => { zoneOf(a).ledsCount = a.size; return changed(); },
    zone_set_format: (a) => { zoneOf(a).fmt = a.format === 'rgb' ? null : { format: a.format, physical: a.physical }; return changed(); },
    zones_auto_set: changed,
    sensors_get: () => ({ cpu: 51, gpu: 44 }),
    hw_get: () => d.hw,
    periph_scan: () => ({ ok: true, mice: d.mice }),
    periph_save_mouse: () => ({ ok: true, mouse: d.savedMouse }), periph_restore_mouse: () => ({ ok: true }),
    periph_mouse_battery: () => ({ ok: true, battery: d.mice[0].battery }),
    periph_live_dpi: (a) => ({ ok: true, dpi: a.dpi }),
    periph_kb_scan: () => ({ ok: true, keyboard: d.keyboard }),
    periph_kb_save: () => ({ ok: true, keyboard: d.keyboard }), periph_kb_restore: () => ({ ok: true, keyboard: d.keyboard }),
    periph_integrations: () => ({}), periph_pick_app: () => ({ ok: false }), periph_run_action: () => ({ ok: true }),
    update_status: () => d.update, update_check: () => d.update, update_install: () => d.update,
    settings_get: () => d.settings,
    settings_set: (a) => { Object.assign(d.settings, a.partial); return { ok: true, settings: d.settings }; },
    giphy_download: (a) => ({ ok: true, path: 'C:\\giphy\\' + a.id + '.gif' }),
    profiles_load: () => d.profiles,
    profiles_save: (a) => { d.profiles[a.name] = copy(d.state); return { ok: true, profiles: Object.keys(d.profiles) }; },
    profiles_apply: () => ({ ok: true, state: d.state }),
    lcd_init: () => ok('Kraken driver connected.'), lcd_liquid: () => ok('no'), lcd_push_frame: () => ok('ok'), lcd_ring: () => ok('ok'),
    lcd_status: () => ok({ raw: 'Liquid 31.4 C, pump 2100 rpm', 'Liquid temperature': { value: 31.4, unit: 'C' }, 'Pump speed': { value: 2100, unit: 'rpm' } }),
    lcd_info: () => ok({ brightness: d.brightness, orientation: d.orientation }),
    lcd_brightness: () => ok('ok'), lcd_orientation: () => ok('ok'),
    lcd_gif: (a) => send('gif', a.path), lcd_image: (a) => send('image', a.path),
    lcd_pick_image: () => {
      if (!d.picks) return { ok: false, error: 'canceled' };
      const r = send(/\.gif$/i.test(d.picks) ? 'gif' : 'image', d.picks);
      return r.ok ? { ...r, path: d.picks } : r;
    },
    lcd_overlay_get: () => ok({ layout: d.layout, showMedia: d.lcd.showMedia, intervalMs: d.lcd.intervalMs }),
    lcd_overlay_set: (a) => {
      if (a.layout) d.layout = a.layout;
      if (a.showMedia != null) d.lcd.showMedia = a.showMedia;
      if (a.intervalMs != null) d.lcd.intervalMs = a.intervalMs;
      return answers.lcd_overlay_get();
    },
    lcd_overlay_run: (a) => {
      if (a.on === d.lcd.on) return ok(lcdStatus());
      overlay(a.on, a.on ? undefined : d.restoreError);
      return !a.on && d.restoreError ? { ok: false, error: d.restoreError } : ok(lcdStatus());
    },
  };

  // ---- Wallpapers, as app/src/wallpapers.rs does it ----
  const w = d.wallpapers;
  const no = (error) => ({ ok: false, error });
  const fine = { ok: true };
  const idOf = (path) => (path.match(/\\431960\\([^\\]+)$/) || [])[1];
  const same = (a, b) => a === b || (!!idOf(a) && idOf(a) === idOf(b));
  const there = (id) => w.monitors.some((m) => m.id === id);
  const told = () => app.emit('wallpapers-status', w.status);
  // The players follow after the answer. With app.slow, not before app.follow().
  let behind = null;
  const anew = new Set(); // monitors whose player starts again, as the look has changed
  const began = {};       // the look that each path was last started with, if that isn't the first one
  const applied = (again = []) => {
    behind = [...(behind || []), ...again];
    if (!app.slow) setTimeout(app.follow);
  };
  app.follow = () => {
    if (!behind) return;
    const again = behind; // a failed one is only tried again when it was picked again
    behind = null;
    const now = {};
    for (const [id, path] of Object.entries(w.choice.monitors)) {
      const was = w.status.monitors[id];
      const stays = there(id) && was && was.path === path && !anew.has(id) && !(was.state === 'failed' && again.includes(id));
      now[id] = stays ? was : { path, state: 'waiting', error: null }; // also without its monitor
    }
    for (const id of anew) if (now[id]) began[now[id].path] = JSON.stringify(w.looks[now[id].path]);
    anew.clear();
    if (JSON.stringify(now) === JSON.stringify(w.status.monitors)) return;
    w.status.monitors = now;
    told();
  };
  // What becomes of the players: each stays "waiting" until this.
  app.players = (state, error = null, id = null) => {
    app.follow();
    for (const [monitor, one] of Object.entries(w.status.monitors)) if (id ? id === monitor : there(monitor)) Object.assign(one, { state, error });
    told();
  };
  app.plug = (monitors) => { w.monitors = monitors; app.emit('wallpapers-monitors', monitors); applied(); };
  const overview = () => {
    const { found, chosen, blank, made, looks, unreadable, ...all } = w;
    return unreadable ? { ...no(unreadable), filters: w.filters } : { ok: true, ...all };
  };
  const SETTINGS = { fps: (v) => [15, 30, 60].includes(v), volume: (v) => Number.isInteger(v) && v >= 0 && v <= 100,
    muted: (v) => typeof v === 'boolean', pause: (v) => typeof v === 'boolean', freeMemory: (v) => typeof v === 'boolean', atStartup: (v) => typeof v === 'boolean' };
  // What of the picture each kind can do, at first and at most.
  const PICTURE = { brightness: [1, 0, 2], contrast: [1, 0, 2], saturation: [1, 0, 2], hue: [0, -180, 180], gamma: [1, 0.25, 2.5],
    fit: ['fill', 'fit', 'stretch', 'center'], flipX: [false, true], flipY: [false, true], speed: [1, 0.25, 2] };
  const can = ({ kind, path }) => Object.keys(PICTURE).filter((name) => (kind === 'live2d' ? name === 'fit'
    : name === 'speed' ? kind === 'video' && !/\.gif$/i.test(path) : name !== 'fit' || kind !== 'web'));
  const first = ({ kind }, name) => (kind === 'live2d' && name === 'fit' ? 'fit' : PICTURE[name][0]);
  const possible = {
    switch: (s, v) => typeof v === 'boolean', slider: (s, v) => typeof v === 'number' && v >= s.min && v <= s.max,
    color: (s, v) => /^#[0-9a-f]{6}$/i.test(v), list: (s, v) => s.options.some((o) => o.value === v),
    text: (s, v) => typeof v === 'string' && v.length <= 1000, heading: () => false,
    picture: (name, v) => { const [a, min, max] = PICTURE[name]; return typeof a === 'number' ? typeof v === 'number' && v >= min && v <= max : PICTURE[name].includes(v); },
  };
  // Changes the look of a wallpaper, if there is a `change`, and tells all of it.
  const lookOf = (path, change = () => {}) => {
    const item = w.items.find((x) => same(x.path, path));
    if (!item) return no("This wallpaper isn't in the list any more. Try Rescan.");
    if (item.trouble) return no(item.trouble);
    const { own, files } = w.made[item.path] || { own: [], files: 0 };
    const was = w.looks[item.path] || { own: {}, picture: {} }, look = structuredClone(was);
    const bad = change(look, item, own);
    if (bad) return no(bad);
    // Only what isn't as at first is kept.
    for (const s of own) if (look.own[s.key] === s.default) delete look.own[s.key];
    for (const name of can(item)) if (look.picture[name] === first(item, name)) delete look.picture[name];
    w.looks[item.path] = look;
    if (JSON.stringify(look) !== JSON.stringify(was)) {
      const first = began[item.path] = began[item.path] || JSON.stringify(was), back = JSON.stringify(look) === first;
      // What is taken back before anything was started starts nothing.
      for (const [id, picked] of Object.entries(w.choice.monitors)) if (same(picked, item.path)) { if (back) anew.delete(id); else anew.add(id); }
      applied();
    }
    const now = Object.fromEntries(own.map((s) => [s.key, Object.hasOwn(look.own, s.key) ? look.own[s.key] : s.default]));
    return { ok: true, fileSettings: files, can: can(item),
      own: own.map(({ when, ...s }) => ({ ...s, ...(s.kind === 'heading' ? {} : { value: now[s.key] }), shown: !when || !!now[when] })),
      picture: Object.fromEntries(can(item).map((name) => [name, name in look.picture ? look.picture[name] : first(item, name)])) };
  };
  Object.assign(answers, {
    wallpapers_look: ({ path }) => lookOf(path),
    wallpapers_set_look: ({ path, change }) => lookOf(path, (look, item, own) => {
      for (const [key, v] of Object.entries(change.own || {})) {
        const setting = own.find((s) => s.key === key);
        if (!setting || !possible[setting.kind](setting, v)) return `${key} can't be ${JSON.stringify(v)}.`;
        look.own[key] = v;
      }
      for (const [name, v] of Object.entries(change.picture || {})) {
        if (!can(item).includes(name) || !possible.picture(name, v)) return `${name} can't be ${JSON.stringify(v)}.`;
        look.picture[name] = v;
      }
      return null;
    }),
    wallpapers_reset_look: ({ path, what }) => lookOf(path, (look) => { if (!look[what]) return `${what} can't be reset.`; look[what] = {}; return null; }),
    wallpapers_get: overview,
    wallpapers_scan: () => { w.age = 0; if (w.found) { w.items = w.found; w.found = null; } return overview(); },
    wallpapers_set: ({ partial }) => {
      const bad = Object.entries(partial).find(([key, v]) => !SETTINGS[key] || !SETTINGS[key](v));
      if (bad) return no(`${bad[0]} can't be ${JSON.stringify(bad[1])}.`);
      Object.assign(w.choice, partial);
      return fine;
    },
    wallpapers_pick: ({ monitorId, path }) => {
      if (monitorId != null && !there(monitorId)) return no("This monitor isn't connected any more.");
      const meant = monitorId != null ? [monitorId] : w.monitors.map((m) => m.id);
      if (path == null) {
        if (monitorId == null) w.choice.monitors = {}; else delete w.choice.monitors[monitorId];
      } else {
        if (!meant.length) return no('No monitor is connected.');
        const item = w.items.find((x) => same(x.path, path));
        if (!item) return no("This wallpaper isn't in the list any more. Try Rescan.");
        if (item.trouble) return no(item.trouble);
        for (const id of meant) w.choice.monitors[id] = item.path;
      }
      applied(path == null ? [] : meant);
      return fine;
    },
    wallpapers_add: () => {
      for (const path of w.chosen) {
        w.items.push({ ...w.blank, path, title: path.replace(/^.*\\|\.\w+$/g, '') });
        w.choice.own.push(path);
      }
      w.chosen = [];
      return fine;
    },
    wallpapers_remove: ({ path }) => {
      if (!w.choice.own.includes(path)) return no("This one isn't among the files you added.");
      w.choice.own = w.choice.own.filter((own) => own !== path);
      w.items = w.items.filter((x) => x.path !== path);
      for (const [id, picked] of Object.entries(w.choice.monitors)) if (picked === path) delete w.choice.monitors[id];
      applied();
      return fine;
    },
  });

  // ---- Steam's Workshop, as app/src/workshop.rs does it ----
  const { steam } = d;
  const finished = (id) => {
    const item = w.items.find((x) => idOf(x.path) === id && x.finished);
    return { path: item && !item.trouble ? item.path : null, trouble: item ? item.trouble : null, needs: item ? item.needs : null, progress: steam.going[id] || null };
  };
  Object.assign(answers, {
    workshop_browse: ({ query: q }) => {
      if (steam.next.length) return steam.next.shift();
      const lists = w.filters, words = q.search.toLowerCase();
      // The number of an item, or a link to it: that one, whatever is chosen but its rating.
      const [meant] = /^\d{6,20}$/.exec(q.search) || (/steamcommunity\.com\/sharedfiles/.test(q.search) && /\d{6,20}/.exec(q.search)) || [];
      if (meant) {
        const items = steam.items.filter((x) => x.id === meant), rating = items.length && lists.ratings.find((tag) => items[0].tags.includes(tag));
        if (rating && !(q.ratings || ['Everyone']).includes(rating)) return { ...no(`This one is rated ${rating}. Choose that under "Age rating" to see it.`), unreadable: false };
        return { ok: true, page: q.page, pages: 1, count: items.length, items: items.map(({ tags, ...x }) => ({ ...x, ...finished(x.id) })) };
      }
      // What is left out is as at first. Of these four an item has one of each.
      const groups = [[lists.types, q.types], [lists.categories, q.categories], [lists.resolutions.flatMap((r) => r.tags.map((t) => t.tag)), q.resolutions],
        [lists.ratings, q.ratings || ['Everyone']]].map(([all, on]) => [all, all.filter((tag) => !on || on.includes(tag))]);
      if (groups.some(([, on]) => !on.length)) return { ok: true, page: q.page, pages: 0, count: 0, items: [] };
      const { wanted = [], hidden = [] } = q.genres || {}, several = wanted.length > 1;
      const fits = (x) => {
        const tags = [...x.tags, ...lists.types.filter((type) => type.toLowerCase() === x.kind)], has = (tag) => tags.includes(tag);
        return x.title.toLowerCase().includes(words) && groups.every(([all, on]) => on.length === all.length || on.some(has)) && (q.only || []).every(has)
          && (!wanted.length || wanted.some(has)) && (several || !hidden.some(has));
      };
      const all = steam.items.filter(fits);
      if (q.sort === 'newest') all.reverse();
      const items = all.slice((q.page - 1) * steam.aPage, q.page * steam.aPage).slice(0, steam.sends[q.page]);
      return { ok: true, page: q.page, pages: Math.ceil(all.length / steam.aPage), count: all.length,
        items: items.map(({ tags, ...x }) => ({ ...x, ...finished(x.id) })) };
    },
    workshop_open: () => (steam.noSteam ? no(steam.noSteam) : fine),
    workshop_subscribe: ({ id }) => wished(id, 'subscribe'),
    workshop_unsubscribe: ({ id }) => wished(id, 'unsubscribe'),
  });
  // As app/src/steam.rs does it: each item once, until it is over. Only a download
  // can be given up.
  const wished = (id, wish) => {
    if (!/^\d{1,20}$/.test(id)) return no("This isn't the number of a Workshop item.");
    const now = steam.going[id];
    if (now && now.wish === wish) return fine;
    if (now && now.state !== 'downloading') return no('Steam is still busy with this one. Try again in a moment.');
    steam.going[id] = { id, wish, state: 'asking', done: 0, of: 0, why: null };
    app.emit('workshop-progress', steam.going[id]);
    return fine;
  };
  // How that goes on. What Steam unsubscribes from is off the monitors, and gone
  // from the disk, unless there is a `why`.
  app.goes = (id, state, { done = 0, of = 0, why = null } = {}) => {
    const was = steam.going[id], now = steam.going[id] = { ...was, state, done, of };
    if (state === 'downloading') return app.emit('workshop-progress', now);
    delete steam.going[id];
    if (state === 'failed' && was.state === 'downloading') why = "Steam has subscribed to it, but it isn't all here yet. " + why;
    if (state === 'gone') {
      app.stopShowing(id);
      w.items = why ? w.items.map((x) => (idOf(x.path) === id ? { ...x, finished: false } : x)) : w.items.filter((x) => idOf(x.path) !== id);
      w.age = 0;
    }
    app.emit('workshop-progress', { ...now, why });
  };
  // Also what is based on it, if the test says so.
  app.stopShowing = (id, ...based) => {
    for (const [monitor, path] of Object.entries(w.choice.monitors)) if ([id, ...based].includes(idOf(path))) delete w.choice.monitors[monitor];
    applied();
    app.follow();
  };
  // Steam has downloaded one, or the part of it that makes it look like all.
  app.download = (id, finished = true, trouble = null) => {
    const { title, kind } = steam.items.find((x) => x.id === id);
    const path = 'D:\\Steam\\steamapps\\workshop\\content\\431960\\' + id;
    const item = { ...w.blank, path, title, kind, workshop: true, finished, trouble };
    // What is based on it can be played now.
    w.items = [...w.items.filter((x) => x.path !== path).map((x) => (finished && x.needs === id ? { ...x, trouble: null, needs: null } : x)), item];
    return path;
  };
  // What was opened in Steam is there, but maybe it can't be played.
  app.arrived = (id, why = null) => {
    const path = app.download(id, true, why);
    app.emit('workshop-arrived', { id, path: why ? null : path, why, listed: true });
  };
  // It isn't waited for any more.
  app.gaveUp = (id, why = "Steam hasn't downloaded it so far. Click to try again.") => app.emit('workshop-arrived', { id, path: null, why, listed: false });

  // What Tauri itself refuses: unknown or forbidden commands, and arguments
  // that are missing or of the wrong type.
  const PLUGINS = { 'plugin:window|start_dragging': 'core:window:allow-start-dragging',
    'plugin:window|internal_toggle_maximize': 'core:window:allow-internal-toggle-maximize' };
  const fits = { String: (v) => typeof v === 'string', bool: (v) => typeof v === 'boolean', f64: (v) => typeof v === 'number',
    u32: (v) => Number.isInteger(v) && v >= 0, usize: (v) => Number.isInteger(v) && v >= 0, Value: () => true };
  function refuse(cmd, args) {
    if (PLUGINS[cmd]) return d.permissions.includes(PLUGINS[cmd]) ? null : cmd + ' not allowed';
    if (!d.commands[cmd]) return 'Command ' + cmd + ' not found';
    for (const [name, type] of Object.entries(d.commands[cmd])) {
      const inner = (type.match(/^Option<(.*)>$/) || [])[1];
      if (inner && args[name] == null) continue;
      if (!(name in args)) return `invalid args \`${name}\` for command \`${cmd}\`: command ${cmd} missing required key ${name}`;
      if (!fits[inner || type](args[name])) return `invalid args \`${name}\` for command \`${cmd}\`: invalid type`;
    }
    return null;
  }

  async function invoke(cmd, args = {}) {
    const sent = copy(args);
    app.calls.push({ cmd, args: sent });
    if (app.held[cmd]) await new Promise((go) => app.held[cmd].push(go));
    if (app.rejects[cmd]) throw app.rejects[cmd];
    const no = refuse(cmd, sent);
    if (no) { app.wrong.push(no); throw no; }
    if (PLUGINS[cmd]) return null;
    const answer = copy(answers[cmd](sent));
    if (app.late[cmd]) await new Promise((go) => app.late[cmd].push(go));
    return answer;
  }
  window.__TAURI_INTERNALS__ = { invoke };
  window.__TAURI__ = {
    core: { invoke, convertFileSrc: (file) => 'http://asset.localhost/' + encodeURIComponent(file) },
    event: { listen: async (event, cb) => { (listeners[event] = listeners[event] || []).push(cb); return () => {}; } },
  };
  document.addEventListener('securitypolicyviolation', (e) => app.wrong.push(`CSP: ${e.violatedDirective} ${e.blockedURI}`));
  window.addEventListener('unhandledrejection', (e) => app.wrong.push('unhandled: ' + ((e.reason && e.reason.stack) || e.reason)));
}

// A colorful square, for every picture the page asks for.
const SQUARE = Buffer.from(
  '<svg xmlns="http://www.w3.org/2000/svg" width="640" height="640"><defs><linearGradient id="g" x2="1" y2="1"><stop stop-color="#13315c"/>'
  + '<stop offset="1" stop-color="#e2557f"/></linearGradient></defs><rect width="640" height="640" fill="url(#g)"/><circle cx="450" cy="190" r="80" fill="#ffd27a"/></svg>');

// Pictures and the GIF search, for a page or a whole browser context.
async function outside(target) {
  await target.route('http://asset.localhost/**', (r) => r.fulfill({ body: SQUARE, contentType: 'image/svg+xml' }));
  await target.route(/^https:\/\/(images\.steamusercontent\.com|steamuserimages-a\.akamaihd\.net)\//, (r) => r.fulfill({ body: SQUARE, contentType: 'image/svg+xml' }));
  await target.route('https://media.giphy.com/**', (r) => r.fulfill({ body: SQUARE, contentType: 'image/svg+xml' }));
  await target.route('https://api.giphy.com/**', (r) => {
    const one = (id) => ({ id, title: 'GIF ' + id, images: Object.fromEntries(['original', 'fixed_width_small', 'fixed_width_downsampled']
      .map((size) => [size, { url: `https://media.giphy.com/${id}-${size}.gif` }])) });
    const many = +new URL(r.request().url()).searchParams.get('limit');
    return r.fulfill({ json: { data: Array.from({ length: Math.min(many, 12) }, (_, i) => one('g' + i)) }, headers: { 'Access-Control-Allow-Origin': '*' } });
  });
}

module.exports = { newMouse, filters, serve, appData, fakeTauri, outside, workshop, manyFound, ownFile, monitor, GIF, PICTURE, LAYOUT, SQUARE };
