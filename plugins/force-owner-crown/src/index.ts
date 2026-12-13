import { padSnowflake, parseCompositeKey, unpadSnowflake } from "../../../shared/cache";

const CROWN_COLOR = 0xFFFAA61A;
const CROWN_SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M5 18a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-1H5v1zm14.4-9.8-3.6 3.1-3.1-5.6a.8.8 0 0 0-1.4 0L8.2 11.3 4.6 8.2A.8.8 0 0 0 3.3 9l1.5 6.5h14.4L20.7 9a.8.8 0 0 0-1.3-.8z"/></svg>';

const settings = phoenix.settings.define({
  memberList: {
    type: "switch",
    title: "Show in member list",
    description: "Display the owner crown next to the guild owner in the member list",
    default: true,
    onChange() {
      refreshActiveOwner();
    },
  },
  messageHeaders: {
    type: "switch",
    title: "Show in message headers",
    description: "Display the owner crown next to the guild owner in message headers",
    default: false,
    onChange() {
      headerAccessory?.update?.();
    },
  },
});

const guildOwners = new Map<string, string>();
const channelGuilds = new Map<string, string | null>();
const pendingChannelLookups = new Set<string>();
let activeGuildId: string | null = null;
let loadedFromCache = false;

function crownRendered(): Phoenix.Rendered {
  return {
    text: "👑",
    color: CROWN_COLOR,
    icons: [{ svg: CROWN_SVG, color: CROWN_COLOR }],
  };
}

function getActiveOwner(): string | null {
  if (!activeGuildId) return null;
  return guildOwners.get(activeGuildId) ?? null;
}

function refreshActiveOwner(): void {
  const owner = getActiveOwner();
  if (owner) memberDecoration?.update?.(owner);
}

function setActiveGuild(guildId: string | null): void {
  if (guildId === activeGuildId) return;
  const previousOwner = getActiveOwner();
  activeGuildId = guildId;
  const nextOwner = getActiveOwner();
  if (previousOwner && previousOwner !== nextOwner) {
    memberDecoration?.update?.(previousOwner);
  }
  if (nextOwner) {
    memberDecoration?.update?.(nextOwner);
  }
}

function recordGuildOwner(guildId: string, ownerId: string): void {
  const prev = guildOwners.get(guildId);
  if (prev === ownerId) return;
  guildOwners.set(guildId, ownerId);
  if (guildId === activeGuildId) {
    if (prev) memberDecoration?.update?.(prev);
    memberDecoration?.update?.(ownerId);
  }
}

async function loadOwnersFromCache(): Promise<void> {
  if (loadedFromCache) return;
  try {
    const rows = await phoenix.stores.sql<{ k: string; owner_id: string | null }>(
      "SELECT k, json_extract(CAST(v AS TEXT), '$.properties.owner_id') AS owner_id FROM guilds",
    );
    loadedFromCache = true;
    for (const row of rows) {
      if (typeof row.k !== "string" || typeof row.owner_id !== "string") continue;
      recordGuildOwner(unpadSnowflake(row.k), row.owner_id);
    }
    if (settings.messageHeaders) {
      headerAccessory.update?.();
    }
  } catch (err) {
    phoenix.log.warn("force-owner-crown: failed to read guilds from cache:", err);
  }
}

async function resolveChannelGuild(channelId: string): Promise<string | null> {
  if (channelGuilds.has(channelId)) {
    return channelGuilds.get(channelId) ?? null;
  }
  if (pendingChannelLookups.has(channelId)) return null;
  pendingChannelLookups.add(channelId);
  try {
    const rows = await phoenix.stores.sql<{ k: string }>(
      "SELECT k FROM channels WHERE k LIKE ? LIMIT 1",
      `%:${padSnowflake(channelId)}`,
    );
    const first = rows[0];
    const parsed = first ? parseCompositeKey(first.k) : null;
    const guildId = parsed && parsed[0] !== "0" ? parsed[0] : null;
    channelGuilds.set(channelId, guildId);
    return guildId;
  } catch (err) {
    phoenix.log.warn("force-owner-crown: channel lookup failed:", err);
    return null;
  } finally {
    pendingChannelLookups.delete(channelId);
  }
}

function extractOwnerId(guild: unknown): { id: string; ownerId: string } | null {
  if (!guild || typeof guild !== "object") return null;
  const g = guild as {
    id?: unknown;
    owner_id?: unknown;
    properties?: { owner_id?: unknown };
  };
  const id = typeof g.id === "string" ? g.id : null;
  const ownerId =
    typeof g.owner_id === "string"
      ? g.owner_id
      : typeof g.properties?.owner_id === "string"
        ? g.properties.owner_id
        : null;
  return id && ownerId ? { id, ownerId } : null;
}

const memberDecoration = phoenix.ui.addMemberDecoration?.({
  priority: 10,
  render({ userId }) {
    if (!settings.memberList) return null;
    const owner = getActiveOwner();
    if (!owner || owner !== userId) return null;
    return crownRendered();
  },
});

const headerAccessory = phoenix.ui.addMessageAccessory({
  placement: "header",
  priority: 10,
  async render(ctx) {
    const rawGuildId = (ctx.message as Phoenix.GatewayMessage | undefined)?.guild_id;
    let guildId: string | null = typeof rawGuildId === "string" ? rawGuildId : null;
    if (!guildId && ctx.channelId) {
      guildId = await resolveChannelGuild(ctx.channelId);
    }
    setActiveGuild(guildId);

    if (!settings.messageHeaders || !guildId) return null;
    const owner = guildOwners.get(guildId);
    const authorId = ctx.message?.author?.id;
    if (!owner || !authorId || owner !== authorId) return null;
    return crownRendered();
  },
});

if (phoenix.gateway.ready) {
  phoenix.on(phoenix.gateway.ready, (ready) => {
    void loadOwnersFromCache();
    const guilds = (ready as { guilds?: unknown[] }).guilds;
    if (!Array.isArray(guilds)) return;
    for (const guild of guilds) {
      const info = extractOwnerId(guild);
      if (info) recordGuildOwner(info.id, info.ownerId);
    }
  });
}

if (phoenix.gateway.guildCreate) {
  phoenix.on(phoenix.gateway.guildCreate, (guild) => {
    const info = extractOwnerId(guild);
    if (info) recordGuildOwner(info.id, info.ownerId);
  });
}

const guildUpdate = phoenix.gateway.guildUpdate;
if (guildUpdate) {
  phoenix.on(guildUpdate, (guild) => {
    const info = extractOwnerId(guild);
    if (info) recordGuildOwner(info.id, info.ownerId);
  });
}

void loadOwnersFromCache();

phoenix.onAccountSwitch(() => {
  const previousOwner = getActiveOwner();
  guildOwners.clear();
  channelGuilds.clear();
  pendingChannelLookups.clear();
  activeGuildId = null;
  loadedFromCache = false;
  if (previousOwner) memberDecoration?.update?.(previousOwner);
  void loadOwnersFromCache();
});

phoenix.onUnload(() => {
  memberDecoration?.();
  headerAccessory();
  guildOwners.clear();
  channelGuilds.clear();
  pendingChannelLookups.clear();
  activeGuildId = null;
});
