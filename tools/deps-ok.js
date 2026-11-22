// Used by the build .bat files: exit 0 when node_modules matches package.json,
// 1 when `npm install` is needed, 2 when Node.js itself is too old.
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const pkg = JSON.parse(fs.readFileSync(path.join(root, 'package.json'), 'utf8'));

const [maj, min] = process.versions.node.split('.').map(Number);
if (maj < 22 || (maj === 22 && min < 12)) {
  console.log(`Node.js ${process.versions.node} is too old for this Electron version.`);
  console.log('Install the current LTS from https://nodejs.org and run this again.');
  process.exit(2);
}
for (const [name, want] of Object.entries({ ...pkg.dependencies, ...pkg.devDependencies })) {
  try {
    const have = JSON.parse(fs.readFileSync(path.join(root, 'node_modules', name, 'package.json'), 'utf8')).version;
    if (/^\d/.test(want) && have !== want) process.exit(1);   // pinned version changed
  } catch (_) {
    process.exit(1);                                         // not installed
  }
}
process.exit(0);
