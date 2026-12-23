import { Database } from "bun:sqlite";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";

export interface ParsedBanner {
  description?: string;
  version?: string;
  author?: string;
  platform?: string[];
  permissions: Set<string>;
}

export function parseSunbirdBanner(source: string): ParsedBanner {
  const result: ParsedBanner = { permissions: new Set() };
  for (const rawLine of source.split("\n")) {
    const line = rawLine.trim();
    if (!line) continue;
    if (!line.startsWith("//")) break;
    const comment = line.slice(2).trim();
    if (!comment.startsWith("@")) continue;
    const tag = comment.slice(1);
    const spaceIdx = tag.indexOf(" ");
    const key = spaceIdx === -1 ? tag : tag.slice(0, spaceIdx);
    const value = spaceIdx === -1 ? "" : tag.slice(spaceIdx + 1).trim();

    switch (key) {
      case "description":
        result.description = value;
        break;
      case "version":
        result.version = value;
        break;
      case "author":
        result.author = value;
        break;
      case "platform":
        result.platform = value.split(",").map((s) => s.trim()).filter(Boolean);
        break;
      case "permissions":
        for (const p of value.split(/\s+/).filter(Boolean)) {
          result.permissions.add(p);
        }
        break;
    }
  }
  return result;
}

export interface MockApiResponse {
  status: number;
  body: unknown;
}

export interface LoadedPluginHarness {
  banner: ParsedBanner;
  db: Database;
  settingsValues: Record<string, unknown>;
  setSetting(key: string, value: unknown): void;
  pressSettingButton(key: string): void;
  storageData: Map<string, unknown>;
  enqueuedEvents: { event: string; payload: unknown }[];
  sheets: Parameters<Phoenix.Ui["showSheet"]>[0][];
  nextSheetPick: number;
  copied: string[];
  toasts: string[];
  openedUrls: string[];
  composerInserts: string[];
  composerInsertResult: boolean;
  activeChannel: string | null;
  composerText: string | null;
  triggeredActions: { messageId: string; action: "reply" | "edit" }[];
  triggerActionResult: boolean;
  favoriteEmojiSets: string[][];
  losslessMediaModes: string[];
  mentionBadgeOnly: boolean;
  betterUploadEnabled: boolean;
  doubleClickVoiceEnabled: boolean;
  alwaysTrustConfigs: { domain: boolean; protocol: boolean }[];
  codeHighlightConfigs: unknown[];
  shortcuts: { key: string; ctrl?: boolean; shift?: boolean; alt?: boolean; run(): void }[];
  localMessages: {
    id: string;
    channelId: string;
    content: string;
    author?: string;
    authorId?: string;
    username?: string;
    avatar?: string | null;
    bot?: boolean;
  }[];
  updatedLocalMessages: Record<string, unknown>[];
  deletedLocalMessages: { channelId: string; id: string }[];
  apiCalls: { method: string; path: string; body?: unknown }[];
  menuActions: Parameters<NonNullable<Phoenix.Ui["addMenuAction"]>>[0][];
  messageActions: Parameters<Phoenix.Ui["addMessageAction"]>[0][];
  messageAccessories: {
    options: Parameters<Phoenix.Ui["addMessageAccessory"]>[0];
    updates: (string | undefined)[];
  }[];
  memberDecorations: {
    options: Parameters<NonNullable<Phoenix.Ui["addMemberDecoration"]>>[0];
    updates: (string | undefined)[];
  }[];
  messageHeaderDecorations: {
    options: Parameters<NonNullable<Phoenix.Ui["addMessageHeaderDecoration"]>>[0];
    updates: (string | undefined)[];
  }[];
  profileSections: Parameters<Phoenix.Ui["addProfileSection"]>[0][];
  profileTabs: Parameters<Phoenix.Ui["addProfileTab"]>[0][];
  composerButtons: {
    options: Parameters<Phoenix.Ui["addComposerButton"]>[0];
    patches: Phoenix.ButtonPatch[];
  }[];
  serverListButtons: {
    options: Parameters<NonNullable<Phoenix.Ui["addServerListButton"]>>[0];
    patches: Phoenix.ButtonPatch[];
  }[];
  uiEvents: { event: string; handler: (ev: Phoenix.ViewEvent) => boolean | void }[];
  commands: Parameters<Phoenix.Commands["register"]>[0][];
  sendInterceptors: Parameters<Phoenix.Messages["onSend"]>[0][];
  requestHooks: {
    filter: Phoenix.RequestFilter;
    handler: (req: Phoenix.InterceptedRequest) => Phoenix.RequestHookResult | Promise<Phoenix.RequestHookResult>;
  }[];
  responseHooks: {
    filter: Phoenix.RequestFilter;
    handler: (res: Phoenix.InterceptedResponse) => Phoenix.ResponseHookResult | Promise<Phoenix.ResponseHookResult>;
  }[];
  emitGateway(event: string, payload: unknown): void;
  runGatewayBeforeHooks<T>(event: string, payload: T): T | false;
  emitAccountSwitch(userId: string): void;
  unload(): void;
  setApiRoute(path: string, response: MockApiResponse): void;
  triggerRequestHooks(
    method: string,
    path: string,
    body?: unknown,
  ): Promise<Phoenix.RequestHookResult>;
  triggerResponseHooks(
    method: string,
    path: string,
    status: number,
    body: unknown,
  ): Promise<{ status: number; body: unknown }>;
}

