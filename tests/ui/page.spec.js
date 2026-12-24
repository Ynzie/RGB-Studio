// The page in a real browser, with a stand-in for the app (fake-app.js).
//   NODE_PATH=$(npm root -g) node --test tests/ui/page.spec.js
const { test, describe, before, after } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { chromium } = require('playwright');
const { newMouse, filters, serve, appData, fakeTauri, outside, workshop, manyFound, ownFile, monitor, GIF, PICTURE, LAYOUT } = require('./fake-app.js');

const UI = path.join(__dirname, '../../ui');
let server, browser;
before(async () => { server = await serve(); browser = await chromium.launch(); });
after(async () => { await browser.close(); server.close(); });

// Opens the page. `change` alters what the app knows, `early` runs in the page
// before its own scripts.
async function open(t, { change, early, viewport = { width: 1280, height: 820 }, expected = [] } = {}) {
  const context = await browser.newContext({ viewport, screen: { width: 1920, height: 1080 } });
  await outside(context);
  const page = await context.newPage();
  const problems = [];
  page.on('pageerror', (e) => problems.push(String(e.stack || e)));
  page.on('console', (m) => { if (['error', 'warning'].includes(m.type())) problems.push(m.text()); });
  page.on('requestfailed', (r) => problems.push('failed: ' + r.url()));
  await page.addInitScript(fakeTauri, appData(change));
  if (early) await page.addInitScript(early);
  await page.goto(server.url);
  t.after(async () => {
    // Whatever a test is about: nothing forbidden, blocked or left unhandled.
    const wrong = await page.evaluate(() => app.wrong);
    await context.close();
    const unexpected = [...problems, ...wrong].filter((p) => !expected.some((e) => p.includes(e)));
    assert.deepEqual(unexpected, []);
  });
  return page;
}

const go = (page, name) => page.click(`nav button[data-page="${name}"]`);
const text = (page, selector) => page.textContent(selector);
const calls = (page, cmd) => page.evaluate((c) => app.sent(c), cmd);
const count = (page, cmd) => page.evaluate((c) => app.count(c), cmd);
const emit = (page, event, payload) => page.evaluate(([e, p]) => app.emit(e, p), [event, payload]);
const until = (page, fn, arg) => page.waitForFunction(fn, arg, { timeout: 5000 });
const label = (page, wanted) => until(page, (w) => document.querySelector('#connLabel').textContent === w, wanted);
const lit = (page) => page.evaluate(() => document.querySelector('#connDot').classList.contains('on'));
const checked = (page, selector) => page.evaluate((s) => document.querySelector(s).checked, selector);
const CONNECTED = 'Connected \u00b7 7 devices';

// Opens the overlay's settings on the LCD page.
async function overlayEditor(page) {
  await label(page, CONNECTED);
  await go(page, 'lcd');
  await page.click('.lcd-main details summary');
  await until(page, () => app.count('lcd_info') === 1);
}
// Clicks a switch: its input is hidden, the drawing beside it isn't.
const flip = (page, selector) => page.click(selector + ' + span');
// Moves a slider the way dragging does: many "input"s, one "change".
const slide = (page, selector, values) => page.evaluate(([s, all]) => {
  const slider = document.querySelector(s);
  for (const v of all) { slider.value = v; slider.dispatchEvent(new Event('input', { bubbles: true })); }
  slider.dispatchEvent(new Event('change', { bubbles: true }));
}, [selector, values]);
const range = (n) => Array.from({ length: n }, (_, i) => i + 1);

test('only the page itself is in ui/, as all of it goes into the exe', () => {
  assert.deepEqual(fs.readdirSync(UI).sort(), ['bridge.js', 'effects.js', 'icon.png', 'index.html']);
});

