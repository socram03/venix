import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

interface Profile {
  venixRepo: string;
  repos: string[];
  venixPlugins: string[];
  officialWasmPlugins: string[];
  pluginsJson: {
    settings?: Record<string, Record<string, unknown>>;
    staff?: boolean;
    remote_shell?: boolean;
  };
}

interface RegistryIndex {
  plugins?: {
    name?: string;
    version?: string;
    format?: string;
    sha256?: string;
  }[];
}

const REGISTRY_ORIGIN = "https://plugins.sunbird.tools";
const UPSTREAM_ASSETS = "https://assets.sunbird.tools";

function parseArgs(): { home?: string; autoUpdate?: boolean } {
  const args = process.argv.slice(2);
  let home: string | undefined;
  let autoUpdate: boolean | undefined;
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === "--home" && args[i + 1]) {
      home = args[i + 1];
      i += 1;
    } else if (arg === "--auto-update") {
      autoUpdate = true;
    } else if (arg === "--no-auto-update") {
      autoUpdate = false;
    }
  }
  return { home, autoUpdate };
}

function detectSunbirdHome(): string {
  if (process.platform === "darwin") {
    const base =
      process.env.LIBDISCORD_DATA_DIR ||
      join(homedir(), "Library", "Application Support", "libdiscord");
    return join(base, "sunbird");
  }
  if (process.platform === "win32") {
    for (const custom of ["S:\\Apps\\Sunbird\\data", "D:\\Apps\\Sunbird\\data"]) {
      if (existsSync(custom)) return custom;
    }
    const appData = process.env.APPDATA || join(homedir(), "AppData", "Roaming");
    return join(appData, "libdiscord", "sunbird");
  }
  const base =
    process.env.LIBDISCORD_DATA_DIR ||
    join(process.env.XDG_DATA_HOME || join(homedir(), ".local", "share"), "libdiscord");
  return join(base, "sunbird");
}

function readJsonOr<T>(path: string, fallback: T): T {
  try {
    if (!existsSync(path)) return fallback;
    return JSON.parse(readFileSync(path, "utf8")) as T;
  } catch {
    return fallback;
  }
}