const ROOT = resolve(import.meta.dir, "..");
const DIST_DIR = join(ROOT, "dist");

function createPhoenixCacheDb(): Database {
  const db = new Database(":memory:");
  db.run("CREATE TABLE guilds (k TEXT PRIMARY KEY, v BLOB NOT NULL)");
  db.run("CREATE TABLE channels (k TEXT PRIMARY KEY, v BLOB NOT NULL)");
  db.run("CREATE TABLE messages (k TEXT PRIMARY KEY, v BLOB NOT NULL)");
  db.run("CREATE TABLE users (k TEXT PRIMARY KEY, v BLOB NOT NULL)");
  db.run("CREATE TABLE members (k TEXT PRIMARY KEY, v BLOB NOT NULL)");
  db.run("CREATE TABLE meta (k TEXT PRIMARY KEY, v BLOB NOT NULL)");
  db.run("CREATE TABLE read_states (k TEXT PRIMARY KEY, v BLOB NOT NULL)");
  db.run("CREATE TABLE user_guild_settings (k TEXT PRIMARY KEY, v BLOB NOT NULL)");
  db.run("CREATE TABLE channel_access (k TEXT PRIMARY KEY, v BLOB NOT NULL)");
  return db;
}

function matchesFilter(
  filter: Phoenix.RequestFilter,
  method: string,
  path: string,
): boolean {
  const pathNoQuery = path.split("?")[0] ?? path;
  if (filter.method && filter.method.toLowerCase() !== method.toLowerCase()) {
    return false;
  }
  if (filter.pathPrefix && !pathNoQuery.startsWith(filter.pathPrefix)) {
    return false;
  }
  if (filter.pathSuffix && !pathNoQuery.endsWith(filter.pathSuffix)) {
    return false;
  }
  if (filter.pathIncludes && !path.includes(filter.pathIncludes)) {
    return false;
  }
  return true;
}

