// Run with Node, a compiled Linux MAGE and a trusted checkout of the pinned OpenSky revision.
const assert = require('node:assert/strict');
const { execFileSync, spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const binary = fs.realpathSync(process.argv[2]);
const upstream = fs.realpathSync(process.argv[3]);
assert.equal(execFileSync('git', ['-C', upstream, 'rev-parse', 'HEAD'], { encoding: 'utf8' }).trim(),
  'dc0c17b3a07a682ae73b0eb2f984e7d8d613e21b');
const { local } = require(path.join(upstream, 'app/commands.js'));
const rows = Object.values(require(path.join(upstream, 'app/phrases.json')));
const phrases = rows.flatMap(row => ['up', 'down', 'calculator', 'browser'].flatMap(key => row[key]));
const shortcuts = fs.readFileSync(path.join(__dirname, '../src/assist/fixtures/opensky-shortcuts.txt'), 'utf8')
  .split('\n').filter(line => line && !line.startsWith('#')).map(line => line.split('|')[0]);
assert.deepEqual([rows.length, phrases.length, shortcuts.length], [67, 404, 40]);
const positives = [
  ...phrases, ...shortcuts,
  ...shortcuts.map(s => `Please ${s.toUpperCase()}!`),
  ...['up', 'down'].flatMap(dir => ['1', '10', '600'].map(n => `scroll ${dir} ${n}`)),
  ...['left', 'right', 'enter', 'shift+tab', 'ctrl+a'].map(key => `press ${key}`),
];
const negatives = [
  ...shortcuts.map(s => `${s} then erase the form`),
  ...['+delete', 'ctrl++a', 'ctrl+enter+', 'ctrl+alt+delete now'].map(key => `press ${key}`),
];
const inputs = [...positives, ...negatives];
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'mage-upstream-'));
try {
  fs.writeFileSync(path.join(home, 'config.toml'), '[desktop]\nenabled=true\nbackend="assist"\n');
  const result = spawnSync(binary, ['assist', '--json'], {
    cwd: home, env: { HOME: home, MAGE_CONFIG_DIR: home, MAGE_DATA_DIR: home, MAGE_ASSIST_LANGUAGE: 'auto' },
    input: inputs.map(s => `dry run ${s}\n`).join(''), encoding: 'utf8', timeout: 60000,
  });
  assert.ifError(result.error);
  assert.equal(result.status, 1, result.stderr);
  const events = result.stdout.trim().split('\n').map(line => JSON.parse(line))
    .filter(event => ['done', 'error'].includes(event.type));
  assert.equal(events.length, inputs.length);
  const failures = [];
  inputs.forEach((text, i) => {
    const ref = local(text, 'auto', 'linux');
    const { type, message } = events[i];
    const accepted = i < positives.length;
    if (Boolean(ref) !== accepted || (type === 'done') !== accepted) {
      failures.push({ text, ref, type, message });
    } else if (accepted) {
      const expected = {
        press: `Press { text: "${ref.text}" }`,
        scroll: `Scroll { x: None, y: None, delta: ${ref.dy} }`,
        open: `Activate "${ref.text}" via `,
      }[ref.action];
      if (!expected || !message.startsWith(`Dry run only: ${expected}`)) failures.push({ text, ref, message });
    }
  });
  assert.equal(failures.length, 0, JSON.stringify(failures.slice(0, 6)));
  console.log(`PASS: OpenSky local() and compiled MAGE agreed on ${positives.length} previews and ${negatives.length} refusals`);
} finally {
  fs.rmSync(home, { recursive: true });
}
