// Where the Python driver scripts are allowed to come from.
//
// RGB Studio runs with admin rights, so it must never run a script from a
// folder an ordinary program could write to. Only two places count:
//   - the app's own bundled copy (resources\<folder>\<script>), and
//   - the project folder, but ONLY when this is a dev build launched from
//     <project>\dist\win-unpacked (so script edits apply without a rebuild).
// The old "..\..\.." lookup also matched installed copies, where it pointed at
// e.g. %LOCALAPPDATA%\kraken or C:\kraken - folders anyone can create.

const fs = require('fs');
const path = require('path');

const exists = (p) => { try { return fs.existsSync(p); } catch (_) { return false; } };

// <project> when running <project>\dist\win-unpacked\RGB Studio.exe or `npm start`, else null.
function devRoot() {
  const fromSrc = path.join(__dirname, '..');                     // npm start: <project>\src\..
  if (!__dirname.includes('app.asar') && exists(path.join(fromSrc, 'package.json'))) return fromSrc;
  const exeDir = path.dirname(process.execPath);
  if (path.basename(exeDir).toLowerCase() !== 'win-unpacked') return null;
  const dist = path.dirname(exeDir);
  if (path.basename(dist).toLowerCase() !== 'dist') return null;
  const root = path.dirname(dist);
  return exists(path.join(root, 'package.json')) && exists(path.join(root, 'src', 'main.js')) ? root : null;
}

// Resolve a driver script: dev project copy first (live edits), then the bundled one.
function driverScript(folder, file) {
  const c = [];
  const dev = devRoot();
  if (dev) c.push(path.join(dev, folder, file));
  if (process.resourcesPath) c.push(path.join(process.resourcesPath, folder, file));
  return c.find(exists);
}

module.exports = { devRoot, driverScript };
