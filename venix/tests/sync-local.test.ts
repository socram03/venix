import { afterEach, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import profile from "../profile.json";
import { resolveSunbirdHome, syncSettings } from "../scripts/sync-local";

function fixture(): string {
  const dir = mkdtempSync(join(tmpdir(), "venix-sync-"));
  afterEachCleanup.push(dir);
  return dir;
}

const afterEachCleanup: string[] = [];
afterEach(() => {
  for (const dir of afterEachCleanup.splice(0)) rmSync(dir, { recursive: true });
});

test("explicit home and Discord data overrides take precedence over Windows discovery", () => {
  const root = fixture();
  const env = { LIBDISCORD_DATA_DIR: join(root, "data") };
  expect(resolveSunbirdHome(root, "win32", env)).toBe(root);
  expect(resolveSunbirdHome(undefined, "win32", env)).toBe(join(root, "data", "sunbird"));
});

test("Windows selects only a unique existing home and follows channel data migration", () => {
  const local = fixture();
  const detect = () => resolveSunbirdHome(undefined, "win32", { LOCALAPPDATA: local });
  expect(detect).toThrow("--home");
  const channel = join(local, "Programs", "DiscordCanary");
  const original = join(channel, "phoenix", "sunbird");
  mkdirSync(original, { recursive: true });
  expect(detect()).toBe(original);
  const moved = join(channel + "-PhoenixData", "sunbird");
  mkdirSync(moved, { recursive: true });
  expect(detect()).toBe(moved);
  mkdirSync(join(local, "DiscordPhoenix", "sunbird"), { recursive: true });
  expect(detect).toThrow("--home");
});

test("sync applies plugin settings without opting into developer features or resetting choices", () => {
  const home = fixture();
  const file = join(home, "plugins.json");
  const read = () => JSON.parse(readFileSync(file, "utf8"));
  syncSettings(home, profile.pluginsJson.settings);
  expect(read()).toEqual({ disabled: [], enabled: [], settings: profile.pluginsJson.settings });

  const choices = {
    staff: false,
    remote_shell: true,
    disabled: ["quick-reply"],
    enabled: [],
    settings: { "shiki-codeblocks": { custom: true } },
  };
  writeFileSync(file, JSON.stringify(choices));
  syncSettings(home, profile.pluginsJson.settings);
  expect(read()).toEqual({
    ...choices,
    settings: { "shiki-codeblocks": { custom: true, theme: "tokyo-night" } },
  });
});
