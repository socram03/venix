import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

interface ExternalEntry {
  name: string;
  description: string;
  version: string;
  platform?: Phoenix.Manifest["platform"];
  warning?: string;
  url: string;
  sha256: string;
}

const VALID_PERMISSIONS = new Set<string>([
  "gateway",
  "rewrite",
  "gateway-send",
  "discord",
  "discord-read",
  "discord-write",
  "http",
  "messages",
  "hooks",
  "native",
]);

function formatBanner(manifest: Phoenix.Manifest): string {
  const lines: string[] = [
    `// @description ${manifest.description}`,
    `// @version ${manifest.version}`,
    `// @author ${manifest.author}`,
  ];
  if (manifest.platform !== undefined) {
    const platforms = Array.isArray(manifest.platform)
      ? manifest.platform
      : [manifest.platform];
    if (platforms.length > 0) {
      lines.push(`// @platform ${platforms.join(",")}`);
    }
  }
  if (manifest.permissions && manifest.permissions.length > 0) {
    lines.push(`// @permissions ${manifest.permissions.join(" ")}`);
  }
  if (manifest.enabled === false) {
    lines.push("// @enabled false");
  }
  if (manifest.minSunbird) {
    lines.push(`// @min-sunbird ${manifest.minSunbird}`);
  }
  if (manifest.restart) {
    lines.push("// @restart");
  }
  return `${lines.join("\n")}\n`;
}

function validateManifest(name: string, manifest: Phoenix.Manifest): void {
  if (!manifest.description?.trim()) {
    throw new Error(`${name}: manifest.description is required`);
  }
  if (!/^\d+\.\d+\.\d+(?:-[\w.-]+)?$/.test(manifest.version ?? "")) {
    throw new Error(`${name}: manifest.version must be semver (got ${String(manifest.version)})`);
  }
  if (!manifest.author?.trim()) {
    throw new Error(`${name}: manifest.author is required`);
  }
  for (const perm of manifest.permissions ?? []) {
    if (!VALID_PERMISSIONS.has(perm)) {
      throw new Error(`${name}: unknown permission "${perm}"`);
    }
  }
}

async function buildPlugin(
  root: string,
  outDir: string,
  name: string,
): Promise<ExternalEntry> {
  const pluginDir = join(root, "plugins", name);
  const manifestPath = join(pluginDir, "manifest.ts");
  const entryPath = join(pluginDir, "src", "index.ts");

  if (!existsSync(manifestPath)) {
    throw new Error(`${name}: missing manifest.ts`);
  }
  if (!existsSync(entryPath)) {
    throw new Error(`${name}: missing src/index.ts`);
  }

  const mod = (await import(pathToFileURL(manifestPath).href)) as {
    default: Phoenix.Manifest;
  };
  const manifest = mod.default;
  validateManifest(name, manifest);

  const result = await Bun.build({
    entrypoints: [entryPath],
    target: "browser",
    format: "iife",
    minify: false,
    sourcemap: "none",
  });

  if (!result.success) {
    const details = result.logs.map((l) => l.message).join("\n");
    throw new Error(`${name}: bundle failed\n${details}`);
  }

  const artifact = result.outputs[0];
  if (!artifact) {
    throw new Error(`${name}: bundle produced no output`);
  }

  const code = (await artifact.text()).replace(/^\s+/, "");
  const output = `${formatBanner(manifest)}${code}`;
  const outFile = join(outDir, `${name}.js`);
  writeFileSync(outFile, output, "utf8");

  const sha256 = createHash("sha256").update(output, "utf8").digest("hex");
  return {
    name,
    description: manifest.description,
    version: manifest.version,
    ...(manifest.platform !== undefined ? { platform: manifest.platform } : {}),
    ...(manifest.warning ? { warning: manifest.warning } : {}),
    url: `${name}.js`,
    sha256,
  };
}

async function main(): Promise<void> {
  const root = resolve(import.meta.dir, "..");
  const pluginsDir = join(root, "plugins");
  const outDir = join(root, "dist");
  const filter = process.argv.slice(2);

  mkdirSync(outDir, { recursive: true });

  const discovered = readdirSync(pluginsDir, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .filter((name) => existsSync(join(pluginsDir, name, "src", "index.ts")))
    .sort();

  const targets =
    filter.length > 0
      ? discovered.filter((name) => filter.includes(name))
      : discovered;

  if (filter.length > 0) {
    const missing = filter.filter((name) => !discovered.includes(name));
    if (missing.length > 0) {
      throw new Error(`Unknown plugin(s): ${missing.join(", ")}`);
    }
  }

  const entries: ExternalEntry[] = [];
  for (const name of targets) {
    const entry = await buildPlugin(root, outDir, name);
    entries.push(entry);
  }

  if (filter.length === 0) {
    const indexPath = join(outDir, "external.json");
    writeFileSync(indexPath, `${JSON.stringify(entries, null, 2)}\n`, "utf8");
  }

  console.log(
    `Built ${entries.length} plugin(s): ${entries.map((e) => e.name).join(", ")}`,
  );
}

await main();