function writeJson(path: string, value: unknown): void {
  writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`, "utf8");
}

function sha256Hex(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("hex");
}

async function fetchBytes(url: string): Promise<Uint8Array> {
  const res = await fetch(url);
  if (!res.ok) {
    throw new Error(`HTTP ${res.status} fetching ${url}`);
  }
  return new Uint8Array(await res.arrayBuffer());
}

async function fetchRegistryMap(): Promise<Map<string, { url: string; sha256?: string }>> {
  const map = new Map<string, { url: string; sha256?: string }>();
  try {
    const res = await fetch(`${REGISTRY_ORIGIN}/index.json`);
    if (!res.ok) return map;
    const idx = (await res.json()) as RegistryIndex;
    for (const item of idx.plugins ?? []) {
      if (item.name && item.version && item.format === "wasm") {
        map.set(item.name, {
          url: `${REGISTRY_ORIGIN}/${item.name}/${item.version}/plugin.wasm`,
          sha256: item.sha256,
        });
      }
    }
  } catch {
    // fallback to assets.sunbird.tools
  }
  return map;
}

function updateLauncherConf(confPath: string, autoUpdate: boolean): void {
  const lines = existsSync(confPath)
    ? readFileSync(confPath, "utf8").split(/\r?\n/).filter((l) => l.length > 0)
    : [];
  const filtered = lines.filter((line) => !/^\s*auto_update\s*=/.test(line));
  filtered.push(`auto_update=${autoUpdate ? "true" : "false"}`);
  writeFileSync(confPath, `${filtered.join("\n")}\n`, "utf8");
}

async function main(): Promise<void> {
  const root = resolve(import.meta.dir, "..");
  const profile = JSON.parse(readFileSync(join(root, "profile.json"), "utf8")) as Profile;
  const opts = parseArgs();
  const home = resolve(opts.home ?? detectSunbirdHome());
  const pluginsDir = join(home, "plugins");
  mkdirSync(pluginsDir, { recursive: true });

  // 1. Register Venix external plugin repository in repos.json (and prune legacy pre-monorepo URL).
  const reposPath = join(home, "repos.json");
  const legacyVenixUrl = "https://github.com/socram03/venix/releases/latest/download/external.json";
  const repos = readJsonOr<string[]>(reposPath, []).filter((url) => url !== legacyVenixUrl);
  for (const url of profile.repos) {
    if (!repos.includes(url)) repos.push(url);
  }
  writeJson(reposPath, repos);

  // 2. Map every Venix plugin to socram03/venix in plugin-sources.json.
  const sourcesPath = join(home, "plugin-sources.json");
  const sources = readJsonOr<Record<string, string>>(sourcesPath, {});
  for (const name of profile.venixPlugins) {
    sources[name] = profile.venixRepo;
  }
  writeJson(sourcesPath, sources);

  // 3. Install/update Venix JS bundles (from local dist/ if built, else GitHub Release),
  // and remove any superseded `.wasm` copy of the same plugin name.
  const distDir = join(root, "dist");
  for (const name of profile.venixPlugins) {
    const localBundle = join(distDir, `${name}.js`);
    const dest = join(pluginsDir, `${name}.js`);
    if (existsSync(localBundle)) {
      copyFileSync(localBundle, dest);
    } else {
      const url = profile.venixRepo.replace(/external\.json$/, `${name}.js`);
      const bytes = await fetchBytes(url);
      writeFileSync(dest, bytes);
    }
    const supersededWasm = join(pluginsDir, `${name}.wasm`);
    if (existsSync(supersededWasm) && !profile.officialWasmPlugins.includes(name)) {
      unlinkSync(supersededWasm);
    }
  }

  // 4. Ensure official Sunbird WASM plugins are present.
  const registry = await fetchRegistryMap();
  let downloadedWasm = 0;
  for (const name of profile.officialWasmPlugins) {
    const dest = join(pluginsDir, `${name}.wasm`);
    const reg = registry.get(name);
    if (existsSync(dest)) {
      if (!reg?.sha256) continue;
      const existingHash = sha256Hex(readFileSync(dest));
      if (existingHash === reg.sha256.toLowerCase()) continue;
    }
    const url = reg?.url ?? `${UPSTREAM_ASSETS}/plugins/${name}.wasm`;
    const bytes = await fetchBytes(url);
    if (reg?.sha256 && sha256Hex(bytes) !== reg.sha256.toLowerCase()) {
      throw new Error(`SHA-256 mismatch for ${name}.wasm`);
    }
    writeFileSync(dest, bytes);
    downloadedWasm += 1;
  }

  // 5. Merge plugins.json settings without clobbering unrelated local state.
  const pluginsJsonPath = join(home, "plugins.json");
  const current = readJsonOr<{
    disabled?: string[];
    enabled?: string[];
    settings?: Record<string, Record<string, unknown>>;
    staff?: boolean;
    remote_shell?: boolean;
  }>(pluginsJsonPath, { disabled: [], enabled: [], settings: {} });
  const mergedSettings: Record<string, Record<string, unknown>> = {
    ...(current.settings ?? {}),
  };
  for (const [plugin, values] of Object.entries(profile.pluginsJson.settings ?? {})) {
    mergedSettings[plugin] = { ...(mergedSettings[plugin] ?? {}), ...values };
  }
  writeJson(pluginsJsonPath, {
    ...current,
    disabled: current.disabled ?? [],
    enabled: current.enabled ?? [],
    settings: mergedSettings,
    ...(profile.pluginsJson.staff !== undefined ? { staff: profile.pluginsJson.staff } : {}),
    ...(profile.pluginsJson.remote_shell !== undefined
      ? { remote_shell: profile.pluginsJson.remote_shell }
      : {}),
  });

  if (opts.autoUpdate !== undefined) {
    updateLauncherConf(join(home, "launcher.conf"), opts.autoUpdate);
  }

  console.log(
    `Synced ${profile.venixPlugins.length} Venix plugins, ${profile.officialWasmPlugins.length} official WASM plugins (${downloadedWasm} fetched), repos.json, plugin-sources.json, and plugins.json -> ${home}`,
  );
}

await main();