export function loadBuiltPlugin(name: string, sleep = (ms: number) => Bun.sleep(ms)): LoadedPluginHarness {
  const filePath = join(DIST_DIR, `${name}.js`);
  const source = readFileSync(filePath, "utf8");
  const banner = parseSunbirdBanner(source);
  const perms = banner.permissions;

  const hasGateway = perms.has("gateway") || perms.has("hooks");
  const hasDiscord = perms.has("discord") || perms.has("discord-read") || perms.has("hooks");
  const hasMessages = perms.has("messages") || perms.has("hooks");
  const hasHttp = perms.has("http") || perms.has("hooks");

  const db = createPhoenixCacheDb();
  const settingsValues: Record<string, unknown> = {};
  const settingOnChange = new Map<string, (v: unknown) => void>();
  const settingButtons = new Map<string, () => void>();
  const storageData = new Map<string, unknown>();
  const enqueuedEvents: { event: string; payload: unknown }[] = [];
  const sheets: Parameters<Phoenix.Ui["showSheet"]>[0][] = [];
  const copied: string[] = [];
  const toasts: string[] = [];
  const openedUrls: string[] = [];
  const composerInserts: string[] = [];
  const triggeredActions: { messageId: string; action: "reply" | "edit" }[] = [];
  const favoriteEmojiSets: string[][] = [];
  const losslessMediaModes: string[] = [];
  const alwaysTrustConfigs: { domain: boolean; protocol: boolean }[] = [];
  const codeHighlightConfigs: unknown[] = [];
  const shortcuts: LoadedPluginHarness["shortcuts"] = [];
  const gatewayHooks = new Map<string, Phoenix.Hooks<unknown>[]>();
  const localMessages: LoadedPluginHarness["localMessages"] = [];
  const updatedLocalMessages: Record<string, unknown>[] = [];
  const deletedLocalMessages: { channelId: string; id: string }[] = [];
  const apiCalls: { method: string; path: string; body?: unknown }[] = [];
  const apiRoutes = new Map<string, MockApiResponse>();
  const menuActions: LoadedPluginHarness["menuActions"] = [];
  const messageActions: LoadedPluginHarness["messageActions"] = [];
  const messageAccessories: LoadedPluginHarness["messageAccessories"] = [];
  const memberDecorations: LoadedPluginHarness["memberDecorations"] = [];
  const messageHeaderDecorations: LoadedPluginHarness["messageHeaderDecorations"] = [];
  const profileSections: LoadedPluginHarness["profileSections"] = [];
  const profileTabs: LoadedPluginHarness["profileTabs"] = [];
  const composerButtons: LoadedPluginHarness["composerButtons"] = [];
  const serverListButtons: LoadedPluginHarness["serverListButtons"] = [];
  const uiEvents: LoadedPluginHarness["uiEvents"] = [];
  const commands: LoadedPluginHarness["commands"] = [];
  const sendInterceptors: LoadedPluginHarness["sendInterceptors"] = [];
  const requestHooks: LoadedPluginHarness["requestHooks"] = [];
  const responseHooks: LoadedPluginHarness["responseHooks"] = [];
  const gatewayListeners = new Map<string, ((payload: unknown) => void)[]>();
  const accountSwitchHandlers: ((userId: string) => void)[] = [];
  const unloadHandlers: (() => void)[] = [];
  let localSeq = 1;

  const gatewaySignals: Record<string, { __event: string }> = {
    ready: { __event: "ready" },
    readySupplemental: { __event: "readySupplemental" },
    messageCreate: { __event: "messageCreate" },
    messageUpdate: { __event: "messageUpdate" },
    messageDelete: { __event: "messageDelete" },
    messageDeleteBulk: { __event: "messageDeleteBulk" },
    guildCreate: { __event: "guildCreate" },
    guildUpdate: { __event: "guildUpdate" },
    guildDelete: { __event: "guildDelete" },
    initialGuild: { __event: "initialGuild" },
    passiveUpdateV2: { __event: "passiveUpdateV2" },
    voiceStateUpdate: { __event: "voiceStateUpdate" },
    voiceStateUpdateBatch: { __event: "voiceStateUpdateBatch" },
    callCreate: { __event: "callCreate" },
    callDelete: { __event: "callDelete" },
  };

  const mockPhoenix = {
    platform: "macos",
    log: {
      debug() {},
      info() {},
      warn() {},
      error() {},
    },
    sleep,
    storage: {
      get(key: string) {
        return storageData.get(key);
      },
      set(key: string, value: unknown) {
        storageData.set(key, value);
      },
      delete(key: string) {
        storageData.delete(key);
      },
      keys() {
        return [...storageData.keys()];
      },
    },
    settings: {
      define(
        schema: Record<
          string,
          { default?: unknown; onChange?: (v: unknown) => void; onPress?: () => void }
        >,
      ) {
        const proxy: Record<string, unknown> = {};
        for (const [key, spec] of Object.entries(schema)) {
          settingsValues[key] = spec.default;
          if (spec.onChange) settingOnChange.set(key, spec.onChange);
          if (spec.onPress) settingButtons.set(key, spec.onPress);
          Object.defineProperty(proxy, key, {
            enumerable: true,
            get: () => settingsValues[key],
            set: (val: unknown) => {
              settingsValues[key] = val;
            },
          });
        }
        return proxy;
      },
      requestRestart() {},
      cancelRestart() {},
    },
    gateway: hasGateway ? gatewaySignals : {},
    on(sig: { __event: string }, listener: (payload: unknown) => void) {
      if (!hasGateway) throw new Error("Missing gateway permission");
      const list = gatewayListeners.get(sig.__event) ?? [];
      list.push(listener);
      gatewayListeners.set(sig.__event, list);
    },
    hook(sig: { __event: string }, hooks: Phoenix.Hooks<unknown>) {
      if (!hasGateway) throw new Error("Missing gateway permission");
      const list = gatewayHooks.get(sig.__event) ?? [];
      list.push(hooks);
      gatewayHooks.set(sig.__event, list);
    },
    enqueue(sig: { __event: string }, payload: unknown) {
      if (!hasGateway) throw new Error("Missing gateway permission");
      enqueuedEvents.push({ event: sig.__event, payload });
    },
    stores: hasGateway
      ? {
          async sql(query: string, ...args: unknown[]) {
            const stmt = db.query(query);
            const textArgs = args.map((a) =>
              typeof a === "string" ? a : JSON.stringify(a),
            );
            return stmt.all(...textArgs);
          },
        }
      : undefined,
    discord: hasDiscord
      ? {
          async me() {
            return {
              id: "999999999999999999",
              username: "socram",
              discriminator: "0",
              avatar: null,
            };
          },
          async get(path: string) {
            apiCalls.push({ method: "GET", path });
            const hit = apiRoutes.get(path);
            if (!hit) {
              return {
                status: 404,
                ok: false,
                text: () => "",
                json: () => null,
              };
            }
            const serialized =
              typeof hit.body === "string" ? hit.body : JSON.stringify(hit.body);
            return {
              status: hit.status,
              ok: hit.status >= 200 && hit.status < 300,
              text: () => serialized,
              json: () => JSON.parse(serialized),
            };
          },
          async post(path: string, body?: unknown) {
            apiCalls.push({ method: "POST", path, body });
            const hit = apiRoutes.get(`POST ${path}`) ?? apiRoutes.get(path);
            if (!hit) {
              return {
                status: 204,
                ok: true,
                text: () => "",
                json: () => null,
              };
            }
            const serialized =
              typeof hit.body === "string" ? hit.body : JSON.stringify(hit.body);
            return {
              status: hit.status,
              ok: hit.status >= 200 && hit.status < 300,
              text: () => serialized,
              json: () => (serialized ? JSON.parse(serialized) : null),
            };
          },
          onRequest(
            filter: Phoenix.RequestFilter,
            handler: LoadedPluginHarness["requestHooks"][number]["handler"],
          ) {
            const entry = { filter, handler };
            requestHooks.push(entry);
            return () => {
              const idx = requestHooks.indexOf(entry);
              if (idx >= 0) requestHooks.splice(idx, 1);
            };
          },
          onResponse(
            filter: Phoenix.RequestFilter,
            handler: LoadedPluginHarness["responseHooks"][number]["handler"],
          ) {
            const entry = { filter, handler };
            responseHooks.push(entry);
            return () => {
              const idx = responseHooks.indexOf(entry);
              if (idx >= 0) responseHooks.splice(idx, 1);
            };
          },
        }
      : undefined,
    messages: hasMessages
      ? {
          addLocal(
            channelId: string,
            content: string,
            options?: Phoenix.LocalOptions,
          ) {
            const id = `99900000000000000${localSeq++}`;
            localMessages.push({
              id,
              channelId,
              content,
              author: options?.author,
              authorId: options?.authorId,
              username: options?.username,
              avatar: options?.avatar,
              bot: options?.bot,
            });
            return id;
          },
          updateLocal(message: Record<string, unknown>) {
            updatedLocalMessages.push(message);
            return true;
          },
          deleteLocal(channelId: string, id: string) {
            deletedLocalMessages.push({ channelId, id });
            return true;
          },
          onSend(interceptor: Parameters<Phoenix.Messages["onSend"]>[0]) {
            sendInterceptors.push(interceptor);
            return () => {
              const idx = sendInterceptors.indexOf(interceptor);
              if (idx >= 0) sendInterceptors.splice(idx, 1);
            };
          },
        }
      : undefined,
    commands: {
      register(options: Parameters<Phoenix.Commands["register"]>[0]) {
        commands.push(options);
        return () => {
          const idx = commands.indexOf(options);
          if (idx >= 0) commands.splice(idx, 1);
        };
      },
      list() {
        return [];
      },
    },
    ui: {
      addMenuAction(options: Parameters<NonNullable<Phoenix.Ui["addMenuAction"]>>[0]) {
        menuActions.push(options);
        return () => {
          const idx = menuActions.indexOf(options);
          if (idx >= 0) menuActions.splice(idx, 1);
        };
      },
      addMessageAction(options: Parameters<Phoenix.Ui["addMessageAction"]>[0]) {
        messageActions.push(options);
        return () => {
          const idx = messageActions.indexOf(options);
          if (idx >= 0) messageActions.splice(idx, 1);
        };
      },
      addMessageAccessory(options: Parameters<Phoenix.Ui["addMessageAccessory"]>[0]) {
        const entry = { options, updates: [] as (string | undefined)[] };
        messageAccessories.push(entry);
        const remover = Object.assign(
          () => {
            const idx = messageAccessories.indexOf(entry);
            if (idx >= 0) messageAccessories.splice(idx, 1);
          },
          {
            update(id?: string) {
              entry.updates.push(id);
            },
          },
        );
        return remover;
      },
      addMemberDecoration(
        options: Parameters<NonNullable<Phoenix.Ui["addMemberDecoration"]>>[0],
      ) {
        const entry = { options, updates: [] as (string | undefined)[] };
        memberDecorations.push(entry);
        return Object.assign(
          () => {
            const idx = memberDecorations.indexOf(entry);
            if (idx >= 0) memberDecorations.splice(idx, 1);
          },
          {
            update(id?: string) {
              entry.updates.push(id);
            },
          },
        );
      },
      addMessageHeaderDecoration(
        options: Parameters<NonNullable<Phoenix.Ui["addMessageHeaderDecoration"]>>[0],
      ) {
        const entry = { options, updates: [] as (string | undefined)[] };
        messageHeaderDecorations.push(entry);
        return Object.assign(
          () => {
            const idx = messageHeaderDecorations.indexOf(entry);
            if (idx >= 0) messageHeaderDecorations.splice(idx, 1);
          },
          {
            update(id?: string) {
              entry.updates.push(id);
            },
          },
        );
      },
      addProfileSection(options: Parameters<Phoenix.Ui["addProfileSection"]>[0]) {
        profileSections.push(options);
        return () => {
          const idx = profileSections.indexOf(options);
          if (idx >= 0) profileSections.splice(idx, 1);
        };
      },
      addProfileTab(options: Parameters<Phoenix.Ui["addProfileTab"]>[0]) {
        profileTabs.push(options);
        return () => {
          const idx = profileTabs.indexOf(options);
          if (idx >= 0) profileTabs.splice(idx, 1);
        };
      },
      addComposerButton(options: Parameters<Phoenix.Ui["addComposerButton"]>[0]) {
        const entry = { options, patches: [] as Phoenix.ButtonPatch[] };
        composerButtons.push(entry);
        return Object.assign(
          () => {
            const idx = composerButtons.indexOf(entry);
            if (idx >= 0) composerButtons.splice(idx, 1);
          },
          {
            update(patch: Phoenix.ButtonPatch) {
              entry.patches.push(patch);
            },
          },
        );
      },
      addServerListButton(
        options: Parameters<NonNullable<Phoenix.Ui["addServerListButton"]>>[0],
      ) {
        const entry = { options, patches: [] as Phoenix.ButtonPatch[] };
        serverListButtons.push(entry);
        return Object.assign(
          () => {
            const idx = serverListButtons.indexOf(entry);
            if (idx >= 0) serverListButtons.splice(idx, 1);
          },
          {
            update(patch: Phoenix.ButtonPatch) {
              entry.patches.push(patch);
            },
          },
        );
      },
      onEvent(
        event: string,
        handler: (ev: Phoenix.ViewEvent) => boolean | void,
      ) {
        const entry = { event, handler };
        uiEvents.push(entry);
        return () => {
          const idx = uiEvents.indexOf(entry);
          if (idx >= 0) uiEvents.splice(idx, 1);
        };
      },
      copy(text: string) {
        copied.push(text);
      },
      insertComposer(text: string) {
        composerInserts.push(text);
        return harness.composerInsertResult;
      },
      getActiveChannel() {
        return harness.activeChannel;
      },
      getComposerText() {
        return harness.composerText;
      },
      triggerMessageAction(messageId: string, action: "reply" | "edit") {
        triggeredActions.push({ messageId, action });
        return harness.triggerActionResult;
      },
      setFavoriteEmojis(names: string[]) {
        const copy = [...names];
        favoriteEmojiSets.push(copy);
        return () => {
          const idx = favoriteEmojiSets.indexOf(copy);
          if (idx >= 0) favoriteEmojiSets.splice(idx, 1);
        };
      },
      setLosslessMedia(mode: string) {
        losslessMediaModes.push(mode);
        return () => {
          const idx = losslessMediaModes.indexOf(mode);
          if (idx >= 0) losslessMediaModes.splice(idx, 1);
        };
      },
      mentionBadgeOnly() {
        harness.mentionBadgeOnly = true;
        return () => {
          harness.mentionBadgeOnly = false;
        };
      },
      enableBetterUploadButton() {
        harness.betterUploadEnabled = true;
        return () => {
          harness.betterUploadEnabled = false;
        };
      },
      isDoubleClickVoiceEnabled() {
        return harness.doubleClickVoiceEnabled;
      },
      setAlwaysTrust(options?: { domain?: boolean; protocol?: boolean }) {
        const entry = {
          domain: options?.domain ?? true,
          protocol: options?.protocol ?? true,
        };
        alwaysTrustConfigs.push(entry);
        return () => {
          const idx = alwaysTrustConfigs.indexOf(entry);
          if (idx >= 0) alwaysTrustConfigs.splice(idx, 1);
        };
      },
      setCodeHighlightTheme(config: unknown) {
        codeHighlightConfigs.push(config);
        return () => {
          const idx = codeHighlightConfigs.indexOf(config);
          if (idx >= 0) codeHighlightConfigs.splice(idx, 1);
        };
      },
      addShortcut(options: LoadedPluginHarness["shortcuts"][number]) {
        shortcuts.push(options);
        return () => {
          const idx = shortcuts.indexOf(options);
          if (idx >= 0) shortcuts.splice(idx, 1);
        };
      },
      toast(text: string) {
        toasts.push(text);
      },
      async showSheet(options: Parameters<Phoenix.Ui["showSheet"]>[0]) {
        sheets.push(options);
        return harness.nextSheetPick;
      },
      openUrl(url: string) {
        const isDiscordUrl =
          url.startsWith("discord://") ||
          url.startsWith("https://discord.com/") ||
          url.startsWith("https://discordapp.com/");
        if (!isDiscordUrl && !hasHttp) {
          throw new Error(`openUrl off Discord requires http permission: ${url}`);
        }
        if (
          !url.startsWith("https://") &&
          !url.startsWith("http://") &&
          !url.startsWith("discord://")
        ) {
          throw new Error(`Unsupported scheme: ${url}`);
        }
        openedUrls.push(url);
      },
    },
    onAccountSwitch(handler: (userId: string) => void) {
      accountSwitchHandlers.push(handler);
    },
    onUnload(handler: () => void) {
      unloadHandlers.push(handler);
    },
  };

  const harness: LoadedPluginHarness = {
    banner,
    db,
    settingsValues,
    setSetting(key, value) {
      settingsValues[key] = value;
      settingOnChange.get(key)?.(value);
    },
    pressSettingButton(key) {
      settingButtons.get(key)?.();
    },
    storageData,
    enqueuedEvents,
    sheets,
    nextSheetPick: -1,
    copied,
    toasts,
    openedUrls,
    composerInserts,
    composerInsertResult: true,
    activeChannel: null,
    composerText: null,
    triggeredActions,
    triggerActionResult: true,
    favoriteEmojiSets,
    losslessMediaModes,
    mentionBadgeOnly: false,
    betterUploadEnabled: false,
    doubleClickVoiceEnabled: false,
    alwaysTrustConfigs,
    codeHighlightConfigs,
    shortcuts,
    localMessages,
    updatedLocalMessages,
    deletedLocalMessages,
    apiCalls,
    menuActions,
    messageActions,
    messageAccessories,
    memberDecorations,
    messageHeaderDecorations,
    profileSections,
    profileTabs,
    composerButtons,
    serverListButtons,
    uiEvents,
    commands,
    sendInterceptors,
    requestHooks,
    responseHooks,
    emitGateway(event, payload) {
      for (const listener of gatewayListeners.get(event) ?? []) {
        listener(payload);
      }
    },
    runGatewayBeforeHooks<T>(event: string, payload: T): T | false {
      let current: unknown = payload;
      for (const hook of gatewayHooks.get(event) ?? []) {
        const res = hook.before?.(current);
        if (res === false) return false;
        if (res !== undefined) current = res;
      }
      return current as T;
    },
    emitAccountSwitch(userId) {
      for (const handler of accountSwitchHandlers) {
        handler(userId);
      }
    },
    unload() {
      for (const handler of unloadHandlers) {
        handler();
      }
      db.close();
    },
    setApiRoute(path, response) {
      apiRoutes.set(path, response);
    },
    async triggerRequestHooks(method, path, body) {
      const serialized =
        body === undefined
          ? ""
          : typeof body === "string"
            ? body
            : JSON.stringify(body);
      for (const { filter, handler } of requestHooks) {
        if (!matchesFilter(filter, method, path)) continue;
        const result = await handler({
          method,
          path,
          body: serialized,
          json<T>() {
            try {
              return JSON.parse(serialized) as T;
            } catch {
              return null;
            }
          },
        });
        if (result !== undefined) return result;
      }
      return undefined;
    },
    async triggerResponseHooks(method, path, status, body) {
      let currentStatus = status;
      let currentBody =
        typeof body === "string" ? body : JSON.stringify(body);
      for (const { filter, handler } of responseHooks) {
        if (!matchesFilter(filter, method, path)) continue;
        const result = await handler({
          method,
          path,
          status: currentStatus,
          body: currentBody,
          json<T>() {
            try {
              return JSON.parse(currentBody) as T;
            } catch {
              return null;
            }
          },
        });
        if (result) {
          if (result.status !== undefined) currentStatus = result.status;
          if (result.body !== undefined) {
            currentBody =
              typeof result.body === "string"
                ? result.body
                : JSON.stringify(result.body);
          }
        }
      }
      return {
        status: currentStatus,
        body: currentBody ? JSON.parse(currentBody) : null,
      };
    },
  };

  const runner = new Function("phoenix", source);
  runner(mockPhoenix);

  return harness;
}

export function sha256File(name: string): string {
  const content = readFileSync(join(DIST_DIR, `${name}.js`), "utf8");
  return createHash("sha256").update(content, "utf8").digest("hex");
}

export function readExternalIndex(): {
  name: string;
  description: string;
  version: string;
  url: string;
  sha256: string;
  platform?: string | string[];
}[] {
  return JSON.parse(readFileSync(join(DIST_DIR, "external.json"), "utf8"));
}
