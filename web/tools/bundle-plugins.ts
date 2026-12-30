// Bundle local Sunbird plugins for desktop development. Venix publishes
// its runtime manifest separately via scripts/venix-release.py.
import { spawnSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../', import.meta.url));
const args = process.argv.slice(2);
const dev = args[0] === '--out';
const out = dev ? `${args[1]}/` : fileURLToPath(new URL('../plugins/', import.meta.url));
const only = dev ? args.slice(2) : [];
interface Listed {
  name: string;
  version?: string;
  description: string;
  warning?: string;
  platform?: Phoenix.Manifest['platform'];
  format: 'wasm';
}
// One line per plugin from crates/plugin-pack.
interface Packed {
  name: string;
  manifest: {
    description: string;
    version?: string;
    warning?: string;
    unlisted?: boolean;
    platform?: Phoenix.Manifest['platform'];
    'min-discord'?: string;
  };
}

const index: Listed[] = [];
// Rust plugins (plugins/<name>/Cargo.toml) build to web/plugins/<name>.wasm through plugin-pack.
const packPlugins = (): string => {
  const crates = readdirSync(`${root}plugins`)
    .filter((name) => existsSync(`${root}plugins/${name}/Cargo.toml`) && (only.length === 0 || only.includes(name)))
    .sort();
  if (crates.length === 0) return '';

  const pack = process.env.PLUGIN_PACK
    ? [process.env.PLUGIN_PACK]
    : ['cargo', 'run', '--quiet', '--release', '--manifest-path', `${root}Cargo.toml`, '-p', 'plugin-pack', '--'];
  // Dev bundles keep panic messages and function names.
  const r = spawnSync(pack[0], [...pack.slice(1), ...(dev ? ['--dev'] : []), ...crates.map((name) => `${root}plugins/${name}`), '--out', out],
    { stdio: ['ignore', 'pipe', 'inherit'], encoding: 'utf8' });
  if (r.status !== 0) process.exit(r.status ?? 1);
  return r.stdout;
};

const manifests = args[0] === '--packed' ? readFileSync(args[1], 'utf8') : packPlugins();
for (const line of manifests.split('\n').filter(Boolean)) {
  const { name, manifest }: Packed = JSON.parse(line);
  if (manifest.unlisted && !dev) continue;
  index.push({
    name,
    description: manifest.description,
    version: manifest.version,
    platform: manifest.platform,
    ...(manifest.warning ? { warning: manifest.warning } : {}),
    format: 'wasm',
  });
}
index.sort((a, b) => a.name.localeCompare(b.name));
if (dev) process.exit(0);
writeFileSync(`${out}index.json`, JSON.stringify(index, null, 2) + '\n');
console.log(`bundled ${index.map((p) => p.name).join(', ')}`);