test('the page brings no content policy and no inline handlers', () => {
  const html = fs.readFileSync(path.join(UI, 'index.html'), 'utf8');
  assert.doesNotMatch(html, /http-equiv/i);
  assert.doesNotMatch(html, /<[^>]*\son[a-z]+\s*=\s*["']/i);
});

test('everything the page uses of window.rgb exists', async (t) => {
  const page = await open(t);
  const html = fs.readFileSync(path.join(UI, 'index.html'), 'utf8');
  const used = [...new Set([...html.matchAll(/window\.rgb\.([\w.]+)\(/g)].map(([, name]) => name))];
  assert.ok(used.length > 30);
  const missing = await page.evaluate((names) => names.filter((n) => typeof n.split('.').reduce((o, k) => o && o[k], rgb) !== 'function'), used);
  assert.deepEqual(missing, []);
});

test('every page and every part of it opens without errors', async (t) => {
  const page = await open(t);
  await label(page, CONNECTED);
  for (const name of ['effects', 'profiles', 'periph', 'wallpapers', 'lcd', 'settings', 'devices']) {
    await go(page, name);
    assert.ok(await page.isVisible('#page-' + name));
    await page.waitForTimeout(100);
  }
  for (const details of await page.$$('#page-devices details.adv > summary')) await details.click();
  await go(page, 'periph');
  for (const tab of [0, 1]) {
    await page.locator('.pdev-tab').nth(tab).click();
    for (const view of [0, 1, 2]) {
      await page.locator('.psub-btn').nth(view).click();
      for (let c = 0; c < await page.locator('.bcat').count(); c++) await page.locator('.bcat').nth(c).click();
    }
  }
  await go(page, 'lcd');
  await page.fill('#giphyQ', 'space');
  await page.waitForSelector('#giphyGrid img');
});

test('a page made anew while connected shows everything, and does not connect', async (t) => {
  const page = await open(t);
  await label(page, CONNECTED);
  assert.ok(await lit(page));
  assert.equal(await text(page, '#devMsg'), '');
  assert.equal(await page.locator('.device').count(), 7);
  assert.equal(await page.inputValue('.device:nth-child(3) .fxSel'), 'static');
  // The effects page starts at the look most devices have.
  assert.deepEqual(await page.evaluate(() => [document.querySelector('.effect-tile.selected').dataset.id, pSpeed.value, pScale.value]), ['rainbowWave', '40', '30']);
  // Settings
  assert.deepEqual(await page.evaluate(() => [setAutoStart.checked, setDramFps.value, setAutoUpd.checked, setGiphyKey.value, appVersion.textContent,
    aboutKraken.textContent, document.querySelector('.theme-card.on').dataset.v]),
  [false, '66', true, 'demo-key', 'v1.2.0', 'Kraken: pump ring 24 LEDs, fan port 24 LEDs', 'kara']);
  assert.equal(await text(page, '#updStatus'), "You're up to date (v1.2.0).");
  assert.deepEqual(await page.locator('#profileList button').allTextContents(), ['Night', 'Gaming']);
  // LCD
  await until(page, () => app.count('lcd_info') === 1);
  assert.deepEqual(await page.evaluate(() => [sensorToggle.checked, ovInterval.value, sensorBg.checked, lcdBrightness.value, lcdOrientation.value]), [false, '3000', true, '65', '90']);
  assert.equal(await page.evaluate(() => lcdPreviewGif.src), 'http://asset.localhost/' + encodeURIComponent(GIF));
  assert.equal(await page.evaluate(() => lcdPreviewGif.style.display), 'block');

  const made = await page.evaluate(() => app.calls.map((c) => c.cmd));
  assert.equal(made.filter((c) => c === 'app_attach').length, 1);
  for (const never of ['openrgb_connect', 'settings_set', 'lcd_gif', 'lcd_image', 'lcd_push_frame', 'lcd_overlay_run', 'lcd_overlay_set']) {
    assert.ok(!made.includes(never), never);
  }
});

test('without OpenRGB it says so, whichever way it finds out', async (t) => {
  const error = 'OpenRGB backend not found.';
  const nothing = (d) => { d.connected = false; d.devices = []; d.state = {}; };
  const notFound = async (page) => {
    await label(page, 'Failed');
    assert.equal(await text(page, '#devMsg'), 'Could not connect: ' + error);
    assert.ok(!await lit(page));
  };
  // Known when the page opens.
  const known = await open(t, { change: (d) => { nothing(d); d.error = 'OpenRGB backend not found.'; } });
  await notFound(known);
  assert.equal(await count(known, 'openrgb_connect'), 0);

  // The first attempt still runs, and fails later.
  const later = await open(t, { change: nothing });
  await until(later, () => document.querySelectorAll('#profileList button').length);
  await later.waitForTimeout(50);
  assert.equal(await text(later, '#connLabel'), 'Connecting\u2026');
  assert.equal(await text(later, '#devMsg'), 'Connecting to devices\u2026');
  await emit(later, 'conn-lost', error);
  await notFound(later);

  // The app keeps trying, and gets there.
  await later.evaluate((fresh) => { Object.assign(app.data, { connected: true, devices: fresh.devices, state: fresh.state }); }, appData());
  await later.evaluate(() => app.emit('conn-restored', { devices: app.data.devices, state: app.data.state }));
  await label(later, CONNECTED);
  assert.ok(await lit(later));
  assert.equal(await text(later, '#devMsg'), '');
  assert.equal(await later.locator('.device').count(), 7);
  assert.equal(await later.evaluate(() => pSpeed.value), '40');

  // From now on it can be lost.
  await emit(later, 'conn-lost', 'reset');
  await label(later, 'Reconnecting\u2026');
  assert.ok(!await lit(later));
  assert.equal(await text(later, '#devMsg'), '');
});

test('the button connects', async (t) => {
  const page = await open(t, { change: (d) => { d.connected = false; d.error = 'refused'; } });
  await page.evaluate(() => { app.hold('openrgb_connect'); });
  await page.waitForSelector('.device');
  await page.click('#btnConnect');
  await label(page, 'Connecting\u2026');
  await page.evaluate(() => { app.release('openrgb_connect'); });
  await label(page, 'Failed');
  assert.equal(await text(page, '#devMsg'), 'Could not connect: refused');
  await page.evaluate(() => { app.data.reachable = true; });
  await page.click('#btnConnect');
  await label(page, CONNECTED);
  assert.ok(await lit(page));
});

test('a page made anew while the connection is away says it is coming back', async (t) => {
  const page = await open(t, { change: (d) => { d.connected = false; d.error = 'reset'; } });
  await label(page, 'Reconnecting\u2026');
  assert.equal(await text(page, '#devMsg'), '');
  assert.equal(await page.locator('.device').count(), 7);
});

test("events that are faster than attach()'s answer are newer", async (t) => {
  const page = await open(t, { early: () => app.hold('app_attach'), change: (d) => { d.lcd.media = null; } });
  await until(page, () => app.count('app_attach') === 1);
  await page.evaluate(() => {
    const old = JSON.parse(JSON.stringify(app.data));
    const newer = JSON.parse(JSON.stringify(app.data));
    newer.devices = newer.devices.slice(0, 2);
    newer.state[0].effectId = 'fire';
    app.emit('devices-updated', { devices: newer.devices, state: newer.state });
    app.emit('conn-lost', 'reset');
    app.emit('hw-changed', { ...old.hw, kraken: false });
    app.emit('update-status', { state: 'available', version: '1.3.0', current: '1.2.0', notes: 'New things' });
    app.release('app_attach');
  });
  await until(page, () => document.querySelector('#appVersion').textContent);
  await label(page, 'Reconnecting\u2026');
  assert.equal(await page.locator('.device').count(), 2);
  assert.equal(await page.inputValue('.device:first-child .fxSel'), 'fire');
  assert.ok(!await page.isVisible('nav button[data-page="lcd"]'));
  assert.equal(await text(page, '#updTitle'), 'RGB Studio v1.3.0 is available (you have v1.2.0)');
});

test('the same for the overlay and the restored picture', async (t) => {
  const page = await open(t, { early: () => app.hold('app_attach'), change: (d) => { d.lcd.restore = { message: 'old', error: false }; } });
  await until(page, () => app.count('app_attach') === 1);
  await page.evaluate(() => {
    app.emit('lcd-restore', { message: 'Restored your gif on the LCD.', error: false });
    app.emit('lcd-overlay', { on: true });
    app.emit('lcd-overlay', { on: false });
    app.release('app_attach');
  });
  await until(page, () => app.count('lcd_info') === 1);
  assert.equal(await text(page, '#lcdMsg'), 'Restored your gif on the LCD.');
  assert.ok(!await checked(page, '#sensorToggle'));
});

test('a cooler that is found before attach() answers still gets its last picture shown', async (t) => {
  const page = await open(t, { early: () => app.hold('app_attach') });
  await until(page, () => app.count('app_attach') === 1);
  await page.evaluate(() => app.emit('hw-changed', app.data.hw));
  await page.waitForTimeout(50);
  await page.evaluate(() => app.release('app_attach'));
  await until(page, () => lcdPreviewGif.style.display === 'block');
});

test('a page made anew after the overlay failed says why it is off', async (t) => {
  const page = await open(t, { change: (d) => { d.lcd.error = 'the cooler did not answer'; } });
  await until(page, () => app.count('lcd_info') === 1);
  assert.equal(await text(page, '#lcdMsg'), 'Overlay off: the cooler did not answer');
  assert.ok(!await checked(page, '#sensorToggle'));
  assert.notEqual(await page.evaluate(() => lcdPreviewGif.style.display), 'block');
});

test('events that come before the effects are known still show each device its effect', async (t) => {
  const page = await open(t, { early: () => app.hold('effects_list') });
  await until(page, () => app.count('app_attach') === 1);
  await page.evaluate(() => {
    app.emit('conn-restored', { devices: app.data.devices, state: app.data.state });
    app.release('effects_list');
  });
  await until(page, () => document.querySelector('.device .fxSel').options.length > 5);
  assert.equal(await page.inputValue('.device:nth-child(3) .fxSel'), 'static');
});

test('no call is made with the saved lists before they are known', async (t) => {
  const page = await open(t, { early: () => app.hold('app_attach') });
  await go(page, 'periph');
  await page.waitForTimeout(100);
  assert.equal(await count(page, 'periph_scan'), 0);
  await go(page, 'lcd');
  await page.evaluate(() => app.release('app_attach'));
  await until(page, () => app.count('periph_scan') === 1);
  // The GIF categories got their pictures: the key was there.
  await until(page, () => [...document.querySelectorAll('.gif-cat')].filter((c) => c.style.backgroundImage).length === 16);
  assert.equal(await count(page, 'settings_set'), 0);
});

test('switching a device, applying an effect and saving a profile', async (t) => {
  const page = await open(t);
  await label(page, CONNECTED);
  await flip(page, '.device:nth-child(1) input[type=checkbox]');
  await page.selectOption('.device:nth-child(6) .fxSel', 'fire');
  assert.deepEqual(await calls(page, 'device_set_state'), [
    { deviceId: 0, partial: { enabled: false } }, { deviceId: 'kraken-ring', partial: { effectId: 'fire' } }]);
  await go(page, 'effects');
  await page.click('.effect-tile[data-id="wave"]');
  await page.click('#btnApplyAll');
  await until(page, () => document.querySelector('#fxMsg').textContent === 'Applied.');
  assert.deepEqual(await calls(page, 'device_apply_all'), [
    { partial: { effectId: 'wave', params: { speed: 40, brightness: 90, scale: 30, colors: ['#ff7ac8', '#7fd6ff'] } } }]);
  await go(page, 'profiles');
  await page.fill('#profileName', 'Evening');
  await page.click('#btnSaveProfile');
  await until(page, () => document.querySelector('#profMsg').textContent === 'Saved "Evening".');
  assert.deepEqual(await calls(page, 'profiles_save'), [{ name: 'Evening' }]);
  await page.click('#profileList button:has-text("Evening")');
  await until(page, () => app.count('profiles_apply') === 1);
});

test('LED counts and types', async (t) => {
  const page = await open(t);
  await label(page, CONNECTED);
  await page.click('.device:nth-child(4) summary');
  await page.fill('.device:nth-child(4) .zrow input', '24');
  await page.press('.device:nth-child(4) .zrow input', 'Enter');
  await until(page, () => app.count('device_resize_zone') === 1);
  await page.waitForSelector('.device:nth-child(4) details[open]');
  await page.locator('.device:nth-child(4) .fmtSel').first().selectOption('rgbw');
  await until(page, () => app.count('zone_set_format') === 1);
  assert.deepEqual(await calls(page, 'device_resize_zone'), [{ deviceId: 3, zoneId: 0, size: 24 }]);
  assert.deepEqual(await calls(page, 'zone_set_format'), [{ deviceId: 3, zoneId: 0, format: 'rgbw', physical: 24 }]);
});

test('a fast slider sends the first and the newest value', async (t) => {
  const page = await open(t);
  await label(page, CONNECTED);
  await go(page, 'effects');
  await page.evaluate(() => app.hold('device_apply_all'));
  await slide(page, '#pSpeed', range(100));
  await go(page, 'settings');
  await page.click('.theme-card[data-v="medal"]');
  assert.equal(await count(page, 'device_apply_all'), 1);
  assert.equal(await count(page, 'settings_set'), 0);
  await page.evaluate(() => app.release('device_apply_all'));
  await until(page, () => app.count('settings_set') === 1);
  assert.deepEqual((await calls(page, 'device_apply_all')).map((a) => a.partial), [{ params: { speed: 1 } }, { params: { speed: 100 } }]);
  assert.equal(await page.evaluate(() => app.data.state[1].params.speed), 100);
});

test('a page made anew while the overlay runs shows it running and leaves it alone', async (t) => {
  const page = await open(t, { change: (d) => { d.lcd.on = true; d.lcd.intervalMs = 5000; d.lcd.showMedia = false; } });
  await until(page, () => app.count('lcd_info') === 1);
  assert.deepEqual(await page.evaluate(() => [sensorToggle.checked, ovInterval.value, sensorBg.checked, $('#lcdMsg').textContent, lcdPreviewGif.style.display]),
    [true, '5000', false, 'Overlay running over your gif.', 'none']);
  for (const never of ['lcd_overlay_run', 'lcd_overlay_set', 'lcd_push_frame', 'lcd_gif']) assert.equal(await count(page, never), 0, never);
  // The app ends it.
  await page.evaluate(() => app.overlay(false, 'The cooler did not answer.'));
  assert.ok(!await checked(page, '#sensorToggle'));
  assert.equal(await text(page, '#lcdMsg'), 'Overlay failed: The cooler did not answer.');
});

test('the preview is drawn from the layout and the values the page reads', async (t) => {
  const page = await open(t, { change: (d) => { d.lcd.on = true; d.lcd.intervalMs = 2000; d.layout.elements = [{ type: 'metric', metric: 'cpu', x: 320, y: 350, size: 150, color: '#fff' }]; } });
  await until(page, () => app.count('sensors_get') >= 1);
  const drawn = () => page.evaluate(() => { redrawPreview(); return sensorsCache; });
  assert.deepEqual(await drawn(), { cpu: 51, gpu: 44, liquid: 31.4, pump: 2100 });
  const before = await count(page, 'lcd_status');
  await until(page, (n) => app.count('lcd_status') > n, before); // it keeps reading
  // A picture from the disk makes the canvas unreadable, which must not matter.
  assert.equal(await page.evaluate(() => { try { lcdPreview.toDataURL(); return 'readable'; } catch (e) { return e.name; } }), 'SecurityError');
});

test('the switch turns the overlay on and off, and shows what the app says', async (t) => {
  const page = await open(t);
  await overlayEditor(page);
  await flip(page, '#sensorToggle');
  await until(page, () => $('#lcdMsg').textContent === 'Overlay running over your gif.');
  assert.ok(await checked(page, '#sensorToggle'));
  await flip(page, '#sensorToggle');
  await until(page, () => $('#lcdMsg').textContent === 'Overlay off \u2014 GIF playback restored.');
  assert.equal(await page.evaluate(() => lcdPreviewGif.style.display), 'block');
  assert.deepEqual(await calls(page, 'lcd_overlay_run'), [{ on: true }, { on: false }]);
  assert.equal(await count(page, 'lcd_push_frame') + await count(page, 'lcd_gif'), 0);

  // The picture can't be put back: off all the same.
  await flip(page, '#sensorToggle');
  await until(page, () => $('#lcdMsg').textContent.startsWith('Overlay running'));
  await page.evaluate(() => { app.data.restoreError = 'the file was moved or deleted'; });
  await flip(page, '#sensorToggle');
  await until(page, () => $('#lcdMsg').textContent === 'Overlay off, but GIF restore failed: the file was moved or deleted');
  assert.ok(!await checked(page, '#sensorToggle'));

  // The call itself fails: the switch goes back.
  await page.evaluate(() => { app.rejects.lcd_overlay_run = 'not now'; });
  await flip(page, '#sensorToggle');
  await until(page, () => $('#lcdMsg').textContent === 'Overlay failed: not now');
  assert.ok(!await checked(page, '#sensorToggle'));
  await page.evaluate(() => { delete app.rejects.lcd_overlay_run; app.overlay(true); app.rejects.lcd_overlay_run = 'not now'; });
  assert.ok(await checked(page, '#sensorToggle'));
  await flip(page, '#sensorToggle');
  await until(page, () => sensorToggle.checked);
});

test('quick clicks on the switch end where the last one says', async (t) => {
  const page = await open(t);
  await overlayEditor(page);
  await page.evaluate(() => app.hold('lcd_overlay_run'));
  for (let i = 0; i < 3; i++) await flip(page, '#sensorToggle');
  await page.evaluate(() => app.release('lcd_overlay_run'));
  await until(page, () => app.count('lcd_overlay_run') === 3 && $('#lcdMsg').textContent === 'Overlay running over your gif.');
  await page.waitForTimeout(100);
  assert.ok(await checked(page, '#sensorToggle'));
  assert.equal(await page.evaluate(() => lcdPreviewGif.style.display), 'none');
});

test('the interval and the background go to the app, and show what it took', async (t) => {
  const page = await open(t);
  await overlayEditor(page);
  await page.selectOption('#ovInterval', '5000');
  await flip(page, '#sensorBg');
  await until(page, () => app.count('lcd_overlay_set') === 2);
  assert.deepEqual(await calls(page, 'lcd_overlay_set'), [
    { layout: null, showMedia: null, intervalMs: 5000 }, { layout: null, showMedia: false, intervalMs: null }]);
  await page.evaluate(() => { app.rejects.lcd_overlay_set = 'not now'; });
  await page.selectOption('#ovInterval', '2000');
  await until(page, () => $('#lcdMsg').textContent === 'not now');
  assert.deepEqual(await page.evaluate(() => [ovInterval.value, sensorBg.checked]), ['5000', false]);
});

test('editing the overlay saves the layout, seldom but always the last one', async (t) => {
  const page = await open(t);
  await overlayEditor(page);
  // All at once, faster than any timer.
  await page.evaluate(() => {
    btnOvAdd.click();
    for (let v = 101; v <= 250; v++) { ovSize.value = v; ovSize.dispatchEvent(new Event('input', { bubbles: true })); }
  });
  await until(page, () => app.count('lcd_overlay_set'));
  await page.waitForTimeout(400);
  let sets = await calls(page, 'lcd_overlay_set');
  assert.equal(sets.length, 1);
  assert.equal(sets[0].layout.elements.length, LAYOUT.elements.length + 1);
  assert.equal(sets[0].layout.elements.at(-1).size, 250);

  // A second of dragging a slider.
  await page.evaluate(async () => {
    for (let v = 20; v < 120; v++) {
      ovSize.value = v;
      ovSize.dispatchEvent(new Event('input', { bubbles: true }));
      await new Promise((r) => setTimeout(r, 10));
    }
  });
  await until(page, () => app.sent('lcd_overlay_set').at(-1).layout.elements.at(-1).size === 119);
  sets = await calls(page, 'lcd_overlay_set');
  assert.ok(sets.length >= 3 && sets.length <= 20, `${sets.length} saves for 100 changes`);

  // Dragging on the preview.
  const box = await page.locator('#lcdPreview').boundingBox();
  await page.evaluate(() => hideGifPreview());
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.mouse.move(box.x + 60, box.y + 100, { steps: 20 });
  await page.mouse.up();
  await until(page, () => {
    const moved = app.sent('lcd_overlay_set').at(-1).layout.elements.at(-1);
    return moved.x < 200 && moved.y < 300;
  });
  assert.equal(await page.evaluate(() => localStorage.length), 1); // the theme
});

test('hiding or closing the page sends what is not saved yet', async (t) => {
  for (const [target, name] of [['window', 'pagehide'], ['document', 'visibilitychange']]) {
    const page = await open(t);
    await overlayEditor(page);
    await page.evaluate(([target, name]) => {
      btnOvAdd.click();
      if (name === 'visibilitychange') Object.defineProperty(document, 'hidden', { value: true });
      window[target].dispatchEvent(new Event(name));
    }, [target, name]);
    assert.equal(await count(page, 'lcd_overlay_set'), 1, name);
    await page.waitForTimeout(400);
    assert.equal(await count(page, 'lcd_overlay_set'), 1, name);
  }
});

test('nothing is saved before the layout is there', async (t) => {
  const page = await open(t, { early: () => app.hold('lcd_overlay_get') });
  await label(page, CONNECTED);
  await go(page, 'lcd');
  await page.click('.lcd-main details summary');
  await page.click('#btnOvAdd');
  await page.waitForTimeout(400);
  assert.equal(await count(page, 'lcd_overlay_set'), 0);
  await page.evaluate(() => app.release('lcd_overlay_get'));
  await until(page, () => overlayCfg.elements.length === 3);
});

test('a new picture ends the overlay, a canceled choice does not', async (t) => {
  const page = await open(t, { change: (d) => { d.lcd.on = true; } });
  await until(page, () => app.count('lcd_info') === 1);
  await go(page, 'lcd');
  const picked = await page.evaluate(() => { const p = app.data.picks; app.data.picks = null; return p; });
  await page.click('#btnLcdImage');
  await until(page, () => app.count('lcd_pick_image') === 1);
  await page.waitForTimeout(50);
  assert.ok(await checked(page, '#sensorToggle'));
  await page.evaluate((p) => { app.data.picks = p; }, picked);
  await page.click('#btnLcdImage');
  await until(page, () => $('#lcdMsg').textContent.startsWith('Image sent to LCD: '));
  assert.ok(!await checked(page, '#sensorToggle'));
  assert.equal(await page.evaluate(() => bgImage.src), 'http://asset.localhost/' + encodeURIComponent(PICTURE));
  await page.waitForTimeout(100);
  assert.ok(await page.evaluate(() => previewIsImage));
  assert.equal(await count(page, 'settings_set'), 0); // the app remembers it itself
});

// The app turns the overlay off before it sends a picture. When the picture's
// answer arrives, the user may have turned it on again long ago.
for (const [name, send] of [
  ['Set image', (page) => page.click('#btnLcdImage')],
  ['Play GIF', (page) => page.click('#btnLcdGif')],
  ['the GIF search', async (page) => { await page.click('.gif-cat:nth-child(2)'); await page.click('#giphyGrid img'); }],
]) {
  const cmd = name === 'the GIF search' ? 'lcd_gif' : 'lcd_pick_image';
  const shown = (page) => page.evaluate(() => [sensorToggle.checked, lcdPreviewGif.style.display === 'block', previewIsImage, !!sensorTimer]);
  const start = async (t) => {
    const page = await open(t, { change: (d) => { d.lcd.on = true; d.picks = 'C:\\Pictures\\other.gif'; } });
    await overlayEditor(page);
    await page.evaluate((c) => app.delay(c), cmd);
    await send(page);
    await until(page, (c) => app.count(c) === 1, cmd);
    return page;
  };

  test(`${name}: an overlay turned on before the answer arrives stays on`, async (t) => {
    const page = await start(t);
    assert.ok(!await checked(page, '#sensorToggle')); // the app's own event
    await flip(page, '#sensorToggle');
    await until(page, () => app.count('lcd_overlay_run') === 1);
    await page.evaluate((c) => app.arrive(c), cmd);
    await until(page, () => /other|g0/.test(lastMedia.path));
    await page.waitForTimeout(100);
    assert.deepEqual(await shown(page), [true, false, false, true]);
    assert.equal(await page.evaluate(() => app.data.lcd.on), true);
    assert.equal(await text(page, '#lcdMsg'), 'Overlay running over your gif.');
  });

  test(`${name}: an overlay turned on after the answer arrives is shown`, async (t) => {
    const page = await start(t);
    await page.evaluate((c) => app.arrive(c), cmd);
    await until(page, () => lcdPreviewGif.style.display === 'block');
    assert.deepEqual(await shown(page), [false, true, false, false]);
    await flip(page, '#sensorToggle');
    await until(page, () => $('#lcdMsg').textContent === 'Overlay running over your gif.');
    assert.deepEqual(await shown(page), [true, false, false, true]);
  });
}

test('a picture is shown as soon as the page hears that the overlay is off', async (t) => {
  for (const file of ['C:\\Pictures\\other.gif', PICTURE]) {
    const page = await open(t, { change: (d) => { d.lcd.on = true; } });
    await overlayEditor(page);
    // The event comes after the answer.
    await page.evaluate((f) => { app.data.picks = f; app.data.lcd.on = false; }, file);
    await page.click('#btnLcdImage');
    await until(page, (f) => lastMedia.path === f, file);
    assert.equal(await page.evaluate(() => lcdPreviewGif.style.display), 'none');
    await emit(page, 'lcd-overlay', { on: false });
    assert.deepEqual(await page.evaluate(() => [sensorToggle.checked, lcdPreviewGif.style.display === 'block', previewIsImage]),
      [false, file.endsWith('.gif'), !file.endsWith('.gif')]);
  }
});

test('a picture is shown if the overlay could not be turned on over it', async (t) => {
  const page = await open(t, { change: (d) => { d.picks = 'C:\\Pictures\\other.gif'; } });
  await overlayEditor(page);
  await page.evaluate(() => { app.delay('lcd_pick_image'); app.hold('lcd_overlay_run'); app.rejects.lcd_overlay_run = 'not now'; });
  await page.click('#btnLcdImage');
  await until(page, () => app.count('lcd_pick_image') === 1);
  await flip(page, '#sensorToggle');
  await page.evaluate(() => app.arrive('lcd_pick_image'));
  await until(page, () => lastMedia.path.includes('other'));
  await page.evaluate(() => app.release('lcd_overlay_run'));
  await until(page, () => $('#lcdMsg').textContent === 'Overlay failed: not now');
  assert.deepEqual(await page.evaluate(() => [sensorToggle.checked, lcdPreviewGif.style.display]), [false, 'block']);
});

test('a GIF from the search plays and is remembered', async (t) => {
  const page = await open(t);
  await label(page, CONNECTED);
  await go(page, 'lcd');
  await page.click('.gif-cat:nth-child(2)');
  await page.click('#giphyGrid img');
  await until(page, () => $('#giphyMsg').textContent === 'Playing on the LCD.');
  assert.deepEqual(await calls(page, 'lcd_gif'), [{ path: 'C:\\giphy\\g0.gif' }]);
  const saved = await calls(page, 'settings_set');
  assert.deepEqual(saved.map((a) => Object.keys(a.partial)), [['recentGifs']]);
  assert.deepEqual(saved[0].partial.recentGifs.map((g) => g.id), ['g0', 'r1']);
});

// The pictures behind the categories, and what the page has asked GIPHY for.
const gifTiles = (page) => page.evaluate(() => [...document.querySelectorAll('.gif-cat')].filter((t) => t.style.backgroundImage).length);
async function giphyAnswers(page, status) {
  const asked = [];
  await page.context().route('https://api.giphy.com/**', (r) => {
    const key = new URL(r.request().url()).searchParams.get('api_key');
    asked.push(key);
    const code = status(key, asked.length);
    return code === 200 ? r.fallback() : r.fulfill({ status: code, json: {}, headers: { 'Access-Control-Allow-Origin': '*' } });
  });
  return asked;
}

test('a GIPHY key that is pasted later brings the pictures of the categories', async (t) => {
  const page = await open(t, { change: (d) => { d.settings.giphyKey = ''; } });
  await label(page, CONNECTED);
  const asked = await giphyAnswers(page, () => 200);
  await go(page, 'lcd');
  await until(page, () => $('#giphyMsg').textContent.includes('needs a free GIPHY API key'));
  assert.equal(await gifTiles(page), 1); // the one that was played last
  assert.equal(asked.length, 0);
  await go(page, 'settings');
  await page.fill('#setGiphyKey', ' new-key ');
  await page.press('#setGiphyKey', 'Tab');
  await until(page, () => GIPHY_KEY === 'new-key');
  await go(page, 'lcd');
  await until(page, () => [...document.querySelectorAll('.gif-cat')].every((c) => c.style.backgroundImage));
  assert.equal(await text(page, '#giphyMsg'), '');
  assert.deepEqual(asked, Array(15).fill('new-key'));
  // They are asked for once.
  await go(page, 'settings');
  await go(page, 'lcd');
  await page.waitForTimeout(100);
  assert.equal(asked.length, 15);
});

test('a GIPHY key that is refused or used up is said, and only what is missing is asked for again', async (t) => {
  const page = await open(t, { expected: ['Failed to load resource'] });
  await label(page, CONNECTED);
  let answer = () => 401;
  const asked = await giphyAnswers(page, (key, n) => answer(key, n));
  await go(page, 'lcd');
  await until(page, () => $('#giphyMsg').textContent === "GIPHY doesn't accept this key. Check it in Settings.");
  assert.equal(await gifTiles(page), 1);
  await go(page, 'settings');
  asked.length = 0;
  answer = (key, n) => (n > 10 ? 429 : 200);
  await go(page, 'lcd');
  await until(page, () => $('#giphyMsg').textContent.startsWith("GIPHY's limit for this key is used up"));
  await until(page, () => [...document.querySelectorAll('.gif-cat')].filter((c) => c.style.backgroundImage).length === 11);
  await go(page, 'settings');
  asked.length = 0;
  answer = () => 200;
  await go(page, 'lcd');
  await until(page, () => [...document.querySelectorAll('.gif-cat')].every((c) => c.style.backgroundImage));
  assert.equal(asked.length, 5);
  assert.equal(await text(page, '#giphyMsg'), '');
});

test('what became of the last picture is shown, from before the page and after', async (t) => {
  const busy = 'The screen was busy \u2014 trying your gif again in a few seconds\u2026';
  const page = await open(t, { change: (d) => { d.lcd.restore = { message: 'The screen was busy \u2014 trying your gif again in a few seconds\u2026', error: false }; } });
  await until(page, () => app.count('lcd_info') === 1);
  assert.equal(await text(page, '#lcdMsg'), busy);
  await emit(page, 'lcd-restore', { message: 'Could not restore your gif: gone', error: true });
  assert.equal(await text(page, '#lcdMsg'), 'Could not restore your gif: gone');
  assert.equal(await page.getAttribute('#lcdMsg', 'class'), 'msg err');
  assert.equal(await page.evaluate(() => lcdPreviewGif.style.display), 'none');
});

test("the cooler's slow answer does not undo a change made meanwhile", async (t) => {
  const page = await open(t, { early: () => app.hold('lcd_info') });
  await until(page, () => app.count('lcd_info') === 1);
  await slide(page, '#lcdBrightness', [20]);
  await page.evaluate(() => app.release('lcd_info'));
  await until(page, () => lcdOrientation.value === '90');
  assert.equal(await page.evaluate(() => lcdBrightness.value), '20');
  assert.deepEqual(await calls(page, 'lcd_brightness'), [{ pct: 20 }]);
});

test('without a Kraken its page is hidden, and comes when one is plugged in', async (t) => {
  const page = await open(t, { change: (d) => { d.hw.kraken = false; d.lcd.media = null; } });
  await label(page, CONNECTED);
  assert.ok(!await page.isVisible('nav button[data-page="lcd"]'));
  assert.ok(!(await page.evaluate(() => app.calls.map((c) => c.cmd))).some((c) => c.startsWith('lcd_')));
  await page.evaluate(() => app.emit('hw-changed', { ...app.data.hw, kraken: true }));
  await until(page, () => app.count('lcd_info') === 1);
  assert.ok(await page.isVisible('nav button[data-page="lcd"]'));
  assert.equal(await page.evaluate(() => overlayCfg.elements.length), 3);
});

test('the bootloader warning stays when the devices arrive', async (t) => {
  const page = await open(t, { change: (d) => { d.connected = false; d.hw.kraken = false; d.hw.krakenBootloader = true; } });
  await until(page, () => $('#devMsg').textContent.startsWith('Warning: the Kraken is stuck'));
  await page.evaluate(() => app.emit('conn-restored', { devices: app.data.devices, state: app.data.state }));
  assert.match(await text(page, '#devMsg'), /^Warning: the Kraken is stuck/);
});

test('rejected calls are told or passed over, never left unhandled', async (t) => {
  const page = await open(t);
  await label(page, CONNECTED);
  await page.evaluate(() => {
    for (const cmd of ['device_set_state', 'openrgb_refresh', 'profiles_save', 'lcd_status', 'sensors_get', 'lcd_pick_image', 'settings_set', 'periph_scan', 'periph_integrations', 'lcd_overlay_set']) app.rejects[cmd] = 'refused by Tauri';
  });
  await flip(page, '.device:nth-child(1) input[type=checkbox]');
  await page.click('#btnRefresh');
  await until(page, () => $('#devMsg').textContent === 'refused by Tauri');
  await go(page, 'profiles');
  await page.fill('#profileName', 'X');
  await page.click('#btnSaveProfile');
  await until(page, () => $('#profMsg').textContent === 'Could not save profile: refused by Tauri');
  await go(page, 'settings');
  await page.click('.theme-card[data-v="medal"]');
  await go(page, 'periph');
  await until(page, () => $('#periphMsg').textContent === 'Mouse: refused by Tauri');
  await go(page, 'lcd');
  await page.click('#btnLcdImage');
  await until(page, () => $('#lcdMsg').textContent === 'refused by Tauri');
  await page.click('.lcd-main details summary');
  await page.click('#btnOvAdd');
  await until(page, () => $('#lcdMsg').textContent === 'Could not save the overlay: refused by Tauri');
});

test('an app that does not answer attach() leaves a message, and Reconnect asks again', async (t) => {
  const page = await open(t, { early: () => { app.rejects.app_attach = 'refused by Tauri'; }, expected: ['refused by Tauri'] });
  await label(page, 'Failed');
  assert.equal(await text(page, '#devMsg'), 'Could not connect: refused by Tauri');
  // OpenRGB answers, but the settings still can't be read.
  await page.click('#btnConnect');
  await label(page, CONNECTED);
  await until(page, () => $('#devMsg').textContent.startsWith('Could not read your settings (refused by Tauri)'));
  assert.equal(await page.locator('.theme-card').count(), 0);

  await page.evaluate(() => { delete app.rejects.app_attach; });
  await page.click('#btnConnect');
  await until(page, () => document.querySelectorAll('.theme-card').length === 6);
  await label(page, CONNECTED);
  assert.equal(await text(page, '#devMsg'), '');
  assert.deepEqual(await page.evaluate(() => [setGiphyKey.value, setDramFps.value, appVersion.textContent]), ['demo-key', '66', 'v1.2.0']);
  await until(page, () => app.count('lcd_info') === 1 && lcdPreviewGif.style.display === 'block');

  // Once is enough.
  const asked = await count(page, 'app_attach');
  await page.click('#btnConnect');
  await label(page, CONNECTED);
  assert.equal(await count(page, 'app_attach'), asked);
  assert.equal(await page.locator('.theme-card').count(), 6);
});

test('Reconnect while the first attach() still waits does not ask twice', async (t) => {
  const page = await open(t, { early: () => app.hold('app_attach') });
  await page.click('#btnConnect');
  await label(page, CONNECTED);
  await page.evaluate(() => app.release('app_attach'));
  await until(page, () => document.querySelectorAll('.theme-card').length > 0);
  await page.waitForTimeout(50);
  assert.equal(await page.locator('.theme-card').count(), 6);
  assert.equal(await count(page, 'app_attach'), 1);
});

test('edits made after a failed attach() survive leaving the page', async (t) => {
  const page = await open(t, { early: () => { app.rejects.app_attach = 'refused by Tauri'; }, expected: ['refused by Tauri'] });
  await label(page, 'Failed');
  await go(page, 'periph');
  await until(page, () => $('#periphMsg').textContent.startsWith('Could not read'));
  await page.evaluate(() => { delete app.rejects.app_attach; });
  await page.click('#btnConnect');
  await label(page, CONNECTED);
  await page.click('#btnPeriphScan');
  await page.click('.rate-btn[data-hz="500"]');
  await go(page, 'devices');
  await go(page, 'periph');
  await page.waitForTimeout(100);
  assert.equal(await count(page, 'periph_scan'), 1);
  assert.equal(await page.getAttribute('.rate-btn.on', 'data-hz'), '500');
});

test('saved lists are never replaced by a page that could not read them', async (t) => {
  const page = await open(t, {
    early: () => { app.rejects.app_attach = 'refused by Tauri'; },
    expected: ['refused by Tauri'],
    // One that isn't in the saved list, so the page would add it.
    change: (d) => { d.mice[0].buttons[3] = { ...d.mice[0].buttons[3], kind: 'macro', steps: [{ t: 'key', code: 9, down: true }] }; },
  });
  await label(page, 'Failed');
  const told = /^Could not read your settings \(refused by Tauri\)/;
  await go(page, 'periph');
  await until(page, () => $('#periphMsg').textContent.startsWith('Could not read'));
  assert.match(await text(page, '#periphMsg'), told);
  assert.equal(await page.getAttribute('#periphMsg', 'class'), 'msg err');
  assert.ok(await page.isEnabled('#btnPeriphScan'));
  await page.click('#btnPeriphScan');
  await go(page, 'lcd');
  await until(page, () => $('#giphyMsg').textContent.startsWith('Could not read'));
  // Whatever way something gets there: nothing is written.
  await page.evaluate(() => {
    persistMacros();
    persistActions();
    rememberGif({ id: 'g', images: { original: { url: 'u' }, fixed_width_small: { url: 't' } } });
  });
  await page.waitForTimeout(50);
  assert.equal(await count(page, 'settings_set'), 0);
  assert.equal(await count(page, 'periph_scan'), 0);

  await page.evaluate(() => { delete app.rejects.app_attach; });
  await page.click('#btnConnect');
  await until(page, () => document.querySelectorAll('.theme-card').length > 0);
  await go(page, 'periph'); // looks by itself now
  await until(page, () => app.count('settings_set') === 1);
  const [{ partial }] = await calls(page, 'settings_set');
  assert.deepEqual(partial.periphMacros.map((m) => m.name), ['Quick build', 'Macro on Side button (back)']);
  await go(page, 'lcd');
  await until(page, () => document.querySelectorAll('.gif-cat').length > 0);
  assert.equal(await text(page, '#giphyMsg'), '');
});

test('"Later" holds for a page made anew, until a newer version or a new start', async (t) => {
  const available = { state: 'available', version: '1.3.0', current: '1.2.0', notes: 'New things' };
  const page = await open(t, { change: (d) => { d.update = { state: 'available', version: '1.3.0', current: '1.2.0', notes: 'New things' }; } });
  const banner = () => page.isVisible('#updBanner');
  const ready = () => until(page, () => $('#appVersion').textContent);
  await ready();
  assert.ok(await banner());
  await page.click('#updLater');
  await until(page, () => updBanner.hidden);

  await page.reload();
  await ready();
  assert.ok(!await banner());
  await emit(page, 'update-status', available); // the next check finds the same
  assert.ok(!await banner());
  await emit(page, 'update-status', { ...available, version: '1.4.0' });
  assert.ok(await banner());

  // The check may be faster than attach()'s answer.
  await page.addInitScript(() => { if (sessionStorage.early) { app.hold('app_attach'); } });
  await page.evaluate(() => { sessionStorage.early = 1; });
  await page.reload();
  await until(page, () => app.count('app_attach') === 1);
  await emit(page, 'update-status', available);
  await page.evaluate(() => { sessionStorage.clear(); app.release('app_attach'); });
  await ready();
  assert.ok(!await banner());

  await page.addInitScript(() => { app.data.run = 'run 2'; });
  await page.reload();
  await ready();
  assert.ok(await banner());
});

test('"Later" before attach() answers is kept too', async (t) => {
  const page = await open(t, { early: () => { if (!sessionStorage.again) app.hold('app_attach'); },
    change: (d) => { d.update = { state: 'available', version: '1.3.0', current: '1.2.0' }; } });
  await until(page, () => app.count('app_attach') === 1);
  await page.evaluate(() => app.emit('update-status', app.data.update));
  await page.click('#updLater');
  await until(page, () => updBanner.hidden);
  await page.evaluate(() => { sessionStorage.again = 1; app.release('app_attach'); });
  await until(page, () => $('#appVersion').textContent);
  assert.ok(!await page.isVisible('#updBanner'));
  await page.reload();
  await until(page, () => $('#appVersion').textContent);
  assert.ok(!await page.isVisible('#updBanner'));
});

test('the app keeps the page as long as the mouse or the keyboard has unsaved changes', async (t) => {
  const page = await open(t);
  await label(page, CONNECTED);
  await go(page, 'periph');
  await page.waitForSelector('.pdev-tab');
  const told = async () => (await calls(page, 'window_keep_page')).map((a) => a.keep);
  const tab = (n) => page.locator('.pdev-tab').nth(n).click();
  const saved = () => until(page, () => /^(Saved to|Original)/.test($('#periphGrid .pmsg').textContent));
  assert.deepEqual(await told(), []);

  // Mouse: changed, changed back, changed and saved.
  await page.click('.rate-btn[data-hz="500"]');
  await page.click('.rate-btn[data-hz="250"]');
  assert.deepEqual(await told(), [true]);
  await page.click('.rate-btn[data-hz="1000"]');
  assert.deepEqual(await told(), [true, false]);
  await page.click('.rate-btn[data-hz="500"]');
  await page.click('.savebar .save');
  await saved();
  assert.deepEqual(await told(), [true, false, true, false]);

  // Both changed, whichever is shown: only without any it may go.
  await page.click('.rate-btn[data-hz="125"]');
  await tab(1);
  assert.equal(await page.locator('.savebar .state.dirty').count(), 0);
  assert.equal((await told()).at(-1), true);
  await page.click('.kb-rates .rate-btn[data-hz="1000"]');
  await tab(0);
  await page.click('.savebar .save');
  await saved();
  assert.equal((await told()).at(-1), true);
  await tab(1);
  await page.click('.savebar .save');
  await saved();
  assert.deepEqual((await told()).slice(4), [true, false]);

  // Restored, and looked for again.
  page.on('dialog', (d) => d.accept());
  await page.click('.kb-rates .rate-btn[data-hz="1000"]');
  await page.click('.savebar .restore');
  await saved();
  assert.deepEqual((await told()).slice(6), [true, false]);
  await tab(0);
  await page.click('.rate-btn[data-hz="250"]');
  await page.click('.savebar .restore');
  await saved();
  assert.deepEqual((await told()).slice(8), [true, false]);
  await page.click('.rate-btn[data-hz="125"]');
  await page.evaluate(() => { app.rejects.periph_scan = 'gone'; });
  await page.click('#btnPeriphScan');
  await until(page, () => $('#periphMsg').textContent === 'Mouse: gone');
  assert.deepEqual((await told()).slice(10), [true, false]);
});

test('a save that fails, and a macro that is on a button, are unsaved changes', async (t) => {
  const page = await open(t);
  await label(page, CONNECTED);
  await go(page, 'periph');
  await page.waitForSelector('.pdev-tab');
  await page.evaluate(() => { app.rejects.periph_save_mouse = 'asleep'; app.rejects.periph_live_dpi = 'asleep'; });
  await page.locator('.psub-btn').nth(2).click();
  await page.selectOption('.assign', '3');
  assert.equal(await page.evaluate(() => app.kept), true);
  await page.click('.savebar .save');
  await until(page, () => $('#periphGrid .pmsg').textContent === 'asleep');
  assert.equal(await page.evaluate(() => app.kept), true);
  await page.evaluate(() => { delete app.rejects.periph_save_mouse; });
  await page.click('.savebar .save');
  await until(page, () => app.kept === false);
  await page.click('.add-delay'); // the button on the mouse still has the old steps
  await until(page, () => app.kept === true);
});

describe('a mouse with profile format 7', () => {
  const tab = async (t, alter = () => {}, options = {}) => {
    const page = await open(t, { change: (d) => { d.mice = [newMouse()]; alter(d.mice[0], d); }, ...options });
    await label(page, CONNECTED);
    await go(page, 'periph');
    await page.waitForSelector('.pdev-tab');
    return page;
  };
  const save = async (page) => {
    await page.click('.savebar .save');
    await until(page, () => $('#periphGrid .pmsg').textContent === 'Saved to the mouse.');
    return (await calls(page, 'periph_save_mouse')).at(-1);
  };
  const speeds = (...list) => list.map(([x, y = x, lift = 2]) => ({ x, y, lift }));
  const type = async (page, selector, value) => { await page.fill(selector, String(value)); await page.press(selector, 'Enter'); };
  const chips = (page) => page.locator('.chip-dpi .v').allTextContents();

  test('both polling rates, and only what changed besides the speeds', async (t) => {
    const page = await tab(t);
    assert.equal(await page.isEnabled('.savebar .save'), false);
    assert.match(await text(page, '.pm-hero'), /8000 Hz wireless · 1000 Hz by cable · 5 speeds/);
    assert.equal(await page.locator('.rate-btn[data-which="wireless"]').count(), 7);
    assert.equal(await page.locator('.rate-btn[data-which="rate"]').count(), 4);
    await page.click('.rate-btn[data-which="wireless"][data-hz="4000"]');
    await page.click('.rate-btn[data-which="rate"][data-hz="500"]');
    assert.deepEqual(await save(page), { id: 'u0123456789ab', cfg: {
      speeds: speeds([800], [1200], [1600], [2400], [3200]), defaultIndex: 2, wirelessHz: 4000, cableHz: 500 } });
    assert.equal(await page.isEnabled('.savebar .save'), false);
  });

  test('one DPI value for both directions, or two', async (t) => {
    const page = await tab(t);
    await type(page, '.dval', 43950);
    assert.deepEqual(await chips(page), ['800', '1200', '44000', '2400', '3200']);
    await page.click('.minus');
    assert.equal((await chips(page))[2], '43800');
    await page.click('.splitxy');
    await type(page, '.dvaly', 203);
    assert.equal((await chips(page))[2], '43800 × 204');
    await page.click('.plusy');
    assert.equal((await chips(page))[2], '43800 × 214');
    await page.click('.chip-dpi[data-k="0"]');
    assert.equal(await page.locator('.dvaly').count(), 0);
    assert.deepEqual((await save(page)).cfg.speeds, speeds([800], [1200], [43800, 214], [2400], [3200]));
    await page.click('.chip-dpi[data-k="2"]');
    await page.click('.splitxy');
    assert.deepEqual((await save(page)).cfg.speeds, speeds([800], [1200], [43800], [2400], [3200]));
  });

  test('a removed speed takes its own values along, an added one gets some', async (t) => {
    const page = await tab(t, (m) => { m.profile.speeds = speeds([800, 900, 1], [1200, 1200, 2], [1600, 1700, 3]); m.profile.dpis = [800, 1200, 1600]; });
    await page.click('.chip-dpi[data-k="0"]');
    await page.click('.rmspeed');
    await page.click('.chip-add');
    const { cfg } = await save(page);
    assert.deepEqual(cfg.speeds, speeds([1200, 1200, 2], [1600, 1700, 3], [3200, 3200, 3]));
    assert.equal(cfg.defaultIndex, 1);
  });

  test('lift-off can be chosen only if the driver has names for it', async (t) => {
    const without = await tab(t);
    assert.equal(await without.locator('.lift').count(), 0);
    const page = await tab(t, (m) => { m.liftNames = [[1, 'Low'], [2, 'Medium'], [3, 'High']]; });
    assert.deepEqual(await page.locator('.lift').allTextContents(), ['Low', 'Medium', 'High']);
    assert.equal(await text(page, '.lift.on'), 'Medium');
    await page.click('.lift[data-v="1"]');
    assert.equal(await text(page, '.lift.on'), 'Low');
    assert.deepEqual((await save(page)).cfg.speeds, speeds([800], [1200], [1600, 1600, 1], [2400], [3200]));
  });

  test('buttons and the shift speed are sent when they changed', async (t) => {
    const page = await tab(t);
    await page.locator('.psub-btn').nth(1).click();
    assert.equal(await page.locator('.btn-row').count(), 5);
    await page.click('.act-tile:has-text("Sniper")');
    await page.click('.snp[data-i="1"]');
    let { cfg } = await save(page);
    assert.deepEqual(cfg.buttons, [1, 2, 3].map((btn) => ({ kind: 'mouse', btn })).concat({ kind: 'special', code: 7 }, { kind: 'mouse', btn: 5 }));
    assert.equal(cfg.shiftIndex, 1);
    await page.locator('.psub-btn').nth(0).click();
    await page.click('.rate-btn[data-which="rate"][data-hz="500"]');
    ({ cfg } = await save(page));
    assert.ok(!('buttons' in cfg) && !('shiftIndex' in cfg));
  });

  test('the battery is renewed without touching what is being typed', async (t) => {
    const page = await open(t, { change: (d) => { d.mice = [newMouse()]; } });
    await page.clock.install();
    await page.reload();
    await label(page, CONNECTED);
    await page.clock.fastForward(61000);
    assert.equal(await count(page, 'periph_mouse_battery'), 0); // the page isn't shown
    await go(page, 'periph');
    await page.waitForSelector('.pdev-tab');
    assert.deepEqual(await page.locator('.pbat').allTextContents(), ['84%', '84%']);
    await page.fill('.dval', '12');
    await page.evaluate(() => { app.data.mice[0].battery = { percent: 85, charging: true, full: false }; });
    await page.clock.fastForward(61000);
    await until(page, () => [...document.querySelectorAll('.pbat')].every((e) => e.textContent === '85% · charging'));
    assert.equal(await page.inputValue('.dval'), '12');
    await page.evaluate(() => { app.rejects.periph_mouse_battery = 'asleep'; });
    await page.clock.fastForward(61000);
    await until(page, () => app.count('periph_mouse_battery') === 2);
    assert.deepEqual(await page.locator('.pbat').allTextContents(), ['85% · charging', '85% · charging']);
  });

  test('a save that failed says so, without a live DPI instead', async (t) => {
    const page = await tab(t);
    await page.evaluate(() => { app.rejects.periph_save_mouse = 'the mouse stopped answering'; });
    await page.click('.rate-btn[data-which="rate"][data-hz="500"]');
    await page.click('.savebar .save');
    await until(page, () => $('#periphGrid .pmsg').textContent === 'the mouse stopped answering');
    assert.equal(await page.getAttribute('#periphGrid .pmsg', 'class'), 'msg pmsg err');
    assert.equal(await count(page, 'periph_live_dpi'), 0);
    assert.equal(await page.isEnabled('.savebar .save'), true);
  });

  test('what is edited during a save is still unsaved after it', async (t) => {
    const page = await tab(t);
    await page.click('.rate-btn[data-which="rate"][data-hz="500"]');
    await page.evaluate(() => app.hold('periph_save_mouse'));
    await page.click('.savebar .save');
    await until(page, () => $('#periphGrid .pmsg').textContent === 'Saving…');
    await page.locator('.psub-btn').nth(1).click();
    await page.click('.act-tile:has-text("Sniper")');
    await page.click('.snp[data-i="1"]');
    assert.equal(await page.isEnabled('.savebar .save'), false); // one at a time
    await page.evaluate(() => app.release('periph_save_mouse'));
    await until(page, () => $('#periphGrid .pmsg').textContent === 'Saved to the mouse.');
    assert.equal(await page.locator('.savebar .state.dirty').count(), 1);
    const { cfg } = await save(page);
    assert.deepEqual(cfg.buttons[3], { kind: 'special', code: 7 });
    assert.equal(cfg.shiftIndex, 1);
    assert.equal(await page.isEnabled('.savebar .save'), false);
  });

  for (const cmd of ['periph_save_mouse', 'periph_restore_mouse']) {
    test(`after a ${cmd} that failed everything is sent`, async (t) => {
      const page = await tab(t);
      await page.evaluate((c) => { app.rejects[c] = 'asleep'; }, cmd);
      if (cmd === 'periph_save_mouse') await page.click('.rate-btn[data-which="rate"][data-hz="500"]');
      await page.click(cmd === 'periph_save_mouse' ? '.savebar .save' : '.savebar .restore');
      await until(page, () => $('#periphGrid .pmsg').textContent === 'asleep');
      if (cmd === 'periph_save_mouse') await page.click('.rate-btn[data-which="rate"][data-hz="1000"]'); // as it was
      await page.evaluate((c) => { delete app.rejects[c]; }, cmd);
      const { cfg } = await save(page);
      assert.equal(cfg.buttons.length, 5);
      assert.equal(cfg.shiftIndex, 0);
      assert.equal(await page.isEnabled('.savebar .save'), false);
    });
  }

  test('up-down is rounded to its own range', async (t) => {
    const page = await tab(t, (m) => { m.dpiY = { min: 100, max: 32000, step: 10, parts: [[100, 32000, 10]] }; m.profile.speeds = speeds([800], [30000]); m.profile.dpis = [800, 30000]; m.profile.defaultIndex = 0; });
    await page.click('.chip-add');
    await page.click('.chip-dpi[data-k="0"]');
    await type(page, '.dval', 805);
    assert.deepEqual((await save(page)).cfg.speeds, speeds([805, 810], [30000], [44000, 32000]));
  });

  test('a value between the steps stays when nothing about it is changed', async (t) => {
    const page = await tab(t, (m) => { m.profile.speeds[2] = { x: 803, y: 803, lift: 2 }; m.profile.dpis[2] = 803; });
    await page.click('.splitxy');
    await page.click('.splitxy');
    assert.equal((await chips(page))[2], '803');
    assert.equal(await page.isEnabled('.savebar .save'), false);
  });

  test('the arrow keys change the speed', async (t) => {
    const page = await tab(t);
    await page.click('.splitxy');
    for (const [selector, key, result] of [['.dval', 'ArrowUp', '1630 × 1600'], ['.dval', 'ArrowDown', '1600'],
      ['.dslide', 'ArrowRight', '1750 × 1600'], ['.dslide', 'ArrowLeft', '1600'], ['.dvaly', 'ArrowUp', '1600 × 1630']]) {
      await page.focus(selector);
      for (let n = 0; n < 3; n++) await page.keyboard.press(key);
      assert.equal((await chips(page))[2], result);
    }
  });

  test('a shift speed that is not there', async (t) => {
    const page = await tab(t, (m) => { m.profile.shiftIndex = 7; m.profile.speeds[0].y = 900; });
    await page.click('.rate-btn[data-which="rate"][data-hz="500"]');
    assert.ok(!('shiftIndex' in (await save(page)).cfg));
    await page.locator('.psub-btn').nth(1).click();
    await page.click('.act-tile:has-text("Sniper")');
    assert.equal(await text(page, '.snp[data-i="0"]'), '800 × 900');
    assert.equal((await save(page)).cfg.shiftIndex, 0);
    const other = await tab(t, (m) => { m.profile.shiftIndex = 7; Object.assign(m.buttons[3], { kind: 'special', code: 7 }); });
    await other.locator('.psub-btn').nth(1).click();
    await other.click('.snp[data-i="0"]');
    assert.equal((await save(other)).cfg.shiftIndex, 0);
  });

  test('it is said when G HUB is in charge, before and after a save', async (t) => {
    const notice = /G HUB is controlling the mouse now\. Close it to use these settings\./;
    const page = await tab(t, (m) => { m.onboard = { mode: 1 }; });
    assert.doesNotMatch(await text(page, '#periphGrid'), notice);
    await page.evaluate(() => { app.data.savedMouse = { onboard: { mode: 2 } }; });
    await page.click('.rate-btn[data-which="rate"][data-hz="500"]');
    await save(page);
    assert.match(await text(page, '#periphGrid'), notice);
    const other = await tab(t, (m) => { m.onboard = { mode: 2 }; });
    assert.match(await text(other, '#periphGrid'), notice);
  });

  test('a broken profile can be put back', async (t) => {
    const page = await tab(t, (m) => { delete m.profile; delete m.buttons; m.writable = false; m.restorable = true; m.why = 'the checksum is wrong'; });
    assert.equal(await page.locator('.ld-apply').count(), 0);
    assert.match(await text(page, '#periphGrid'), /the checksum is wrong/);
    await page.click('#periphGrid .restore');
    await until(page, () => app.count('periph_scan') === 2);
    assert.deepEqual(await calls(page, 'periph_restore_mouse'), [{ id: 'u0123456789ab' }]);
  });

  for (const width of [1280, 760]) {
    test(`nothing sticks out at ${width}`, async (t) => {
      const page = await tab(t, (m) => { m.liftNames = [[1, 'Low'], [2, 'Medium'], [3, 'High']]; m.profile.speeds[2].y = 32000; },
        { viewport: { width, height: 800 } });
      const out = await page.evaluate(() => [...document.querySelectorAll('#periphGrid .card *')]
        .filter((e) => e.getBoundingClientRect().right > e.closest('.card').getBoundingClientRect().right + 1).map((e) => e.className));
      assert.deepEqual(out, []);
      if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}/mouse-${width}.png`, fullPage: false });
      if (process.env.SHOTS) { await page.locator('.rates-big').last().scrollIntoViewIfNeeded(); await page.screenshot({ path: `${process.env.SHOTS}/mouse-${width}-b.png` }); }
    });
  }
});

test('the theme is there at the first paint, and the app is told', async (t) => {
  const page = await open(t, { early: () => { localStorage.setItem('rgbTheme', 'james'); app.hold('app_attach'); } });
  const bg = () => page.evaluate(() => document.documentElement.style.getPropertyValue('--bg'));
  assert.equal(await bg(), '#080c0a');
  await page.evaluate(() => app.release('app_attach'));
  await until(page, () => app.count('app_titlebar') === 2);
  assert.equal(await bg(), '#0c0911');
  assert.deepEqual(await calls(page, 'app_titlebar'), [{ bg: '#080c0a' }, { bg: '#0c0911' }]);
  await go(page, 'settings');
  await page.click('.theme-card[data-v="dnarte"]');
  assert.deepEqual((await calls(page, 'app_titlebar')).at(-1), { bg: '#07090f' });
  assert.deepEqual(await calls(page, 'settings_set'), [{ partial: { theme: 'dnarte' } }]);
});

test('the window buttons', async (t) => {
  const page = await open(t);
  await label(page, CONNECTED);
  const bar = await page.evaluate(() => ['winMin', 'winMax', 'winClose'].map((id) => {
    const b = document.getElementById(id), r = b.getBoundingClientRect();
    return [b.getAttribute('aria-label'), r.x, r.y, r.width, r.height, getComputedStyle(b).userSelect];
  }));
  assert.deepEqual(bar, [['Minimize', 1142, 0, 46, 36, 'none'], ['Maximize', 1188, 0, 46, 36, 'none'], ['Close', 1234, 0, 46, 36, 'none']]);
  await page.click('#winMin');
  await page.click('#winMax');
  await page.click('#winClose');
  await page.keyboard.press('Space'); // must not press the last one again
  assert.deepEqual(await page.evaluate(() => ['window_minimize', 'window_toggle_maximize', 'window_hide'].map((c) => app.count(c))), [1, 1, 1]);
  await page.hover('#winClose');
  assert.equal(await page.evaluate(() => getComputedStyle(winClose).backgroundColor), 'rgb(232, 17, 35)');
  // As large as the screen: it offers to restore.
  await page.setViewportSize({ width: 1920, height: 1080 });
  await until(page, () => winMax.getAttribute('aria-label') === 'Restore');
  assert.deepEqual(await page.evaluate(() => ['.max', '.restore'].map((s) => getComputedStyle(winMax.querySelector(s)).display)), ['none', 'inline']);
  await page.evaluate(() => {
    Object.defineProperty(screen, 'availWidth', { value: 2560, configurable: true });
    window.dispatchEvent(new Event('resize'));
  });
  assert.equal(await page.getAttribute('#winMax', 'aria-label'), 'Maximize');
  // On a small screen the window is larger than that without being maximized.
  await page.evaluate(() => {
    Object.defineProperty(screen, 'availWidth', { value: 1024 });
    Object.defineProperty(screen, 'availHeight', { value: 720 });
    window.dispatchEvent(new Event('resize'));
  });
  assert.equal(await page.getAttribute('#winMax', 'aria-label'), 'Maximize');
});

// Tauri's own script decides what drags the window. It is where Cargo keeps its
// sources, if the app was built here.
function dragScript() {
  const version = fs.readFileSync(path.join(__dirname, '../../Cargo.lock'), 'utf8').match(/name = "tauri"\nversion = "(.*)"/)[1];
  const all = path.join(process.env.CARGO_HOME || path.join(os.homedir(), '.cargo'), 'registry/src');
  const found = fs.existsSync(all) ? fs.readdirSync(all).map((dir) => path.join(all, dir, `tauri-${version}`, 'src/window/scripts/drag.js')) : [];
  const file = found.find((f) => fs.existsSync(f));
  return file && fs.readFileSync(file, 'utf8').replace('__TEMPLATE_os_name__', '"windows"');
}
const drag = dragScript();
test('the bar and the name drag the window, the buttons do not', { skip: !drag && "Tauri's source is not here" }, async (t) => {
  const page = await open(t, { early: drag });
  await label(page, CONNECTED);
  const drags = () => count(page, 'plugin:window|start_dragging');
  await page.mouse.click(700, 18);
  assert.equal(await drags(), 1);
  await page.click('.brand img');
  await page.click('.brand span');
  assert.equal(await drags(), 3);
  await page.click('#winMin');
  await page.click('#winMax svg');
  await page.click('.page-head h1');
  await go(page, 'effects');
  assert.equal(await drags(), 3);
  await page.mouse.dblclick(700, 18);
  assert.equal(await count(page, 'plugin:window|internal_toggle_maximize'), 1);
});

// ---- Wallpapers ----
describe('wallpapers', () => {
  const card = (page, title) => page.locator('.wp-card', { has: page.locator('.wp-title', { hasText: new RegExp(`^${title}$`) }) });
  const play = (page, title) => card(page, title).locator('.wp-play').click();
  const titles = (page) => page.locator('.wp-card .wp-title').allTextContents();
  const picks = (page) => calls(page, 'wallpapers_pick');
  const badge = (page, title) => card(page, title).locator('.wp-badge').textContent();
  // What plays now, one text for each line.
  const now = (page) => page.evaluate(() => [...document.querySelectorAll('.wp-now-row')].map((r) => [r.querySelector('b').textContent, r.querySelector('.wp-state').textContent].join(' | ')));
  const nowIs = (page, wanted) => until(page, (w) => [...document.querySelectorAll('.wp-now-row')]
    .map((r) => [r.querySelector('b').textContent, r.querySelector('.wp-state').textContent].join(' | ')).join('\n') === w, wanted.join('\n'));
  const chip = (page, n) => page.locator('#wpMonitors button').nth(n).click();
  const state = (page, ...args) => page.evaluate((a) => app.players(...a), args);
  const LEFT = monitor(1, 'DELL U2720Q', true), RIGHT = monitor(2, 'DELL U2720Q');
  const RAIN = workshop('1001', 'Forest Rain', 'scene').path, NEON = workshop('1002', 'Neon Street', 'video').path;
  const OWN = 'C:\\Videos\\Holiday & sea.mp4';
  const FREE = "Scenes only: after a pause the wallpaper takes a moment to come back. With battery saver on, Windows' own picture shows meanwhile.";
  const two = (d) => { d.wallpapers.monitors = [monitor(1, 'DELL U2720Q', true), monitor(2, 'DELL U2720Q')]; };
  // Opens the tab and waits for its list.
  async function tab(t, change, { waits = true, ...more } = {}) {
    const page = await open(t, { ...more, change: (d) => change && change(d.wallpapers, d) });
    await go(page, 'wallpapers');
    if (!waits) return page;
    await until(page, () => app.count('wallpapers_get') > 0 && !document.querySelector('#wpNow').hidden);
    return page;
  }
  // The filters of a view: '#wpSide' or '#wbSide'.
  const box = (page, side, name, value) => page.locator(`${side} input[name="${name}"][value="${value}"]`);
  const ticked = (page, side, name) => page.locator(`${side} input[name="${name}"]:checked`).evaluateAll((all) => all.map((i) => i.value));
  const genre = (page, side, name) => page.locator(`${side} .wf-genre`, { hasText: name });
  const toldOf = (page, side, name) => genre(page, side, name).getAttribute('aria-label');
  const saved = async (page) => (await calls(page, 'settings_set')).map((a) => a.partial);
  const withTwo = (t, change, more) => tab(t, (w, d) => { two(d); if (change) change(w, d); }, more);

  test('the tab lists wallpapers with picture, title and kind', async (t) => {
    const page = await open(t);
    await label(page, CONNECTED);
    assert.equal(await count(page, 'wallpapers_get'), 0); // not before it is opened
    await go(page, 'wallpapers');
    await page.waitForSelector('.wp-card');
    // Those that can't be played come after the others, programs last.
    assert.deepEqual(await titles(page), ['Forest Rain', 'Holiday & sea', 'Neon Street', 'Star Clock', 'Lost Harbor', 'Chess Game']);
    assert.deepEqual(await page.locator('.wp-card .wp-kind').allTextContents(),
      ['Scene', 'Video \u00b7 your file', 'Video', 'Web page', 'Scene', 'Program']);
    await until(page, () => document.querySelector('.wp-card img').complete);
    assert.equal(await card(page, 'Forest Rain').locator('img').getAttribute('src'), 'http://asset.localhost/' + encodeURIComponent(RAIN + '\\preview.jpg'));
    // Without a picture: its kind.
    assert.equal(await card(page, 'Star Clock').locator('img').count(), 0);
    assert.equal(await card(page, 'Star Clock').locator('.wp-pic').textContent(), 'Web page');
    assert.equal(await count(page, 'wallpapers_scan'), 0);
    assert.equal(await count(page, 'settings_set'), 0);
  });

  test('a picture that fails gives way to its kind', async (t) => {
    const page = await tab(t, (w) => { w.items[1].preview = 'D:\\gone.jpg'; }, {
      early: () => { const real = window.__TAURI__.core.convertFileSrc; window.__TAURI__.core.convertFileSrc = (f) => (f === 'D:\\gone.jpg' ? 'data:image/png;base64,AAAA' : real(f)); } });
    await until(page, () => wpBroken.size === 1);
    assert.equal(await card(page, 'Forest Rain').locator('img').count(), 0);
    assert.equal(await card(page, 'Forest Rain').locator('.wp-pic').textContent(), 'Scene');
  });

  test('a click plays it on the chosen monitor', async (t) => {
    const page = await withTwo(t);
    // Both have the same name.
    assert.deepEqual(await page.locator('#wpMonitors button').allTextContents(), ['All monitors', 'DELL U2720Q 1main', 'DELL U2720Q 2']);
    assert.deepEqual(await page.locator('#wpMonitors .on').allTextContents(), ['All monitors']);
    await play(page, 'Forest Rain');
    await nowIs(page, ['Forest Rain | All monitors \u00b7 Starting\u2026']);
    await chip(page, 2);
    await play(page, 'Neon Street');
    await nowIs(page, ['Neon Street | Starting\u2026']);
    await chip(page, 0);
    await nowIs(page, ['Forest Rain | DELL U2720Q 1 \u00b7 Starting\u2026', 'Neon Street | DELL U2720Q 2 \u00b7 Starting\u2026']);
    assert.equal(await text(page, '#wpStop'), 'Stop all');
    assert.deepEqual(await picks(page), [{ monitorId: null, path: RAIN }, { monitorId: RIGHT.id, path: NEON }]);
    // Each monitor has its own.
    await state(page, 'playing');
    await chip(page, 1);
    assert.deepEqual(await now(page), ['Forest Rain | Playing']);
    assert.deepEqual(await page.locator('.wp-card.on .wp-title').allTextContents(), ['Forest Rain']);
  });

  test('with one monitor, or none, there is no choice of monitors', async (t) => {
    const page = await tab(t);
    assert.ok(!await page.isVisible('#wpMonitors'));
    await play(page, 'Forest Rain');
    await nowIs(page, ['Forest Rain | Starting\u2026']);
    assert.deepEqual(await picks(page), [{ monitorId: null, path: RAIN }]);
    const none = await tab(t, (w) => { w.monitors = []; });
    assert.ok(!await none.isVisible('#wpMonitors'));
    await play(none, 'Forest Rain');
    await until(none, () => /No monitor is connected\.$/.test($('#wpMsg').textContent));
    await until(none, () => !document.querySelector('.wp-card.on'));
  });

  test('the keyboard plays one too', async (t) => {
    const page = await tab(t);
    await card(page, 'Forest Rain').locator('.wp-play').focus();
    await page.keyboard.press('Enter');
    await nowIs(page, ['Forest Rain | Starting\u2026']);
    for (const other of ['Edit', 'Unsubscribe']) {
      await page.keyboard.press('Tab');
      assert.equal(await page.evaluate(() => document.activeElement.textContent), other);
    }
    await page.keyboard.press('Tab');
    await page.keyboard.press('Space');
    await nowIs(page, ['Holiday & sea | Starting\u2026']);
    assert.notEqual(await page.evaluate(() => getComputedStyle(document.activeElement.parentNode).outlineStyle), 'none');
    // A switch can be reached as well.
    await page.focus('#wpMuted');
    await page.keyboard.press('Space');
    assert.deepEqual(await calls(page, 'wallpapers_set'), [{ partial: { muted: false } }]);
  });

  test('the one that plays is marked, and can be stopped', async (t) => {
    const page = await withTwo(t);
    assert.ok(!await page.isVisible('#wpStop'));
    await play(page, 'Forest Rain');
    await until(page, () => document.querySelector('.wp-card.on .wp-badge').textContent === 'Starting\u2026');
    await state(page, 'playing');
    assert.equal(await badge(page, 'Forest Rain'), 'Playing');
    assert.deepEqual(await now(page), ['Forest Rain | All monitors \u00b7 Playing']);
    assert.match(await page.locator('.wp-now-row img').getAttribute('src'), /1001/);
    assert.equal(await text(page, '#wpStop'), 'Stop');
    // On one, and then on the rest.
    await chip(page, 1);
    await page.click('#wpStop');
    await until(page, () => !document.querySelector('.wp-card.on'));
    assert.ok(!await page.isVisible('#wpStop'));
    await chip(page, 0);
    assert.deepEqual(await now(page), ['Forest Rain | DELL U2720Q 2 \u00b7 Playing']);
    await page.click('#wpStop');
    await nowIs(page, []);
    assert.deepEqual((await picks(page)).slice(1), [{ monitorId: LEFT.id, path: null }, { monitorId: null, path: null }]);
  });

  test('a page made anew shows what plays, also a copy in another library and one that is gone', async (t) => {
    const page = await withTwo(t, (w) => {
      const [a, b] = w.monitors.map((m) => m.id);
      w.choice.monitors = { [a]: 'E:\\Games\\steamapps\\workshop\\content\\431960\\1001', [b]: 'D:\\Clips\\Old <b>clip.mp4' };
      w.status.monitors = { [a]: { path: w.choice.monitors[a], state: 'playing', error: null }, [b]: { path: w.choice.monitors[b], state: 'playing', error: null } };
    });
    assert.deepEqual(await now(page), ['Forest Rain | DELL U2720Q 1 \u00b7 Playing', 'Old <b>clip.mp4 | DELL U2720Q 2 \u00b7 Playing']);
    assert.equal(await badge(page, 'Forest Rain'), 'Playing');
    await page.reload();
    await go(page, 'wallpapers');
    await nowIs(page, ['Forest Rain | DELL U2720Q 1 \u00b7 Playing', 'Old <b>clip.mp4 | DELL U2720Q 2 \u00b7 Playing']);
    assert.equal(await count(page, 'wallpapers_pick'), 0);
  });

  test('a monitor that is not connected', async (t) => {
    const page = await withTwo(t, (w) => {
      w.choice.monitors = { gone: w.items[1].path };
      w.status.monitors = { gone: { path: w.items[1].path, state: 'waiting', error: null } };
    });
    assert.deepEqual(await now(page), ['Forest Rain | Not connected']);
    assert.equal(await page.locator('.wp-card.on').count(), 0);
    await chip(page, 1);
    assert.deepEqual(await now(page), []);
    await chip(page, 0);
    await page.click('#wpStop');
    await nowIs(page, []);
    assert.deepEqual(await picks(page), [{ monitorId: null, path: null }]);
  });

  test('monitors come and go', async (t) => {
    const page = await withTwo(t);
    await chip(page, 2);
    await play(page, 'Neon Street');
    await state(page, 'playing');
    const asked = await count(page, 'wallpapers_get');
    await page.evaluate((m) => app.plug([m]), LEFT);
    await nowIs(page, ['Neon Street | Not connected']);
    assert.ok(!await page.isVisible('#wpMonitors'));
    await until(page, (n) => app.count('wallpapers_get') > n, asked);
    await page.evaluate((m) => app.plug(m), [LEFT, RIGHT, monitor(3, 'LG 27GP')]);
    await nowIs(page, ['Neon Street | Starting\u2026']); // it is the chosen one again
    assert.deepEqual(await page.locator('#wpMonitors button').allTextContents(), ['All monitors', 'DELL U2720Q 1main', 'DELL U2720Q 2', 'LG 27GP']);
  });

  test("one with trouble can't be clicked and says why", async (t) => {
    const page = await tab(t);
    const harbor = card(page, 'Lost Harbor');
    assert.equal(await harbor.locator('.wp-why').textContent(), 'A part of this one is missing. Steam may still be downloading it.');
    await harbor.locator('.wp-play').click({ force: true });
    await harbor.locator('.wp-play').focus(); // reachable, so that it is read out
    await page.keyboard.press('Enter');
    assert.equal(await harbor.locator('.wp-play').getAttribute('aria-disabled'), 'true');
    await card(page, 'Chess Game').locator('.wp-play').click({ force: true });
    await page.waitForTimeout(50);
    assert.equal(await count(page, 'wallpapers_pick'), 0);
  });

  test('the search takes words in any order', async (t) => {
    const page = await tab(t);
    await page.fill('#wpSearch', ' STREET neon ');
    assert.deepEqual(await titles(page), ['Neon Street']);
    await page.fill('#wpSearch', '<i>nope');
    assert.deepEqual(await titles(page), []);
    assert.equal(await text(page, '#wpEmpty'), 'Nothing here matches \u201c<i>nope\u201d.');
    await page.fill('#wpSearch', '');
    assert.equal((await titles(page)).length, 6);
    assert.ok(!await page.isVisible('#wpEmpty'));
  });

  // What My wallpapers can be filtered by. `null` is what isn't known of an item.
  const tagged = (w) => {
    const about = {
      'Forest Rain': { tags: ['Nature'], rating: 'Everyone', customizable: true, added: 300, updated: 10, size: 5 },
      'Neon Street': { tags: ['Cyberpunk', 'Relaxing'], rating: 'Questionable', customizable: false, added: 100, updated: 30, size: 50 },
      'Star Clock': { tags: ['Relaxing'], rating: 'Mature', customizable: null, added: 200, updated: 20, size: null },
      'Holiday & sea': { added: 400, updated: null, size: 7 },
    };
    for (const item of w.items) Object.assign(item, about[item.title]);
    w.items = w.items.filter((x) => about[x.title]);
    w.items.push(ownFile('C:\\Pictures\\Tulips.png', 'Tulips', 'image'));
  };
  const ALL = ['Forest Rain', 'Holiday & sea', 'Neon Street', 'Star Clock', 'Tulips'];

  test('My wallpapers is filtered by what the items say of themselves', async (t) => {
    const page = await tab(t, tagged);
    const side = '#wpSide';
    const click = (name, value) => box(page, side, name, value).click();
    assert.deepEqual(await page.locator(`${side} summary b`).allTextContents(), ['Show only', 'Type', 'Age rating', 'Genre']);
    assert.deepEqual(await page.locator(`${side} label`).allTextContents(),
      ['Customizable', 'Own files', 'Scene', 'Video', 'Web', 'Other', 'Everyone', 'Questionable', 'Mature']);
    // Everything that was subscribed to is shown at first, whatever its rating.
    assert.deepEqual(await titles(page), ALL);
    assert.deepEqual([await ticked(page, side, 'only'), await ticked(page, side, 'ratings')], [[], ['Everyone', 'Questionable', 'Mature']]);
    const shows = async (what, wanted) => assert.deepEqual(await titles(page), wanted, what);
    await click('types', 'Video');
    await shows('no videos', ['Forest Rain', 'Star Clock', 'Tulips']);
    await click('types', 'Other');
    await shows('no pictures either', ['Forest Rain', 'Star Clock']);
    await page.click(`${side} .wf-reset`);
    await shows('all again', ALL);
    // What isn't known isn't held against an item.
    await click('ratings', 'Mature');
    await click('ratings', 'Questionable');
    await shows('for everyone', ['Forest Rain', 'Holiday & sea', 'Tulips']);
    await click('ratings', 'Questionable');
    await click('ratings', 'Mature');
    await click('only', 'Customizable');
    await shows('customizable', ['Forest Rain', 'Star Clock']);
    await click('only', 'Customizable');
    await click('only', 'Own files');
    await shows('own files', ['Holiday & sea', 'Tulips']);
    await click('only', 'Own files');
    // Except under a wanted genre.
    await genre(page, side, 'Nature').click();
    await shows('Nature', ['Forest Rain']);
    await genre(page, side, 'Relaxing').click();
    await shows('Nature or Relaxing', ['Forest Rain', 'Neon Street', 'Star Clock']);
    await genre(page, side, 'Cyberpunk').click({ clickCount: 2 });
    await shows('any of several wanted, whatever is hidden', ['Forest Rain', 'Neon Street', 'Star Clock']);
    await genre(page, side, 'Nature').click();
    await genre(page, side, 'Nature').click();
    await shows('only Relaxing, without Cyberpunk', ['Star Clock']);
    await genre(page, side, 'Relaxing').click();
    await shows('hidden: Cyberpunk and Relaxing', ['Forest Rain', 'Holiday & sea', 'Tulips']);
    // The search is on top of that.
    await page.fill('#wpSearch', 'neon');
    assert.equal(await text(page, '#wpEmpty'), 'Nothing here matches \u201cneon\u201d with these filters.Reset filters');
    await page.click('#wpEmpty button');
    await shows('found', ['Neon Street']);
    await page.fill('#wpSearch', '');
    await click('types', 'Scene');
    await click('types', 'Video');
    await click('types', 'Web');
    await click('types', 'Other');
    assert.equal(await text(page, '#wpEmpty'), 'Nothing is chosen under \u201cType\u201d, so there is nothing to show.Reset filters');
    await page.click('#wpEmpty button');
    await shows('all at the end', ALL);
    assert.equal(await count(page, 'workshop_browse'), 0);
    assert.equal(await count(page, 'wallpapers_scan'), 0);
  });

  test('a type that is not known is not held against an item', async (t) => {
    // Of a preset without its base not even the type is known.
    const page = await tab(t, (w) => { tagged(w); w.items.find((x) => x.title === 'Star Clock').kind = 'unknown'; });
    await box(page, '#wpSide', 'types', 'Other').click();
    await box(page, '#wpSide', 'types', 'Web').click();
    assert.deepEqual(await titles(page), ['Forest Rain', 'Holiday & sea', 'Neon Street', 'Star Clock']);
  });

  test('My wallpapers is sorted, with what is not known at the end', async (t) => {
    const page = await tab(t, (w) => { tagged(w); w.items[0].trouble = 'It is gone.'; });
    assert.deepEqual(await page.locator('#wpSort option').allTextContents(), ['Name', 'Recently added', 'Recently updated', 'Largest']);
    assert.equal(await page.inputValue('#wpSort'), 'name');
    for (const [sort, wanted] of [['added', ['Holiday & sea', 'Star Clock', 'Neon Street', 'Tulips']], ['updated', ['Neon Street', 'Star Clock', 'Holiday & sea', 'Tulips']],
      ['size', ['Neon Street', 'Holiday & sea', 'Star Clock', 'Tulips']], ['name', ['Holiday & sea', 'Neon Street', 'Star Clock', 'Tulips']]]) {
      await page.selectOption('#wpSort', sort);
      assert.deepEqual(await titles(page), [...wanted, 'Forest Rain'], sort); // that one can't be played
    }
    assert.equal(await count(page, 'workshop_browse'), 0);
  });

  test('without files of its own the list says how to add some', async (t) => {
    const page = await tab(t, (w) => { w.items = w.items.filter((x) => x.workshop); w.choice.own = []; });
    await box(page, '#wpSide', 'only', 'Own files').click();
    assert.equal(await text(page, '#wpEmpty'), 'No files of your own yet. Click Add file to pick a video, picture or web page.Reset filters');
    await page.click('#wpEmpty button');
    assert.equal((await titles(page)).length, 5);
    // The keyboard doesn't get lost with the button.
    assert.notEqual(await page.evaluate(() => document.activeElement.tagName), 'BODY');
  });

  test('titles are text, not HTML', async (t) => {
    const evil = '"><img src=x onerror="window.hit=1"><script>window.hit=1</script>\' onfocus=\'window.hit=1';
    const page = await tab(t, (w, d) => {
      const title = '"><img src=x onerror="window.hit=1"><script>window.hit=1</script>\' onfocus=\'window.hit=1';
      w.items = [{ ...w.items[1], title }, { ...w.items[2], title, path: 'C:\\' + title + '.mp4', preview: 'C:\\" onerror="window.hit=1.png' },
        { ...w.items[3], title, trouble: title }];
      w.choice.own = [w.items[1].path];
      w.monitors = [{ ...w.monitors[0], name: title }, { id: title, name: 'B', primary: false }];
    });
    assert.deepEqual(await titles(page), [evil, evil, evil]);
    assert.equal(await text(page, '.wp-why'), evil);
    await page.locator('.wp-play').nth(1).click();
    await page.evaluate((e) => app.players('failed', e), evil);
    await until(page, () => document.querySelector('.wp-state').textContent.includes('Failed'));
    assert.deepEqual(await now(page), [`${evil} | All monitors \u00b7 Failed: ${evil}`]);
    await page.evaluate((e) => { app.rejects.wallpapers_pick = e; }, evil);
    await page.click('#wpStop');
    await until(page, () => $('#wpMsg').textContent.includes('<script>'));
    assert.equal(await page.evaluate(() => window.hit), undefined);
    assert.equal(await page.locator('#page-wallpapers script, #page-wallpapers img[src="x"], #page-wallpapers [onerror], #page-wallpapers [onfocus]').count(), 0);
  });

  test('no Wallpaper Engine: says what works without it', async (t) => {
    const page = await tab(t, (w) => { w.engine = false; w.items = []; w.choice.own = []; });
    assert.match(await text(page, '#wpNoEngine'), /Scenes need Wallpaper Engine, installed through Steam\. Your own videos, pictures and web pages work without it\./);
    assert.ok(await page.isVisible('#wpNoEngine'));
    // What works comes first, and nobody is sent to the Workshop for nothing.
    assert.match(await text(page, '#wpEmpty'), /^No wallpapers yetClick Add file.*Steam Workshop need Wallpaper Engine.*Browse Workshop\.$/);
    const none = await tab(t, (w) => { w.items = []; w.choice.own = []; });
    assert.match(await text(none, '#wpEmpty'), /^No wallpapers yetClick the ones you like under Browse Workshop\. .*Add file/);
    assert.doesNotMatch(await text(none, '#wpEmpty'), /Rescan|Subscribe/);
    const has = await tab(t);
    assert.ok(!await has.isVisible('#wpNoEngine'));
    assert.ok(!await has.isVisible('#wpNoPlayer'));
    assert.ok(!await has.isVisible('#wpEngineRuns'));
  });

  test('Wallpaper Engine is running: says to quit it', async (t) => {
    const page = await tab(t, (w) => { w.engineRunning = true; });
    assert.ok(await page.isVisible('#wpEngineRuns'));
    assert.match(await text(page, '#wpEngineRuns'), /both would draw on the desktop.*quit Wallpaper Engine/is);
    // Seen again when the user is back in this window.
    await page.evaluate(() => { app.data.wallpapers.engineRunning = false; window.dispatchEvent(new Event('focus')); });
    await until(page, () => $('#wpEngineRuns').hidden);
  });

  test('the player is missing: says to install RGB Studio again', async (t) => {
    const page = await tab(t, (w) => { w.installed = false; });
    assert.ok(await page.isVisible('#wpNoPlayer'));
    assert.match(await text(page, '#wpNoPlayer'), /wallpaper player is missing.*install RGB Studio again/is);
  });

  test('volume, mute, frame rate, startup, pause and graphics memory are sent', async (t) => {
    const page = await tab(t);
    // All in one bar, below everything else, and each with its full meaning.
    const bar = await page.locator('#wpSettings').boundingBox();
    assert.ok(bar.height <= 82, `${bar.height} high`);
    assert.deepEqual(await page.locator('#wpSettings label[for]').evaluateAll((all) => all.map((l) => [l.textContent, l.title])), [['Volume', ''], ['Mute', ''],
      ['Show at startup', 'Show again when RGB Studio starts'], ['Pause when covered', 'Pause while an app is fullscreen or maximized'], ['Free graphics memory while paused', FREE]]);
    const shown = () => page.evaluate(() => [wpVolume.value, wpVolumeText.textContent, wpMuted.checked, document.querySelector('#wpFps .on').textContent, wpPause.checked, wpStartup.checked, wpFree.checked]);
    assert.deepEqual(await shown(), ['50', '50%', true, '30', true, true, false]);
    await flip(page, '#wpFree');
    await slide(page, '#wpVolume', [51, 60, 72]);
    await until(page, () => app.data.wallpapers.choice.volume === 72);
    await flip(page, '#wpMuted');
    await page.click('#wpFps button[data-v="60"]');
    await flip(page, '#wpPause');
    await flip(page, '#wpStartup');
    await until(page, () => app.count('wallpapers_set') >= 6);
    const sent = (await calls(page, 'wallpapers_set')).map((a) => a.partial);
    assert.deepEqual(sent.filter((p) => 'volume' in p).at(-1), { volume: 72 });
    assert.deepEqual(sent.filter((p) => !('volume' in p)), [{ freeMemory: true }, { muted: false }, { fps: 60 }, { pause: false }, { atStartup: false }]);
    assert.deepEqual(await shown(), ['72', '72%', false, '60', false, false, true]);
    assert.equal(await count(page, 'settings_set'), 0);
    await page.reload();
    await go(page, 'wallpapers');
    await page.waitForSelector('.wp-card');
    assert.deepEqual(await shown(), ['50', '50%', true, '30', true, true, false]); // the stand-in is new as well
  });

  test('that the graphics memory is freed belongs to the pause', async (t) => {
    const page = await tab(t, (w) => Object.assign(w.choice, { pause: false, freeMemory: true }));
    const free = () => page.evaluate(() => { const one = wpFree.closest('.one'); return [wpFree.checked, wpFree.disabled, one.classList.contains('off'), wpFree.title, getComputedStyle(one).opacity < 1]; });
    // Still to be seen as it is, but it does next to nothing.
    assert.deepEqual(await free(), [true, false, true, 'This needs \u201cPause when covered\u201d. ' + FREE, true]);
    await flip(page, '#wpPause');
    assert.deepEqual(await free(), [true, false, false, FREE, false]);
  });

  test('the volume can be set exactly in a narrow window too', async (t) => {
    const page = await tab(t, null, { viewport: { width: 760, height: 800 } });
    const [slider, bar] = [await page.locator('#wpVolume').boundingBox(), await page.locator('#wpSettings').boundingBox()];
    assert.ok(slider.width >= 220, `${slider.width} wide`);
    assert.ok(bar.height <= 125, `${bar.height} high`);
  });

  test('an answer does not move a slider that is being dragged, and a refused value goes back', async (t) => {
    const page = await tab(t);
    await page.evaluate(() => { app.delay('wallpapers_get'); window.dispatchEvent(new Event('focus')); });
    await until(page, () => app.count('wallpapers_get') === 2);
    await page.evaluate(() => { wpVolume.value = 80; wpVolume.dispatchEvent(new Event('input', { bubbles: true })); });
    await until(page, () => app.data.wallpapers.choice.volume === 80);
    await page.evaluate(() => app.arrive('wallpapers_get')); // still says 50
    await page.waitForTimeout(50);
    assert.equal(await page.inputValue('#wpVolume'), '80');
    // The app hasn't even got this one when it answers.
    await page.evaluate(() => {
      app.hold('wallpapers_set');
      wpVolume.value = 90;
      wpVolume.dispatchEvent(new Event('input', { bubbles: true }));
      window.dispatchEvent(new Event('focus'));
    });
    await until(page, () => app.count('wallpapers_get') === 3);
    await page.waitForTimeout(50);
    assert.equal(await page.inputValue('#wpVolume'), '90');
    await page.evaluate(() => app.release('wallpapers_set'));
    await until(page, () => app.data.wallpapers.choice.volume === 90);
    await page.evaluate(() => { app.rejects.wallpapers_set = 'The disk is full.'; });
    await flip(page, '#wpMuted');
    await until(page, () => $('#wpMsg').textContent === 'The disk is full.');
    await until(page, () => wpMuted.checked);
    assert.equal(await page.getAttribute('#wpMsg', 'class'), 'msg err');
  });

  test('a slider in the hand stays there, also when its value was refused', async (t) => {
    const page = await tab(t);
    await page.evaluate(() => { app.rejects.wallpapers_set = 'The disk is full.'; });
    const box = await page.locator('#wpVolume').boundingBox();
    const at = (part) => [box.x + box.width * part, box.y + box.height / 2];
    await page.mouse.move(...at(0.5));
    await page.mouse.down();
    await page.mouse.move(...at(0.8), { steps: 4 });
    await until(page, () => $('#wpMsg').textContent === 'The disk is full.' && app.count('wallpapers_get') > 1);
    await page.waitForTimeout(50);
    const held = +await page.inputValue('#wpVolume');
    assert.ok(held > 70, String(held));
    assert.equal(await text(page, '#wpVolumeText'), held + '%');
    await page.mouse.up();
    await until(page, () => wpVolume.value === '50' && wpVolumeText.textContent === '50%');
  });

  test('a failure shows its reason', async (t) => {
    const page = await withTwo(t);
    await play(page, 'Forest Rain');
    await nowIs(page, ['Forest Rain | All monitors \u00b7 Starting\u2026']);
    await state(page, 'failed', 'The wallpaper player stopped (code 7).', RIGHT.id);
    await state(page, 'playing', null, LEFT.id);
    assert.deepEqual(await now(page), ['Forest Rain | DELL U2720Q 1 \u00b7 Playing', 'Forest Rain | DELL U2720Q 2 \u00b7 Failed: The wallpaper player stopped (code 7).']);
    assert.equal(await badge(page, 'Forest Rain'), 'Failed');
    // Only where it failed is it tried again. That is seen before the app has answered.
    await page.evaluate(() => app.hold('wallpapers_pick'));
    await page.click('.wp-now-row .wp-again');
    assert.match((await now(page))[1], /Starting\u2026$/);
    await page.evaluate(() => app.release('wallpapers_pick'));
    await nowIs(page, ['Forest Rain | DELL U2720Q 1 \u00b7 Playing', 'Forest Rain | DELL U2720Q 2 \u00b7 Starting\u2026']);
    assert.deepEqual((await picks(page)).at(-1), { monitorId: RIGHT.id, path: RAIN });
    // The app refuses one: the page says so, and shows what is there.
    await page.evaluate(() => { app.rejects.wallpapers_pick = 'This one is gone, or its drive is.'; });
    await play(page, 'Neon Street');
    await until(page, () => $('#wpMsg').textContent === 'Could not play Neon Street: This one is gone, or its drive is.');
    assert.equal(await page.getAttribute('#wpMsg', 'class'), 'msg err');
    await nowIs(page, ['Forest Rain | DELL U2720Q 1 \u00b7 Playing', 'Forest Rain | DELL U2720Q 2 \u00b7 Starting\u2026']);
  });

  test('events that come long after the answer', async (t) => {
    const page = await withTwo(t);
    await page.evaluate(() => { app.slow = true; });
    const answered = async (n) => { await until(page, (k) => app.count('wallpapers_get') === k, n); await page.waitForTimeout(50); };
    await play(page, 'Forest Rain');
    await answered(2);
    assert.deepEqual(await now(page), ['Forest Rain | All monitors \u00b7 Starting\u2026']);
    await state(page, 'playing');
    assert.deepEqual(await now(page), ['Forest Rain | All monitors \u00b7 Playing']);
    // Another one: the app still says that the old one plays.
    await play(page, 'Neon Street');
    await answered(3);
    assert.deepEqual(await now(page), ['Neon Street | All monitors \u00b7 Starting\u2026']);
    await state(page, 'failed', 'It broke.');
    assert.deepEqual(await now(page), ['Neon Street | All monitors \u00b7 Failed: It broke.']);
    // Try again: the app still says that it has failed, and says so once more for the other monitor.
    await page.click('.wp-again');
    await answered(4);
    assert.deepEqual(await now(page), ['Neon Street | All monitors \u00b7 Starting\u2026']);
    await emit(page, 'wallpapers-status', await page.evaluate(() => app.data.wallpapers.status));
    assert.deepEqual(await now(page), ['Neon Street | All monitors \u00b7 Starting\u2026']);
    await page.evaluate(() => app.follow());
    await state(page, 'failed', 'It broke.');
    assert.deepEqual(await now(page), ['Neon Street | All monitors \u00b7 Failed: It broke.']);
    // A refused one has still failed.
    await page.evaluate(() => { app.rejects.wallpapers_pick = 'It is gone.'; });
    await page.click('.wp-again');
    await until(page, () => $('#wpMsg').textContent.endsWith('It is gone.'));
    await nowIs(page, ['Neon Street | All monitors \u00b7 Failed: It broke.']);
  });

  test('Try again and Stop keep the keyboard on what plays', async (t) => {
    const page = await tab(t);
    await play(page, 'Forest Rain');
    await state(page, 'failed', 'It broke.');
    await page.focus('.wp-again');
    await page.keyboard.press('Enter');
    await nowIs(page, ['Forest Rain | Starting\u2026']);
    assert.equal(await page.evaluate(() => document.activeElement.id), 'wpStop');
    await page.keyboard.press('Enter');
    await nowIs(page, []);
    await page.waitForTimeout(50);
    assert.equal(await page.evaluate(() => document.activeElement.id), 'wpNowRows');
    // What happens by itself doesn't take the focus.
    await play(page, 'Forest Rain');
    await page.focus('#wpSearch');
    await state(page, 'failed', 'It broke.');
    assert.equal(await page.evaluate(() => document.activeElement.id), 'wpSearch');
  });

  test('a change by itself keeps the focus on Try again, and never puts it on Stop', async (t) => {
    const page = await withTwo(t);
    // Which button has the focus: its row's text, or its id.
    const focus = () => page.evaluate(() => {
      const el = document.activeElement;
      return el.matches('.wp-again') ? 'again: ' + el.closest('.wp-now-row').querySelector('.wp-state').textContent : el.id;
    });
    await play(page, 'Forest Rain');
    await state(page, 'failed', 'It broke.', LEFT.id);
    await page.focus('.wp-again');
    await state(page, 'playing', null, RIGHT.id);
    assert.equal(await focus(), 'again: DELL U2720Q 1 \u00b7 Failed: It broke.');
    // Both the same: one row for them, and two again.
    await state(page, 'failed', 'It broke.', RIGHT.id);
    assert.equal(await focus(), 'again: All monitors \u00b7 Failed: It broke.');
    await state(page, 'failed', 'Another reason.', RIGHT.id);
    assert.equal(await focus(), 'again: DELL U2720Q 1 \u00b7 Failed: It broke.');
    // Its own button goes away, the other monitor's stays: that one isn't meant.
    await state(page, 'playing', null, LEFT.id);
    assert.equal(await focus(), 'wpNowRows');
    await page.keyboard.press('Enter');
    assert.equal(await count(page, 'wallpapers_pick'), 1);
    // The user's own click: to the button beside it.
    await page.focus('.wp-again');
    await page.keyboard.press('Enter');
    assert.equal(await focus(), 'wpStop');
    assert.deepEqual((await picks(page)).at(-1), { monitorId: RIGHT.id, path: RAIN });
  });

  test('Starting does not stay when the app has nothing new to say', async (t) => {
    const page = await tab(t);
    await play(page, 'Forest Rain');
    await state(page, 'failed', 'It broke.');
    await page.clock.install();
    await page.evaluate(() => { app.slow = true; }); // and it never follows
    await page.click('.wp-again');
    await until(page, () => app.count('wallpapers_get') === 3);
    await page.clock.fastForward(3000);
    assert.deepEqual(await now(page), ['Forest Rain | Starting\u2026']);
    // Clicked once more: the time of the first click doesn't count for this one.
    await play(page, 'Forest Rain');
    await until(page, () => app.count('wallpapers_get') === 4);
    await page.clock.fastForward(3000);
    assert.deepEqual(await now(page), ['Forest Rain | Starting\u2026']);
    assert.equal(await count(page, 'wallpapers_get'), 4);
    await page.clock.fastForward(3000);
    await nowIs(page, ['Forest Rain | Failed: It broke.']);
    assert.equal(await count(page, 'wallpapers_get'), 5);
    // One that did follow isn't asked for again.
    await page.evaluate(() => { app.slow = false; });
    await page.click('.wp-again');
    await until(page, () => app.count('wallpapers_get') === 6);
    await state(page, 'playing');
    await page.clock.fastForward(6000);
    assert.equal(await count(page, 'wallpapers_get'), 6);
  });

  test('a long reason leaves room for the other monitors', async (t) => {
    const page = await withTwo(t, null, { viewport: { width: 800, height: 600 } });
    const reason = 'It broke in a long way. '.repeat(13).slice(0, 300);
    await play(page, 'Forest Rain');
    await state(page, 'playing');
    await state(page, 'failed', reason, LEFT.id);
    const line = page.locator('.wp-now-row .wp-state').first();
    assert.ok((await line.boundingBox()).height < 65);
    assert.ok((await line.getAttribute('title')).includes(reason));
    assert.ok(await page.evaluate(() => wpNowRows.scrollHeight <= wpNowRows.clientHeight)); // the other one is in view
  });

  test('a click is seen at once, whatever comes in meanwhile', async (t) => {
    const page = await tab(t);
    await play(page, 'Forest Rain');
    await state(page, 'playing');
    await page.evaluate(() => app.hold('wallpapers_pick'));
    await play(page, 'Neon Street');
    await play(page, 'Star Clock');
    assert.equal(await badge(page, 'Star Clock'), 'Starting\u2026');
    // The old one still plays, and an answer that doesn't know the click comes in.
    await state(page, 'playing');
    await page.evaluate(() => window.dispatchEvent(new Event('focus')));
    await page.waitForTimeout(50);
    assert.deepEqual(await now(page), ['Star Clock | Starting\u2026']);
    await page.evaluate(() => app.release('wallpapers_pick'));
    await until(page, () => Object.values(app.data.wallpapers.status.monitors)[0].path.endsWith('1003'));
    await state(page, 'playing');
    await nowIs(page, ['Star Clock | Playing']);
    assert.deepEqual(await page.locator('.wp-card.on .wp-title').allTextContents(), ['Star Clock']);
  });

  test('an old answer does not win over a newer one or an event', async (t) => {
    const page = await tab(t);
    await page.evaluate(() => { app.delay('wallpapers_get'); window.dispatchEvent(new Event('focus')); }); // nothing plays
    await until(page, () => app.count('wallpapers_get') === 2);
    await page.evaluate(() => { const late = app.late.wallpapers_get; delete app.late.wallpapers_get; window.arrive = () => late.forEach((go) => go()); });
    await play(page, 'Forest Rain');
    await until(page, () => app.count('wallpapers_get') === 3);
    await state(page, 'playing');
    await nowIs(page, ['Forest Rain | Playing']);
    await page.evaluate(() => window.arrive());
    await page.waitForTimeout(50);
    assert.deepEqual(await now(page), ['Forest Rain | Playing']);

    // Two answers in the wrong order, and nothing else has happened.
    await page.evaluate(() => {
      app.data.wallpapers.engineRunning = true;
      app.delay('wallpapers_get');
      window.dispatchEvent(new Event('focus'));
    });
    await page.waitForTimeout(50);
    await page.evaluate(() => {
      const late = app.late.wallpapers_get;
      delete app.late.wallpapers_get;
      window.arrive = () => late.forEach((go) => go());
      app.data.wallpapers.engineRunning = false;
      window.dispatchEvent(new Event('focus'));
    });
    await page.waitForTimeout(50);
    await page.evaluate(() => window.arrive());
    await page.waitForTimeout(50);
    assert.ok(!await page.isVisible('#wpEngineRuns'));

    // One event before the tab's first answer.
    const slow = await open(t, { change: (d) => {
      const w = d.wallpapers, id = w.monitors[0].id;
      w.choice.monitors[id] = w.items[1].path;
      w.status.monitors[id] = { path: w.items[1].path, state: 'waiting', error: null };
    } });
    await slow.evaluate(() => app.delay('wallpapers_get'));
    await go(slow, 'wallpapers');
    await until(slow, () => app.count('wallpapers_get') === 1);
    assert.ok(await slow.isVisible('#wpEmpty'));
    assert.equal(await text(slow, '#wpEmpty'), 'Looking for your wallpapers\u2026');
    await state(slow, 'playing');
    await slow.evaluate(() => app.arrive('wallpapers_get'));
    await nowIs(slow, ['Forest Rain | Playing']);
  });

  test('what the app plays without the page is asked for', async (t) => {
    const page = await tab(t);
    await page.evaluate((path) => {
      const w = app.data.wallpapers, id = w.monitors[0].id;
      w.choice.monitors[id] = path;
      w.status.monitors[id] = { path, state: 'playing', error: null };
      app.emit('wallpapers-status', w.status);
    }, NEON);
    await nowIs(page, ['Neon Street | Playing']);
  });

  test('Rescan keeps the list and its place until the new one is there', async (t) => {
    const many = (w) => { w.items = Array.from({ length: 60 }, (_, i) => ({ ...w.items[1], path: w.items[1].path + i, title: 'Item ' + (100 + i) })); };
    const page = await tab(t, many);
    await page.evaluate(() => {
      const w = app.data.wallpapers;
      w.found = [...w.items.filter((x) => x.title !== 'Item 101'), { ...w.items[0], path: 'C:\\new.mp4', title: 'Item 999' }];
      app.hold('wallpapers_scan');
      document.querySelector('#wpGrid').scrollTop = 700;
    });
    await page.click('#wpRescan');
    assert.ok(await page.isDisabled('#wpRescan'));
    assert.equal(await text(page, '#wpRescan'), 'Looking\u2026');
    assert.equal(await page.locator('.wp-card').count(), 60);
    await page.evaluate(() => app.release('wallpapers_scan'));
    await until(page, () => !$('#wpRescan').disabled);
    assert.equal(await text(page, '#wpRescan'), 'Rescan');
    const all = await titles(page);
    assert.ok(all.includes('Item 999') && !all.includes('Item 101'));
    assert.equal(await page.evaluate(() => document.querySelector('#wpGrid').scrollTop), 700);
    // One that fails leaves the list as it was.
    await page.evaluate(() => { app.rejects.wallpapers_scan = 'It broke.'; });
    await page.click('#wpRescan');
    await until(page, () => $('#wpMsg').textContent === 'Could not look for wallpapers: It broke.');
    assert.equal(await page.locator('.wp-card').count(), 60);
    assert.ok(await page.isEnabled('#wpRescan'));
  });

  test('a later visit shows the list at once and looks for new ones behind it', async (t) => {
    const page = await tab(t, (w) => { w.items = Array.from({ length: 60 }, (_, i) => ({ ...w.items[1], path: w.items[1].path + i, title: 'Item ' + (100 + i) })); });
    const leave = () => go(page, 'devices');
    await page.evaluate((own) => {
      const w = app.data.wallpapers;
      Object.assign(w, { age: 59, found: [{ ...w.items[0], path: own, title: 'Item 001' }, ...w.items] });
      app.hold('wallpapers_scan');
    }, OWN);
    await leave();
    await go(page, 'wallpapers');
    await until(page, () => app.count('wallpapers_get') === 2);
    await page.waitForTimeout(50);
    assert.equal(await count(page, 'wallpapers_scan'), 0); // less than a minute ago

    await leave();
    await page.evaluate(() => { app.data.wallpapers.age = 60; });
    await go(page, 'wallpapers');
    await until(page, () => app.count('wallpapers_scan') === 1);
    assert.equal(await page.locator('.wp-card').count(), 60);
    assert.equal(await text(page, '#wpRescan'), 'Rescan');
    assert.ok(await page.isEnabled('#wpRescan'));
    // Meanwhile the user goes on.
    await page.fill('#wpSearch', 'item');
    await page.evaluate(() => { document.querySelector('#wpGrid').scrollTop = 700; });
    await until(page, () => document.querySelectorAll('.wp-card img').length > 20);
    await page.evaluate(() => {
      document.querySelectorAll('.wp-play')[30].focus({ preventScroll: true });
      window.before = { focus: document.activeElement, pictures: [...document.querySelectorAll('.wp-card img')] };
      // Coming back to the window doesn't look a second time.
      window.dispatchEvent(new Event('focus'));
    });
    await until(page, () => app.count('wallpapers_get') === 4);
    await page.evaluate(() => app.release('wallpapers_scan'));
    await until(page, () => document.querySelectorAll('.wp-card').length === 61);
    assert.equal((await titles(page))[0], 'Item 001');
    assert.deepEqual(await page.evaluate(() => [document.activeElement === before.focus, before.pictures.every((p) => p.isConnected),
      document.querySelector('#wpGrid').scrollTop, document.querySelector('#wpSearch').value]), [true, true, 700, 'item']);
    await page.evaluate(() => window.dispatchEvent(new Event('focus')));
    await until(page, () => app.count('wallpapers_get') === 5);
    await page.waitForTimeout(50);
    assert.equal(await count(page, 'wallpapers_scan'), 1);

    // Nobody has asked for it, so nobody is told that it failed. The window can
    // have been away too.
    await page.evaluate(() => { app.data.wallpapers.age = 3600; app.rejects.wallpapers_scan = 'It broke.'; window.dispatchEvent(new Event('focus')); });
    await until(page, () => app.count('wallpapers_scan') === 2);
    await page.waitForTimeout(50);
    assert.equal(await text(page, '#wpMsg'), '');
    assert.equal(await page.locator('.wp-card').count(), 61);
  });

  test('an answer from before a Rescan does not bring the old list back', async (t) => {
    const page = await tab(t, (w) => { w.found = [w.items[1]]; });
    await page.evaluate(() => { app.hold('wallpapers_scan'); });
    await page.click('#wpRescan');
    await page.evaluate(() => { app.delay('wallpapers_get'); window.dispatchEvent(new Event('focus')); }); // asked later, answered with the old list
    await until(page, () => app.count('wallpapers_get') === 2);
    await page.evaluate(() => app.release('wallpapers_scan'));
    await until(page, () => document.querySelectorAll('.wp-card').length === 1);
    await page.evaluate(() => app.arrive('wallpapers_get'));
    await page.waitForTimeout(50);
    assert.deepEqual(await titles(page), ['Forest Rain']);
  });

  test('a file added during a Rescan stays, and what that has found is shown too', async (t) => {
    const page = await tab(t, (w) => { w.chosen = ['C:\\Videos\\City lights.mp4']; });
    await page.evaluate(() => app.delay('wallpapers_scan')); // it was looked before the file was added
    await page.click('#wpRescan');
    await page.click('#wpAdd');
    await until(page, () => $('#wpMsg').textContent === 'Added City lights.mp4.');
    await page.evaluate(() => app.arrive('wallpapers_scan'));
    await until(page, () => !$('#wpRescan').disabled);
    assert.ok((await titles(page)).includes('City lights'));
    // The same with a removed one.
    await page.evaluate(() => app.delay('wallpapers_scan'));
    await page.click('#wpRescan');
    await card(page, 'City lights').locator('.wp-remove').click();
    await until(page, () => /still on your disk/.test($('#wpMsg').textContent));
    await page.evaluate(() => app.arrive('wallpapers_scan'));
    await until(page, () => !$('#wpRescan').disabled);
    assert.ok(!(await titles(page)).includes('City lights'));
    // Canceled: then only the Rescan has news.
    await page.evaluate(() => { app.data.wallpapers.found = [app.data.wallpapers.items[1]]; app.hold('wallpapers_scan'); });
    await page.click('#wpRescan');
    await page.click('#wpAdd');
    await until(page, () => !$('#wpAdd').disabled);
    await page.evaluate(() => app.release('wallpapers_scan'));
    await until(page, () => document.querySelectorAll('.wp-card').length === 1);
  });

  test('an old question that fails late is passed over, a Rescan is not', async (t) => {
    const page = await tab(t);
    const late = (cmd, ask) => page.evaluate(([c, a]) => {
      app.hold(c);
      if (a) document.querySelector(a).click(); else window.dispatchEvent(new Event('focus'));
      return new Promise((go) => setTimeout(() => {
        const waiting = app.held[c];
        delete app.held[c];
        window.fail = () => { app.rejects[c] = 'It broke.'; waiting.forEach((w) => w()); setTimeout(() => { delete app.rejects[c]; }, 20); };
        window.dispatchEvent(new Event('focus'));
        go();
      }, 20));
    }, [cmd, ask]);
    await late('wallpapers_get');
    await until(page, () => app.count('wallpapers_get') === 3);
    await page.waitForTimeout(50);
    await page.evaluate(() => window.fail());
    await page.waitForTimeout(50);
    assert.equal(await text(page, '#wpMsg'), '');
    await late('wallpapers_scan', '#wpRescan');
    await page.waitForTimeout(50);
    await page.evaluate(() => window.fail());
    await until(page, () => $('#wpMsg').textContent === 'Could not look for wallpapers: It broke.');
  });

  test('a first look that fails says so, and Rescan tries again', async (t) => {
    const page = await open(t);
    await page.evaluate(() => { app.rejects.wallpapers_get = 'It broke.'; });
    await go(page, 'wallpapers');
    await until(page, () => $('#wpMsg').textContent === 'Could not look for wallpapers: It broke.');
    assert.ok(!await page.isVisible('#wpEmpty'));
    await page.click('#wpRescan');
    await page.waitForSelector('.wp-card');
    assert.equal(await text(page, '#wpMsg'), '');
  });

  test('the filters can be used although the wallpapers can not be read', async (t) => {
    const page = await tab(t, (w, d) => { w.unreadable = 'It broke.'; d.settings.wallpaperFilters = { browse: { types: ['Scene'] } }; }, { waits: false });
    await until(page, () => $('#wpMsg').textContent === 'Could not look for wallpapers: It broke.');
    assert.deepEqual(await ticked(page, '#wpSide', 'types'), ['Scene', 'Video', 'Web', 'Other']);
    await page.click('#wpView button[data-v="browse"]');
    assert.deepEqual(await ticked(page, '#wbSide', 'types'), ['Scene']);
    assert.equal(await text(page, '#wbFold'), 'Filters 2 changed');
    await until(page, () => { const all = app.sent('workshop_browse'); return all.length && (all.at(-1).query.types || []).join() === 'Scene'; });
    await page.click('#wbSide .wf-reset');
    await until(page, () => !app.sent('workshop_browse').at(-1).query.types);
    assert.deepEqual(await ticked(page, '#wbSide', 'types'), ['Scene', 'Video', 'Web']);
  });

  test('own files are added and taken out again', async (t) => {
    const page = await tab(t, (w) => { w.chosen = ['C:\\Videos\\City lights.mp4']; });
    await page.evaluate(() => app.hold('wallpapers_add'));
    await page.click('#wpAdd');
    assert.ok(await page.isDisabled('#wpAdd'));
    await page.evaluate(() => app.release('wallpapers_add'));
    await until(page, () => document.querySelectorAll('.wp-card').length === 7);
    assert.ok(await page.isEnabled('#wpAdd'));
    assert.equal(await text(page, '#wpMsg'), 'Added City lights.mp4.');
    // Canceled: nothing to say.
    await page.click('#wpAdd');
    await until(page, () => !$('#wpAdd').disabled && $('#wpMsg').textContent === '');
    await page.evaluate(() => { app.rejects.wallpapers_add = 'odd.mp4: It is broken.'; });
    await page.click('#wpAdd');
    await until(page, () => $('#wpMsg').textContent === 'odd.mp4: It is broken.');

    // Only the files the user added have the button.
    assert.equal(await page.locator('.wp-remove').count(), 2);
    const remove = card(page, 'Holiday & sea').locator('.wp-remove');
    assert.equal(await remove.getAttribute('aria-label'), 'Remove Holiday & sea from the list');
    assert.match(await remove.getAttribute('title'), /The file stays on your disk/);
    await page.evaluate(() => app.hold('wallpapers_remove'));
    await remove.click();
    const going = () => page.locator('.wp-card.going .wp-title').allTextContents();
    assert.deepEqual(await going(), ['Holiday & sea']);
    assert.equal(await remove.getAttribute('aria-disabled'), 'true');
    await page.evaluate(() => app.release('wallpapers_remove'));
    await until(page, () => document.querySelectorAll('.wp-card').length === 6);
    assert.deepEqual(await calls(page, 'wallpapers_remove'), [{ path: OWN }]);
    assert.equal(await count(page, 'wallpapers_pick'), 0);
    assert.match(await text(page, '#wpMsg'), /still on your disk/);
    await page.evaluate(() => { app.rejects.wallpapers_remove = 'The disk is full.'; });
    await card(page, 'City lights').locator('.wp-remove').click();
    await until(page, () => $('#wpMsg').textContent === 'The disk is full.');
    assert.ok(await card(page, 'City lights').locator('.wp-remove').isEnabled());
    assert.deepEqual(await going(), []);
  });

  test('300 items stay quick', async (t) => {
    const page = await open(t, { change: (d) => {
      const w = d.wallpapers;
      w.items = Array.from({ length: 300 }, (_, i) => ({ ...w.items[1], path: w.items[1].path + '0' + i, title: 'Item ' + (1000 + i), preview: `D:\\p\\${i}.gif` }));
    } });
    const asked = [];
    page.on('request', (r) => { if (r.url().startsWith('http://asset.localhost/D')) asked.push(r.url()); });
    await label(page, CONNECTED);
    await go(page, 'wallpapers');
    await page.waitForSelector('.wp-card img');
    await page.waitForTimeout(200);
    assert.equal(await page.locator('.wp-card').count(), 300);
    const first = asked.length;
    assert.ok(first >= 5 && first < 60, `${first} pictures`);
    // The last ones only when they are seen.
    await page.evaluate(() => { document.querySelector('#wpGrid').scrollTop = 1e6; });
    await until(page, () => [...document.querySelectorAll('.wp-card')].at(-1).querySelector('img'));
    await page.waitForTimeout(100);
    assert.ok(asked.length < first + 60, `${asked.length} pictures`);
    // A change of what plays leaves the cards alone.
    const same = await page.evaluate(() => {
      const cards = [...document.querySelectorAll('.wp-card')];
      app.players('playing');
      return [...document.querySelectorAll('.wp-card')].every((c, i) => c === cards[i]);
    });
    assert.ok(same);
    const took = await page.evaluate(() => {
      const start = performance.now();
      for (const q of ['1', '12', '123', '']) { wpSearch.value = q; wpSearch.dispatchEvent(new Event('input', { bubbles: true })); }
      return performance.now() - start;
    });
    assert.ok(took < 500, `${took} ms`);
  });

  // ---- Browse Workshop ----
  describe('browsing the Workshop', () => {
    const TOO_MANY = 'Steam says there were too many requests. Try again in a minute.';
    const DIFFERENT = "Steam's Workshop page isn't what RGB Studio expects, so it can't be shown here.";
    const view = (page, v) => page.click(`#wpView button[data-v="${v}"]`);
    // A card that has just come up takes no click.
    const calm = (page) => page.waitForTimeout(650);
    // Opens the view, and waits for its first cards or for what it says instead.
    // A picture that is given back while it still loads is broken off.
    async function browse(t, change, more) {
      const page = await tab(t, (w, d) => change && change(d.steam, w, d), { expected: ['failed: https://images.steamusercontent.com/'], ...more });
      await view(page, 'browse');
      await until(page, () => document.querySelector('#wbGrid .wp-card') || app.held.workshop_browse || app.late.workshop_browse
        || (document.querySelector('#wbFoot').textContent && !/^Loading/.test(document.querySelector('#wbFoot').textContent)));
      await calm(page);
      return page;
    }
    const asked = async (page) => (await calls(page, 'workshop_browse')).map((c) => c.query);
    const opened = async (page) => (await calls(page, 'workshop_open')).map((c) => c.id);
    const subscribed = async (page) => (await calls(page, 'workshop_subscribe')).map((c) => c.id);
    // What becomes of what was clicked.
    const goes = (page, ...args) => page.evaluate((a) => app.goes(...a), args);
    const CLOSED = "Steam isn't running.", INSTEAD = ' Press Subscribe in Steam instead.';
    // Subscribing fails, so the item is opened in Steam, and may come from there.
    const opens = async (page, title, id) => {
      await item(page, title).locator('.wp-play').click();
      await badgeIs(page, title, 'Subscribing\u2026');
      await goes(page, id, 'failed', { why: CLOSED });
      await badgeIs(page, title, 'Waiting for Steam');
    };
    const found = (page) => page.locator('#wbGrid .wp-title').allTextContents();
    const item = (page, title) => page.locator('#wbGrid .wp-card', { has: page.locator('.wp-title', { hasText: new RegExp(`^${title}$`) }) });
    const foot = (page) => text(page, '#wbFoot');
    const cards = (page, n) => until(page, (m) => document.querySelectorAll('#wbGrid .wp-card').length === m, n);
    const footIs = (page, start) => until(page, (s) => document.querySelector('#wbFoot').textContent.startsWith(s), start);
    // Why it can't be played or didn't come, by its card. '' if that says nothing.
    const whyIs = (page, title, wanted) => until(page, ([name, w]) => {
      const card = [...document.querySelectorAll('#wbGrid .wp-card')].find((c) => c.querySelector('.wp-title').textContent === name);
      return !!card && [...card.querySelectorAll('.wp-why')].map((x) => x.textContent).join(' | ') === w;
    }, [title, wanted]);
    const NOT_YET = "Steam hasn't downloaded it so far. Click to try again.", NO_BASE = "The wallpaper this preset is based on isn't installed.";
    const NO_ENGINE = 'Needs Wallpaper Engine installed through Steam';
    const SHOW = 'Show the one it needs', BASE = '700700';
    // The user comes back to the window, and the library is looked through anew.
    const lookAgain = async (page) => {
      const before = await count(page, 'wallpapers_scan');
      await page.evaluate(() => { app.data.wallpapers.age = 60; window.dispatchEvent(new Event('focus')); });
      await until(page, (n) => app.count('wallpapers_scan') > n, before);
      await settled(page);
    };
    const badgeIs = (page, title, wanted) => until(page, ([name, w]) => {
      const card = [...document.querySelectorAll('#wbGrid .wp-card')].find((c) => c.querySelector('.wp-title').textContent === name);
      return !!card && ((card.querySelector('.wp-badge') || {}).textContent || null) === w;
    }, [title, wanted]);
    const scroll = (page, top) => page.evaluate((y) => { document.querySelector('#wbGrid').scrollTop = y; }, top);
    const END = 1e6;
    // Until the page has seen what has just happened, scrolling too.
    const settled = (page) => page.evaluate(() => new Promise((done) => {
      requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done)));
    }));
    // Answers the nth question that is held back.
    const answer = (page, n) => page.evaluate((i) => app.held.workshop_browse[i](), n);
    const away = (page, hidden) => page.evaluate((h) => {
      Object.defineProperty(document, 'hidden', { configurable: true, get: () => h });
      document.dispatchEvent(new Event('visibilitychange'));
    }, hidden);
    // From now on time only passes with clock.runFor().
    // The clock begins anew at 0: far enough on, what was there before is no longer new.
    const stopClock = async (page) => { await page.clock.install({ time: 0 }); await page.clock.pauseAt(60000); };
    const FIRST = { search: '', sort: 'trend', days: 7, ratings: ['Everyone'], page: 1 };
    const searched = (search, more) => ({ search, sort: 'match', ratings: ['Everyone'], page: 1, ...more });
    const SIDE = '#wbSide';
    // Only these types.
    const types = async (page, ...wanted) => {
      for (const type of ['Scene', 'Video', 'Web']) await box(page, SIDE, 'types', type).setChecked(wanted.includes(type));
    };
    const allTypes = (page) => types(page, 'Scene', 'Video', 'Web');

    test('Steam is asked when Browse is opened, and its items are shown in its order', async (t) => {
      const page = await tab(t, (w, d) => {
        const { items } = d.steam;
        Object.assign(items[0], { subscribers: 999, size: 5 * 1048576 / 2 });
        Object.assign(items[1], { subscribers: 1000, size: 1024 ** 3 * 1.5 });
        Object.assign(items[2], { subscribers: 999960, size: 1 });
        Object.assign(items[3], { subscribers: 1, size: 0, kind: null });
        items[4].subscribers = 2345678;
      });
      await settled(page);
      assert.equal(await count(page, 'workshop_browse'), 0);
      assert.deepEqual(await page.locator('#wpView button').allTextContents(), ['My wallpapers', 'Browse Workshop']);
      assert.deepEqual(await page.locator('#wpView [aria-pressed="true"]').allTextContents(), ['My wallpapers']);
      await view(page, 'browse');
      await cards(page, 30);
      assert.deepEqual(await page.locator('#wpView [aria-pressed="true"]').allTextContents(), ['Browse Workshop']);
      assert.ok(!await page.isVisible('#wpGrid') && !await page.isVisible('#wpSearch'));
      assert.deepEqual(await asked(page), [FIRST]);
      assert.deepEqual((await found(page)).slice(0, 5), ['Item 1001', 'Forest Rain', 'Lost Harbor', 'Item 1004', 'Item 1005']);
      const facts = await page.locator('#wbGrid .wp-card').evaluateAll((all) => all.slice(0, 6).map((c) => [...c.querySelectorAll('.wp-kind')].map((k) => k.textContent)));
      assert.deepEqual(facts, [['Scene \u00b7 2.5 MB', '999 subscribers'], ['Scene \u00b7 1.5 GB', '1k subscribers'], ['Scene \u00b7 0.1 MB', '1M subscribers'],
        ['Other', '1 subscriber'], ['Video \u00b7 36 MB', '2.3M subscribers'], ['Web page \u00b7 36 MB', '12.3k subscribers']]);
      await until(page, () => document.querySelector('#wbGrid img').complete);
      assert.equal(await page.locator('#wbGrid img').first().getAttribute('src'), 'https://images.steamusercontent.com/ugc/5001/');
      assert.equal(await page.locator('#wbGrid img').first().getAttribute('loading'), 'lazy');
      // One that is there says so. One that is only half there doesn't.
      assert.deepEqual((await page.locator('#wbGrid .wp-badge').allTextContents()).slice(0, 4), ['Subscribe', 'Play', 'Subscribe', 'Subscribe']);
      await badgeIs(page, 'Forest Rain', 'Play');
    });

    test('scrolling near the end asks for the next page once, until the last', async (t) => {
      const page = await browse(t, (steam) => { steam.sends = { 1: 28 }; });
      await cards(page, 28);
      await settled(page);
      assert.equal(await count(page, 'workshop_browse'), 1);
      await page.evaluate(() => app.hold('workshop_browse'));
      await scroll(page, END);
      await footIs(page, 'Loading');
      for (const top of [0, END, 0, END]) { await scroll(page, top); await settled(page); }
      assert.deepEqual((await asked(page)).map((q) => q.page), [1, 2]);
      await page.evaluate(() => app.release('workshop_browse'));
      await cards(page, 58);
      await scroll(page, END);
      await cards(page, 73);
      await footIs(page, "That's all");
      for (const top of [0, END]) { await scroll(page, top); await settled(page); }
      assert.deepEqual((await asked(page)).map((q) => q.page), [1, 2, 3]);
    });

    test('a tall window is filled without scrolling, and no further', async (t) => {
      const page = await browse(t, (steam) => { steam.items = manyFound(600); }, { viewport: { width: 2560, height: 1400 } });
      await until(page, () => document.querySelectorAll('#wbGrid .wp-card').length >= 90 && !document.querySelector('#wbFoot').textContent);
      await settled(page);
      const screens = await page.evaluate(() => document.querySelector('#wbGrid').scrollHeight / document.querySelector('#wbGrid').clientHeight);
      assert.ok(screens > 2 && screens < 3, `${screens} screens`);
      assert.equal(await count(page, 'workshop_browse'), (await found(page)).length / 30);
    });

    test('an item that moves on to the next page is not shown twice', async (t) => {
      const page = await browse(t);
      await page.evaluate((more) => app.data.steam.items.unshift(...more), manyFound(3).map((x, i) => ({ ...x, id: '700' + i, title: 'New ' + i })));
      await scroll(page, END);
      await cards(page, 57);
      const all = await found(page);
      assert.equal(new Set(all).size, 57);
      assert.equal(all[30], 'Item 1031');
    });

    test('empty pages further down are passed over, but not one after the other', async (t) => {
      const page = await browse(t, (steam) => { steam.items = manyFound(240); steam.sends = { 2: 0, 4: 0, 5: 0, 6: 0, 7: 0 }; });
      await scroll(page, END);
      await cards(page, 60); // page 2 is empty, 3 isn't
      assert.deepEqual((await asked(page)).map((q) => q.page), [1, 2, 3]);
      await scroll(page, END);
      await page.waitForSelector('#wbFoot button');
      for (const top of [0, END]) { await scroll(page, top); await settled(page); }
      assert.deepEqual((await asked(page)).map((q) => q.page), [1, 2, 3, 4, 5]);
      await page.click('#wbFoot button:text-is("Look further")');
      await until(page, () => app.count('workshop_browse') === 7);
      await page.waitForSelector('#wbFoot button');
      await page.click('#wbFoot button');
      await cards(page, 90);
      await footIs(page, "That's all");
      assert.equal(await count(page, 'workshop_browse'), 8);
    });

    test('nothing found is said, whatever Steam counts', async (t) => {
      const page = await browse(t);
      await page.fill('#wbSearch', '<b>nope</b>');
      await footIs(page, 'Nothing in the Workshop matches \u201c<b>nope</b>\u201d.');
      assert.equal(await page.locator('#wbFoot b, #wbFoot button').count(), 0);
      await page.evaluate(() => app.data.steam.next.push({ ok: true, items: [], page: 1, pages: 1, count: 1 }));
      const before = await count(page, 'workshop_browse');
      await page.selectOption('#wbSort', 'newest');
      await until(page, (n) => app.count('workshop_browse') > n, before);
      await footIs(page, 'Nothing in the Workshop matches');
      await settled(page);
      assert.equal(await count(page, 'workshop_browse'), before + 1);
      await page.evaluate(() => { app.data.steam.items = []; });
      await page.fill('#wbSearch', '');
      await footIs(page, 'The Workshop has nothing to show.');
    });

    test('a first page with nothing on it is not the end if there are more', async (t) => {
      const empty = (page) => ({ ok: true, items: [], page, pages: 9, count: 270 });
      const page = await browse(t, (steam) => { steam.sends = { 1: 0 }; });
      await cards(page, 30); // of page 2
      assert.deepEqual((await asked(page)).map((q) => q.page), [1, 2]);
      // But not without an end.
      await page.evaluate((next) => app.data.steam.next.push(...next), [1, 2, 3, 4].map(empty));
      const before = await count(page, 'workshop_browse');
      await page.selectOption('#wbSort', 'newest');
      await footIs(page, 'Nothing on the first 2 of 9 pages.');
      await settled(page);
      assert.equal(await count(page, 'workshop_browse'), before + 2);
      assert.deepEqual(await page.locator('#wbFoot button').allTextContents(), ['Look further']);
      await page.click('#wbFoot button');
      await footIs(page, 'Nothing on the first 4 of 9 pages.');
      assert.equal(await count(page, 'workshop_browse'), before + 4);
    });

    test('typing asks once, 400 ms after the last letter', async (t) => {
      const page = await browse(t);
      await scroll(page, 60);
      await stopClock(page);
      await page.focus('#wbSearch');
      for (const letter of 'ITEM 103') { await page.keyboard.press(letter === ' ' ? 'Space' : letter); await page.clock.fastForward(200); }
      await page.clock.runFor(199);
      assert.equal(await count(page, 'workshop_browse'), 1);
      await scroll(page, END); // the old list doesn't go on either
      await page.clock.runFor(1);
      await until(page, () => document.querySelectorAll('#wbGrid .wp-card').length === 10);
      assert.deepEqual((await asked(page)).slice(1), [searched('ITEM 103')]);
      assert.equal(await page.evaluate(() => document.querySelector('#wbGrid').scrollTop), 0);
      assert.equal(await page.evaluate(() => document.activeElement.id), 'wbSearch');
      await page.clock.fastForward(5000);
      assert.equal(await count(page, 'workshop_browse'), 2);
    });

    test('a space more or less is the same search, and keeps the place', async (t) => {
      const page = await browse(t);
      await page.fill('#wbSearch', 'item');
      await until(page, () => app.count('workshop_browse') === 2);
      await cards(page, 30);
      await scroll(page, 60);
      await stopClock(page);
      await page.focus('#wbSearch');
      await page.keyboard.press('End');
      await page.keyboard.press('Space');
      await page.clock.runFor(1000);
      await page.fill('#wbSearch', '  item');
      await page.clock.runFor(1000);
      assert.equal(await count(page, 'workshop_browse'), 2);
      assert.equal(await page.evaluate(() => document.querySelector('#wbGrid').scrollTop), 60);
      await scroll(page, END); // it goes on as before
      await until(page, () => app.count('workshop_browse') === 3);
      assert.deepEqual((await asked(page))[2], searched('item', { page: 2 }));
      // Typed and taken back before the 400 ms are over: the search of before.
      await page.fill('#wbSearch', 'items');
      await page.clock.runFor(200);
      await page.fill('#wbSearch', 'item');
      await page.clock.runFor(400);
      await until(page, () => document.querySelectorAll('#wbGrid .wp-card').length === 30);
      assert.deepEqual((await asked(page)).slice(3), [searched('item')]);
    });

    test('an old answer never shows under a new search', async (t) => {
      const page = await browse(t);
      await page.evaluate(() => app.hold('workshop_browse'));
      await scroll(page, END);
      await until(page, () => app.count('workshop_browse') === 2);
      // Page 2 of the old list comes while something is typed.
      await stopClock(page);
      await page.fill('#wbSearch', 'Item 104');
      await answer(page, 0);
      await page.clock.runFor(399);
      assert.equal((await found(page)).length, 30);
      await page.clock.runFor(1);
      assert.deepEqual(await found(page), []);
      assert.match(await foot(page), /^Loading/);
      await page.fill('#wbSearch', 'Item 105');
      await page.clock.runFor(400);
      await until(page, () => app.count('workshop_browse') === 4);
      // The newer question is answered first, then the older one: dropped, or with a list.
      await answer(page, 2);
      await cards(page, 10);
      await page.evaluate(() => app.data.steam.next.push({ ok: false, error: 'Something else was searched for since.', unreadable: false }));
      await answer(page, 1);
      await box(page, SIDE, 'types', 'Scene').click();
      await page.clock.runFor(400);
      await box(page, SIDE, 'types', 'Scene').click();
      await page.clock.runFor(400);
      await until(page, () => app.count('workshop_browse') === 6);
      await answer(page, 3); // of the other types before
      await page.evaluate(() => new Promise((done) => queueMicrotask(done)));
      assert.match(await foot(page), /^Loading/);
      assert.deepEqual(await found(page), []);
      await answer(page, 4);
      await cards(page, 10);
      assert.ok((await found(page)).every((title) => title.startsWith('Item 105')));
      assert.doesNotMatch(await text(page, '#wpBrowse'), /searched for since/);
    });

    test('a dropped question that was the newest leaves a way on, without a word about it', async (t) => {
      const sentence = /const REPLACED: &str = "(.*)";/.exec(fs.readFileSync(path.join(UI, '../app/src/workshop.rs'), 'utf8'))[1];
      const page = await tab(t, (w, d) => d.steam.next.push({ ok: false, error: sentence, unreadable: false }));
      await view(page, 'browse');
      await page.waitForSelector('#wbFoot button');
      assert.equal(await foot(page), 'Look further');
      assert.equal(await count(page, 'workshop_browse'), 1);
      await page.click('#wbFoot button');
      await cards(page, 30);
    });

    test('sorting asks anew from the first page', async (t) => {
      const page = await browse(t);
      const options = (select) => page.locator(select + ' option').allTextContents();
      assert.deepEqual(await options('#wbSort'), ['Most popular', 'Top rated', 'Newest', 'Recently updated', 'Most subscribed']);
      assert.deepEqual(await options('#wbDays'), ['Today', 'This week', 'This month', '3 months', '6 months', 'This year']);
      assert.deepEqual([await page.inputValue('#wbSort'), await page.inputValue('#wbDays')], ['trend', '7']);
      const { days, ...rest } = FIRST;
      const anew = async (act, wanted) => {
        await scroll(page, END);
        await cards(page, 60);
        const before = await count(page, 'workshop_browse');
        await act();
        await until(page, (n) => app.count('workshop_browse') > n && document.querySelector('#wbGrid .wp-card'), before);
        assert.deepEqual((await asked(page)).slice(before), [wanted]);
        assert.equal(await page.evaluate(() => document.querySelector('#wbGrid').scrollTop), 0);
      };
      await anew(() => page.selectOption('#wbDays', '90'), { ...rest, days: 90 });
      for (const sort of ['newest', 'topRated', 'updated', 'mostSubscribed']) {
        await anew(() => page.selectOption('#wbSort', sort), { ...rest, sort });
        assert.ok(!await page.isVisible('#wbDays'), sort); // only what is popular has a time
      }
      await anew(() => page.selectOption('#wbSort', 'trend'), { ...rest, days: 90 });
      assert.ok(await page.isVisible('#wbDays'));
      for (const select of ['#wbSort', '#wbDays', '#wpSort']) assert.ok(await page.getAttribute(select, 'aria-label'), select);
    });

    test('a search starts with the best match, which is only there for a search', async (t) => {
      const page = await browse(t);
      const options = () => page.locator('#wbSort option').allTextContents();
      const last = async (n) => { await until(page, (m) => app.count('workshop_browse') === m, n); return (await asked(page)).at(-1); };
      await page.selectOption('#wbSort', 'newest');
      await last(2);
      await page.fill('#wbSearch', 'item');
      assert.equal((await options()).at(-1), 'Best match');
      assert.equal(await page.inputValue('#wbSort'), 'match');
      assert.deepEqual(await last(3), searched('item'));
      // Another order stays for as long as something is searched for.
      await page.selectOption('#wbSort', 'topRated');
      assert.deepEqual(await last(4), searched('item', { sort: 'topRated' }));
      await page.fill('#wbSearch', 'item 10');
      assert.deepEqual(await last(5), searched('item 10', { sort: 'topRated' }));
      await page.selectOption('#wbSort', 'match');
      assert.deepEqual(await last(6), searched('item 10'));
      await page.fill('#wbSearch', '  ');
      assert.ok(!(await options()).includes('Best match'));
      assert.equal(await page.inputValue('#wbSort'), 'topRated');
      assert.deepEqual(await last(7), searched('', { sort: 'topRated' }));
      await page.fill('#wbSearch', 'rain');
      assert.deepEqual(await last(8), searched('rain'));
      // It isn't a choice to remember.
      assert.ok(!JSON.stringify(await saved(page)).includes('match'));
    });

    test('every filter that Steam has is there, in its group', async (t) => {
      const page = await browse(t);
      const lists = filters();
      assert.deepEqual(await page.locator(`${SIDE} summary b`).allTextContents(), ['Show only', 'Type', 'Category', 'Age rating', 'Resolution', 'Genre']);
      const boxes = (name) => page.locator(`${SIDE} input[name="${name}"]`).evaluateAll((all) => all.map((i) => i.value));
      assert.deepEqual(await boxes('only'), [...lists.only, 'Not installed yet']);
      for (const name of ['types', 'categories', 'ratings']) assert.deepEqual(await boxes(name), lists[name]);
      assert.deepEqual(await boxes('resolutions'), lists.resolutions.flatMap((r) => r.tags.map((x) => x.tag)));
      assert.deepEqual(await page.locator(`${SIDE} .wf-sub b`).allTextContents(), lists.resolutions.map((r) => r.name));
      assert.deepEqual(await page.locator(`${SIDE} .wf-genre span:nth-child(2)`).allTextContents(), lists.genres);
      // At first: everything that is for everyone.
      assert.deepEqual([await ticked(page, SIDE, 'only'), await ticked(page, SIDE, 'types'), await ticked(page, SIDE, 'categories'), await ticked(page, SIDE, 'ratings')],
        [[], lists.types, lists.categories, ['Everyone']]);
      assert.equal((await ticked(page, SIDE, 'resolutions')).length, 25);
      // Real controls: a name for each group and for each thing in it, below the heading that says which screen it is for.
      assert.equal(await page.locator(`${SIDE}`).getAttribute('aria-label'), 'Filters');
      assert.equal(await page.getByRole('group', { name: 'Age rating' }).getByRole('checkbox', { name: 'Mature' }).count(), 1);
      await page.click(`${SIDE} summary:has-text("Resolution")`);
      assert.equal(await page.getByRole('group', { name: 'Ultrawide' }).getByRole('checkbox', { name: 'Standard Definition' }).count(), 1);
      assert.equal(await page.getByRole('button', { name: 'None of Portrait' }).count(), 1);
    });

    test('each group changes what is asked for', async (t) => {
      const page = await browse(t);
      await page.click(`${SIDE} summary:has-text("Resolution")`);
      const all = filters(), sizes = all.resolutions.flatMap((r) => r.tags.map((x) => x.tag));
      const wide = all.resolutions[0].tags.map((x) => x.tag);
      const click = (name, value) => () => box(page, SIDE, name, value).click();
      const genreClick = (name) => () => genre(page, SIDE, name).click();
      // One after the other, each on top of those before.
      let wanted = FIRST;
      for (const [act, more] of [
        [click('only', 'HDR'), { only: ['HDR'] }],
        [click('only', 'Approved'), { only: ['Approved', 'HDR'] }],
        [click('types', 'Web'), { types: ['Scene', 'Video'] }],
        [click('categories', 'Preset'), { categories: ['Wallpaper'] }],
        [click('ratings', 'Questionable'), { ratings: ['Everyone', 'Questionable'] }],
        [click('ratings', 'Everyone'), { ratings: ['Questionable'] }],
        [click('resolutions', 'Dual 3840 x 1080'), { resolutions: sizes.filter((x) => x !== 'Dual 3840 x 1080') }],
        [() => page.getByRole('button', { name: 'None of Widescreen' }).click(), { resolutions: sizes.filter((x) => x !== 'Dual 3840 x 1080' && !wide.includes(x)) }],
        [() => page.getByRole('button', { name: 'All of Dual monitor' }).click(), { resolutions: sizes.filter((x) => !wide.includes(x)) }],
        [genreClick('Nature'), { genres: { wanted: ['Nature'], hidden: [] } }],
        [genreClick('Anime'), { genres: { wanted: ['Anime', 'Nature'], hidden: [] } }],
        [genreClick('Anime'), { genres: { wanted: ['Nature'], hidden: ['Anime'] } }],
      ]) {
        const before = await count(page, 'workshop_browse');
        await act();
        await until(page, (n) => app.count('workshop_browse') === n + 1, before);
        wanted = { ...wanted, ...more };
        assert.deepEqual((await asked(page)).at(-1), wanted);
      }
      // Back at the start it asks as at the start.
      await page.click(`${SIDE} .wf-reset`);
      await until(page, () => app.count('workshop_browse') === 14);
      assert.deepEqual((await asked(page)).at(-1), FIRST);
    });

    test('several quick clicks are one question, 400 ms after the last', async (t) => {
      const page = await browse(t);
      await stopClock(page);
      for (const [name, value] of [['only', 'HDR'], ['types', 'Web'], ['types', 'Video'], ['types', 'Web']]) {
        await box(page, SIDE, name, value).click();
        await page.clock.runFor(200);
      }
      await genre(page, SIDE, 'Nature').click();
      await page.clock.runFor(399);
      assert.equal(await count(page, 'workshop_browse'), 1);
      assert.equal((await found(page)).length, 30);
      await page.clock.runFor(1);
      await until(page, () => app.count('workshop_browse') === 2);
      assert.deepEqual((await asked(page))[1], { ...FIRST, only: ['HDR'], types: ['Scene', 'Web'], genres: { wanted: ['Nature'], hidden: [] } });
      await page.clock.runFor(5000);
      assert.equal(await count(page, 'workshop_browse'), 2);
      // An answer for before is of no use any more, also while it is still waited.
      await page.evaluate(() => app.hold('workshop_browse'));
      await box(page, SIDE, 'only', 'HDR').click();
      await page.clock.runFor(400);
      await until(page, () => app.count('workshop_browse') === 3);
      await box(page, SIDE, 'only', 'Approved').click();
      await answer(page, 0);
      await page.clock.runFor(100);
      assert.deepEqual(await found(page), []);
      assert.match(await foot(page), /^Loading/);
    });

    test('a genre is wanted, hidden or neither, and says so', async (t) => {
      const page = await browse(t);
      const word = (name) => genre(page, SIDE, name).locator('.wf-word').textContent();
      assert.deepEqual([await toldOf(page, SIDE, 'Nature'), await word('Nature')], ['Nature: neutral', '']);
      await genre(page, SIDE, 'Nature').click();
      assert.deepEqual([await toldOf(page, SIDE, 'Nature'), await word('Nature')], ['Nature: wanted', 'Wanted']);
      await genre(page, SIDE, 'Nature').click();
      assert.deepEqual([await toldOf(page, SIDE, 'Nature'), await word('Nature')], ['Nature: hidden', 'Hidden']);
      await genre(page, SIDE, 'Nature').click();
      assert.equal(await toldOf(page, SIDE, 'Nature'), 'Nature: neutral');
      // With the keyboard, which stays where it is.
      await genre(page, SIDE, 'Music').focus();
      await page.keyboard.press('Tab');
      await page.keyboard.press('Space');
      assert.equal(await toldOf(page, SIDE, 'Nature'), 'Nature: wanted');
      await page.keyboard.press('Enter');
      assert.equal(await toldOf(page, SIDE, 'Nature'), 'Nature: hidden');
      assert.notEqual(await page.evaluate(() => getComputedStyle(document.activeElement).outlineStyle), 'none');
      assert.match(await text(page, `${SIDE} .wf-hint`), /several wanted.*any.*hidden.*don't count/is);
      // Of several wanted ones any will do, so that the hidden ones say nothing.
      for (const name of ['Anime', 'Music']) await genre(page, SIDE, name).click();
      assert.equal(await toldOf(page, SIDE, 'Nature'), "Nature: hidden, which doesn't count now");
      await genre(page, SIDE, 'Music').click();
      assert.equal(await toldOf(page, SIDE, 'Nature'), 'Nature: hidden');
      assert.equal(await toldOf(page, SIDE, 'Music'), 'Music: hidden');
    });

    test('the button counts what differs, and Reset takes it all back', async (t) => {
      const page = await browse(t);
      const button = () => page.locator('#wbFold').textContent();
      const resets = () => page.getAttribute(`${SIDE} .wf-reset`, 'aria-disabled');
      const changed = () => page.locator(`${SIDE} summary`).evaluateAll((all) => all.map((s) => s.textContent).filter((x) => /\d/.test(x)));
      assert.deepEqual([await button(), await resets(), await changed()], ['Filters', 'true', []]);
      await page.click(`${SIDE} summary:has-text("Resolution")`);
      await box(page, SIDE, 'only', 'HDR').click();
      await box(page, SIDE, 'ratings', 'Mature').click();
      await box(page, SIDE, 'ratings', 'Everyone').click(); // off is a difference too
      await page.getByRole('button', { name: 'None of Ultrawide' }).click();
      await genre(page, SIDE, 'Anime').click({ clickCount: 2 });
      await genre(page, SIDE, 'Nature').click();
      await page.selectOption('#wbSort', 'newest');
      assert.equal(await button(), 'Filters 8 changed');
      assert.deepEqual(await changed(), ['Show only 1 changed', 'Age rating 2 changed', 'Resolution 3 changed', 'Genre 2 changed']);
      assert.equal(await resets(), null);
      // The other view has filters of its own.
      await view(page, 'mine');
      assert.equal(await page.locator('#wpFold').textContent(), 'Filters');
      await view(page, 'browse');
      await until(page, () => app.count('workshop_browse') === 2);
      await page.focus(`${SIDE} .wf-reset`);
      await page.keyboard.press('Enter');
      await until(page, () => app.count('workshop_browse') === 3);
      const { days, ...rest } = FIRST;
      assert.deepEqual((await asked(page))[2], { ...rest, sort: 'newest' }); // the order is no filter
      assert.deepEqual([await button(), await resets()], ['Filters', 'true']);
      assert.equal(await toldOf(page, SIDE, 'Anime'), 'Anime: neutral');
      assert.deepEqual(await ticked(page, SIDE, 'ratings'), ['Everyone']);
      assert.ok(await page.evaluate(() => document.activeElement.matches('.wf-reset'))); // the keyboard goes on from there
      await page.keyboard.press('Enter');
      await page.waitForTimeout(500);
      assert.equal(await count(page, 'workshop_browse'), 3); // nothing to take back
    });

    test('"Not installed yet" leaves out what is there, and asks on for more', async (t) => {
      const page = await browse(t, (steam, w) => {
        // Of the first page all but two are there, one of them without being playable.
        steam.items.slice(3, 30).forEach((x, i) => w.items.push(workshop(x.id, x.title, x.kind, { trouble: i ? null : 'It is broken.' })));
      });
      assert.equal(await page.locator('#wbGrid .wp-badge', { hasText: 'Play' }).count(), 27);
      await box(page, SIDE, 'only', 'Not installed yet').click();
      await until(page, () => app.count('workshop_browse') === 3);
      await cards(page, 32); // these two, and page 2
      assert.deepEqual((await found(page)).slice(0, 3), ['Item 1001', 'Lost Harbor', 'Item 1031']); // Steam is still at Lost Harbor
      assert.deepEqual((await asked(page)).slice(1), [FIRST, { ...FIRST, page: 2 }]); // it is nothing for Steam
      assert.equal(await page.locator('#wbFold').textContent(), 'Filters 1 changed');
      // One that arrives now keeps its place, to be played.
      await item(page, 'Item 1001').locator('.wp-play').click();
      await goes(page, '5001', 'done');
      await page.evaluate(() => app.arrived('5001'));
      await badgeIs(page, 'Item 1001', 'Play');
      // Who asks for a certain one by its number or link gets it.
      await page.evaluate(() => app.data.steam.next.push({ ok: true, page: 1, pages: 1, count: 1, items: [{ ...app.data.steam.items[1], tags: undefined, path: 'D:\\1001', trouble: null }] }));
      await page.fill('#wbSearch', 'https://steamcommunity.com/sharedfiles/filedetails/?id=1001');
      await footIs(page, "That's all");
      assert.deepEqual(await found(page), ['Forest Rain']);
    });

    test('a year or another short number is no item, so the filters go for it', async (t) => {
      const page = await browse(t, (steam, w, d) => {
        steam.items[4].title = 'Night City 2077';
        steam.items[5].title = 'City of 2077';
        w.items.push(workshop(steam.items[4].id, 'Night City 2077', 'video'));
        d.settings.wallpaperFilters = { browse: { only: ['Not installed yet'] } };
      });
      await page.fill('#wbSearch', '2077');
      await footIs(page, "That's all");
      assert.deepEqual(await found(page), ['City of 2077']);
    });

    test('an item that is not there is not blamed on the filters', async (t) => {
      const page = await browse(t, (steam, w, d) => { d.settings.wallpaperFilters = { browse: { types: ['Scene'], ratings: [] } }; });
      for (const text of ['123456789', 'https://steamcommunity.com/sharedfiles/filedetails/?id=123456789']) {
        await page.fill('#wbSearch', text);
        await footIs(page, `Nothing in the Workshop matches \u201c${text}\u201d.`);
        assert.equal(await page.locator('#wbFoot button').count(), 0);
      }
    });

    test('a filter that leaves a few on each page does not make the page ask for minutes', async (t) => {
      const page = await browse(t, (steam, w, d) => {
        steam.items = manyFound(1200);
        d.settings.wallpaperFilters = { browse: { only: ['Not installed yet'] } };
        steam.items.forEach((x, i) => { if (i % 30) w.items.push(workshop(x.id, x.title, x.kind)); });
      });
      await page.waitForSelector('#wbFoot button');
      await settled(page);
      const first = await count(page, 'workshop_browse');
      assert.ok(first <= 6, `${first} questions`);
      assert.equal((await found(page)).length, first);
      assert.equal(await foot(page), 'Look further');
      await page.click('#wbFoot button');
      await until(page, (n) => app.count('workshop_browse') === 2 * n, first);
      await page.waitForSelector('#wbFoot button');
      // All of them are there: two pages are enough to say so.
      await page.evaluate(() => { const w = app.data.wallpapers; w.items = app.data.steam.items.map((x) => ({ ...w.items[0], path: w.items[0].path.replace(/\d+$/, x.id) })); });
      await page.selectOption('#wbSort', 'topRated');
      await footIs(page, 'Nothing on the first 2 of 40 pages.');
      await settled(page);
      assert.equal(await count(page, 'workshop_browse'), 2 * first + 2);
      assert.deepEqual(await page.locator('#wbFoot button').allTextContents(), ['Look further', 'Reset filters']);
    });

    test('ten pages are asked for by themselves, and more when the user goes on', async (t) => {
      // Just enough new ones on each page, in a window that takes many.
      const page = await browse(t, (steam) => {
        steam.items = manyFound(1500);
        for (let n = 1; n <= 50; n++) steam.sends[n] = 5;
      }, { viewport: { width: 3840, height: 2160 } });
      await page.waitForSelector('#wbFoot button');
      await settled(page);
      assert.equal(await count(page, 'workshop_browse'), 10);
      assert.equal(await foot(page), 'Look further');
      await page.click('#wbFoot button');
      await until(page, () => app.count('workshop_browse') === 20);
      await page.waitForSelector('#wbFoot button');
      // Whoever scrolls is there, and needs no button.
      await page.setViewportSize({ width: 1280, height: 800 });
      await settled(page);
      assert.equal(await count(page, 'workshop_browse'), 20);
      await scroll(page, END);
      await until(page, () => app.count('workshop_browse') > 20);
    });

    test('nothing found with filters offers to reset them', async (t) => {
      const page = await browse(t);
      await genre(page, SIDE, 'Nature').click();
      await footIs(page, 'The Workshop has nothing with these filters.');
      assert.deepEqual(await page.locator('#wbFoot button').allTextContents(), ['Reset filters']);
      await page.fill('#wbSearch', 'Item 100');
      await footIs(page, 'Nothing in the Workshop matches \u201cItem 100\u201d with these filters.');
      await page.focus('#wbFoot button');
      await page.keyboard.press('Enter');
      await cards(page, 7);
      assert.equal(await page.inputValue('#wbSearch'), 'Item 100');
      assert.equal(await page.locator('#wbFold').textContent(), 'Filters');
      assert.equal(await page.evaluate(() => document.activeElement.querySelector('.wp-title').textContent), 'Item 1001'); // the keyboard goes on
      // Nothing is chosen, which is no wonder then.
      await box(page, SIDE, 'ratings', 'Everyone').click();
      await footIs(page, 'Nothing is chosen under \u201cAge rating\u201d, so there is nothing to show.');
      await page.click('#wbFoot button:text-is("Reset filters")');
      await cards(page, 7);
    });

    test('the filters are remembered for each view, and only what differs', async (t) => {
      const page = await browse(t);
      await box(page, SIDE, 'only', 'HDR').click();
      await genre(page, SIDE, 'Anime').click();
      await genre(page, SIDE, 'Anime').click();
      await page.selectOption('#wbDays', '30');
      await view(page, 'mine');
      assert.deepEqual(await ticked(page, '#wpSide', 'only'), []);
      await box(page, '#wpSide', 'types', 'Video').click();
      await page.selectOption('#wpSort', 'size');
      const last = (await saved(page)).at(-1);
      assert.deepEqual(last, { wallpaperFilters: { mine: { types: ['Scene', 'Web', 'Other'], sort: 'size' }, browse: { only: ['HDR'], hidden: ['Anime'], days: 30 } } });

      const again = await browse(t, (steam, w, d) => { Object.assign(d.settings, { wallpaperFilters: { mine: { types: ['Scene', 'Web', 'Other'], sort: 'size' }, browse: { only: ['HDR'], hidden: ['Anime'], days: 30 } } }); });
      assert.deepEqual(await asked(again), [{ ...FIRST, days: 30, only: ['HDR'], genres: { wanted: [], hidden: ['Anime'] } }]);
      assert.equal(await toldOf(again, SIDE, 'Anime'), 'Anime: hidden');
      assert.equal(await again.locator('#wbFold').textContent(), 'Filters 2 changed');
      await view(again, 'mine');
      assert.deepEqual([await again.inputValue('#wpSort'), await again.locator('#wpFold').textContent()], ['size', 'Filters 1 changed']);
      assert.ok(!(await titles(again)).includes('Neon Street'));
      assert.equal(await count(again, 'settings_set'), 0);
    });

    test('what is saved and makes no sense is as at first', async (t) => {
      const evil = '"><img src=x onerror="window.hit=1">';
      for (const odd of ['x', 7, null, [], { browse: null, mine: 'Scene' }, { browse: [1], mine: [] },
        { browse: { only: 'HDR', types: ['Radio', 7, null], ratings: { Mature: true }, resolutions: 'All', wanted: [evil], hidden: null, sort: 'match', days: 8, folded: 'yes', constructor: ['x'], more: ['Mature'] },
          mine: { types: 3, sort: evil, folded: 1 } }]) {
        const page = await browse(t, (steam, w, d) => Object.assign(d.settings, { workshopAdult: true, wallpaperFilters: odd }));
        await until(page, () => app.count('workshop_browse') > 0 && document.querySelector('#wbGrid .wp-card'));
        assert.deepEqual((await asked(page)).at(-1), FIRST, JSON.stringify(odd));
        assert.deepEqual([await page.locator('#wbFold').textContent(), await page.locator('#wpFold').textContent(), await page.inputValue('#wpSort')], ['Filters', 'Filters', 'name']);
        assert.ok(await page.isVisible(SIDE));
        assert.equal(await page.evaluate(() => window.hit), undefined);
      }
      // What still makes sense stays, and no choice at all is one too.
      const page = await browse(t, (steam, w, d) => { d.settings.wallpaperFilters = { browse: { types: ['Scene', 'Radio'], wanted: ['Nature'], hidden: ['Nature', 'Anime'], ratings: [] } }; });
      assert.deepEqual((await asked(page)).at(-1), { ...FIRST, types: ['Scene'], ratings: [], genres: { wanted: ['Nature'], hidden: ['Anime'] } });
    });

    test('"Show adult content" of 1.4.0 is taken over, once', async (t) => {
      const old = (steam, w, d) => { d.settings.workshopAdult = true; steam.items[4].tags = ['Mature', 'Wallpaper', '1920 x 1080']; };
      const EVERY = ['Everyone', 'Questionable', 'Mature'];
      const page = await browse(t, old);
      assert.deepEqual(await asked(page), [{ ...FIRST, ratings: EVERY }]);
      assert.ok((await found(page)).includes('Item 1005'));
      assert.deepEqual(await ticked(page, SIDE, 'ratings'), EVERY);
      assert.equal(await count(page, 'settings_set'), 0);
      await box(page, SIDE, 'ratings', 'Mature').click();
      await box(page, SIDE, 'ratings', 'Questionable').click();
      await until(page, () => app.count('workshop_browse') === 2);
      assert.ok(!(await found(page)).includes('Item 1005'));
      assert.deepEqual((await saved(page)).at(-1), { wallpaperFilters: { mine: {}, browse: {} } });
      // From now on the new ones count, and 1.4.0 would still find its own.
      const later = await browse(t, (steam, w, d) => { old(steam, w, d); d.settings.wallpaperFilters = { mine: {}, browse: {} }; });
      assert.deepEqual(await asked(later), [FIRST]);
      // The settings can come after the first question.
      const late = await browse(t, old, { early: () => app.hold('app_attach') });
      assert.deepEqual(await asked(late), [FIRST]);
      await late.evaluate(() => app.release('app_attach'));
      await until(late, () => app.count('workshop_browse') === 2);
      assert.deepEqual((await asked(late))[1], { ...FIRST, ratings: EVERY });
    });

    test('the list does not wait for the filters', async (t) => {
      const page = await tab(t, (w, d) => { d.settings.wallpaperFilters = { browse: { types: ['Scene'], ratings: ['Radio'] } }; }, { early: () => { document.addEventListener('DOMContentLoaded', () => app.hold('wallpapers_get')); }, waits: false });
      await view(page, 'browse');
      await until(page, () => app.count('workshop_browse') === 1);
      assert.match(await text(page, SIDE), /Loading/);
      await page.evaluate(() => app.release('wallpapers_get'));
      await until(page, () => app.count('workshop_browse') === 2); // now it is known what makes sense
      assert.deepEqual((await asked(page))[1], { ...FIRST, types: ['Scene'] });
      assert.deepEqual(await ticked(page, SIDE, 'types'), ['Scene']);
    });

    test('the filters can be folded away, in each view', async (t) => {
      const page = await browse(t);
      const wide = (p = page) => p.evaluate(() => document.querySelector('#wbGrid').clientWidth);
      const [before, sideBox] = [await wide(), await page.locator(SIDE).boundingBox()];
      const button = page.locator('#wbFold');
      assert.deepEqual([await button.getAttribute('aria-expanded'), await button.getAttribute('aria-controls')], ['true', 'wbSide']);
      await button.click();
      assert.ok(!await page.isVisible(SIDE));
      assert.equal(await button.getAttribute('aria-expanded'), 'false');
      assert.ok(await wide() >= before + sideBox.width, 'the cards have its place');
      assert.equal(await count(page, 'workshop_browse'), 1);
      assert.deepEqual(await saved(page), [{ wallpaperFilters: { mine: {}, browse: { folded: true } } }]);
      await view(page, 'mine');
      assert.ok(await page.isVisible('#wpSide'));
      const again = await browse(t, (steam, w, d) => { d.settings.wallpaperFilters = { mine: {}, browse: { folded: true } }; });
      assert.ok(!await again.isVisible(SIDE));
      await again.focus('#wbFold');
      await again.keyboard.press('Enter');
      assert.ok(await again.isVisible(SIDE));
      assert.equal(await wide(again), before);
      assert.deepEqual((await saved(again)).at(-1), { wallpaperFilters: { mine: {}, browse: {} } });
      // Escape is not for a sidebar that is in nobody's way.
      await genre(again, SIDE, 'Nature').focus();
      await again.keyboard.press('Escape');
      assert.ok(await again.isVisible(SIDE));
    });

    test('in a narrow window the filters lie over the cards, when they are asked for', async (t) => {
      const page = await browse(t, null, { viewport: { width: 760, height: 800 } });
      const wide = () => page.evaluate(() => document.querySelector('#wbGrid').clientWidth);
      const before = await wide();
      assert.ok(!await page.isVisible(SIDE));
      await page.click('#wbFold');
      assert.ok(await page.isVisible(SIDE));
      assert.equal(await wide(), before);
      const [side, grid] = [await page.locator(SIDE).boundingBox(), await page.locator('#wbGrid').boundingBox()];
      assert.ok(side.x < grid.x + 20 && side.x + side.width > grid.x + 200 && side.x + side.width < 760, JSON.stringify(side));
      assert.ok(side.height > 250, `${side.height} high`);
      await box(page, SIDE, 'only', 'HDR').click();
      assert.ok(await page.isVisible(SIDE)); // more may be wanted
      await page.keyboard.press('Escape');
      assert.ok(!await page.isVisible(SIDE));
      assert.equal(await page.evaluate(() => document.activeElement.id), 'wbFold');
      // A click beside it only closes it.
      await page.selectOption('#wbSort', 'newest');
      await box(page, SIDE, 'only', 'HDR').evaluate((i) => i.click());
      await cards(page, 30);
      await page.click('#wbFold');
      await page.mouse.click(side.x + side.width + 40, side.y + 120);
      assert.ok(!await page.isVisible(SIDE));
      assert.equal(await count(page, 'workshop_open'), 0);
      // The other view begins without them too, and none of this is remembered.
      await page.click('#wbFold');
      await view(page, 'mine');
      assert.ok(!await page.isVisible('#wpSide'));
      await view(page, 'browse');
      assert.ok(!await page.isVisible(SIDE));
      assert.ok(!JSON.stringify(await saved(page)).includes('folded'));
      // Made wider, there is place for it.
      await page.setViewportSize({ width: 1280, height: 800 });
      await until(page, () => !document.querySelector('#wbSide').hidden);
      // Nothing sticks out to the side.
      for (const width of [760, 1000, 1001, 1280]) {
        await page.setViewportSize({ width, height: 800 });
        await settled(page);
        assert.deepEqual(await page.evaluate(() => [...document.querySelectorAll('#page-wallpapers, #page-wallpapers .card, .wf-side:not([hidden])')].filter((x) => x.scrollWidth > x.clientWidth).map((x) => x.className)), [], String(width));
      }
    });

    for (const [which, id] of [['mine', '#wp'], ['browse', '#wb']]) {
      test(`what lies under the filters is out of reach until they are closed: ${which}`, async (t) => {
        const page = await browse(t, null, { viewport: { width: 760, height: 800 } });
        await view(page, which);
        const card = `${id}Grid .wp-play`;
        // The titles that Chromium tells a screen reader.
        const reader = await page.context().newCDPSession(page);
        const seen = async () => {
          const { nodes } = await reader.send('Accessibility.getFullAXTree');
          const told = new Set(nodes.filter((x) => !x.ignored && x.name).map((x) => x.name.value));
          return (await page.locator(`${id}Grid .wp-title`).allTextContents()).filter((title) => [...told].some((name) => name.includes(title)));
        };
        const inCards = () => page.evaluate((g) => document.querySelector(g).contains(document.activeElement), `${id}Grid`);
        const open = async () => { await page.click(`${id}Fold`); assert.ok(await page.isVisible(`${id}Side`)); };
        const closed = async (how) => {
          assert.ok(!await page.isVisible(`${id}Side`), how);
          assert.equal(await page.evaluate(() => document.activeElement.id), `${id.slice(1)}Fold`, how);
        };
        const before = await seen();
        assert.ok(before.length > 3, `${before}`);
        await open();
        // With the keyboard, from the last of the filters.
        await page.focus(`${id}Side .wf-genre:last-of-type`);
        for (let i = 0; i < 3; i++) { await page.keyboard.press('Tab'); assert.ok(!await inCards(), `${i + 1} times Tab`); }
        await page.locator(card).first().evaluate((b) => b.focus());
        assert.ok(!await inCards());
        // And for a screen reader.
        assert.deepEqual(await seen(), []);
        // Escape closes them wherever the focus is: on nothing, after a click on text,
        await page.click(`${id}Side .wf-head b`);
        assert.equal(await page.evaluate(() => document.activeElement.tagName), 'BODY');
        await page.keyboard.press('Escape');
        await closed('on nothing');
        // in the filters, in the tools, and on the rest of the page.
        for (const place of [`${id}Side input`, `${id}Search`, '#wpVolume', '#wpStop']) {
          await open();
          await page.locator(place).first().focus();
          await page.keyboard.press('Escape');
          await closed(place);
        }
        assert.deepEqual(await seen(), before);
        await page.locator(card).first().focus();
        assert.ok(await inCards());
        // Also by another click on the button, or by going to the other list and back.
        await open();
        await page.click(`${id}Fold`);
        await closed('the button');
        await open();
        await view(page, which === 'mine' ? 'browse' : 'mine');
        await view(page, which);
        assert.ok(!await page.isVisible(`${id}Side`));
        assert.deepEqual(await seen(), before);
        // In a wide window they stand beside the cards, and Escape is not for them.
        await open();
        await page.locator(`${id}Side input`).first().focus();
        await page.setViewportSize({ width: 1280, height: 800 });
        await until(page, (g) => !document.querySelector(g).closest('[inert]'), `${id}Grid`);
        await page.keyboard.press('Escape');
        assert.ok(await page.isVisible(`${id}Side`));
        assert.ok((await seen()).length > 3);
        // Made narrow again they go, and the keyboard goes on with their button.
        assert.ok(await page.evaluate((side) => document.querySelector(side).contains(document.activeElement), `${id}Side`));
        await page.setViewportSize({ width: 760, height: 800 });
        await until(page, (side) => document.querySelector(side).hidden, `${id}Side`);
        await closed('narrow again');
        assert.equal(await count(page, 'workshop_open'), 0);
      });
    }

    test('another panel can lie over the cards in the same way, one at a time', async (t) => {
      const page = await browse(t, null, { viewport: { width: 760, height: 800 } });
      await page.evaluate(() => {
        const panel = document.createElement('aside');
        panel.id = 'other';
        document.querySelector('#wbSide').parentNode.append(panel);
        window.lay = (open) => { panel.hidden = !open; wpLayOver(panel, open, () => { window.lay(false); document.querySelector('#wbSearch').focus(); }); };
        window.lay(true);
      });
      const state = () => page.evaluate(() => [['#other', '#wbSide', '.wb-foot'].map((x) => !document.querySelector(x).closest('[inert], [hidden]')), document.activeElement.id]);
      assert.deepEqual((await state())[0], [true, false, false]);
      await page.click('#wbFold');
      assert.deepEqual(await state(), [[false, true, false], 'wbFold']);
      await page.evaluate(() => window.lay(true));
      assert.deepEqual((await state())[0], [true, false, false]);
      // Escape is for this page only as long as it is shown.
      await page.click('nav button[data-page="devices"]');
      await page.keyboard.press('Escape');
      await page.click('nav button[data-page="wallpapers"]');
      assert.deepEqual((await state())[0], [true, false, false]);
      // What has to do with the other one only leaves this one alone.
      await page.evaluate(() => Object.keys(wfViews).forEach(wfShow));
      assert.deepEqual((await state())[0], [true, false, false]);
      assert.ok(await page.isVisible('#wpBrowse .wf-cover'));
      await page.keyboard.press('Escape');
      assert.deepEqual(await state(), [[false, false, true], 'wbSearch']);
      await page.click('#wbFold');
      await page.evaluate(() => { document.querySelector('#other').hidden = true; wpLayOver(document.querySelector('#other'), false); });
      assert.deepEqual((await state())[0], [false, true, false]);
      assert.ok(await page.isVisible('#wpBrowse .wf-cover'));
    });

    test('a click subscribes, and what has arrived plays with the next one', async (t) => {
      const page = await browse(t, (steam, w, d) => two(d));
      const one = item(page, 'Item 1005').locator('.wp-play');
      await badgeIs(page, 'Item 1005', 'Subscribe');
      await page.evaluate(() => app.hold('workshop_subscribe'));
      await one.dblclick();
      await badgeIs(page, 'Item 1005', 'Subscribing\u2026');
      assert.equal(await one.getAttribute('aria-disabled'), 'true');
      await page.evaluate(() => app.release('workshop_subscribe'));
      await settled(page);
      await one.click({ force: true });
      assert.deepEqual(await subscribed(page), ['5005']);
      await badgeIs(page, 'Item 1005', 'Subscribing\u2026');
      await goes(page, '5005', 'downloading'); // Steam doesn't say how much it is
      await badgeIs(page, 'Item 1005', 'Downloading\u2026');
      assert.equal(await item(page, 'Item 1005').locator('.ws-bar').count(), 0);
      await goes(page, '5005', 'downloading', { done: 43.9e6, of: 100e6 });
      await badgeIs(page, 'Item 1005', 'Downloading 43%');
      assert.equal(await item(page, 'Item 1005').locator('.ws-bar span').evaluate((b) => b.style.width), '43%');
      // Also under another search.
      await types(page, 'Scene');
      await until(page, () => document.querySelectorAll('#wbGrid .wp-card').length === 27);
      await allTypes(page);
      await cards(page, 30);
      await calm(page);
      await badgeIs(page, 'Item 1005', 'Downloading 43%');
      await goes(page, '5005', 'done');
      await badgeIs(page, 'Item 1005', 'Finishing\u2026');
      assert.equal(await one.getAttribute('aria-disabled'), 'true');

      await page.evaluate(() => app.arrived('5005'));
      await badgeIs(page, 'Item 1005', 'Play');
      assert.equal(await one.getAttribute('aria-disabled'), null);
      await until(page, () => [...document.querySelectorAll('#wpGrid .wp-title')].some((x) => x.textContent === 'Item 1005'));
      assert.equal(await count(page, 'wallpapers_scan'), 0);
      assert.deepEqual(await picks(page), []); // nothing plays by itself
      // On the chosen monitor, as in My wallpapers.
      await chip(page, 2);
      await one.click();
      const PATH = workshop('5005', '', 'video').path;
      await nowIs(page, ['Item 1005 | Starting\u2026']);
      await badgeIs(page, 'Item 1005', 'Starting\u2026');
      assert.deepEqual(await picks(page), [{ monitorId: RIGHT.id, path: PATH }]);
      await state(page, 'playing');
      await badgeIs(page, 'Item 1005', 'Playing');
      assert.deepEqual(await page.locator('#wbGrid .on .wp-title').allTextContents(), ['Item 1005']);
      await state(page, 'failed', 'It broke.');
      await badgeIs(page, 'Item 1005', 'Failed');
      assert.deepEqual(await now(page), ['Item 1005 | Failed: It broke.']);
      await page.click('#wpStop');
      await badgeIs(page, 'Item 1005', 'Play');
      assert.deepEqual([await subscribed(page), await opened(page)], [['5005'], []]);
      // The app refuses to play one: said here too.
      await page.evaluate(() => { app.rejects.wallpapers_pick = 'This one is gone, or its drive is.'; });
      await one.click();
      await until(page, () => $('#wpMsg').textContent === 'Could not play Item 1005: This one is gone, or its drive is.');
      assert.ok(await page.isVisible('#wpMsg'));
    });

    test('where subscribing fails the card says why and Steam is opened, and a click tries again, but not a double one', async (t) => {
      const page = await browse(t);
      const one = item(page, 'Item 1005').locator('.wp-play');
      const off = () => one.getAttribute('aria-disabled');
      await stopClock(page);
      await one.click();
      await goes(page, '5005', 'failed', { why: CLOSED }); // at once, in the middle of a double click
      await badgeIs(page, 'Item 1005', 'Waiting for Steam');
      await whyIs(page, 'Item 1005', CLOSED + INSTEAD);
      assert.deepEqual(await opened(page), ['5005']);
      await one.click({ force: true });
      await page.clock.runFor(999);
      await one.click({ force: true });
      assert.equal(await off(), 'true');
      assert.deepEqual(await subscribed(page), ['5005']);
      await page.clock.runFor(1);
      assert.equal(await off(), null);
      assert.equal(await one.getAttribute('title'), 'Click to subscribe here again.');
      await one.dblclick();
      await badgeIs(page, 'Item 1005', 'Subscribing\u2026');
      await whyIs(page, 'Item 1005', '');
      assert.equal(await one.getAttribute('title'), null);
      assert.deepEqual(await subscribed(page), ['5005', '5005']);
      // This time Steam doesn't open either. The app still waits since the first time.
      await page.evaluate(() => { app.data.steam.noSteam = "Steam didn't open."; });
      await goes(page, '5005', 'failed', { why: CLOSED });
      await whyIs(page, 'Item 1005', CLOSED + " Steam didn't open.");
      await badgeIs(page, 'Item 1005', 'Waiting for Steam');
      await page.evaluate(() => app.arrived('5005'));
      await badgeIs(page, 'Item 1005', 'Play');
      await whyIs(page, 'Item 1005', '');
      await page.clock.runFor(1000);
      assert.equal(await off(), null);
      assert.deepEqual(await opened(page), ['5005', '5005']);
      assert.deepEqual(await picks(page), []);
    });

    test('several at once: each once, in order, each with its own state', async (t) => {
      const page = await browse(t);
      for (const n of [1005, 1006, 1007, 1008]) await item(page, 'Item ' + n).locator('.wp-play').click();
      assert.deepEqual(await subscribed(page), ['5005', '5006', '5007', '5008']);
      await goes(page, '5005', 'downloading', { done: 1, of: 2 });
      await goes(page, '5006', 'downloading', { done: 1, of: 1000 });
      await goes(page, '5007', 'done');
      await badgeIs(page, 'Item 1005', 'Downloading 50%');
      await badgeIs(page, 'Item 1006', 'Downloading 0%');
      await badgeIs(page, 'Item 1007', 'Finishing\u2026');
      await badgeIs(page, 'Item 1008', 'Subscribing\u2026');
      await badgeIs(page, 'Item 1009', 'Subscribe');
      await page.evaluate(() => app.arrived('5007'));
      await badgeIs(page, 'Item 1007', 'Play');
      await badgeIs(page, 'Item 1005', 'Downloading 50%');
      assert.deepEqual(await now(page), []);
    });

    test('several that fail together open Steam once, for the first, and each can be clicked again', async (t) => {
      const page = await browse(t);
      for (const n of [1005, 1006, 1007]) await item(page, 'Item ' + n).locator('.wp-play').click();
      await goes(page, '5006', 'downloading', { done: 1, of: 2 });
      await page.evaluate((why) => { for (const id of ['5005', '5006', '5007']) app.goes(id, 'failed', { why }); }, CLOSED);
      await whyIs(page, 'Item 1005', CLOSED + INSTEAD);
      await badgeIs(page, 'Item 1005', 'Waiting for Steam');
      // This one is on its way all the same.
      await whyIs(page, 'Item 1006', "Steam has subscribed to it, but it isn't all here yet. " + CLOSED);
      await badgeIs(page, 'Item 1006', 'Waiting for Steam');
      await whyIs(page, 'Item 1007', CLOSED);
      await badgeIs(page, 'Item 1007', 'Subscribe');
      assert.deepEqual(await opened(page), ['5005']);
      await page.evaluate(() => app.arrived('5006'));
      await badgeIs(page, 'Item 1006', 'Play');
      await whyIs(page, 'Item 1006', '');
      // Clicked again, it is one of its own.
      await opens(page, 'Item 1007', '5007');
      await whyIs(page, 'Item 1007', CLOSED + INSTEAD);
      assert.deepEqual(await opened(page), ['5005', '5007']);
    });

    test('what the app refuses at once is said, and Steam stays closed', async (t) => {
      const page = await browse(t);
      const BUSY = 'Steam is still busy with this one. Try again in a moment.';
      // Asked for before this page was made: it knows nothing of that.
      await page.evaluate(() => { app.data.steam.going['5005'] = { id: '5005', wish: 'unsubscribe', state: 'asking', done: 0, of: 0, why: null }; });
      await item(page, 'Item 1005').locator('.wp-play').click();
      await whyIs(page, 'Item 1005', BUSY);
      await badgeIs(page, 'Item 1005', 'Subscribe');
      await goes(page, '5005', 'gone');
      await item(page, 'Item 1005').locator('.wp-play').click();
      await badgeIs(page, 'Item 1005', 'Subscribing\u2026');
      await whyIs(page, 'Item 1005', '');
      assert.deepEqual(await opened(page), []);
    });

    test('a page that comes back shows what goes on, but not from an old answer', async (t) => {
      const page = await browse(t, (steam) => {
        const going = (id, more) => { steam.going[id] = { id, wish: 'subscribe', state: 'downloading', done: 43, of: 100, why: null, ...more }; };
        going('5005');
        going('1001', { wish: 'unsubscribe', state: 'gone', done: 0, of: 0 }); // its files are still there
      });
      await badgeIs(page, 'Item 1005', 'Downloading 43%');
      await badgeIs(page, 'Forest Rain', 'Unsubscribing\u2026');
      await goes(page, '1001', 'gone');
      await badgeIs(page, 'Forest Rain', 'Subscribe');
      // The other view, and another page.
      for (const [leave, back] of [[() => view(page, 'mine'), () => view(page, 'browse')], [() => go(page, 'devices'), () => go(page, 'wallpapers')]]) {
        await leave();
        await back();
        await badgeIs(page, 'Item 1005', 'Downloading 43%');
      }
      // It is done while the list is asked for: what that says of it is old.
      await page.evaluate(() => app.delay('workshop_browse'));
      await page.selectOption('#wbSort', 'topRated');
      await until(page, () => app.late.workshop_browse.length === 1);
      await goes(page, '5005', 'failed', { why: CLOSED });
      await page.evaluate(() => app.arrived('5005'));
      await page.evaluate(() => app.arrive('workshop_browse'));
      await cards(page, 30);
      await badgeIs(page, 'Item 1005', 'Play');
      // And what is unsubscribed from meanwhile doesn't come back.
      await page.evaluate(() => { app.data.steam.going['5005'] = { id: '5005', wish: 'unsubscribe', state: 'asking' }; app.delay('workshop_browse'); });
      await page.selectOption('#wbSort', 'updated');
      await until(page, () => app.late.workshop_browse.length === 1);
      await goes(page, '5005', 'gone');
      await page.evaluate(() => app.arrive('workshop_browse'));
      await cards(page, 30);
      await badgeIs(page, 'Item 1005', 'Subscribe');
    });

    test('"Not installed yet" keeps what is on its way, and what has just arrived stays in its place', async (t) => {
      const page = await browse(t);
      await item(page, 'Item 1005').locator('.wp-play').click();
      await goes(page, '5005', 'downloading', { done: 43, of: 100 });
      await box(page, SIDE, 'only', 'Not installed yet').click();
      await until(page, () => app.count('workshop_browse') === 2);
      await badgeIs(page, 'Item 1005', 'Downloading 43%');
      const before = await found(page);
      await goes(page, '5005', 'done');
      await page.evaluate(() => app.arrived('5005'));
      await badgeIs(page, 'Item 1005', 'Play');
      await lookAgain(page);
      assert.deepEqual(await found(page), before);
      // So does a preset whose other part is on its way, and what isn't quite gone. In
      // a new list the others that are there are left out.
      await page.evaluate((why) => {
        app.download('5006', true, why);
        app.data.wallpapers.items.at(-1).needs = '5020';
        app.download('5007');
        for (const [id, wish] of [['5020', 'subscribe'], ['5007', 'unsubscribe']]) {
          app.data.steam.going[id] = { id, wish, state: 'asking', done: 0, of: 0, why: null };
          app.emit('workshop-progress', app.data.steam.going[id]);
        }
      }, NO_BASE);
      await page.selectOption('#wbSort', 'topRated');
      await until(page, () => app.count('workshop_browse') === 3);
      await badgeIs(page, 'Item 1006', 'Subscribing\u2026');
      await whyIs(page, 'Item 1006', NO_BASE);
      await badgeIs(page, 'Item 1007', 'Unsubscribing\u2026');
      assert.ok(!(await found(page)).includes('Item 1005'));
    });

    test('a preset without the one it is based on: a button shows that one in Browse, and only a click there gets it', async (t) => {
      const page = await browse(t, (steam, w) => {
        w.items.push(workshop('5005', 'Item 1005', 'scene', { trouble: NO_BASE, needs: BASE }));
        steam.items.push({ ...steam.items[0], id: BASE, title: 'Rain Base' });
      });
      const views = [['browse', '#wbGrid'], ['mine', '#wpGrid']];
      const inView = (grid) => page.locator(`${grid} .wp-card`, { has: page.locator('.wp-title', { hasText: /^Item 1005$/ }) });
      const says = async (badge, why, shows) => {
        for (const [v, grid] of views) {
          await view(page, v);
          const one = inView(grid), badges = one.locator('.wp-badge');
          // At rest only the cards of the Workshop say what a click does.
          const wanted = v === 'mine' && ['Play', 'Open in Steam'].includes(badge) ? [] : [badge];
          await until(page, ([g, w]) => {
            const c = [...document.querySelectorAll(g + ' .wp-card')].find((x) => x.querySelector('.wp-title').textContent === 'Item 1005');
            return JSON.stringify([...c.querySelectorAll('.wp-badge')].map((x) => x.textContent)) === w;
          }, [grid, JSON.stringify(wanted)]);
          assert.equal(await badges.count(), wanted.length);
          assert.deepEqual(await one.locator('.wp-why').allTextContents(), why ? [why] : [], v);
          assert.equal(await one.locator('button:visible', { hasText: SHOW }).count(), shows ? 1 : 0, v);
        }
      };
      await says('Open in Steam', NO_BASE, true);
      assert.equal(await inView('#wpGrid').locator('button', { hasText: SHOW }).getAttribute('aria-label'), SHOW + ', for Item 1005');
      // From both views, with what was looked at before.
      await view(page, 'browse');
      await page.fill('#wbSearch', 'Item 100');
      await cards(page, 7);
      await box(page, SIDE, 'types', 'Scene').click();
      await box(page, SIDE, 'types', 'Web').click();
      await cards(page, 2);
      await calm(page);
      for (const [v, grid] of views) {
        await view(page, v);
        const n = await count(page, 'workshop_browse');
        const show = v === 'browse' ? item(page, 'Item 1005') : inView(grid);
        await show.locator('button', { hasText: SHOW }).dblclick();
        await until(page, () => document.querySelectorAll('#wbGrid .wp-title').length === 1 && document.querySelector('#wbGrid .wp-title').textContent === 'Rain Base');
        assert.deepEqual(await page.locator('#wpView [aria-pressed="true"]').allTextContents(), ['Browse Workshop']);
        assert.equal(await page.inputValue('#wbSearch'), BASE);
        assert.deepEqual((await asked(page)).slice(n).map((q) => q.search), [BASE]);
        await footIs(page, '\u201cItem 1005\u201d is based on this one.');
        await badgeIs(page, 'Rain Base', 'Subscribe');
        // The way back: a button, or a search that is cleared.
        await page.click('#wbFoot button:text-is("Go back")');
        assert.deepEqual(await page.locator('#wpView [aria-pressed="true"]').allTextContents(), [v === 'browse' ? 'Browse Workshop' : 'My wallpapers']);
        await view(page, 'browse');
        await cards(page, 2);
        await settled(page);
        assert.deepEqual((await asked(page)).slice(n).map((q) => q.search), [BASE]); // what was here is still known
        assert.equal(await page.inputValue('#wbSearch'), 'Item 100');
      }
      assert.deepEqual([await subscribed(page), await opened(page)], [[], []]);
      await view(page, 'mine');
      await inView('#wpGrid').locator('button', { hasText: SHOW }).focus();
      await page.keyboard.press('Enter');
      await badgeIs(page, 'Rain Base', 'Subscribe');
      await page.keyboard.press('Enter');
      await calm(page);
      await page.keyboard.press('Enter');
      assert.deepEqual(await subscribed(page), []);
      await item(page, 'Rain Base').locator('.wp-play').click();
      assert.deepEqual(await subscribed(page), [BASE]);
      await page.fill('#wbSearch', '');
      await cards(page, 24);
      const { page: _, ...rest } = (await asked(page)).at(-1);
      assert.deepEqual(rest, { search: '', sort: 'trend', days: 7, types: ['Video'], ratings: ['Everyone'] });
      await allTypes(page);
      await cards(page, 30);
      // Its card tells how that goes on.
      await says('Subscribing\u2026', NO_BASE, true);
      await goes(page, BASE, 'downloading', { done: 43, of: 100 });
      await says('Downloading 43%', NO_BASE, true);
      await goes(page, BASE, 'failed', { why: CLOSED });
      await says('Waiting for Steam', "Steam has subscribed to it, but it isn't all here yet. " + CLOSED, true);
      await page.evaluate((id) => app.arrived(id), BASE);
      await until(page, () => ![...document.querySelectorAll('#wpGrid .wp-card')].some((c) => c.textContent.includes('isn\'t installed')));
      await says('Play', '', false);
      assert.deepEqual(await picks(page), []);
      await view(page, 'browse');
      await inView('#wbGrid').locator('.wp-play').click();
      await nowIs(page, ['Item 1005 | Starting\u2026']);
    });

    // Far down in Browse there is a preset, and it is in view.
    async function farDown(t) {
      const page = await browse(t, (steam, w) => {
        for (const n of ['5005', '5065']) w.items.push(workshop(n, 'Item 1' + n.slice(1), 'scene', { trouble: NO_BASE, needs: BASE }));
        w.items.push(workshop('5006', 'Item 1006', 'scene', { trouble: NO_BASE, needs: '700701' }));
        steam.items.push(...['Rain Base', 'Snow Base'].map((title, i) => ({ ...steam.items[0], id: '70070' + i, title })));
      });
      for (const n of [60, 77]) { await scroll(page, END); await cards(page, n); }
      await item(page, 'Item 1065').scrollIntoViewIfNeeded();
      await calm(page);
      return page;
    }
    const place = (page) => page.evaluate(() => document.querySelector('#wbGrid').scrollTop);
    const goBack = (page) => page.click('#wbFoot button:text-is("Go back")');
    const show = (page, grid, title) => page.locator(`${grid} .wp-card`, { hasText: title }).locator('button', { hasText: SHOW }).click();
    const focus = (page) => page.evaluate(() => {
      const el = document.activeElement, card = el.closest('.wp-card');
      return card ? `${card.querySelector('.wp-title').textContent}: ${el.className}` : el.tagName;
    });

    test('from what a preset needs, Go back leads to where one was', async (t) => {
      const page = await farDown(t);
      const top = await place(page), y = () => item(page, 'Item 1065').evaluate((el) => el.getBoundingClientRect().top), at = await y();
      const n = await count(page, 'workshop_browse');
      assert.ok(top > 1000);
      await show(page, '#wbGrid', 'Item 1065');
      await footIs(page, '\u201cItem 1065\u201d is based on this one.');
      await goBack(page);
      await cards(page, 77);
      await settled(page);
      assert.deepEqual([await place(page), await y()], [top, at]);
      assert.equal(await focus(page), 'Item 1065: ws-needs');
      await until(page, () => [...document.querySelectorAll('#wbGrid .wp-card')].find((c) => c.textContent.includes('Item 1065')).querySelector('img'));
      await footIs(page, "That's all");
      // The other part arrives while it is shown: that is to be seen afterwards.
      await show(page, '#wbGrid', 'Item 1065');
      await badgeIs(page, 'Rain Base', 'Subscribe');
      await calm(page);
      await item(page, 'Rain Base').locator('.wp-play').click();
      await page.evaluate((id) => app.arrived(id), BASE);
      await badgeIs(page, 'Rain Base', 'Play');
      await settled(page);
      await goBack(page);
      assert.equal(await item(page, 'Item 1065').locator('.wp-badge').textContent(), 'Play'); // at once
      await badgeIs(page, 'Item 1005', 'Play');
      await badgeIs(page, 'Rain Base', 'Play');
      await whyIs(page, 'Item 1065', '');
      assert.ok(Math.abs(await y() - at) < 2);
      assert.equal(await focus(page), 'Item 1065: wp-play');
      assert.equal(await count(page, 'workshop_browse'), n + 2);
      assert.deepEqual([await subscribed(page), await picks(page)], [[BASE], []]);
      // From My wallpapers: Browse is as it was, too.
      await scroll(page, top);
      await view(page, 'mine');
      await show(page, '#wpGrid', 'Item 1006');
      await badgeIs(page, 'Snow Base', 'Subscribe');
      await goBack(page);
      assert.equal(await focus(page), 'Item 1006: ws-needs');
      await view(page, 'browse');
      await cards(page, 77);
      await settled(page);
      assert.equal(await place(page), top);
      assert.equal(await count(page, 'workshop_browse'), n + 3);
      // With other filters it is another list. The keyboard goes on there.
      await scroll(page, 0);
      await show(page, '#wbGrid', 'Item 1006');
      await badgeIs(page, 'Snow Base', 'Subscribe');
      await box(page, SIDE, 'types', 'Web').click();
      await until(page, (m) => app.count('workshop_browse') === m, n + 5);
      await footIs(page, '\u201cItem 1006\u201d is based on this one.');
      await goBack(page);
      await until(page, () => document.querySelectorAll('#wbGrid .wp-card').length > 1);
      assert.deepEqual((await asked(page)).at(-1).types, ['Scene', 'Video']);
      assert.match(await focus(page), /: wp-card/);
    });

    test('a second look at what a preset needs keeps the first way back', async (t) => {
      const page = await farDown(t);
      await page.fill('#wbSearch', 'Item 100');
      await cards(page, 7);
      await calm(page);
      const mine = ['Item 1001', 'Item 1004', 'Item 1005', 'Item 1006', 'Item 1007', 'Item 1008', 'Item 1009'];
      assert.deepEqual(await found(page), mine);
      await show(page, '#wbGrid', 'Item 1005');
      await badgeIs(page, 'Rain Base', 'Subscribe');
      for (const [title, base] of [['Item 1006', 'Snow Base'], ['Item 1005', 'Rain Base']]) {
        await view(page, 'mine');
        await show(page, '#wpGrid', title);
        await badgeIs(page, base, 'Subscribe');
        await footIs(page, `\u201c${title}\u201d is based on this one.`);
      }
      await goBack(page);
      assert.deepEqual(await page.locator('#wpView [aria-pressed="true"]').allTextContents(), ['My wallpapers']);
      assert.equal(await focus(page), 'Item 1005: ws-needs');
      await view(page, 'browse');
      assert.equal(await page.inputValue('#wbSearch'), 'Item 100');
      assert.deepEqual(await found(page), mine);
      await footIs(page, "That's all of them.");
    });

    test('a question in Browse goes with the list it was asked in', async (t) => {
      const page = await browse(t);
      await item(page, 'Forest Rain').locator('.ws-leave').click();
      assert.equal(await page.locator('.ws-ask').count(), 1);
      await page.selectOption('#wbSort', 'newest');
      await until(page, () => app.count('workshop_browse') === 2 && document.querySelectorAll('#wbGrid .wp-card').length);
      await lookAgain(page);
      assert.equal(await page.locator('.ws-ask').count(), 0);
      await view(page, 'mine');
      await card(page, 'Neon Street').locator('.ws-leave').click();
      // One in My wallpapers stays, whatever becomes of the list in Browse.
      await page.evaluate(() => { const box = document.querySelector('#wbSort'); box.value = 'trend'; box.dispatchEvent(new Event('change')); });
      await page.waitForTimeout(500);
      assert.equal(await page.locator('#wpGrid .ws-ask').count(), 1);
    });

    test('a card that the user has scrolled to takes the first click', async (t) => {
      const page = await browse(t, (steam, w) => { w.items = []; steam.sends = { 1: 30 }; });
      await scroll(page, 500);
      await settled(page);
      await calm(page);
      const b = await page.locator('#wbGrid').boundingBox(), spot = [b.x + 60, b.y + b.height / 2];
      const under = () => page.evaluate(([x, y]) => { const c = document.elementFromPoint(x, y).closest('.wp-card'); return c && c.dataset.id; }, spot);
      await page.mouse.move(...spot);
      const wheel = async (by) => {
        const [was, id] = [await place(page), await under()];
        await page.mouse.wheel(0, by);
        await until(page, (y) => document.querySelector('#wbGrid').scrollTop === y, was + by);
        await settled(page);
        assert.ok(await under() && await under() !== id);
      };
      const clicked = async () => { const id = await under(); await page.mouse.click(...spot); return id; };
      const wanted = [];
      await wheel(-300);
      wanted.push(await clicked());
      assert.deepEqual(await subscribed(page), wanted);
      // Also one that has only just been made, further down.
      await page.evaluate(() => app.hold('workshop_browse'));
      const end = await page.evaluate(() => { const g = document.querySelector('#wbGrid'); return g.scrollHeight - g.clientHeight; });
      await scroll(page, end - 20);
      await until(page, () => (app.held.workshop_browse || []).length);
      await calm(page);
      await page.evaluate(() => app.release('workshop_browse'));
      await cards(page, 60);
      await wheel(600);
      wanted.push(await clicked());
      assert.ok(+wanted[1] > 5030, wanted[1]);
      assert.deepEqual(await subscribed(page), wanted);
      // The page scrolls to the top for another list: nobody has asked for that card.
      await page.evaluate(() => { const box = document.querySelector('#wbSort'); box.value = 'newest'; box.dispatchEvent(new Event('change')); });
      await until(page, () => app.count('workshop_browse') === 3 && document.querySelectorAll('#wbGrid .wp-card').length);
      await settled(page);
      assert.ok(await clicked());
      assert.deepEqual(await subscribed(page), wanted);
    });

    test('what a preset needs and cannot be shown says why, as for a pasted link', async (t) => {
      const page = await browse(t, (steam, w) => {
        for (const [id, needs] of [['5005', BASE], ['5006', '800800'], ['5007', '42']]) w.items.push(workshop(id, 'Item 1' + id.slice(1), 'scene', { trouble: NO_BASE, needs }));
        steam.items.push({ ...steam.items[0], id: BASE, title: 'Rain Base', tags: ['Mature'] });
      });
      await item(page, 'Item 1005').locator('button', { hasText: SHOW }).click();
      await footIs(page, 'This one is rated Mature. Choose that under "Age rating" to see it.');
      await box(page, SIDE, 'ratings', 'Mature').click();
      await badgeIs(page, 'Rain Base', 'Subscribe');
      await page.click('#wbFoot button:text-is("Go back")');
      await cards(page, 30);
      await calm(page);
      await item(page, 'Item 1006').locator('button', { hasText: SHOW }).click(); // another game's, or none at all
      await footIs(page, 'Nothing in the Workshop matches \u201c800800\u201d.');
      await page.click('#wbFoot button:text-is("Go back")');
      await cards(page, 30);
      // Too short for an item's number: that would search for a word.
      await whyIs(page, 'Item 1007', NO_BASE);
      assert.equal(await item(page, 'Item 1007').locator('button', { hasText: SHOW }).count(), 0);
      assert.deepEqual([await subscribed(page), await opened(page)], [[], []]);
    });

    test('the first click after a list was made anew counts for nothing if it comes too soon', async (t) => {
      const error = { ok: false, error: TOO_MANY, unreadable: false };
      const page = await browse(t, (steam, w) => { w.items = []; steam.next.push(error); });
      const at = async (selector) => { const b = await page.locator(selector).boundingBox(); return [b.x + b.width / 2, b.y + b.height / 2]; };
      const spot = await at('#wbFoot button:text-is("Try again")');
      await page.mouse.click(...spot);
      await cards(page, 30);
      await page.mouse.click(...spot);
      await page.waitForTimeout(200);
      await page.mouse.click(...spot);
      assert.deepEqual(await subscribed(page), []);
      await item(page, 'Item 1001').locator('.wp-play').click(); // nor on another one of them
      assert.deepEqual(await subscribed(page), []);
      await calm(page);
      await page.mouse.click(...spot);
      assert.equal((await subscribed(page)).length, 1);
      // The keyboard goes on at the first card, but not on a button that does something.
      await page.evaluate((e) => app.data.steam.next.push(e), error);
      await page.selectOption('#wbSort', 'newest');
      await footIs(page, TOO_MANY);
      await page.focus('#wbFoot button');
      await page.keyboard.down('Enter');
      await cards(page, 30);
      await page.keyboard.down('Enter'); // it is still held
      await page.keyboard.up('Enter');
      await calm(page);
      await page.keyboard.press('Enter');
      assert.equal((await subscribed(page)).length, 1);
      const first = (await found(page))[0];
      assert.equal(await page.evaluate(() => document.activeElement.querySelector('.wp-title').textContent), first);
      await page.keyboard.press('Tab');
      assert.ok(await page.evaluate(() => document.activeElement.matches('#wbGrid .wp-card:first-child .wp-play')));
      await page.keyboard.press('Enter');
      assert.equal((await subscribed(page)).length, 2);
    });

    test('a key that is held counts once', async (t) => {
      const page = await browse(t);
      const one = item(page, 'Item 1005').locator('.wp-play');
      await stopClock(page);
      await one.focus();
      await page.keyboard.down('Enter');
      await badgeIs(page, 'Item 1005', 'Subscribing\u2026');
      await goes(page, '5005', 'failed', { why: CLOSED });
      await badgeIs(page, 'Item 1005', 'Waiting for Steam');
      await page.clock.runFor(2000);
      assert.equal(await one.getAttribute('aria-disabled'), null);
      await page.keyboard.down('Enter');
      await page.keyboard.down('Enter');
      assert.deepEqual([await subscribed(page), await opened(page)], [['5005'], ['5005']]);
      await page.keyboard.up('Enter');
      await page.keyboard.press('Enter');
      assert.deepEqual(await subscribed(page), ['5005', '5005']);
    });

    test('a card that comes up under the pointer, or gets the focus from the page, takes no click at once', async (t) => {
      const page = await browse(t);
      await view(page, 'mine');
      const at = async (title) => { const b = await card(page, title).locator('.wp-play').boundingBox(); return [b.x + b.width / 2, b.y + b.height / 2]; };
      const spot = await at('Neon Street');
      await page.mouse.move(...spot);
      await page.evaluate(() => {
        app.data.steam.items[4].title = 'A new one';
        app.download('5005');
        app.data.wallpapers.items.unshift(app.data.wallpapers.items.pop()); // the first one by name
        app.emit('workshop-arrived', { id: '5005', path: app.data.wallpapers.items[0].path, why: null, listed: true });
      });
      await until(page, () => document.querySelector('#wpGrid .wp-title').textContent === 'A new one');
      await page.mouse.click(...spot);
      await page.mouse.move(spot[0] + 1, spot[1]); // a hand isn't that still
      await page.mouse.click(...spot);
      await settled(page);
      assert.deepEqual(await picks(page), []);
      await card(page, 'A new one').locator('.wp-play').click(); // that is meant
      assert.equal((await picks(page)).length, 1);
      await calm(page);
      await page.mouse.click(...spot);
      assert.equal((await picks(page)).length, 2);
      // The button goes, so the page gives the focus to a card.
      await genre(page, '#wpSide', 'Nature').click();
      await page.focus('#wpEmpty button');
      await page.keyboard.press('Enter');
      assert.ok(await page.evaluate(() => document.activeElement.matches('#wpGrid .wp-play')));
      await page.keyboard.press('Enter');
      assert.equal((await picks(page)).length, 2);
      await calm(page);
      await page.keyboard.press('Enter');
      assert.equal((await picks(page)).length, 3);
    });

    test('a double click on Keep plays nothing', async (t) => {
      const page = await browse(t);
      for (const [v, grid] of [['browse', '#wbGrid'], ['mine', '#wpGrid']]) {
        await view(page, v);
        const one = page.locator(`${grid} .wp-card`, { hasText: 'Forest Rain' });
        await one.locator('.ws-leave').click();
        await calm(page);
        const b = await one.locator('.ws-ask button', { hasText: 'Keep' }).boundingBox();
        await page.mouse.dblclick(b.x + b.width / 2, b.y + b.height / 2);
        await settled(page);
        assert.equal(await one.locator('.ws-ask').count(), 0);
        assert.deepEqual(await picks(page), [], v);
      }
    });

    test('a download can be given up, in both views', async (t) => {
      const page = await browse(t);
      const GIVEN_UP = 'The download stops, and Steam deletes what is here.';
      const one = item(page, 'Item 1005'), leave = one.locator('.ws-leave:visible');
      const answers = async (box) => { await page.waitForTimeout(650); await box.locator('.ws-ask button', { hasText: 'Unsubscribe' }).click(); };
      await one.locator('.wp-play').click();
      await badgeIs(page, 'Item 1005', 'Subscribing\u2026');
      assert.equal(await leave.count(), 0); // the app doesn't take it yet
      await goes(page, '5005', 'downloading', { done: 1, of: 100 });
      await badgeIs(page, 'Item 1005', 'Downloading 1%');
      await leave.click();
      assert.equal(await one.locator('.ws-ask p').textContent(), GIVEN_UP);
      await goes(page, '5005', 'downloading', { done: 2, of: 100 });
      assert.equal(await one.locator('.ws-ask').count(), 1); // it still asks
      await answers(one);
      await badgeIs(page, 'Item 1005', 'Unsubscribing\u2026');
      assert.deepEqual((await calls(page, 'workshop_unsubscribe')).map((c) => c.id), ['5005']);
      assert.equal(await leave.count(), 0);
      // That it fails is of no interest any more. Steam stays closed.
      await page.evaluate((why) => app.emit('workshop-progress', { id: '5005', wish: 'subscribe', state: 'failed', done: 0, of: 0, why }), CLOSED);
      await settled(page);
      await badgeIs(page, 'Item 1005', 'Unsubscribing\u2026');
      assert.deepEqual(await opened(page), []);
      await goes(page, '5005', 'gone');
      await badgeIs(page, 'Item 1005', 'Subscribe');
      assert.equal(await leave.count(), 0);
      // Steam has subscribed to it, and brings the rest some time.
      await calm(page);
      await one.locator('.wp-play').click();
      await goes(page, '5005', 'downloading', { done: 1, of: 100 });
      await goes(page, '5005', 'failed', { why: CLOSED });
      await badgeIs(page, 'Item 1005', 'Waiting for Steam');
      assert.equal(await leave.count(), 1);
      await page.evaluate(() => { app.download('5005', false, 'A part of this one is missing. Steam may still be downloading it.'); });
      await lookAgain(page);
      assert.equal(await leave.count(), 1);
      await leave.click();
      await answers(one);
      await goes(page, '5005', 'gone', { why: 'Steam deletes its files a little later.' });
      await badgeIs(page, 'Item 1005', 'Subscribe');
      await settled(page);
      assert.equal(await leave.count(), 0); // some of it is here, but nothing to unsubscribe from
      // In My wallpapers, of one that is half there.
      await view(page, 'mine');
      const half = card(page, 'Lost Harbor');
      await page.evaluate(() => {
        app.data.steam.going['1005'] = { id: '1005', wish: 'subscribe', state: 'downloading', done: 1, of: 2, why: null };
        app.emit('workshop-progress', app.data.steam.going['1005']);
      });
      await half.locator('.ws-leave:visible').click();
      assert.equal(await half.locator('.ws-ask p').textContent(), GIVEN_UP);
      await answers(half);
      assert.deepEqual((await calls(page, 'workshop_unsubscribe')).at(-1), { id: '1005' });
      await goes(page, '1005', 'gone');
      await until(page, () => ![...document.querySelectorAll('#wpGrid .wp-title')].some((x) => x.textContent === 'Lost Harbor'));
    });

    test('a refusal that comes after something newer changes nothing', async (t) => {
      const page = await browse(t);
      await page.evaluate(() => {
        app.data.steam.going['5005'] = { id: '5005', wish: 'unsubscribe', state: 'asking', done: 0, of: 0, why: null };
        app.delay('workshop_subscribe');
      });
      await item(page, 'Item 1005').locator('.wp-play').click();
      await until(page, () => (app.late.workshop_subscribe || []).length === 1);
      await page.evaluate(() => app.emit('workshop-progress', { id: '5005', wish: 'subscribe', state: 'downloading', done: 43, of: 100, why: null }));
      await page.evaluate(() => app.arrive('workshop_subscribe'));
      await settled(page);
      await badgeIs(page, 'Item 1005', 'Downloading 43%');
      await whyIs(page, 'Item 1005', '');
      // The app doesn't give it up either: what it was doing goes on.
      await page.evaluate(() => { app.data.steam.going['5005'] = { id: '5005', wish: 'subscribe', state: 'done' }; });
      await item(page, 'Item 1005').locator('.ws-leave').click();
      await page.waitForTimeout(650);
      await item(page, 'Item 1005').locator('.ws-ask button', { hasText: 'Unsubscribe' }).click();
      await badgeIs(page, 'Item 1005', 'Downloading 43%');
    });

    test('the question goes with what it is about, and stays with a card that is made anew', async (t) => {
      const evil = '"><img src=x onerror="window.hit=1"><script>window.hit=1</script>';
      const page = await browse(t, (steam, w) => { steam.items[1].title = w.items.find((x) => x.title === 'Forest Rain').title = evil; });
      const drop = (id) => page.evaluate((i) => { app.data.wallpapers.items = app.data.wallpapers.items.filter((x) => !x.path.endsWith(i)); }, id);
      const focused = () => page.evaluate(() => document.activeElement.closest('.wp-card') && document.activeElement.className);
      const rain = page.locator('#wbGrid .wp-card[data-id="1001"]');
      await rain.locator('.ws-leave').click();
      assert.equal(await rain.locator('.ws-ask b').textContent(), `Unsubscribe from ${evil}?`);
      assert.equal(await page.locator('.ws-ask img, .ws-ask script').count(), 0);
      assert.equal(await page.evaluate(() => window.hit), undefined);
      // It is taken out in Steam meanwhile.
      await drop('1001');
      await lookAgain(page);
      assert.equal(await page.locator('.ws-ask').count(), 0);
      assert.equal(await focused(), 'wp-play');
      // Steam brings it up to date.
      await view(page, 'mine');
      const neon = card(page, 'Neon Street');
      await neon.locator('.ws-leave').click();
      const again = async (title) => { await page.evaluate((n) => { app.data.wallpapers.items.find((x) => x.path.endsWith('1002')).title = n; }, title); await lookAgain(page); };
      await again('Neon Street 2');
      assert.equal(await card(page, 'Neon Street 2').locator('.ws-ask b').textContent(), 'Unsubscribe from Neon Street 2?');
      assert.equal(await page.evaluate(() => document.activeElement.textContent), 'Keep');
      await page.keyboard.press('Enter');
      assert.equal(await page.locator('.ws-ask').count(), 0);
      assert.equal(await page.evaluate(() => document.activeElement.textContent), 'Unsubscribe');
      assert.deepEqual(await picks(page), []);
      // The keyboard is somewhere else, and stays there.
      await page.keyboard.press('Enter');
      await page.focus('#wpSearch');
      await again('Neon Street 3');
      assert.equal(await page.locator('.ws-ask').count(), 1);
      assert.equal(await page.evaluate(() => document.activeElement.id), 'wpSearch');
      await drop('1002');
      await lookAgain(page);
      assert.equal(await page.locator('.ws-ask').count(), 0);
    });

    test('the question says what stops playing', async (t) => {
      const page = await browse(t, (steam, w, d) => two(d));
      await view(page, 'mine');
      const mine = (title) => page.locator('#wpGrid .wp-card', { hasText: title });
      const says = async (title) => {
        await mine(title).locator('.ws-leave').click();
        const said = await mine(title).locator('.ws-ask p').textContent();
        await page.keyboard.press('Escape');
        return said.replace('Steam deletes its files from this PC.', '').trim();
      };
      assert.equal(await says('Neon Street'), '');
      await chip(page, 1);
      await mine('Neon Street').locator('.wp-play').click();
      await nowIs(page, ['Neon Street | Starting\u2026']);
      await chip(page, 2);
      assert.equal(await says('Neon Street'), 'It stops playing.'); // though not on the chosen monitor
      assert.equal(await says('Star Clock'), 'If what plays is based on it, that stops too.');
      await calm(page);
      await mine('Forest Rain').locator('.wp-play').click();
      await nowIs(page, ['Forest Rain | Starting\u2026']);
      assert.equal(await says('Neon Street'), 'It stops playing, and so does what is based on it.');
      // Nothing can be based on one that isn't here yet.
      await view(page, 'browse');
      await item(page, 'Item 1005').locator('.wp-play').click();
      await goes(page, '5005', 'downloading', { done: 1, of: 2 });
      await item(page, 'Item 1005').locator('.ws-leave').click();
      assert.equal(await item(page, 'Item 1005').locator('.ws-ask p').textContent(), 'The download stops, and Steam deletes what is here.');
    });

    test('one that fails out of sight says why above the list', async (t) => {
      const page = await browse(t);
      await item(page, 'Item 1005').locator('.wp-play').click();
      await page.fill('#wbSearch', 'Item 104');
      await cards(page, 10);
      await goes(page, '5005', 'failed', { why: CLOSED });
      await until(page, (w) => $('#wpMsg').textContent === w, 'Item 1005: ' + CLOSED + INSTEAD);
      assert.ok(await page.isVisible('#wpMsg'));
      assert.deepEqual(await opened(page), ['5005']);
      // One that is in sight says it itself.
      await calm(page);
      await opens(page, 'Item 1041', '5041');
      await whyIs(page, 'Item 1041', CLOSED + INSTEAD);
      assert.equal(await text(page, '#wpMsg'), '');
      // In the other view it can't be seen either.
      await item(page, 'Item 1042').locator('.wp-play').click();
      await view(page, 'mine');
      await goes(page, '5042', 'failed', { why: CLOSED });
      await until(page, () => $('#wpMsg').textContent.startsWith('Item 1042: '));
    });

    test('unsubscribing asks once more in the card, in both views', async (t) => {
      const page = await browse(t, (steam, w) => { w.items.push(workshop('5005', 'Item 1005', 'video')); });
      for (const [v, grid, title, id] of [['browse', '#wbGrid', 'Forest Rain', '1001'], ['mine', '#wpGrid', 'Neon Street', '1002']]) {
        await view(page, v);
        const one = page.locator(`${grid} .wp-card`, { hasText: title }), leave = one.locator('.ws-leave'), ask = one.locator('.ws-ask');
        const focused = () => page.evaluate(() => document.activeElement.textContent);
        assert.equal(await leave.textContent(), 'Unsubscribe');
        assert.equal(await leave.getAttribute('aria-label'), 'Unsubscribe from ' + title);
        // The keyboard starts on the safe answer. Both ways out lead back.
        for (const out of ['Enter', 'Escape']) {
          await leave.focus();
          await page.keyboard.press('Enter');
          assert.equal(await focused(), 'Keep');
          assert.equal(await ask.textContent(), `Unsubscribe from ${title}?Steam deletes its files from this PC.KeepUnsubscribe`);
          assert.equal(await ask.getAttribute('aria-label'), `Unsubscribe from ${title}?`);
          assert.ok(await one.locator('.wp-play').evaluate((b) => !!b.closest('[inert]')));
          await page.keyboard.press(out);
          assert.equal(await ask.count(), 0);
          assert.equal(await focused(), 'Unsubscribe');
        }
        // One at a time, and the second half of a double click is no answer.
        const last = page.locator(`${grid} .wp-card`, { hasText: v === 'mine' ? 'Star Clock' : 'Item 1005' });
        await last.locator('.ws-leave').click();
        assert.equal(await last.locator('.ws-ask').count(), 1);
        await leave.click();
        assert.equal(await page.locator('.ws-ask').count(), 1);
        const before = await count(page, 'workshop_unsubscribe');
        await ask.locator('button', { hasText: 'Unsubscribe' }).evaluate((b) => b.click());
        await settled(page);
        assert.equal(await ask.count(), 1);
        assert.equal(await count(page, 'workshop_unsubscribe'), before);
        await page.waitForTimeout(550);
        await ask.locator('button', { hasText: 'Unsubscribe' }).click();
        await until(page, ([g, name]) => [...document.querySelectorAll(g + ' .wp-card')].some((c) => c.querySelector('.wp-title').textContent === name
          && (c.querySelector('.wp-badge') || {}).textContent === 'Unsubscribing\u2026'), [grid, title]);
        assert.deepEqual((await calls(page, 'workshop_unsubscribe')).at(-1), { id });
        assert.ok(await one.locator('.wp-play').evaluate((b) => b === document.activeElement && b.getAttribute('aria-disabled') === 'true'));
        await page.keyboard.press('Enter');
        assert.equal(await leave.isVisible(), false);
        await goes(page, id, 'gone');
        await until(page, (name) => ![...document.querySelectorAll('#wpGrid .wp-title')].some((x) => x.textContent === name), title);
      }
      await view(page, 'browse');
      await badgeIs(page, 'Forest Rain', 'Subscribe');
      assert.equal(await item(page, 'Forest Rain').locator('button:visible').count(), 1);
      assert.deepEqual(await picks(page), []);
      // Files of one's own have "Remove", and nothing of the Workshop has.
      await view(page, 'mine');
      const has = (s) => page.locator('#wpGrid .wp-card', { has: page.locator(s) }).locator('.wp-title').allTextContents();
      assert.deepEqual(await has('.wp-remove'), ['Holiday & sea']);
      assert.deepEqual(await has('.ws-leave'), ['Star Clock', 'Item 1005', 'Lost Harbor', 'Chess Game']);
    });

    test('unsubscribing from what plays stops it, and the page does not go on about it', async (t) => {
      const page = await browse(t, (steam, w, d) => two(d));
      await item(page, 'Forest Rain').locator('.wp-play').click();
      await state(page, 'playing');
      await badgeIs(page, 'Forest Rain', 'Playing');
      await item(page, 'Forest Rain').locator('.ws-leave').click();
      assert.match(await item(page, 'Forest Rain').locator('.ws-ask').textContent(), /It stops playing\./);
      await page.waitForTimeout(550);
      await item(page, 'Forest Rain').locator('.ws-ask button', { hasText: 'Unsubscribe' }).click();
      await badgeIs(page, 'Forest Rain', 'Unsubscribing\u2026');
      await page.evaluate(() => app.stopShowing('1001')); // before Steam is asked
      await nowIs(page, []);
      // Steam doesn't want to. It is still here, but off the monitors.
      await goes(page, '1001', 'failed', { why: "Steam didn't unsubscribe from it." });
      await badgeIs(page, 'Forest Rain', 'Play');
      await whyIs(page, 'Forest Rain', "Steam didn't unsubscribe from it.");
      assert.deepEqual(await opened(page), []); // that would be no help
      await view(page, 'mine');
      assert.equal(await page.locator('#wpGrid .wp-card', { hasText: 'Forest Rain' }).locator('.wp-why').textContent(), "Steam didn't unsubscribe from it.");
      await lookAgain(page);
      await view(page, 'browse');
      await whyIs(page, 'Forest Rain', "Steam didn't unsubscribe from it.");
      // Again. Its files stay for a while, and My wallpapers says so.
      await item(page, 'Forest Rain').locator('.ws-leave').click();
      await page.waitForTimeout(550);
      await item(page, 'Forest Rain').locator('.ws-ask button', { hasText: 'Unsubscribe' }).click();
      await whyIs(page, 'Forest Rain', '');
      await goes(page, '1001', 'gone', { why: 'Steam deletes its files a little later.' });
      await badgeIs(page, 'Forest Rain', 'Subscribe');
      await settled(page);
      await badgeIs(page, 'Forest Rain', 'Subscribe');
      await view(page, 'mine');
      assert.equal(await page.locator('#wpGrid .wp-card', { hasText: 'Forest Rain' }).locator('.wp-why').textContent(), 'Steam deletes its files a little later.');
      assert.equal(await page.locator('#wpGrid .wp-card', { hasText: 'Forest Rain' }).locator('.ws-leave:visible').count(), 0); // only files are left of it
      // Later they are gone too. That it is unsubscribed from has been said.
      const told = () => page.locator('#wsTold p', { hasText: 'Unsubscribed from Forest Rain.' }).count();
      assert.equal(await told(), 1);
      await page.evaluate(() => {
        app.data.wallpapers.items = app.data.wallpapers.items.filter((x) => x.title !== 'Forest Rain');
        app.emit('workshop-progress', { id: '1001', wish: 'unsubscribe', state: 'gone', done: 0, of: 0, why: null });
      });
      await until(page, () => ![...document.querySelectorAll('#wpGrid .wp-title')].some((x) => x.textContent === 'Forest Rain'));
      assert.equal(await told(), 1);
      await view(page, 'browse');
      await whyIs(page, 'Forest Rain', '');
    });

    test('a preset stops with the one it is based on', async (t) => {
      const page = await browse(t, (steam, w) => { w.items.push(workshop('5005', 'Item 1005', 'scene')); });
      await item(page, 'Item 1005').locator('.wp-play').click();
      await state(page, 'playing');
      await item(page, 'Forest Rain').locator('.ws-leave').click();
      await page.waitForTimeout(550);
      await item(page, 'Forest Rain').locator('.ws-ask button', { hasText: 'Unsubscribe' }).click();
      await badgeIs(page, 'Forest Rain', 'Unsubscribing\u2026');
      await page.evaluate((why) => {
        app.stopShowing('1001', '5005');
        Object.assign(app.data.wallpapers.items.find((x) => x.title === 'Item 1005'), { trouble: why, needs: '1001' });
        app.goes('1001', 'gone');
      }, NO_BASE);
      await nowIs(page, []);
      await badgeIs(page, 'Item 1005', 'Open in Steam');
      await whyIs(page, 'Item 1005', NO_BASE);
    });

    test('the cards say before the click what it does, also to a screen reader', async (t) => {
      const page = await browse(t);
      assert.equal(await text(page, '#wbHow'), 'A click subscribes to a wallpaper with your Steam account; once it is downloaded, the next click plays it. '
        + 'While it downloads, friends may see you playing Wallpaper Engine.');
      const named = (name) => page.locator('#wbGrid').getByRole('button', { name });
      assert.equal(await named(/^Subscribe Item 1005 /).count(), 1);
      assert.equal(await named(/^Play Forest Rain /).count(), 1);
      // Each step once, and nothing at every percent.
      const told = () => page.locator('#wsTold p').allTextContents();
      await item(page, 'Item 1005').locator('.wp-play').click();
      assert.equal(await page.getAttribute('#wsTold', 'role'), 'log');
      for (let done = 0; done <= 100; done += 10) await goes(page, '5005', 'downloading', { done, of: 100 });
      assert.equal(await item(page, 'Item 1005').locator('.wp-badge span').getAttribute('aria-hidden'), 'true');
      assert.equal(await named(/^Downloading Item 1005 /).count(), 1); // without the number
      await goes(page, '5005', 'done');
      await page.evaluate(() => app.arrived('5005'));
      await badgeIs(page, 'Item 1005', 'Play');
      await opens(page, 'Item 1006', '5006');
      await until(page, () => document.querySelectorAll('#wsTold p').length === 4);
      assert.deepEqual(await told(), ['Subscribing to Item 1005.', 'Item 1005 can be played now.', 'Subscribing to Item 1006.', 'Item 1006: ' + CLOSED + INSTEAD]);
      // The last ones are enough.
      for (let i = 0; i < 30; i++) await page.evaluate((n) => { app.emit('workshop-progress', { id: '5010', wish: 'subscribe', state: 'failed', done: 0, of: 0, why: 'No. ' + n }); }, i);
      assert.ok((await told()).length <= 20);
    });

    test('one that is not waited for any more can be clicked again', async (t) => {
      const page = await browse(t);
      await opens(page, 'Item 1005', '5005');
      await page.evaluate(() => app.gaveUp('5005'));
      await badgeIs(page, 'Item 1005', 'Subscribe');
      await whyIs(page, 'Item 1005', NOT_YET);
      // That is still so when the user comes back, and under another search.
      await lookAgain(page);
      await whyIs(page, 'Item 1005', NOT_YET);
      await types(page, 'Scene');
      await until(page, () => document.querySelectorAll('#wbGrid .wp-card').length === 27);
      await allTypes(page);
      await cards(page, 30);
      await whyIs(page, 'Item 1005', NOT_YET);
      await calm(page);
      await opens(page, 'Item 1005', '5005');
      await whyIs(page, 'Item 1005', CLOSED + INSTEAD);
      assert.deepEqual(await opened(page), ['5005', '5005']);
      // Given up for newer ones: there is nothing new to say.
      await page.evaluate(() => app.gaveUp('5005', null));
      await badgeIs(page, 'Item 1005', 'Subscribe');
      await whyIs(page, 'Item 1005', CLOSED + INSTEAD);
      // One that isn't in the list (any more) does no harm.
      await page.evaluate(() => {
        app.emit('workshop-arrived', { id: '42', path: null, why: 'No.', listed: false });
        app.emit('workshop-arrived', { id: '43', path: null, why: 'No.', listed: true });
        app.emit('workshop-arrived', { id: '44', path: 'D:\\44', why: null, listed: true });
      });
      await settled(page);
      assert.equal((await found(page)).length, 30);
    });

    test('one that comes after it was given up needs no reason any more', async (t) => {
      const page = await browse(t);
      for (const [id, title] of [['5005', 'Item 1005'], ['5006', 'Item 1006']]) {
        await opens(page, title, id);
        await page.evaluate((i) => app.gaveUp(i), id);
        await whyIs(page, title, NOT_YET);
      }
      await page.evaluate(() => { app.download('5005'); app.download('5006', false); });
      await lookAgain(page);
      await badgeIs(page, 'Item 1005', 'Play');
      await whyIs(page, 'Item 1005', '');
      await whyIs(page, 'Item 1006', NOT_YET); // only half of it is there
      await badgeIs(page, 'Item 1006', 'Subscribe');
      // And not when it is taken out of Steam again either.
      await page.evaluate((id) => { app.data.wallpapers.items = app.data.wallpapers.items.filter((x) => !x.path.endsWith(id)); }, '5005');
      await lookAgain(page);
      await badgeIs(page, 'Item 1005', 'Subscribe');
      await whyIs(page, 'Item 1005', '');
      // It has come while another list was shown.
      await types(page, 'Scene');
      await until(page, () => document.querySelectorAll('#wbGrid .wp-card').length === 27);
      await page.evaluate((why) => app.download('5006', true, why), NO_BASE);
      await allTypes(page);
      await cards(page, 30);
      await whyIs(page, 'Item 1006', NO_BASE);
    });

    test('one that has arrived but cannot be played says why', async (t) => {
      const page = await browse(t);
      const one = item(page, 'Item 1005').locator('.wp-play');
      await one.click();
      await goes(page, '5005', 'done');
      await page.evaluate((why) => app.arrived('5005', why), NO_BASE);
      await whyIs(page, 'Item 1005', NO_BASE);
      await badgeIs(page, 'Item 1005', 'Open in Steam');
      // My wallpapers has it by now, and says the same.
      await until(page, (why) => [...document.querySelectorAll('#wpGrid .wp-card')].some((c) => c.querySelector('.wp-title').textContent === 'Item 1005'
        && c.querySelector('.wp-why').textContent === why), NO_BASE);
      await whyIs(page, 'Item 1005', NO_BASE);
      // A click opens it in Steam, and the app looks again.
      await until(page, () => ![...document.querySelectorAll('#wbGrid .wp-play')].some((b) => b.getAttribute('aria-disabled')));
      await one.dblclick();
      await settled(page);
      assert.deepEqual([await subscribed(page), await opened(page)], [['5005'], ['5005']]);
      assert.deepEqual(await picks(page), []);
      await page.evaluate((why) => app.arrived('5005', why), NO_BASE);
      await badgeIs(page, 'Item 1005', 'Open in Steam');
      await whyIs(page, 'Item 1005', NO_BASE);
      // What it is based on comes too.
      await page.evaluate(() => app.download('5005'));
      await lookAgain(page);
      await badgeIs(page, 'Item 1005', 'Play');
      await whyIs(page, 'Item 1005', '');
      await one.click();
      await nowIs(page, ['Item 1005 | Starting\u2026']);
    });

    test('an answer from before an arrival does not take its reason away', async (t) => {
      const page = await browse(t);
      await opens(page, 'Item 1005', '5005');
      await page.evaluate(() => { app.delay('workshop_browse'); app.delay('wallpapers_get'); });
      await page.evaluate(() => window.dispatchEvent(new Event('focus'))); // the library of before
      await page.selectOption('#wbSort', 'topRated');
      await until(page, () => app.count('workshop_browse') === 2);
      await page.evaluate((why) => app.arrived('5005', why), NO_BASE);
      await page.evaluate(() => app.arrive('workshop_browse'));
      await cards(page, 30);
      await whyIs(page, 'Item 1005', NO_BASE);
      await until(page, () => app.late.wallpapers_get.length === 2);
      await page.evaluate(() => app.late.wallpapers_get[0]()); // the old one first
      await settled(page);
      await whyIs(page, 'Item 1005', NO_BASE);
      await page.evaluate(() => app.arrive('wallpapers_get'));
      await settled(page);
      await whyIs(page, 'Item 1005', NO_BASE);
      await badgeIs(page, 'Item 1005', 'Open in Steam');
    });

    test('one that was there before and cannot be played says why, as long as that is so', async (t) => {
      const page = await browse(t, (steam, w) => {
        Object.assign(w.items.find((x) => x.title === 'Forest Rain'), { trouble: 'Needs Wallpaper Engine installed through Steam' });
      });
      await badgeIs(page, 'Forest Rain', 'Open in Steam');
      await whyIs(page, 'Forest Rain', NO_ENGINE);
      await whyIs(page, 'Lost Harbor', ''); // half there: Steam is still at it
      assert.equal(await item(page, 'Forest Rain').locator('.wp-play').getAttribute('aria-disabled'), null);
      const has = (trouble) => page.evaluate((why) => { app.data.wallpapers.items.find((x) => x.title === 'Forest Rain').trouble = why; }, trouble);
      await has(null);
      await lookAgain(page);
      await badgeIs(page, 'Forest Rain', 'Play');
      await whyIs(page, 'Forest Rain', '');
      await has(NO_ENGINE);
      await lookAgain(page);
      await badgeIs(page, 'Forest Rain', 'Open in Steam');
      await whyIs(page, 'Forest Rain', NO_ENGINE);
      // Not subscribed to any more.
      await page.evaluate(() => { app.data.wallpapers.items = app.data.wallpapers.items.filter((x) => x.title !== 'Forest Rain'); });
      await lookAgain(page);
      await whyIs(page, 'Forest Rain', '');
      assert.equal(await page.locator('#wbGrid .wp-why').count(), 0);
    });

    test('a reason is text, and not longer than it may be', async (t) => {
      const page = await browse(t);
      const evil = '<img src=x onerror="window.hit=1"><script>window.hit=1</script>' + '\u{1F327}'.repeat(5000);
      const whys = () => page.locator('#wbGrid .wp-why').allTextContents();
      const capped = [...evil].slice(0, 299).join('') + '\u2026';
      for (const how of ['gaveUp', 'arrived']) {
        await opens(page, 'Item 1005', '5005');
        await page.evaluate(([h, why]) => app[h]('5005', why), [how, evil]);
        await until(page, () => document.querySelector('#wbGrid .wp-why').textContent.startsWith('<img'));
        assert.deepEqual(await whys(), [capped]);
        await until(page, () => ![...document.querySelectorAll('#wbGrid .wp-play')].some((b) => b.getAttribute('aria-disabled')));
      }
      assert.equal(await page.evaluate(() => window.hit), undefined);
      assert.equal(await page.locator('#wbGrid script, #wbGrid img[src="x"], #wbGrid [onerror]').count(), 0);
    });

    test('without Wallpaper Engine Browse says so, once that is known', async (t) => {
      const page = await tab(t, (w) => { w.engine = false; }, { early: () => { document.addEventListener('DOMContentLoaded', () => app.hold('wallpapers_get')); }, waits: false });
      const NOTE = "Wallpaper Engine wasn't found on this PC. Scenes need it, and Steam may not download Workshop wallpapers without it.";
      const notes = () => page.locator('#page-wallpapers .setup:visible').allTextContents();
      await view(page, 'browse');
      await cards(page, 30);
      assert.deepEqual(await notes(), []);
      await page.evaluate(() => app.release('wallpapers_get'));
      await until(page, () => !document.querySelector('#wbNoEngine').hidden);
      assert.deepEqual(await notes(), [NOTE]);
      await view(page, 'mine');
      assert.deepEqual((await notes()).map((x) => x.slice(0, 28)), ['Scenes need Wallpaper Engine']);
      await view(page, 'browse');
      assert.deepEqual(await notes(), [NOTE]);
      // It is installed, and the user comes back.
      await page.evaluate(() => { app.data.wallpapers.engine = true; });
      await lookAgain(page);
      assert.deepEqual(await notes(), []);
      await view(page, 'mine');
      assert.deepEqual(await notes(), []);
    });

    test('a wait that ends while one tries again says nothing about the new try', async (t) => {
      const page = await browse(t);
      const one = item(page, 'Item 1005').locator('.wp-play');
      await opens(page, 'Item 1005', '5005');
      await one.click();
      await badgeIs(page, 'Item 1005', 'Subscribing\u2026');
      await page.evaluate(() => app.gaveUp('5005')); // the 15 minutes are over
      await badgeIs(page, 'Item 1005', 'Subscribing\u2026');
      assert.ok(!(await text(page, '#wsTold')).includes(NOT_YET));
      await goes(page, '5005', 'failed', { why: CLOSED });
      await badgeIs(page, 'Item 1005', 'Waiting for Steam');
      await whyIs(page, 'Item 1005', CLOSED + INSTEAD);
      // Or it arrives just then. That it failed doesn't matter any more.
      await one.click();
      await goes(page, '5005', 'downloading', { done: 1, of: 2 });
      await page.evaluate(() => app.arrived('5005'));
      await badgeIs(page, 'Item 1005', 'Play');
      await goes(page, '5005', 'failed', { why: CLOSED });
      await settled(page);
      await badgeIs(page, 'Item 1005', 'Play');
      await whyIs(page, 'Item 1005', '');
      assert.deepEqual(await opened(page), ['5005', '5005']);
      await page.evaluate(() => { app.download('5005', false); app.data.wallpapers.age = 0; window.dispatchEvent(new Event('focus')); });
      await badgeIs(page, 'Item 1005', 'Subscribe'); // it isn't waited for any more, so the library counts
    });

    test('an answer from before an arrival does not take it back', async (t) => {
      const page = await browse(t);
      await opens(page, 'Item 1005', '5005');
      await page.evaluate(() => { app.delay('workshop_browse'); app.delay('wallpapers_get'); });
      await page.evaluate(() => window.dispatchEvent(new Event('focus'))); // the library of before
      await page.selectOption('#wbSort', 'topRated');
      await until(page, () => app.count('workshop_browse') === 2);
      await page.evaluate(() => { app.arrived('5005'); });
      await page.evaluate(() => app.arrive('workshop_browse'));
      await cards(page, 30);
      await badgeIs(page, 'Item 1005', 'Play');
      await until(page, () => app.late.wallpapers_get.length === 2);
      await page.evaluate(() => app.late.wallpapers_get[0]()); // the old one first
      await settled(page);
      await badgeIs(page, 'Item 1005', 'Play');
      await page.evaluate(() => app.arrive('wallpapers_get'));
      await settled(page);
      await badgeIs(page, 'Item 1005', 'Play');
    });

    test('Steam that does not open is said on the card', async (t) => {
      const NO_STEAM = "Steam isn't installed on this PC.";
      const page = await browse(t, (steam, w) => {
        steam.noSteam = NO_STEAM;
        w.items.push(workshop('5007', 'Item 1007', 'web', { trouble: 'It is broken.' }));
      });
      await item(page, 'Item 1005').locator('.wp-play').click();
      await goes(page, '5005', 'failed', { why: NO_ENGINE });
      await whyIs(page, 'Item 1005', `${NO_ENGINE} ${NO_STEAM}`);
      await badgeIs(page, 'Item 1005', 'Subscribe');
      await item(page, 'Item 1007').locator('.wp-play').click();
      await whyIs(page, 'Item 1007', NO_STEAM);
      await badgeIs(page, 'Item 1007', 'Open in Steam');
      await page.evaluate(() => { app.data.steam.noSteam = null; });
      await opens(page, 'Item 1005', '5005');
      await item(page, 'Item 1007').locator('.wp-play').click();
      await whyIs(page, 'Item 1007', 'It is broken.');
      assert.deepEqual(await opened(page), ['5005', '5007', '5005', '5007']);
      // Of no interest any more once it is there all the same.
      await page.evaluate((why) => { app.data.steam.noSteam = why; }, NO_STEAM);
      await item(page, 'Item 1006').locator('.wp-play').click();
      await goes(page, '5006', 'failed', { why: NO_STEAM }); // and not said twice
      await whyIs(page, 'Item 1006', NO_STEAM);
      await page.evaluate(() => { app.download('5006'); window.dispatchEvent(new Event('focus')); });
      await badgeIs(page, 'Item 1006', 'Play');
      await whyIs(page, 'Item 1006', '');
    });

    test('an error on the first page has two ways out, and nothing is asked without a click', async (t) => {
      const errors = [{ ok: false, error: TOO_MANY, unreadable: false }, { ok: false, error: DIFFERENT, unreadable: true }];
      const page = await tab(t, (w, d) => d.steam.next.push(...errors), { expected: ['failed: https://images.steamusercontent.com/'] });
      await view(page, 'browse');
      await footIs(page, TOO_MANY);
      assert.deepEqual(await page.locator('#wbFoot button').allTextContents(), ['Try again', 'Open the Workshop in Steam']);
      // Coming back isn't a click on "Try again".
      await view(page, 'mine');
      assert.equal((await titles(page)).length, 6); // these are as before
      await view(page, 'browse');
      await go(page, 'devices');
      await go(page, 'wallpapers');
      await page.evaluate(() => window.dispatchEvent(new Event('focus')));
      await away(page, true);
      await away(page, false);
      await page.setViewportSize({ width: 1100, height: 900 });
      await settled(page);
      assert.equal(await count(page, 'workshop_browse'), 1);
      await page.click('#wbFoot button:text-is("Try again")');
      await footIs(page, DIFFERENT);
      assert.deepEqual(await page.locator('#wbFoot button').allTextContents(), ['Try again', 'Open the Workshop in Steam']);
      await page.click('#wbFoot button:text-is("Open the Workshop in Steam")');
      await until(page, () => app.count('workshop_open') === 1);
      assert.deepEqual(await opened(page), [null]);
      await page.evaluate(() => { app.data.steam.noSteam = "Steam isn't installed on this PC."; });
      await page.click('#wbFoot button:text-is("Open the Workshop in Steam")');
      await until(page, () => $('#wpMsg').textContent === "Steam isn't installed on this PC.");
      // The call itself fails.
      await page.evaluate(() => { app.rejects.workshop_browse = 'It broke.'; });
      await page.focus('#wbFoot button');
      await page.keyboard.press('Enter');
      await footIs(page, 'It broke.');
      await page.evaluate(() => { delete app.rejects.workshop_browse; });
      await page.click('#wbFoot button:text-is("Try again")');
      await cards(page, 30);
      assert.equal(await page.locator('#wbFoot button').count(), 0);
      assert.equal(await count(page, 'workshop_browse'), 4);
    });

    test('an error further down keeps the cards', async (t) => {
      const page = await browse(t);
      await page.evaluate((e) => app.data.steam.next.push({ ok: false, error: e, unreadable: false }), TOO_MANY);
      await scroll(page, END);
      await footIs(page, TOO_MANY);
      assert.equal((await found(page)).length, 30);
      for (const top of [0, END, 100, END]) { await scroll(page, top); await settled(page); }
      assert.equal(await count(page, 'workshop_browse'), 2);
      // The keyboard goes on with the first new card.
      await page.focus('#wbFoot button');
      await page.keyboard.press('Enter');
      await cards(page, 60);
      assert.deepEqual((await asked(page)).map((q) => q.page), [1, 2, 2]);
      assert.equal(await page.evaluate(() => document.activeElement.querySelector('.wp-title').textContent), 'Item 1031');
    });

    test('after 1000 cards it says to search', async (t) => {
      const page = await browse(t, (steam) => { steam.items = manyFound(1300); steam.aPage = 300; });
      for (const n of [300, 600, 900]) { await cards(page, n); await scroll(page, END); }
      await footIs(page, 'Search to narrow it down');
      assert.equal((await found(page)).length, 1000);
      for (const top of [0, END]) { await scroll(page, top); await settled(page); }
      assert.equal(await count(page, 'workshop_browse'), 4);
      await page.fill('#wbSearch', 'Item 1500');
      await cards(page, 1);
    });

    test('titles are text, and pictures only come from Steam', async (t) => {
      const evil = '"><img src=x onerror="window.hit=1"><script>window.hit=1</script>\' onfocus=\'window.hit=1';
      const page = await browse(t, (steam) => {
        const title = '"><img src=x onerror="window.hit=1"><script>window.hit=1</script>\' onfocus=\'window.hit=1';
        const pictures = ['http://images.steamusercontent.com/a', 'https://images.steamusercontent.com.example.com/a', 'https://example.com/a',
          'https://images.steamusercontent.com@example.com/a', 'javascript:window.hit=1', null, 'https://images.steamusercontent.com/ugc/" onerror="window.hit=1'];
        steam.items = pictures.map((picture, i) => ({ ...steam.items[0], id: String(i + 1), title, picture }));
        steam.items.push({ ...steam.items[0], id: '9', title: '' });
        steam.noSteam = title;
      });
      await cards(page, 8);
      assert.deepEqual(await found(page), [...Array(7).fill(evil), 'Workshop item 9']);
      assert.equal(await page.locator('#wbGrid .wp-title').first().getAttribute('title'), evil);
      await until(page, () => document.querySelector('#wbGrid img'));
      await settled(page);
      assert.deepEqual(await page.locator('#wbGrid img').evaluateAll((all) => all.map((i) => i.src)), ['https://images.steamusercontent.com/ugc/%22%20onerror=%22window.hit=1']);
      await page.locator('#wbGrid .wp-play').first().click();
      await goes(page, '1', 'failed', { why: evil });
      await until(page, () => document.querySelector('#wbGrid .wp-why'));
      assert.equal(await text(page, '#wbGrid .wp-why'), evil);
      await page.evaluate((e) => app.data.steam.next.push({ ok: false, error: e, unreadable: false }), evil);
      await page.selectOption('#wbSort', 'newest');
      await footIs(page, evil);
      assert.equal(await page.evaluate(() => window.hit), undefined);
      assert.equal(await page.locator('#page-wallpapers script, #page-wallpapers img[src="x"], #page-wallpapers [onerror], #page-wallpapers [onfocus]').count(), 0);
    });

    test('the keyboard goes through the cards', async (t) => {
      const page = await browse(t);
      const at = () => page.evaluate(() => document.activeElement.querySelector('.wp-title').textContent);
      await genre(page, SIDE, 'Unspecified').focus(); // the last of the filters
      await page.keyboard.press('Tab');
      assert.equal(await at(), 'Item 1001');
      await page.keyboard.press('Tab');
      await page.keyboard.press('Enter');
      await nowIs(page, ['Forest Rain | Starting\u2026']);
      await page.keyboard.press('Tab');
      assert.equal(await page.evaluate(() => document.activeElement.textContent), 'Unsubscribe');
      for (let n = 0; n < 3; n++) await page.keyboard.press('Tab'); // the next one is half there: that can be unsubscribed from too
      assert.notEqual(await page.evaluate(() => getComputedStyle(document.activeElement.parentNode).outlineStyle), 'none');
      await page.keyboard.press('Enter');
      await badgeIs(page, 'Item 1004', 'Subscribing\u2026');
      await goes(page, '5004', 'done');
      await badgeIs(page, 'Item 1004', 'Finishing\u2026');
      assert.equal(await at(), 'Item 1004'); // it stays there, also when it has arrived
      await page.evaluate(() => app.arrived('5004'));
      await badgeIs(page, 'Item 1004', 'Play');
      assert.equal(await at(), 'Item 1004');
      await page.keyboard.press('Enter');
      await nowIs(page, ['Item 1004 | Starting\u2026']);
      assert.deepEqual(await subscribed(page), ['5004']);
      // Down to the end, and the next page comes.
      for (let n = 0; n < 27; n++) await page.keyboard.press('Tab');
      await cards(page, 60);
    });

    test('the view, the search and the place stay, and nothing goes on out of sight', async (t) => {
      const page = await browse(t);
      await page.fill('#wbSearch', 'item');
      await until(page, () => app.count('workshop_browse') === 2);
      await cards(page, 30);
      await scroll(page, 60);
      await until(page, () => document.querySelectorAll('#wbGrid img').length > 5);
      const there = () => page.evaluate(() => [document.querySelector('#wbGrid').scrollTop, $('#wbSearch').value, document.querySelectorAll('#wbGrid .wp-card').length]);
      for (const [leave, back] of [[() => view(page, 'mine'), () => view(page, 'browse')], [() => go(page, 'devices'), () => go(page, 'wallpapers')],
        [() => away(page, true), () => away(page, false)]]) {
        await leave();
        await until(page, () => !document.querySelector('#wbGrid img'));
        await back();
        await until(page, () => document.querySelectorAll('#wbGrid img').length > 5);
        assert.deepEqual(await there(), [60, 'item', 30]);
      }
      assert.equal(await count(page, 'workshop_browse'), 2);
      // An answer that comes while it is away is kept, but nothing more is asked.
      await page.evaluate(() => { app.data.steam.sends = { 2: 0 }; app.hold('workshop_browse'); });
      await scroll(page, END);
      await until(page, () => app.count('workshop_browse') === 3);
      await view(page, 'mine');
      await page.evaluate(() => app.release('workshop_browse'));
      await settled(page);
      assert.equal(await count(page, 'workshop_browse'), 3);
      await view(page, 'browse');
      await until(page, () => app.count('workshop_browse') === 4);
      // The same with what was typed just before.
      await stopClock(page);
      await page.fill('#wbSearch', 'Item 1005');
      await go(page, 'devices');
      await page.clock.runFor(1000);
      assert.equal(await count(page, 'workshop_browse'), 4);
      await go(page, 'wallpapers');
      await cards(page, 1);
      assert.equal(await count(page, 'workshop_browse'), 5);
    });

    test('what was subscribed to in Steam itself is seen when the user comes back', async (t) => {
      const page = await browse(t);
      const back = () => page.evaluate(() => window.dispatchEvent(new Event('focus')));
      await opens(page, 'Item 1006', '5006'); // this one is waited for by the app
      await page.evaluate(() => {
        const w = app.data.wallpapers, before = w.items;
        app.download('5005');
        app.download('5006');
        w.found = w.items.filter((x) => !x.path.endsWith('1001')); // and one is gone
        w.items = before;
        w.age = 59;
      });
      await back();
      await until(page, () => app.count('wallpapers_get') === 3);
      await settled(page);
      assert.equal(await count(page, 'wallpapers_scan'), 0); // no more often than My wallpapers
      await badgeIs(page, 'Forest Rain', 'Play');
      await page.evaluate(() => { app.data.wallpapers.age = 60; });
      await back();
      await badgeIs(page, 'Item 1005', 'Play');
      await badgeIs(page, 'Forest Rain', 'Subscribe');
      await badgeIs(page, 'Lost Harbor', 'Subscribe'); // still half there
      await badgeIs(page, 'Item 1006', 'Waiting for Steam');
      assert.equal(await count(page, 'wallpapers_scan'), 1);
      assert.equal(await count(page, 'workshop_browse'), 1);
      await page.evaluate(() => app.arrived('5006'));
      await badgeIs(page, 'Item 1006', 'Play');
    });

    test('one that Steam has not finished is not "Play", however often one comes back', async (t) => {
      // Its folder has all that it takes to play it, but Steam isn't done.
      const page = await browse(t);
      const back = async () => {
        const before = await count(page, 'wallpapers_get');
        await page.evaluate(() => window.dispatchEvent(new Event('focus')));
        await until(page, (n) => app.count('wallpapers_get') > n, before);
        await settled(page);
      };
      const scanned = async (id, finished) => {
        await page.evaluate(([i, f]) => { app.download(i, f); app.data.wallpapers.age = 0; }, [id, finished]);
        await back();
      };
      await scanned('5005', false);
      await badgeIs(page, 'Item 1005', 'Subscribe');
      await back();
      await view(page, 'mine');
      // My wallpapers has it, and plays it as before.
      assert.ok((await titles(page)).includes('Item 1005'));
      await page.locator('#wpGrid .wp-card', { hasText: 'Item 1005' }).locator('.wp-play').click();
      await nowIs(page, ['Item 1005 | Starting\u2026']);
      await page.evaluate(() => { document.querySelectorAll('#wpGrid .wp-card').forEach((c) => { c.known = true; }); });
      await view(page, 'browse');
      await settled(page);
      await badgeIs(page, 'Item 1005', 'Subscribe');
      await page.click('#wpStop');
      await nowIs(page, []);
      await scanned('5005', true);
      await badgeIs(page, 'Item 1005', 'Play');
      assert.ok(await page.evaluate(() => [...document.querySelectorAll('#wpGrid .wp-card')].every((c) => c.known))); // nothing new there
      // An update begins.
      await scanned('5005', false);
      await badgeIs(page, 'Item 1005', 'Subscribe');
    });

    test('a library that was read before the list does not know better', async (t) => {
      const page = await browse(t, (steam, w) => { w.age = 50; });
      const lists = async (id, before, now) => {
        // What Steam says has changed since that library was read.
        await page.evaluate(([i, b, n]) => { app.download(i, n); window.old = b; }, [id, before, now]);
        const asked = await count(page, 'workshop_browse');
        await page.selectOption('#wbSort', asked % 2 ? 'topRated' : 'trend');
        await until(page, (n) => app.count('workshop_browse') > n, asked);
        await cards(page, 30);
        const gets = await count(page, 'wallpapers_get');
        await page.evaluate((i) => { app.download(i, window.old); window.dispatchEvent(new Event('focus')); }, id);
        await until(page, (n) => app.count('wallpapers_get') > n, gets);
        await settled(page);
      };
      await lists('5005', true, false); // an update has begun
      await badgeIs(page, 'Item 1005', 'Subscribe');
      await lists('5006', false, true); // it has been finished
      await badgeIs(page, 'Item 1006', 'Play');
    });

    test('a card that was made during a look at the library gets what that has found', async (t) => {
      const page = await browse(t);
      // The app begins to look, and only tells later what it has found. Until then
      // the answers for the list go by the library before that.
      const during = async (found, meanwhile) => {
        await page.evaluate((change) => {
          const w = app.data.wallpapers, before = w.items;
          app.delay('wallpapers_scan');
          for (const [id, finished] of change) app.download(id, finished);
          w.found = w.items;
          w.items = window.beforeIt = before;
          w.age = 60;
          window.dispatchEvent(new Event('focus'));
        }, found);
        await until(page, () => app.late.wallpapers_scan && app.late.wallpapers_scan.length === 1);
        const asked = await count(page, 'workshop_browse');
        await page.evaluate((change) => {
          app.data.wallpapers.items = window.beforeIt;
          for (const [id, finished] of change) app.download(id, finished);
        }, meanwhile);
        await page.selectOption('#wbSort', asked % 2 ? 'topRated' : 'trend');
        await until(page, (n) => app.count('workshop_browse') > n && document.querySelector('#wbGrid .wp-card'), asked);
        await cards(page, 30);
        await page.evaluate(() => app.arrive('wallpapers_scan'));
        await settled(page);
      };
      // Subscribed to in Steam itself, before the look began.
      await during([['5005', true], ['5006', false]], []);
      await badgeIs(page, 'Item 1005', 'Play');
      await badgeIs(page, 'Item 1006', 'Subscribe'); // and this one is still half there
      // Steam has finished this one since the look, and the list's answer knows.
      await during([['5006', false]], [['5006', true]]);
      await badgeIs(page, 'Item 1006', 'Play');
    });

    test('a list in a low window goes on in time', async (t) => {
      const page = await browse(t, null, { viewport: { width: 760, height: 640 } });
      const high = await page.evaluate(() => document.querySelector('#wbGrid').clientHeight);
      assert.ok(high < 300, `${high} high`);
      const left = (n) => page.evaluate((m) => { const g = document.querySelector('#wbGrid'); g.scrollTop = g.scrollHeight - g.clientHeight - m; }, n);
      await left(620);
      await settled(page);
      assert.equal(await count(page, 'workshop_browse'), 1);
      await left(580); // almost three rows
      await cards(page, 60);
    });

    test('only the pictures near the view are loaded, however far one scrolls', async (t) => {
      const page = await browse(t, (steam) => { steam.items = manyFound(300); });
      const seen = () => page.evaluate(() => {
        const box = document.querySelector('#wbGrid').getBoundingClientRect();
        const all = [...document.querySelectorAll('#wbGrid .wp-card')].map((c) => ({ c, r: c.getBoundingClientRect() }));
        const inView = all.filter(({ r }) => r.bottom > box.top && r.top < box.bottom);
        return { loaded: document.querySelectorAll('#wbGrid img[src]').length, inView: inView.length, ready: inView.every(({ c }) => c.querySelector('img[src]')) };
      });
      let most = 0;
      for (let n = 1; n < 10; n++) {
        await scroll(page, END);
        await cards(page, 30 * (n + 1));
        await settled(page);
        const { loaded, inView } = await seen();
        most = Math.max(most, loaded);
        assert.ok(loaded <= 3 * inView, `${loaded} loaded, ${inView} in view`);
      }
      const high = () => page.evaluate(() => document.querySelector('#wbGrid').scrollHeight);
      const before = await high();
      for (let top = before; top > -1; top -= 700) {
        await scroll(page, top);
        await settled(page);
        most = Math.max(most, (await seen()).loaded);
      }
      await scroll(page, 0);
      await until(page, () => document.querySelector('#wbGrid img') && document.querySelector('#wbGrid img').complete);
      await settled(page);
      const { loaded, inView, ready } = await seen();
      t.diagnostic(`300 cards: at most ${most} pictures at once, ${inView} cards in view`);
      assert.ok(ready && loaded <= 3 * inView, `${loaded} loaded, ${inView} in view`);
      assert.ok(most >= inView && most <= 3 * inView, `at most ${most}, ${inView} in view`);
      assert.equal(await high(), before); // no card has another height without its picture
    });

    test('pictures come from both places where Steam keeps them', async (t) => {
      const OTHER = 'https://steamuserimages-a.akamaihd.net/ugc/1/A/';
      const page = await browse(t, (steam) => { steam.items[1].picture = OTHER; }, { expected: ['failed: https://images.steamusercontent.com/', 'failed: ' + OTHER] });
      await until(page, () => [0, 1].every((n) => { const i = document.querySelectorAll('#wbGrid .wp-card')[n].querySelector('img'); return i && i.complete && i.naturalWidth > 0; }));
      assert.equal(await item(page, 'Forest Rain').locator('img').getAttribute('src'), OTHER);
    });

    test('a picture that fails gives way to its kind', async (t) => {
      const page = await browse(t, (steam) => { steam.items[0].picture = null; steam.items[3].picture = 'https://images.steamusercontent.com/gone'; }, {
        early: () => { const real = Object.getOwnPropertyDescriptor(HTMLImageElement.prototype, 'src');
          Object.defineProperty(HTMLImageElement.prototype, 'src', { ...real, set(v) { real.set.call(this, v.endsWith('/gone') ? 'data:image/png;base64,AAAA' : v); } }); } });
      await until(page, () => document.querySelectorAll('#wbGrid img').length > 5 && !document.querySelector('#wbGrid img[src^="data:"]'));
      for (const [title, kind] of [['Item 1001', 'Scene'], ['Item 1004', 'Scene']]) {
        assert.equal(await item(page, title).locator('img').count(), 0);
        assert.equal(await item(page, title).locator('.wp-pic').textContent(), kind);
      }
      const heights = await page.locator('#wbGrid .wp-card').evaluateAll((all) => [...new Set(all.map((c) => c.offsetHeight))]);
      assert.equal(heights.length, 1);
    });
  });

  describe('editing a wallpaper', () => {
    const PANEL = '#wpEdit';
    const view = (page, v) => page.click(`#wpView button[data-v="${v}"]`);
    const CLOCK = workshop('1003', '', 'web').path;
    // The settings that a maker gave to one of them: the first ones, unless told.
    const made = (own, { files = 0, path = RAIN } = {}) => (w) => { w.made[path] = { files, own }; };
    const plays = (path) => (w) => {
      for (const m of w.monitors) { w.choice.monitors[m.id] = path; w.status.monitors[m.id] = { path, state: 'playing', error: null }; }
    };
    const ONE_OF_EACH = [
      { key: 'head', label: 'Weather', kind: 'heading' },
      { key: 'sky', label: 'Sky', kind: 'color', default: '#336699' },
      { key: 'rain', label: 'Rain', kind: 'switch', default: true },
      { key: 'amount', label: 'Amount', kind: 'slider', default: 0.5, min: 0, max: 2, step: 0.01, when: 'rain' },
      { key: 'style', label: 'Style', kind: 'list', default: '1', options: [{ label: 'Soft', value: '1' }, { label: 'Hard', value: '2' }] },
      { key: 'text', label: 'Greeting', kind: 'text', default: 'Hello' },
    ];
    const button = (page, title) => card(page, title).locator('.we-open');
    const NOW = '#wpNowRows .we-open';
    const field = (page, name) => page.locator(PANEL).getByLabel(name, { exact: true });
    const said = (page) => text(page, '#weSaid');
    const saidIs = (page, wanted) => until(page, (w) => document.querySelector('#weSaid').textContent === w, wanted);
    const titleIs = (page, wanted) => until(page, (w) => !document.querySelector('#wpEdit').hidden && document.querySelector('#weTitle').textContent === w, wanted);
    const changes = (page) => calls(page, 'wallpapers_set_look');
    // All that is to be seen in the panel: the labels, without what is hidden.
    const seen = (page) => page.locator(`${PANEL} .we-one, ${PANEL} .we-heading, ${PANEL} .we-none`)
      .evaluateAll((all) => all.filter((x) => x.offsetParent).map((x) => (x.querySelector('label') || x).textContent));
    const drawn = (page) => page.waitForSelector(`${PANEL} .we-part`);
    // Opens it from the wallpaper's card.
    async function edit(t, change, more = {}, title = 'Forest Rain') {
      const page = await tab(t, change, more);
      await button(page, title).click();
      await drawn(page);
      return page;
    }
    const PICTURE = ['Brightness', 'Contrast', 'Saturation', 'Hue', 'Gamma', 'Fit', 'Mirrored', 'Upside down'];

    test('it opens from what plays and from a card, and closes again', async (t) => {
      const page = await tab(t, plays(NEON));
      assert.ok(!await page.isVisible(PANEL));
      assert.equal(await page.locator(NOW).getAttribute('aria-expanded'), 'false');
      const before = await page.evaluate(() => wpGrid.clientWidth);
      await page.click(NOW);
      await titleIs(page, 'Neon Street');
      await drawn(page);
      assert.deepEqual(await calls(page, 'wallpapers_look'), [{ path: NEON }]);
      assert.equal(await page.evaluate(() => document.activeElement.id), 'wpEdit');
      assert.equal(await page.locator(NOW).getAttribute('aria-expanded'), 'true');
      assert.equal(await button(page, 'Neon Street').getAttribute('aria-expanded'), 'true');
      assert.equal(await page.locator(NOW).getAttribute('aria-label'), 'Edit Neon Street');
      // It stands beside the cards, on the right.
      const [grid, panel] = [await page.locator('#wpGrid').boundingBox(), await page.locator(PANEL).boundingBox()];
      assert.ok(panel.x >= grid.x + grid.width - 10 && panel.width >= 280, JSON.stringify([grid, panel]));
      assert.ok(await page.evaluate(() => wpGrid.clientWidth) < before);
      // Another card takes its place, and so does another click close it.
      await button(page, 'Star Clock').click();
      await titleIs(page, 'Star Clock');
      await drawn(page);
      assert.deepEqual([await page.locator(NOW).getAttribute('aria-expanded'), await button(page, 'Star Clock').getAttribute('aria-expanded')], ['false', 'true']);
      await button(page, 'Star Clock').click();
      assert.ok(!await page.isVisible(PANEL));
      assert.equal(await page.evaluate(() => wpGrid.clientWidth), before);
      // The picture itself still plays it.
      assert.equal(await count(page, 'wallpapers_pick'), 0);
      await play(page, 'Star Clock');
      await until(page, () => app.count('wallpapers_pick') === 1);
      // There is nothing to edit of what can't be played.
      for (const title of ['Chess Game', 'Lost Harbor']) assert.equal(await button(page, title).count(), 0);
    });

    test('one that plays and is not in the list any more can not be edited', async (t) => {
      const page = await tab(t, plays(workshop('77', '', 'scene').path));
      assert.equal((await now(page)).length, 1);
      assert.equal(await page.locator(NOW).count(), 0);
    });

    test('every kind of control shows its value and sends a new one', async (t) => {
      const page = await edit(t, (w) => { made(ONE_OF_EACH)(w); w.looks[RAIN] = { own: { style: '2', amount: 1.25 }, picture: { hue: -30 } }; });
      assert.deepEqual(await seen(page), ['Weather', 'Sky', 'Rain', 'Amount', 'Style', 'Greeting', ...PICTURE]);
      assert.equal(await page.locator(`${PANEL} h4`).textContent(), 'Weather');
      const value = async (name) => field(page, name).evaluate((i) => (i.type === 'checkbox' ? i.checked : i.value));
      const all = async (names) => { const now = []; for (const name of names) now.push(await value(name)); return now; };
      assert.deepEqual(await all(['Sky', 'Rain', 'Amount', 'Style', 'Greeting', ...PICTURE]),
        ['#336699', true, '1.25', '2', 'Hello', '1', '1', '1', '-30', '1', 'fill', false, false]);
      assert.deepEqual(await page.locator(`${PANEL} output`).allTextContents(), ['1.25', '100%', '100%', '100%', '-30\u00b0', '1']);
      assert.deepEqual(await field(page, 'Fit').locator('option').allTextContents(), ['Fill', 'Fit', 'Stretch', 'Center']);
      const set = (name, v) => field(page, name).evaluate((i, x) => { i.value = x; for (const e of ['input', 'change']) i.dispatchEvent(new Event(e, { bubbles: true })); }, v);
      const steps = [
        [() => set('Sky', '#ff0000'), { own: { sky: '#ff0000' } }],
        [() => field(page, 'Rain').locator('+ span').click(), { own: { rain: false } }],
        [() => set('Amount', '2'), { own: { amount: 2 } }],
        [() => field(page, 'Style').selectOption({ label: 'Soft' }), { own: { style: '1' } }],
        [async () => { await field(page, 'Greeting').fill('Good "night" <b>'); await page.keyboard.press('Enter'); }, { own: { text: 'Good "night" <b>' } }],
        [() => set('Brightness', '0.5'), { picture: { brightness: 0.5 } }],
        [() => set('Hue', '180'), { picture: { hue: 180 } }],
        [() => set('Gamma', '2.5'), { picture: { gamma: 2.5 } }],
        [() => field(page, 'Fit').selectOption('center'), { picture: { fit: 'center' } }],
        [() => field(page, 'Mirrored').locator('+ span').click(), { picture: { flipX: true } }],
        [() => field(page, 'Upside down').locator('+ span').click(), { picture: { flipY: true } }],
      ];
      for (const [i, [act, change]] of steps.entries()) {
        await act();
        await until(page, (n) => app.count('wallpapers_set_look') === n, i + 1);
        assert.deepEqual((await changes(page)).at(-1), { path: RAIN, change });
      }
      await page.waitForTimeout(50);
      assert.deepEqual(await all(['Sky', 'Rain', 'Style', 'Greeting', ...PICTURE]), ['#ff0000', false, '1', 'Good "night" <b>', '0.5', '1', '1', '180', '2.5', 'center', true, true]);
      assert.equal((await page.locator(`${PANEL} output`).allTextContents()).at(-2), '180\u00b0');
      assert.equal(await said(page), 'Not playing now. What you change is there when it plays.');
    });

    test('what a wallpaper can not do is not shown', async (t) => {
      const page = await tab(t, (w) => {
        const [LIVE, GIF_FILE] = ['C:\\Models\\cat.model3.json', 'C:\\Videos\\loop.gif'];
        w.items.push(ownFile(LIVE, 'Cat', 'live2d'), ownFile(GIF_FILE, 'Loop', 'video'));
        w.made[CLOCK].own = [];
        w.made[NEON] = { own: [], files: 1 };
        w.made[RAIN].files = 1;
        w.items.find((x) => x.path === NEON).customizable = true;
      });
      const none = 'This wallpaper has no settings of its own.';
      for (const [title, wanted] of [
        ['Neon Street', ['It has 1 setting, which needs a file and can\u2019t be changed here.', ...PICTURE, 'Speed']],
        ['Star Clock', ['It has 2 settings, which need a file and can\u2019t be changed here.', ...PICTURE.filter((x) => x !== 'Fit')]],
        ['Cat', [none, 'Fit']],
        ['Loop', [none, ...PICTURE]],
        ['Holiday & sea', [none, ...PICTURE, 'Speed']],
        ['Forest Rain', ['Scheme color', 'Rain', 'Amount', '1 more setting needs a file and can\u2019t be changed here.', ...PICTURE]],
      ]) {
        await button(page, title).click();
        await titleIs(page, title);
        await drawn(page);
        assert.deepEqual(await seen(page), wanted, title);
      }
      await button(page, 'Cat').click();
      await drawn(page);
      assert.equal(await field(page, 'Fit').inputValue(), 'fit');
      assert.equal(await page.locator(`${PANEL} .we-reset`).count(), 1); // nothing of its own to reset
      assert.equal(await page.locator(`${PANEL} .we-reset`).getAttribute('aria-disabled'), 'true');
    });

    test('a setting that depends on another one comes and goes', async (t) => {
      const page = await edit(t);
      assert.deepEqual((await seen(page)).slice(0, 3), ['Scheme color', 'Rain', 'Amount']);
      await field(page, 'Rain').focus();
      await page.keyboard.press('Space');
      await until(page, () => !document.querySelector('#wpEdit input[type=range][max="2"][step="0.01"]').offsetParent);
      assert.deepEqual((await seen(page)).slice(0, 3), ['Scheme color', 'Rain', 'Brightness']);
      assert.ok(await field(page, 'Rain').evaluate((i) => i === document.activeElement));
      // Whoever was in it meanwhile isn't left nowhere.
      await page.keyboard.press('Space');
      await until(page, () => app.count('wallpapers_set_look') === 2);
      await field(page, 'Amount').waitFor();
      await page.evaluate(() => app.delay('wallpapers_set_look'));
      await field(page, 'Rain').locator('+ span').click();
      await field(page, 'Amount').focus();
      await page.evaluate(() => app.arrive('wallpapers_set_look'));
      await until(page, () => document.activeElement.id === 'wpEdit');
    });

    test('a dragged slider sends its last value, and nothing moves it meanwhile', async (t) => {
      const page = await edit(t, plays(RAIN));
      await page.evaluate(() => app.delay('wallpapers_set_look'));
      const at = await field(page, 'Brightness').boundingBox();
      const x = (part) => at.x + at.width * part, y = at.y + at.height / 2;
      await page.mouse.move(x(0.5), y);
      await page.mouse.down();
      await page.mouse.move(x(0.2), y, { steps: 6 });
      await until(page, () => app.count('wallpapers_set_look') === 1);
      const held = await field(page, 'Brightness').inputValue();
      assert.ok(+held < 0.6, held);
      // The number beside it goes along.
      const number = () => field(page, 'Brightness').evaluate((i) => [i.parentNode.querySelector('output').textContent, i.getAttribute('aria-valuetext')]);
      assert.deepEqual(await number(), Array(2).fill(Math.round(held * 100) + '%'));
      // The answer to the first step says what that one was.
      await page.evaluate(() => { app.arrive('wallpapers_set_look'); app.hold('wallpapers_set_look'); });
      await until(page, () => app.count('wallpapers_set_look') === 2);
      await page.waitForTimeout(50);
      assert.equal(await field(page, 'Brightness').inputValue(), held);
      await page.mouse.move(x(0.75), y, { steps: 6 });
      await page.mouse.up();
      const last = await field(page, 'Brightness').inputValue();
      assert.ok(+last > 1.4, last);
      await page.evaluate(() => app.release('wallpapers_set_look'));
      await until(page, (v) => app.data.wallpapers.looks[Object.keys(app.data.wallpapers.looks)[0]].picture.brightness === +v, last);
      await page.waitForTimeout(50);
      assert.equal(await field(page, 'Brightness').inputValue(), last);
      assert.equal((await page.locator(`${PANEL} output`).allTextContents())[1], Math.round(last * 100) + '%');
      const sent = (await changes(page)).map((c) => c.change);
      assert.ok(sent.length <= 4 && sent.every((c) => Object.keys(c).join() === 'picture'), JSON.stringify(sent));
    });

    test('a late answer moves nothing back', async (t) => {
      const page = await edit(t, made(ONE_OF_EACH));
      const put = (name, v) => field(page, name).evaluate((i, x) => {
        if (i.type === 'checkbox') i.checked = x; else i.value = x;
        for (const e of ['input', 'change']) i.dispatchEvent(new Event(e, { bubbles: true }));
      }, v);
      const value = (name) => field(page, name).evaluate((i) => (i.type === 'checkbox' ? i.checked : i.value));
      let sent = 0;
      for (const [name, first, last] of [['Rain', false, true], ['Mirrored', true, false], ['Sky', '#ff0000', '#00ff00'], ['Style', '2', '1'], ['Fit', 'center', 'fit'], ['Greeting', 'One', 'Two'], ['Amount', '1', '2']]) {
        await page.evaluate(() => app.delay('wallpapers_set_look'));
        await put(name, first);
        await until(page, (n) => app.count('wallpapers_set_look') === n, ++sent);
        await put(name, last);
        // Only now it is told what the first one did.
        await page.evaluate(() => { app.hold('wallpapers_set_look'); app.arrive('wallpapers_set_look'); });
        await until(page, (n) => app.count('wallpapers_set_look') === n, ++sent);
        await page.waitForTimeout(30);
        assert.equal(await value(name), last, `${name} before the last answer`);
        await page.evaluate(() => app.release('wallpapers_set_look'));
        await page.waitForTimeout(30);
        assert.equal(await value(name), last, `${name} at the end`);
      }
      // Nor does that of a reset.
      for (const [n, name, v] of [[0, 'Rain', false], [0, 'Sky', '#0000ff'], [0, 'Style', '2'], [0, 'Greeting', 'Three'], [1, 'Mirrored', true]]) {
        await put(name, v);
        await until(page, (m) => app.count('wallpapers_set_look') === m, ++sent);
        await page.evaluate(() => app.delay('wallpapers_reset_look'));
        await page.locator(`${PANEL} .we-reset`).nth(n).click();
        await put(name, v);
        await page.evaluate(() => { app.hold('wallpapers_set_look'); app.arrive('wallpapers_reset_look'); });
        await until(page, (m) => app.count('wallpapers_set_look') === m, ++sent);
        await page.waitForTimeout(30);
        assert.equal(await value(name), v, `${name} after a reset`);
        await page.evaluate(() => app.release('wallpapers_set_look'));
        await page.waitForTimeout(30);
        assert.equal(await value(name), v, `${name} at last`);
      }
    });

    test('several settings at once are all kept, in order', async (t) => {
      const page = await edit(t, made(ONE_OF_EACH));
      await page.evaluate(() => app.hold('wallpapers_set_look'));
      const nudge = (name, v) => field(page, name).evaluate((i, x) => { i.value = x; i.dispatchEvent(new Event('input', { bubbles: true })); }, v);
      for (const v of [0.6, 0.7, 0.8]) { await nudge('Amount', v); await nudge('Contrast', v); }
      await nudge('Sky', '#00ff00');
      await page.evaluate(() => app.release('wallpapers_set_look'));
      await until(page, () => Object.values(app.data.wallpapers.looks)[0] && Object.values(app.data.wallpapers.looks)[0].own.sky);
      assert.deepEqual((await changes(page)).map((c) => c.change), [{ own: { amount: 0.6 } }, { own: { amount: 0.8 } }, { picture: { contrast: 0.8 } }, { own: { sky: '#00ff00' } }]);
      await page.waitForTimeout(50);
      assert.deepEqual([await field(page, 'Amount').inputValue(), await field(page, 'Contrast').inputValue(), await field(page, 'Sky').inputValue()], ['0.8', '0.8', '#00ff00']);
    });

    test('a typed text goes out when the typing is over, and is never lost', async (t) => {
      const page = await edit(t, made(ONE_OF_EACH));
      const texts = async () => (await changes(page)).map((c) => c.change.own.text);
      await field(page, 'Greeting').fill('');
      await field(page, 'Greeting').pressSequentially('Good morning', { delay: 10 });
      // Something else is answered meanwhile. What is typed stays.
      await field(page, 'Rain').evaluate((i) => i.click());
      await until(page, () => app.count('wallpapers_set_look') === 1);
      await page.waitForTimeout(50);
      assert.equal(await field(page, 'Greeting').inputValue(), 'Good morning');
      await until(page, () => app.count('wallpapers_set_look') === 2);
      assert.deepEqual((await texts()).slice(1), ['Good morning']);
      // The panel goes, or shows another one, before that.
      await field(page, 'Greeting').fill('Good evening');
      await page.click('#weClose');
      await until(page, () => app.count('wallpapers_set_look') === 3);
      await button(page, 'Forest Rain').click();
      await drawn(page);
      assert.equal(await field(page, 'Greeting').inputValue(), 'Good evening');
      await field(page, 'Greeting').fill('Good night');
      await button(page, 'Neon Street').click();
      await titleIs(page, 'Neon Street');
      await until(page, () => app.count('wallpapers_set_look') === 4);
      assert.deepEqual((await changes(page)).at(-1), { path: RAIN, change: { own: { text: 'Good night' } } });
      await page.waitForTimeout(900);
      assert.equal(await count(page, 'wallpapers_set_look'), 4);
      // The same with Escape, and when it goes along with what plays by itself.
      await button(page, 'Forest Rain').click();
      await drawn(page);
      await field(page, 'Greeting').fill('Once');
      await page.keyboard.press('Escape');
      await until(page, () => app.count('wallpapers_set_look') === 5);
      await play(page, 'Forest Rain');
      await page.click(NOW);
      await drawn(page);
      await field(page, 'Greeting').fill('Twice');
      await page.evaluate((path) => {
        const w = app.data.wallpapers;
        for (const id of Object.keys(w.choice.monitors)) { w.choice.monitors[id] = path; w.status.monitors[id].path = path; }
        app.emit('wallpapers-status', w.status);
      }, NEON);
      await titleIs(page, 'Neon Street');
      await until(page, () => app.count('wallpapers_set_look') === 6);
      assert.deepEqual((await changes(page)).slice(4), ['Once', 'Twice'].map((text) => ({ path: RAIN, change: { own: { text } } })));
      assert.equal(await page.evaluate(() => document.activeElement.id), 'wpEdit');
    });

    test('each group goes back to its start', async (t) => {
      const page = await edit(t, (w) => { made(ONE_OF_EACH)(w); w.looks[RAIN] = { own: { sky: '#111111', rain: false }, picture: { gamma: 2, flipX: true } }; });
      const reset = (n) => page.locator(`${PANEL} .we-reset`).nth(n);
      assert.deepEqual([await reset(0).getAttribute('aria-disabled'), await reset(1).getAttribute('aria-disabled')], [null, null]);
      assert.deepEqual(await page.locator(`${PANEL} .we-reset`).evaluateAll((all) => all.map((b) => [b.textContent, b.getAttribute('aria-label')])),
        [['Reset to default', 'Reset to default: its own settings'], ['Reset to default', 'Reset to default: picture']]);
      // What was still being typed is reset too.
      await field(page, 'Greeting').fill('Bye');
      await reset(0).focus();
      await page.keyboard.press('Enter');
      await until(page, () => app.count('wallpapers_reset_look') === 1);
      await until(page, () => document.querySelector('.we-reset').getAttribute('aria-disabled') === 'true');
      assert.deepEqual(await calls(page, 'wallpapers_reset_look'), [{ path: RAIN, what: 'own' }]);
      assert.deepEqual([await field(page, 'Sky').inputValue(), await field(page, 'Rain').isChecked(), await field(page, 'Greeting').inputValue(), await field(page, 'Gamma').inputValue()], ['#336699', true, 'Hello', '2']);
      assert.ok((await seen(page)).includes('Amount'));
      assert.ok(await reset(0).evaluate((b) => b === document.activeElement)); // the keyboard keeps its place
      await page.keyboard.press('Enter');
      await reset(1).click();
      await until(page, () => app.count('wallpapers_reset_look') === 2);
      await until(page, () => document.querySelectorAll('.we-reset[aria-disabled]').length === 2);
      assert.deepEqual([await field(page, 'Gamma').inputValue(), await field(page, 'Mirrored').isChecked()], ['1', false]);
      await page.waitForTimeout(800);
      assert.deepEqual(await page.evaluate(() => Object.values(app.data.wallpapers.looks)), [{ own: {}, picture: {} }]);
    });

    test('a reset right after a change counts', async (t) => {
      const page = await edit(t, made(ONE_OF_EACH));
      const reset = (n) => page.locator(`${PANEL} .we-reset`).nth(n), off = (n) => reset(n).getAttribute('aria-disabled');
      assert.equal(await off(1), 'true');
      await page.evaluate(() => app.hold('wallpapers_set_look'));
      await field(page, 'Mirrored').locator('+ span').click();
      assert.deepEqual([await off(0), await off(1)], ['true', null]);
      await reset(1).click();
      await page.evaluate(() => app.release('wallpapers_set_look'));
      await until(page, () => app.count('wallpapers_reset_look') === 1);
      await until(page, () => document.querySelectorAll('.we-reset[aria-disabled]').length === 2);
      assert.equal(await field(page, 'Mirrored').isChecked(), false);
      // The same while a text is typed.
      await field(page, 'Greeting').pressSequentially('!');
      assert.equal(await off(0), null);
      await reset(0).click();
      await until(page, () => app.count('wallpapers_reset_look') === 2);
      await until(page, () => document.querySelectorAll('.we-reset[aria-disabled]').length === 2);
      assert.equal(await field(page, 'Greeting').inputValue(), 'Hello');
    });

    test('the colored part of a slider goes back with it', async (t) => {
      // Without the look at all sliders now and then that finds it some time later.
      const page = await edit(t, (w) => { w.looks[RAIN] = { own: { amount: 1.5 }, picture: {} }; }, { early: () => { window.setInterval = () => 0; } });
      const fill = () => field(page, 'Amount').evaluate((i) => i.style.getPropertyValue('--fill'));
      assert.equal(await fill(), '75%');
      await page.locator(`${PANEL} .we-reset`).first().click();
      await until(page, () => document.querySelector('.we-reset').getAttribute('aria-disabled') === 'true');
      assert.equal(await fill(), '25%');
    });

    test('the sliders of the picture go as far as the app lets them', async (t) => {
      const page = await edit(t, null, {}, 'Neon Street');
      const names = ['Brightness', 'Contrast', 'Saturation', 'Hue', 'Gamma', 'Speed'], ends = [];
      for (const name of names) ends.push(await field(page, name).evaluate((i) => [+i.min, +i.max]));
      assert.deepEqual(ends, [[0, 2], [0, 2], [0, 2], [-180, 180], [0.25, 2.5], [0.25, 2]]);
      let sent = 0;
      for (const name of names) for (const key of ['Home', 'End']) {
        await field(page, name).press(key);
        await until(page, (n) => app.count('wallpapers_set_look') === n, ++sent);
      }
      await page.waitForTimeout(50);
      assert.equal(await page.evaluate(() => weSaid.classList.contains('err')), false);
      assert.deepEqual(await page.evaluate(() => Object.values(app.data.wallpapers.looks)[0].picture), { brightness: 2, contrast: 2, saturation: 2, hue: 180, gamma: 2.5, speed: 2 });
    });

    test('a text of several lines keeps them', async (t) => {
      const page = await edit(t, made([{ key: 'poem', label: 'Poem', kind: 'text', default: 'one\r\ntwo' }, { key: 'name', label: 'Name', kind: 'text', default: 'Ann' }]));
      assert.deepEqual([await field(page, 'Poem').inputValue(), await field(page, 'Name').evaluate((i) => i.type)], ['one\ntwo', 'text']);
      await field(page, 'Poem').press('Control+End');
      await page.keyboard.press('Enter');
      await page.keyboard.type('three');
      await until(page, () => app.count('wallpapers_set_look') === 1);
      assert.deepEqual((await changes(page))[0].change, { own: { poem: 'one\ntwo\nthree' } });
    });

    test('labels, lists and texts of strangers are text, whatever their names are', async (t) => {
      const evil = '"><img src=x onerror="window.hit=1"><b>', long = 'W'.repeat(200), KEY = '__proto__" \'] #\n\u202e';
      const own = [
        { key: 'h', label: evil, kind: 'heading' }, { key: 'h2', label: long, kind: 'heading' },
        { key: 'constructor', label: evil + 1, kind: 'switch', default: false },
        { key: KEY, label: evil + 2, kind: 'slider', default: 5, min: -1e9, max: 1e9, step: 0.000001 },
        { key: '', label: evil + 3, kind: 'text', default: evil },
        { key: 'list', label: long, kind: 'list', default: evil, options: [{ label: evil, value: evil }, { label: long, value: long }] },
        { key: 'on', label: long + ' ', kind: 'switch', default: true }, { key: 'color', label: long + '.', kind: 'color', default: '#000000' },
        { key: 'one', label: 'Only one', kind: 'slider', default: 3, min: 3, max: 3, step: 1 },
        ...Array.from({ length: 191 }, (_, i) => ({ key: 'n' + i, label: 'Setting ' + i, kind: 'switch', default: false })),
      ];
      const page = await edit(t, (w) => { made(own)(w); w.items.find((x) => x.path === RAIN).title = evil + long; plays(RAIN)(w); }, {}, '.*WWW');
      assert.deepEqual((await seen(page)).slice(0, 5), [evil, long, evil + 1, evil + 2, evil + 3]);
      assert.equal(await text(page, '#weTitle'), evil + long);
      assert.equal(await field(page, evil + 3).inputValue(), evil);
      assert.deepEqual(await page.locator(`${PANEL} option`).evaluateAll((all) => all.slice(0, 2).map((o) => o.textContent)), [evil, long]);
      await field(page, evil + 1).locator('+ span').click();
      await field(page, evil + 2).evaluate((i) => { i.value = 7; i.dispatchEvent(new Event('input', { bubbles: true })); });
      await until(page, () => app.count('wallpapers_set_look') === 2);
      assert.deepEqual((await changes(page)).map((c) => c.change.own), [{ constructor: true }, { [KEY]: 7 }]);
      assert.equal(await page.evaluate(() => window.hit), undefined);
      assert.equal(await page.locator(`${PANEL} img, ${PANEL} b b`).count(), 0);
      for (const width of [1920, 1280, 1241, 1240, 760]) {
        await page.setViewportSize({ width, height: 800 });
        await page.waitForTimeout(50);
        assert.deepEqual(await page.evaluate(() => [...document.querySelectorAll('#page-wallpapers, #page-wallpapers .card, #wpEdit, #wpEdit div:not(.we-name)')]
          .filter((x) => x.offsetParent && x.scrollWidth > x.clientWidth + 1).map((x) => x.className + x.id)), [], String(width));
      }
    });

    test('what the app refuses is said, and the control goes back', async (t) => {
      const page = await edit(t);
      await page.evaluate(() => { app.rejects.wallpapers_set_look = 'The disk is full.'; });
      await field(page, 'Brightness').evaluate((i) => { i.value = 0.4; for (const e of ['input', 'change']) i.dispatchEvent(new Event(e, { bubbles: true })); });
      await saidIs(page, 'The disk is full.');
      assert.ok(await page.evaluate(() => weSaid.classList.contains('err')));
      await until(page, () => app.count('wallpapers_look') === 2);
      await page.waitForTimeout(50);
      assert.equal(await field(page, 'Brightness').inputValue(), '1');
      assert.equal(await said(page), 'The disk is full.');
      // Not out of the user's hand, though.
      const at = await field(page, 'Brightness').boundingBox(), y = at.y + at.height / 2;
      await page.mouse.move(at.x + at.width / 2, y);
      await page.mouse.down();
      await page.mouse.move(at.x + at.width * 0.8, y, { steps: 3 });
      const held = await field(page, 'Brightness').inputValue();
      await until(page, () => app.count('wallpapers_look') > 2);
      await page.waitForTimeout(100);
      assert.ok(+held > 1.4, held);
      assert.equal(await field(page, 'Brightness').inputValue(), held);
      await page.mouse.up();
      await page.waitForTimeout(100);
      assert.equal(await field(page, 'Brightness').inputValue(), '1');
      // It is gone with the next change that works.
      await page.evaluate(() => { delete app.rejects.wallpapers_set_look; });
      await field(page, 'Rain').locator('+ span').click();
      await saidIs(page, 'Not playing now. What you change is there when it plays.');
      assert.ok(!await page.evaluate(() => weSaid.classList.contains('err')));
      // Said at the top if the panel is closed by then.
      await page.evaluate(() => { app.rejects.wallpapers_set_look = 'The disk is full.'; app.hold('wallpapers_set_look'); });
      await field(page, 'Rain').locator('+ span').click();
      await page.click('#weClose');
      await page.evaluate(() => app.release('wallpapers_set_look'));
      await until(page, () => $('#wpMsg').textContent === 'Forest Rain: The disk is full.');
    });

    test('a refused value goes back also if the settings can not be read any more', async (t) => {
      const page = await edit(t, made(ONE_OF_EACH));
      await page.evaluate(() => { app.rejects.wallpapers_set_look = app.rejects.wallpapers_look = 'It is gone.'; });
      await field(page, 'Rain').locator('+ span').click();
      await field(page, 'Style').selectOption('2');
      await field(page, 'Sky').evaluate((i) => { i.value = '#ff0000'; i.dispatchEvent(new Event('input', { bubbles: true })); });
      await until(page, () => app.count('wallpapers_look') === 4);
      await page.waitForTimeout(50);
      assert.deepEqual([await field(page, 'Rain').isChecked(), await field(page, 'Style').inputValue(), await field(page, 'Sky').inputValue()], [true, '1', '#336699']);
      assert.equal(await said(page), 'It is gone.');
    });

    test('a control sends to its own wallpaper, whatever is in the panel', async (t) => {
      const page = await edit(t);
      await page.evaluate(() => { window.old = document.querySelector('#wpEdit input[type=color]'); window.late = (v) => { old.value = v; old.dispatchEvent(new Event('input')); }; });
      await button(page, 'Star Clock').click();
      await titleIs(page, 'Star Clock');
      await page.evaluate(() => late('#ff0000'));
      await page.click('#weClose');
      await page.evaluate(() => late('#00ff00'));
      await until(page, () => app.count('wallpapers_set_look') === 2);
      assert.deepEqual(await changes(page), ['#ff0000', '#00ff00'].map((schemecolor) => ({ path: RAIN, change: { own: { schemecolor } } })));
    });

    test('taking one out of the list says nothing of a change that came too late', async (t) => {
      const page = await edit(t, null, {}, 'Holiday & sea');
      await page.evaluate(() => app.hold('wallpapers_set_look'));
      await field(page, 'Mirrored').locator('+ span').click();
      await card(page, 'Holiday & sea').locator('.wp-remove').click();
      const good = 'Holiday & sea is off the list. The file is still on your disk.';
      await until(page, (w) => $('#wpMsg').textContent === w, good);
      await page.evaluate(() => app.release('wallpapers_set_look'));
      await page.waitForTimeout(100);
      assert.equal(await text(page, '#wpMsg'), good);
    });

    test('a long reason leaves room for the settings', async (t) => {
      const page = await edit(t, plays(RAIN), { viewport: { width: 760, height: 600 } });
      const why = 'It broke badly. '.repeat(18).trim();
      await state(page, 'failed', why);
      await saidIs(page, 'Failed: ' + why);
      const [top, panel] = [await page.locator('.we-top').boundingBox(), await page.locator(PANEL).boundingBox()];
      assert.ok(top.height <= 125, `${top.height} of ${panel.height}`);
      assert.equal(await page.getAttribute('#weSaid', 'title'), 'Failed: ' + why);
    });

    test('settings that can not be read are said', async (t) => {
      const page = await tab(t);
      await page.evaluate(() => { app.rejects.wallpapers_look = 'It broke.'; });
      await button(page, 'Forest Rain').click();
      await saidIs(page, 'It broke.');
      assert.equal(await page.locator(`${PANEL} .we-one`).count(), 0);
      // An old answer isn't taken for that of the next one.
      await page.evaluate(() => { delete app.rejects.wallpapers_look; app.delay('wallpapers_look'); });
      await button(page, 'Star Clock').click();
      await button(page, 'Neon Street').click();
      await page.evaluate(() => { app.hold('wallpapers_look'); app.arrive('wallpapers_look'); });
      await until(page, () => app.count('wallpapers_look') === 3);
      await page.waitForTimeout(50);
      assert.equal(await text(page, '#weParts'), 'Loading\u2026');
      await page.evaluate(() => app.release('wallpapers_look'));
      await drawn(page);
      await until(page, () => app.count('wallpapers_look') === 3);
      await page.waitForTimeout(50);
      assert.ok((await seen(page)).includes('Speed'));
      assert.ok(!(await seen(page)).includes('Style'));
    });

    test('it shows that the wallpaper starts again, and says if it could not', async (t) => {
      const page = await edit(t, plays(RAIN));
      assert.equal(await said(page), 'Playing');
      const APPLIES = 'Starting it with your change\u2026';
      await field(page, 'Rain').locator('+ span').click();
      await saidIs(page, APPLIES);
      const dot = () => page.evaluate(() => ['#weSaid', '#wpNowRows'].map((x) => getComputedStyle(document.querySelector(x + ' .status-dot')).backgroundColor));
      await until(page, () => app.data.wallpapers.status.monitors[Object.keys(app.data.wallpapers.status.monitors)[0]].state === 'waiting');
      assert.equal((await dot())[0], (await dot())[1]);
      // More can be changed all the while.
      await field(page, 'Mirrored').locator('+ span').click();
      await until(page, () => app.count('wallpapers_set_look') === 2);
      assert.equal(await field(page, 'Mirrored').isChecked(), true);
      await page.waitForTimeout(1700); // the scene is a large one
      assert.equal(await said(page), APPLIES);
      await state(page, 'playing');
      await saidIs(page, 'Playing');
      // The player ends with the next one.
      await field(page, 'Fit').selectOption('stretch');
      await saidIs(page, APPLIES);
      await until(page, () => app.count('wallpapers_set_look') === 3);
      await page.waitForTimeout(50);
      await state(page, 'failed', 'The wallpaper player stopped (code 7).');
      await saidIs(page, 'It couldn\u2019t be started with this change: The wallpaper player stopped (code 7).');
      assert.ok(await page.evaluate(() => weSaid.classList.contains('err')));
      await page.locator(`${PANEL} .we-reset`).nth(1).click();
      await saidIs(page, APPLIES);
      await until(page, () => app.count('wallpapers_reset_look') === 1);
      await page.waitForTimeout(50);
      await state(page, 'playing');
      await saidIs(page, 'Playing');
      // A value that is the same after all starts nothing.
      await field(page, 'Mirrored').evaluate((i) => i.dispatchEvent(new Event('change', { bubbles: true })));
      await until(page, () => app.count('wallpapers_set_look') === 4);
      await saidIs(page, 'Playing');
      // One that fails by itself isn't blamed on a change.
      await state(page, 'failed', 'It broke.');
      await saidIs(page, 'Failed: It broke.');
    });

    test('a failure is put down to the change however late the app starts it', async (t) => {
      const page = await edit(t, plays(RAIN));
      await page.evaluate(() => { app.slow = true; });
      await field(page, 'Fit').selectOption('stretch');
      await until(page, () => app.count('wallpapers_set_look') === 1);
      await saidIs(page, 'Playing'); // nothing more was heard of it
      await page.evaluate(() => app.follow());
      await saidIs(page, 'Starting it with your change\u2026');
      await page.waitForTimeout(1700);
      assert.equal(await said(page), 'Starting it with your change\u2026');
      await state(page, 'failed', 'It broke.');
      await saidIs(page, 'It couldn\u2019t be started with this change: It broke.');
      // Back to what played before is a change as well.
      await field(page, 'Fit').selectOption('fill');
      await until(page, () => app.count('wallpapers_set_look') === 2);
      await page.waitForTimeout(1700);
      await page.evaluate(() => app.follow());
      await saidIs(page, 'Starting it with your change\u2026');
      await state(page, 'playing');
      await saidIs(page, 'Playing');
      await state(page, 'waiting');
      await saidIs(page, 'Starting\u2026');
      await state(page, 'failed', 'It broke.');
      await saidIs(page, 'Failed: It broke.');
    });

    test('a change that is taken back before it was started with is not blamed for anything', async (t) => {
      const page = await edit(t, plays(RAIN));
      await page.evaluate(() => { app.slow = true; });
      // So many clicks on one switch, right after each other.
      const flip = async (times) => {
        const before = await count(page, 'wallpapers_set_look');
        await field(page, 'Mirrored').evaluate((i, n) => { while (n--) i.click(); }, times);
        await until(page, (n) => app.count('wallpapers_set_look') === n, before + times);
      };
      const BLAMED = 'It couldn\u2019t be started with this change: It broke.';
      await flip(2);
      await page.evaluate(() => app.follow()); // it starts nothing
      await saidIs(page, 'Playing');
      await state(page, 'failed', 'It broke.');
      await saidIs(page, 'Failed: It broke.');
      // Back only after a while: it has been started with the change by then.
      await state(page, 'playing');
      await flip(1);
      await page.waitForTimeout(500);
      await flip(1);
      await page.waitForTimeout(1700);
      await state(page, 'failed', 'It broke.');
      await saidIs(page, BLAMED);
      // What it can't be started with is still that, after another change was taken back.
      await flip(1);
      await page.evaluate(() => app.follow());
      await saidIs(page, 'Starting it with your change\u2026');
      await state(page, 'failed', 'It broke.');
      await saidIs(page, BLAMED);
      await flip(2);
      await saidIs(page, BLAMED);
    });

    test('nor if the panel was opened while the wallpaper started', async (t) => {
      const page = await tab(t, (w) => { plays(RAIN)(w); for (const s of Object.values(w.status.monitors)) s.state = 'waiting'; });
      await page.evaluate(() => { app.slow = true; app.hold('wallpapers_look'); });
      await button(page, 'Forest Rain').click();
      await saidIs(page, 'Starting\u2026');
      await state(page, 'playing');
      await saidIs(page, 'Playing');
      await page.evaluate(() => app.release('wallpapers_look')); // only now
      await drawn(page);
      await field(page, 'Mirrored').evaluate((i) => { i.click(); i.click(); });
      await until(page, () => app.count('wallpapers_set_look') === 2);
      await saidIs(page, 'Playing');
      await state(page, 'failed', 'It broke.');
      await saidIs(page, 'Failed: It broke.');
    });

    test('with two monitors it says which one failed', async (t) => {
      const page = await withTwo(t, plays(RAIN));
      await page.click(NOW);
      await drawn(page);
      await field(page, 'Mirrored').locator('+ span').click();
      await until(page, () => app.count('wallpapers_set_look') === 1);
      await page.waitForTimeout(50);
      await state(page, 'playing', null, LEFT.id);
      await state(page, 'failed', 'It broke.', RIGHT.id);
      await saidIs(page, 'On DELL U2720Q 2 it couldn\u2019t be started with this change: It broke.');
      await state(page, 'failed', 'It broke.', LEFT.id);
      await saidIs(page, 'It couldn\u2019t be started with this change: It broke.');
      await state(page, 'playing', null, RIGHT.id);
      await saidIs(page, 'On DELL U2720Q 1 it couldn\u2019t be started with this change: It broke.');
      await state(page, 'playing');
      await saidIs(page, 'Playing');
      await state(page, 'failed', 'It broke.', RIGHT.id);
      await saidIs(page, 'Failed on DELL U2720Q 2: It broke.');
    });

    test('a monitor that is not connected says nothing of how it is', async (t) => {
      const page = await edit(t, (w) => {
        w.choice.monitors[RIGHT.id] = RAIN;
        w.status.monitors[RIGHT.id] = { path: RAIN, state: 'waiting', error: null };
      });
      assert.equal(await said(page), 'Not playing now. What you change is there when it plays.');
      await page.waitForTimeout(650); // the panel has moved the cards
      await play(page, 'Forest Rain');
      await saidIs(page, 'Starting\u2026');
      await state(page, 'playing', null, LEFT.id);
      await saidIs(page, 'Playing');
    });

    test('it goes along with the wallpaper that plays', async (t) => {
      const page = await withTwo(t, plays(RAIN));
      await page.click(NOW);
      await titleIs(page, 'Forest Rain');
      await play(page, 'Star Clock');
      await titleIs(page, 'Star Clock');
      await drawn(page);
      assert.ok((await seen(page)).includes('City'));
      assert.ok(await card(page, 'Star Clock').locator('.wp-play').evaluate((b) => b === document.activeElement)); // the focus isn't taken away
      // Only on one of two: it still plays.
      await chip(page, 1);
      await play(page, 'Neon Street');
      await until(page, () => app.count('wallpapers_pick') === 2);
      assert.equal(await text(page, '#weTitle'), 'Star Clock');
      await chip(page, 2);
      await play(page, 'Forest Rain');
      await titleIs(page, 'Forest Rain'); // where Star Clock was
      // Nothing plays: it stays, for what comes then.
      await chip(page, 0);
      await page.click('#wpStop');
      await saidIs(page, 'Not playing now. What you change is there when it plays.');
      assert.equal(await text(page, '#weTitle'), 'Forest Rain');
      await play(page, 'Holiday & sea');
      await titleIs(page, 'Holiday & sea');
      // It is taken out of the list.
      await card(page, 'Holiday & sea').locator('.wp-remove').click();
      await until(page, () => document.querySelector('#wpEdit').hidden);
      // One that doesn't play has nothing to do with what does.
      await button(page, 'Neon Street').click();
      await play(page, 'Forest Rain');
      await nowIs(page, ['Forest Rain | All monitors \u00b7 Starting\u2026']);
      await page.waitForTimeout(50);
      assert.equal(await text(page, '#weTitle'), 'Neon Street');
    });

    test('a pick that the app refuses brings the panel back', async (t) => {
      const page = await edit(t, plays(RAIN));
      await page.evaluate(() => { app.rejects.wallpapers_pick = 'This one is gone, or its drive is.'; app.hold('wallpapers_pick'); });
      await play(page, 'Star Clock');
      await titleIs(page, 'Star Clock');
      await page.evaluate(() => app.release('wallpapers_pick'));
      await titleIs(page, 'Forest Rain');
    });

    test('one that is gone from the disk closes the panel', async (t) => {
      const page = await edit(t);
      await page.evaluate(() => { const w = app.data.wallpapers; w.found = w.items.filter((x) => x.title !== 'Forest Rain'); });
      await field(page, 'Hue').focus();
      await page.evaluate(() => wpRescan.click());
      await until(page, () => document.querySelector('#wpEdit').hidden);
      assert.notEqual(await page.evaluate(() => document.activeElement.tagName), 'BODY');
    });

    test('the keyboard goes in, through, and back out', async (t) => {
      const page = await tab(t, (w) => { made(ONE_OF_EACH)(w); plays(RAIN)(w); });
      const active = () => page.evaluate(() => { const a = document.activeElement; return a.getAttribute('aria-label') || (a.labels && a.labels[0].textContent) || a.id; });
      await page.focus(NOW);
      await page.keyboard.press('Enter');
      await drawn(page);
      const names = [];
      for (let i = 0; i < 17; i++) { await page.keyboard.press('Tab'); names.push(await active()); }
      assert.deepEqual(names, ['Close', 'Reset to default: its own settings', 'Sky', 'Rain', 'Amount', 'Style', 'Greeting', 'Reset to default: picture', ...PICTURE, 'Volume']);
      // The arrow keys move a slider step by step.
      await field(page, 'Hue').focus();
      for (let i = 0; i < 3; i++) await page.keyboard.press('ArrowRight');
      await until(page, () => { const all = app.sent('wallpapers_set_look'); return all.length && all.at(-1).change.picture.hue === 3; });
      assert.equal(await field(page, 'Hue').getAttribute('aria-valuetext'), '3\u00b0');
      // The row above is made anew meanwhile. Escape still finds its button.
      await state(page, 'playing');
      await page.keyboard.press('Escape');
      assert.ok(!await page.isVisible(PANEL));
      assert.equal(await page.evaluate(() => document.activeElement.closest('#wpNowRows') && document.activeElement.getAttribute('aria-label')), 'Edit Forest Rain');
      // And its button keeps the focus when the row changes by itself.
      await state(page, 'failed', 'It broke.');
      assert.equal(await active(), 'Edit Forest Rain');
      // Back to the card it came from, also by the button.
      await button(page, 'Star Clock').focus();
      await page.keyboard.press('Enter');
      await drawn(page);
      await page.keyboard.press('Tab');
      await page.keyboard.press('Enter');
      assert.ok(await button(page, 'Star Clock').evaluate((b) => b === document.activeElement));
      // Escape after a click on nothing in particular closes it, but not from the cards.
      await page.keyboard.press('Enter');
      await page.click('#weTitle');
      await page.focus('#wpSearch');
      await page.keyboard.press('Escape');
      assert.ok(await page.isVisible(PANEL));
      await page.click('#wpEdit h3 >> nth=0');
      await page.keyboard.press('Escape');
      assert.ok(!await page.isVisible(PANEL));
    });

    test('in a narrow window it lies over the cards, and only it can be reached', async (t) => {
      const page = await edit(t, plays(RAIN), { viewport: { width: 760, height: 800 } });
      const [split, panel] = [await page.locator('#wpMine .wf-split').boundingBox(), await page.locator(PANEL).boundingBox()];
      assert.ok(panel.x > split.x && panel.x + panel.width <= 760 && panel.width >= 280 && panel.height > 250, JSON.stringify([split, panel]));
      const reach = () => page.evaluate(() => [wpEdit, wpSide, wpGrid].map((x) => !x.hidden && !x.closest('[inert]')));
      assert.deepEqual(await reach(), [true, false, false]);
      assert.ok(await page.isVisible('#wpMine .wf-cover'));
      // Whatever happens on the page meanwhile.
      await state(page, 'playing');
      await page.evaluate(() => wpAsk());
      assert.deepEqual(await reach(), [true, false, false]);
      // The filters take its place, and it takes theirs.
      await page.click('#wpFold');
      assert.deepEqual(await reach(), [false, true, false]);
      assert.equal(await page.evaluate(() => document.activeElement.id), 'wpFold');
      await page.click(NOW);
      await drawn(page);
      assert.deepEqual(await reach(), [true, false, false]);
      assert.equal(await page.getAttribute('#wpFold', 'aria-expanded'), 'false');
      // Escape from anywhere, and a click beside it.
      await page.click('#weTitle');
      await page.keyboard.press('Escape');
      assert.deepEqual(await reach(), [false, false, true]);
      assert.ok(await page.evaluate(() => !!document.activeElement.closest('#wpNowRows')));
      await button(page, 'Star Clock').click();
      await page.mouse.click(split.x + 20, split.y + 100);
      assert.deepEqual(await reach(), [false, false, true]);
      assert.ok(await button(page, 'Star Clock').evaluate((b) => b === document.activeElement));
      assert.equal(await count(page, 'wallpapers_pick'), 0);
      // Wider, it stands beside them, and is there again when it is narrow.
      await button(page, 'Star Clock').click();
      await page.setViewportSize({ width: 1280, height: 800 });
      await until(page, () => !wpGrid.closest('[inert]'));
      assert.deepEqual(await reach(), [true, true, true]);
      await page.focus('#wpGrid .wp-play');
      await page.setViewportSize({ width: 1100, height: 800 });
      await until(page, () => wpGrid.closest('[inert]'));
      assert.deepEqual(await reach(), [true, false, false]);
      assert.equal(await page.evaluate(() => document.activeElement.id), 'wpEdit');
    });

    test('it lies over the cards exactly where they are out of reach', async (t) => {
      const page = await edit(t, null, { viewport: { width: 1241, height: 800 } });
      for (const [width, over] of [[1241, false], [1240, true], [1001, true], [1000, true], [1241, false]]) {
        await page.setViewportSize({ width, height: 800 });
        await until(page, (o) => !!wpGrid.closest('[inert]') === o, over);
        assert.equal(await page.evaluate(() => getComputedStyle(wpEdit).position === 'absolute'), over, String(width));
      }
    });

    for (const [which, id] of [['mine', '#wp'], ['browse', '#wb']]) {
      test(`"Filters" takes the place of the panel that lies over them: ${which}`, async (t) => {
        const page = await tab(t, plays(RAIN), { viewport: { width: 1100, height: 800 } });
        if (which === 'browse') await view(page, which);
        const now = () => page.evaluate((x) => {
          const [side, fold] = ['Side', 'Fold'].map((name) => document.querySelector(x + name));
          return [!wpEdit.hidden, !side.hidden && !side.closest('[inert]'), fold.getAttribute('aria-expanded'), document.activeElement === fold];
        }, id);
        const open = async () => { await page.click(NOW); await drawn(page); };
        assert.deepEqual(await now(), [false, true, 'true', false]);
        await open();
        assert.deepEqual(await now(), [true, false, 'false', false]);
        await page.click(`${id}Fold`);
        assert.deepEqual(await now(), [false, true, 'true', true]);
        assert.equal(await count(page, 'settings_set'), 0); // they were never folded
        await box(page, `${id}Side`, 'types', 'Video').click();
        assert.ok(!(await ticked(page, `${id}Side`, 'types')).includes('Video'));
        // Also if they were folded away before.
        await page.click(`${id}Fold`);
        assert.deepEqual(await now(), [false, false, 'false', true]);
        await open();
        await page.click(`${id}Fold`);
        assert.deepEqual(await now(), [false, true, 'true', true]);
        assert.ok(!JSON.stringify((await saved(page)).at(-1)).includes('folded'));
        // Without a click there they are back when the panel goes.
        await open();
        await page.keyboard.press('Escape');
        assert.deepEqual((await now()).slice(0, 3), [false, true, 'true']);
      });
    }

    test('it is there in Browse too, and closes with the view', async (t) => {
      const page = await tab(t, plays(RAIN), { viewport: { width: 760, height: 800 } });
      await page.click(NOW);
      await view(page, 'browse');
      assert.ok(!await page.isVisible(PANEL));
      assert.equal(await page.evaluate(() => document.activeElement.dataset.v), 'browse');
      await page.waitForSelector('#wbGrid .wp-card');
      const open = () => page.evaluate(() => [wbGrid, wpGrid].map((x) => !!x.closest('[inert]')));
      assert.deepEqual(await open(), [false, false]);
      await page.click(NOW);
      await drawn(page);
      assert.ok(await page.isVisible('#wpBrowse #wpEdit'));
      assert.deepEqual(await open(), [true, false]);
      await field(page, 'Mirrored').locator('+ span').click();
      await until(page, () => app.count('wallpapers_set_look') === 1);
      await view(page, 'mine');
      assert.ok(!await page.isVisible(PANEL));
      assert.deepEqual(await open(), [false, false]);
      assert.equal(await count(page, 'workshop_open'), 0);
      // Escape elsewhere does nothing here.
      await page.click(NOW);
      await go(page, 'devices');
      await page.keyboard.press('Escape');
      await go(page, 'wallpapers');
      assert.ok(await page.isVisible(PANEL));
    });
  });
});
