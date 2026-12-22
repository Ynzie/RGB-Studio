// Records what src/effects.js draws, so the Rust port can be checked against it.
//   node tools/gen-effect-fixtures.js
const fs = require('fs');
const path = require('path');
const fx = require('../src/effects.js');

const SEED = 12345;
// Small seeded generator; the Rust test runs the same one.
function mulberry32(a) {
  return function () {
    a |= 0;
    a = (a + 0x6D2B79F5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const hex = (frame) => frame
  .map((c) => [c.red, c.green, c.blue].map((v) => v.toString(16).padStart(2, '0')).join(''))
  .join('');

const counts = [0, 1, 2, 8, 24, 40, 110];
const params = [
  { speed: 50, brightness: 100, scale: 50 },
  { speed: 0, brightness: 100, scale: 0 },
  { speed: 100, brightness: 37, scale: 100 },
];
const colorLists = [[], ['#ff0000'], ['#ff7ac8', '#7fd6ff', '#ffffff']];
const times = [0, 0.37, 12.5, 90061.2];
// These remember the previous frame, so they are run like an animation.
const stateful = ['sparkle', 'twinkle', 'fire', 'candle'];
const FRAMES = 90;

const cases = [];
for (const { id } of fx.listEffects()) {
  for (const count of counts) {
    for (const ring of [false, true]) {
      params.forEach((p, pi) => {
        colorLists.forEach((colors, ci) => {
          Math.random = mulberry32(SEED);
          const key = String(cases.length); // fresh memory for every case
          const draw = (t) => fx.renderEffect(id, t, count, { ...p, colors }, key, { ring });
          let frames;
          if (stateful.includes(id)) {
            let last = [];
            for (let i = 0; i < FRAMES; i++) last = draw(i / 30);
            frames = [hex(last)];
          } else {
            frames = times.map((t) => hex(draw(t)));
          }
          cases.push([id, count, ring ? 1 : 0, pi, ci, frames]);
        });
      });
    }
  }
}

// Odd color strings, to pin down how the hex parser reads them.
const hexInputs = [
  '', '#', '#f', '#abc', '123456', '#ABCDEF', '##ff0000', 'ff#00#00', 'zzz', '#12zz56',
  '  #00ff00', '#  00ff00', '-1', '+ff', '0x1234', '#0X00ff', '0x', '-0x10', '#ff0000ff',
  '#123456789abcdef', 'ffffffffffffffffffffffffffffffffffffffffffff', 'é€', '\ufeff\t12',
];
const hexCases = hexInputs.map((s) => [s, hex(fx.renderEffect('static', 0, 1, { colors: [s] }))]);

// A strip with every channel different, so a swapped byte shows up.
const phys = Array.from({ length: 29 }, (_, i) => ({
  red: (i * 37 + 11) % 256, green: (i * 59 + 101) % 256, blue: (i * 83 + 197) % 256,
}));
const rgbw = {
  input: hex(phys),
  slots: fx.rgbwSlots(phys.length),
  modes: ['rgbw', 'rgbw-rg', 'rgbw-alt'].map((m) => [m, hex(fx.packRgbw(phys, fx.rgbwSlots(phys.length), m))]),
};

const out = {
  seed: SEED, frames: FRAMES, params, colorLists, times, stateful,
  list: fx.listEffects(), rgbw, hex: hexCases, cases,
};
const file = path.join(__dirname, '../crates/core/tests/fixtures/effects.json');
fs.writeFileSync(file, JSON.stringify(out) + '\n');
console.log(`${cases.length} cases, ${fs.statSync(file).size} bytes`);
