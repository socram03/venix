import { LruCache, padSnowflake, parseJson } from "../../../shared/cache";
import {
  extractMessageLinks,
  formatDisplayName,
  parseCsvIds,
  snowflakeToUnixSeconds,
  truncateText,
  type ParsedMessageLink,
} from "../../../shared/discord";

const MAX_CACHE_ENTRIES = 500;
const MISS_TTL_MS = 60_000;
const DEFAULT_MAX_LINKS = 3;
const DEFAULT_MAX_CHARS = 2000;
const IMAGE_EXT_RE = /\.(?:png|jpe?g|webp|gif|avif)(?:\?|$)/i;

interface CachedEntry {
  message: Phoenix.Message | null;
  expiresAt: number;
}

interface ChannelMeta {
  name: string | null;
  guildId: string | null;
}

interface RoleMeta {
  id: string;
  position: number;
  color: number;
  icon: string | null;
}

interface GuildMeta {
  name: string | null;
  icon: string | null;
  roles: Map<string, RoleMeta>;
}

interface MemberMeta {
  nick: string | null;
  avatar: string | null;
  roles: string[];
}

interface ExtendedUser extends Phoenix.User {
  bot?: boolean;
  system?: boolean;
}

const settings = phoenix.settings.define({
  listMode: {
    type: "select",
    title: "Filter mode",
    description: "Whether the ID list below acts as a blacklist or whitelist",
    options: [
      { value: "blacklist", label: "Blacklist" },
      { value: "whitelist", label: "Whitelist" },
    ],
    default: "blacklist",
  },
  idList: {
    type: "text",
    title: "Channel / Server / User IDs",
    description: "Comma or space separated IDs for the filter list",
    default: "",
  },
  fetchUncached: {
    type: "switch",
    title: "Fetch uncached messages",
    description: "Query Discord's API when a linked message is not in Phoenix's local cache",
    default: true,
  },
  maxLinks: {
    type: "number",
    title: "Max links per message",
    description: "Maximum number of message links to embed on a single message",
    default: DEFAULT_MAX_LINKS,
  },
  maxLength: {
    type: "number",
    title: "Max embed characters",
    description: "Truncate embedded message content beyond this length",
    default: DEFAULT_MAX_CHARS,
  },
});

const cache = new LruCache<string, CachedEntry>(MAX_CACHE_ENTRIES);
const sourceMessages = new LruCache<string, Phoenix.Message>(MAX_CACHE_ENTRIES);
const channelMetaCache = new LruCache<string, ChannelMeta>(200);
const guildMetaCache = new LruCache<string, GuildMeta | null>(120);
const memberMetaCache = new LruCache<string, MemberMeta | null>(400);
const userMetaCache = new LruCache<string, ExtendedUser | null>(400);
const inFlight = new Map<string, Promise<Phoenix.Message | null>>();

function isAllowedByFilter(
  link: ParsedMessageLink,
  sourceChannelId: string | null,
  sourceGuildId: string | null,
  authorId?: string,
): boolean {
  const ids = parseCsvIds(settings.idList);
  const matched =
    ids.has(link.channelId) ||
    (link.guildId !== null && ids.has(link.guildId)) ||
    (sourceChannelId !== null && ids.has(sourceChannelId)) ||
    (sourceGuildId !== null && ids.has(sourceGuildId)) ||
    (authorId !== undefined && ids.has(authorId));

  return settings.listMode === "whitelist" ? matched : !matched;
}

async function readCachedMessage(
  channelId: string,
  messageId: string,
): Promise<Phoenix.Message | null> {
  try {
    const key = `${padSnowflake(channelId)}:${padSnowflake(messageId)}`;
    const rows = await phoenix.stores.sql<{ v: string }>(
      "SELECT CAST(v AS TEXT) AS v FROM messages WHERE k = ? LIMIT 1",
      key,
    );
    return parseJson<Phoenix.Message>(rows[0]?.v);
  } catch (err) {
    phoenix.log.warn("message-link-embeds: cache lookup failed:", err);
    return null;
  }
}

async function resolveSourceMessage(
  ctx: Phoenix.MessageContext,
): Promise<Phoenix.Message | null> {
  if (ctx.message) return ctx.message;
  const known = sourceMessages.get(ctx.messageId);
  if (known) return known;

  const hintChannel = ctx.channelId ?? phoenix.ui.getActiveChannel?.() ?? null;
  if (hintChannel) {
    const exact = await readCachedMessage(hintChannel, ctx.messageId);
    if (exact) {
      sourceMessages.set(ctx.messageId, exact);
      return exact;
    }
  }

  try {
    const suffix = `%:${padSnowflake(ctx.messageId)}`;
    const rows = await phoenix.stores.sql<{ v: string }>(
      "SELECT CAST(v AS TEXT) AS v FROM messages WHERE k LIKE ? LIMIT 1",
      suffix,
    );
    const parsed = parseJson<Phoenix.Message>(rows[0]?.v);
    if (parsed) {
      sourceMessages.set(ctx.messageId, parsed);
      return parsed;
    }
  } catch (err) {
    phoenix.log.warn("message-link-embeds: source lookup failed:", err);
  }
  return null;
}

async function fetchMessageFromApi(
  channelId: string,
  messageId: string,
): Promise<Phoenix.Message | null> {
  try {
    const res = await phoenix.discord.get(
      `/channels/${channelId}/messages?limit=1&around=${messageId}`,
    );
    if (!res.ok) return null;
    const list = res.json<unknown>();
    if (!Array.isArray(list)) return null;
    for (const item of list) {
      if (
        item &&
        typeof item === "object" &&
        (item as { id?: unknown }).id === messageId
      ) {
        return item as Phoenix.Message;
      }
    }
    return null;
  } catch (err) {
    phoenix.log.warn("message-link-embeds: API fetch failed:", err);
    return null;
  }
}

async function resolveLinkedMessage(
  link: ParsedMessageLink,
): Promise<Phoenix.Message | null> {
  const key = `${link.channelId}:${link.messageId}`;
  const now = Date.now();
  const cached = cache.get(key);
  if (cached && (cached.message !== null || cached.expiresAt > now)) {
    return cached.message;
  }

  const fromLive = sourceMessages.get(link.messageId);
  if (fromLive) {
    cache.set(key, { message: fromLive, expiresAt: Number.POSITIVE_INFINITY });
    return fromLive;
  }

  const running = inFlight.get(key);
  if (running) return running;

  const task = (async (): Promise<Phoenix.Message | null> => {
    let msg = await readCachedMessage(link.channelId, link.messageId);
    if (!msg && settings.fetchUncached) {
      msg = await fetchMessageFromApi(link.channelId, link.messageId);
    }
    cache.set(key, {
      message: msg,
      expiresAt: msg ? Number.POSITIVE_INFINITY : Date.now() + MISS_TTL_MS,
    });
    return msg;
  })();

  inFlight.set(key, task);
  try {
    return await task;
  } finally {
    inFlight.delete(key);
  }
}

async function resolveChannelMeta(
  guildId: string | null,
  channelId: string,
): Promise<ChannelMeta> {
  const cached = channelMetaCache.get(channelId);
  if (cached) return cached;
  let meta: ChannelMeta = { name: null, guildId };
  try {
    const key = guildId
      ? `${padSnowflake(guildId)}:${padSnowflake(channelId)}`
      : `%:${padSnowflake(channelId)}`;
    const sql = guildId
      ? "SELECT CAST(v AS TEXT) AS v FROM channels WHERE k = ? LIMIT 1"
      : "SELECT CAST(v AS TEXT) AS v FROM channels WHERE k LIKE ? LIMIT 1";
    const rows = await phoenix.stores.sql<{ v: string }>(sql, key);
    const parsed = parseJson<{ name?: string | null; guild_id?: string | null }>(rows[0]?.v);
    if (parsed) {
      meta = {
        name: typeof parsed.name === "string" && parsed.name.trim() ? parsed.name.trim() : null,
        guildId: parsed.guild_id ?? guildId,
      };
    }
  } catch {
    // non-fatal
  }
  channelMetaCache.set(channelId, meta);
  return meta;
}

async function resolveGuildMeta(guildId: string | null): Promise<GuildMeta | null> {
  if (!guildId) return null;
  if (guildMetaCache.has(guildId)) return guildMetaCache.get(guildId) ?? null;
  let meta: GuildMeta | null = null;
  try {
    const rows = await phoenix.stores.sql<{ v: string }>(
      "SELECT CAST(v AS TEXT) AS v FROM guilds WHERE k = ? LIMIT 1",
      padSnowflake(guildId),
    );
    const parsed = parseJson<{
      name?: string;
      icon?: string | null;
      properties?: { name?: string; icon?: string | null };
      roles?: {
        id?: string;
        position?: number;
        color?: number;
        icon?: string | null;
      }[];
    }>(rows[0]?.v);
    if (parsed) {
      const roles = new Map<string, RoleMeta>();
      for (const role of parsed.roles ?? []) {
        if (!role?.id) continue;
        roles.set(String(role.id), {
          id: String(role.id),
          position: typeof role.position === "number" ? role.position : 0,
          color: typeof role.color === "number" ? role.color : 0,
          icon: typeof role.icon === "string" && role.icon.length > 0 ? role.icon : null,
        });
      }
      const rawName = parsed.properties?.name ?? parsed.name;
      const rawIcon = parsed.properties?.icon ?? parsed.icon;
      meta = {
        name: typeof rawName === "string" && rawName.trim() ? rawName.trim() : null,
        icon: typeof rawIcon === "string" && rawIcon.length > 0 ? rawIcon : null,
        roles,
      };
    }
  } catch {
    // non-fatal
  }
  guildMetaCache.set(guildId, meta);
  return meta;
}

async function resolveMemberMeta(
  guildId: string | null,
  userId: string | undefined,
): Promise<MemberMeta | null> {
  if (!guildId || !userId) return null;
  const cacheKey = `${guildId}:${userId}`;
  if (memberMetaCache.has(cacheKey)) return memberMetaCache.get(cacheKey) ?? null;
  let meta: MemberMeta | null = null;
  try {
    const key = `${padSnowflake(guildId)}:${padSnowflake(userId)}`;
    const rows = await phoenix.stores.sql<{ v: string }>(
      "SELECT CAST(v AS TEXT) AS v FROM members WHERE k = ? LIMIT 1",
      key,
    );
    const parsed = parseJson<{
      nick?: string | null;
      avatar?: string | null;
      roles?: string[];
    }>(rows[0]?.v);
    if (parsed) {
      meta = {
        nick: typeof parsed.nick === "string" && parsed.nick.trim() ? parsed.nick.trim() : null,
        avatar: typeof parsed.avatar === "string" && parsed.avatar.length > 0 ? parsed.avatar : null,
        roles: Array.isArray(parsed.roles) ? parsed.roles.map(String) : [],
      };
    }
  } catch {
    // non-fatal
  }
  memberMetaCache.set(cacheKey, meta);
  return meta;
}

async function resolveCachedUser(userId: string | undefined): Promise<ExtendedUser | null> {
  if (!userId) return null;
  if (userMetaCache.has(userId)) return userMetaCache.get(userId) ?? null;
  let user: ExtendedUser | null = null;
  try {
    const rows = await phoenix.stores.sql<{ v: string }>(
      "SELECT CAST(v AS TEXT) AS v FROM users WHERE k = ? LIMIT 1",
      padSnowflake(userId),
    );
    user = parseJson<ExtendedUser>(rows[0]?.v);
  } catch {
    // non-fatal
  }
  userMetaCache.set(userId, user);
  return user;
}

function avatarUrlFor(
  author: ExtendedUser | undefined,
  cachedUser: ExtendedUser | null,
  guildId: string | null,
  member: MemberMeta | null,
): string {
  const userId = author?.id ?? cachedUser?.id;
  if (!userId) return "https://cdn.discordapp.com/embed/avatars/0.png";
  if (guildId && member?.avatar) {
    const ext = member.avatar.startsWith("a_") ? "gif" : "png";
    return `https://cdn.discordapp.com/guilds/${guildId}/users/${userId}/avatars/${member.avatar}.${ext}?size=64`;
  }
  const avatar = author?.avatar ?? cachedUser?.avatar;
  if (avatar) {
    const ext = avatar.startsWith("a_") ? "gif" : "png";
    return `https://cdn.discordapp.com/avatars/${userId}/${avatar}.${ext}?size=64`;
  }
  try {
    const idx = Number((BigInt(userId) >> 22n) % 6n);
    return `https://cdn.discordapp.com/embed/avatars/${idx}.png`;
  } catch {
    return "https://cdn.discordapp.com/embed/avatars/0.png";
  }
}

function guildIconUrl(guildId: string | null, icon: string | null): string | undefined {
  if (!guildId || !icon) return undefined;
  const ext = icon.startsWith("a_") ? "gif" : "png";
  return `https://cdn.discordapp.com/icons/${guildId}/${icon}.${ext}?size=32`;
}

function resolveRoleExtras(
  guild: GuildMeta | null,
  member: MemberMeta | null,
): { color?: number; iconUri?: string } {
  if (!guild || !member || member.roles.length === 0) return {};
  const matched: RoleMeta[] = [];
  for (const roleId of member.roles) {
    const role = guild.roles.get(roleId);
    if (role) matched.push(role);
  }
  matched.sort((a, b) => {
    if (b.position !== a.position) return b.position - a.position;
    return a.id < b.id ? -1 : a.id > b.id ? 1 : 0;
  });
  let color: number | undefined;
  let iconUri: string | undefined;
  for (const role of matched) {
    if (color === undefined && role.color > 0) {
      color = (0xff00_0000 | (role.color & 0x00ff_ffff)) >>> 0;
    }
    if (iconUri === undefined && role.icon) {
      iconUri = `https://cdn.discordapp.com/role-icons/${role.id}/${role.icon}.png?size=32`;
    }
    if (color !== undefined && iconUri !== undefined) break;
  }
  return { color, iconUri };
}

function formatMessageTimestamp(msg: Phoenix.Message): string | undefined {
  let date: Date | null = null;
  if (typeof msg.timestamp === "string" && msg.timestamp.length > 0) {
    const parsed = new Date(msg.timestamp);
    if (!Number.isNaN(parsed.getTime())) date = parsed;
  }
  if (!date) {
    const secs = snowflakeToUnixSeconds(msg.id);
    if (secs !== null) date = new Date(secs * 1000);
  }
  if (!date) return undefined;

  const rawH = date.getHours();
  const suffix = rawH >= 12 ? "PM" : "AM";
  const h12 = rawH % 12 === 0 ? 12 : rawH % 12;
  const mm = String(date.getMinutes()).padStart(2, "0");
  const time = `${h12}:${mm} ${suffix}`;
  const now = new Date();
  const sameDay = (a: Date, b: Date) =>
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate();

  if (sameDay(date, now)) return time;
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (sameDay(date, yesterday)) return `Yesterday at ${time}`;

  const dd = String(date.getDate()).padStart(2, "0");
  const mo = String(date.getMonth() + 1).padStart(2, "0");
  return `${dd}/${mo}/${date.getFullYear()} ${time}`;
}

function formatBytes(size: number | undefined): string {
  if (typeof size !== "number" || !Number.isFinite(size) || size <= 0) return "";
  if (size < 1024) return `${size} B`;
  if (size < 1024 * 1024) return `${(size / 1024).toFixed(1)} KB`;
  return `${(size / (1024 * 1024)).toFixed(1)} MB`;
}

function truncateMarkdownSafely(text: string, maxChars: number): string {
  if (text.length <= maxChars) return text;
  let cut = truncateText(text, maxChars);
  const fences = cut.match(/```/g);
  if (fences && fences.length % 2 === 1) {
    cut = `${cut}\n\`\`\``;
  }
  return cut;
}

function isImageAttachment(att: Phoenix.Attachment): boolean {
  if (typeof att.content_type === "string" && att.content_type.startsWith("image/")) {
    return true;
  }
  return IMAGE_EXT_RE.test(att.filename ?? "") || IMAGE_EXT_RE.test(att.url ?? "");
}

async function buildMessageCard(
  msg: Phoenix.Message,
  link: ParsedMessageLink,
): Promise<Phoenix.RenderedCard> {
  const author = msg.author as ExtendedUser | undefined;
  const chMeta = await resolveChannelMeta(link.guildId, link.channelId);
  const originGuildId = chMeta.guildId ?? link.guildId;
  const [guildMeta, memberMeta, cachedUser] = await Promise.all([
    resolveGuildMeta(originGuildId),
    resolveMemberMeta(originGuildId, author?.id),
    author?.primary_guild ? Promise.resolve(null) : resolveCachedUser(author?.id),
  ]);

  const roleExtras = resolveRoleExtras(guildMeta, memberMeta);
  const who = author ?? cachedUser;
  const displayName = memberMeta?.nick ?? (who ? formatDisplayName(who) : "Unknown");
  const avatarUri = avatarUrlFor(author, cachedUser, originGuildId, memberMeta);

  const primaryGuild = author?.primary_guild ?? cachedUser?.primary_guild ?? null;
  const clanTag =
    primaryGuild &&
    primaryGuild.identity_enabled !== false &&
    typeof primaryGuild.tag === "string" &&
    primaryGuild.tag.trim().length > 0
      ? primaryGuild.tag.trim()
      : undefined;
  const clanIconUri =
    clanTag && primaryGuild?.identity_guild_id && primaryGuild.badge
      ? `https://cdn.discordapp.com/clan-badges/${primaryGuild.identity_guild_id}/${primaryGuild.badge}.png?size=32`
      : undefined;

  const isSystem = Boolean(author?.system ?? cachedUser?.system);
  const isBot = Boolean(author?.bot ?? cachedUser?.bot);
  const badge = isSystem ? "SYSTEM" : isBot ? "APP" : undefined;

  const maxChars = Math.max(
    80,
    Math.min(4000, Math.floor(settings.maxLength || DEFAULT_MAX_CHARS)),
  );
  const trimmed = (msg.content ?? "").trim();
  const body = trimmed.length > 0 ? truncateMarkdownSafely(trimmed, maxChars) : undefined;

  const images: Phoenix.RenderedCardImage[] = [];
  const chips: string[] = [];
  for (const att of msg.attachments ?? []) {
    if (isImageAttachment(att) && images.length < 4) {
      const uri = att.proxy_url || att.url;
      if (uri) {
        images.push({
          uri,
          ...(typeof att.width === "number" ? { width: att.width } : {}),
          ...(typeof att.height === "number" ? { height: att.height } : {}),
        });
        continue;
      }
    }
    const size = formatBytes(att.size);
    const label = att.filename ?? "attachment";
    chips.push(size ? `${label} (${size})` : label);
  }

  for (const embed of msg.embeds ?? []) {
    if (chips.length >= 6) break;
    if (embed.title) {
      chips.push(`Embed: ${truncateText(embed.title, 48)}`);
    } else if (embed.description) {
      chips.push(`Embed: ${truncateText(embed.description, 48)}`);
    } else if (embed.url) {
      chips.push("Embed");
    }
  }

  for (const sticker of msg.sticker_items ?? []) {
    if (chips.length >= 6) break;
    chips.push(`Sticker: ${sticker.name}`);
  }

  const headerServer = guildMeta?.name ?? undefined;
  const headerChannel = chMeta.name ?? (!originGuildId ? "Direct Message" : undefined);
  const headerIconUri = guildIconUrl(originGuildId, guildMeta?.icon ?? null);
  const jumpUrl = `discord://-/channels/${originGuildId ?? "@me"}/${link.channelId}/${link.messageId}`;
  const timestamp = formatMessageTimestamp(msg);

  return {
    ...(headerServer ? { headerServer } : {}),
    ...(headerChannel ? { headerChannel } : {}),
    ...(headerIconUri ? { headerIconUri } : {}),
    author: displayName,
    ...(roleExtras.color !== undefined ? { authorColor: roleExtras.color } : {}),
    avatarUri,
    ...(roleExtras.iconUri ? { roleIconUri: roleExtras.iconUri } : {}),
    ...(clanTag ? { tag: clanTag } : {}),
    ...(clanIconUri ? { tagIconUri: clanIconUri } : {}),
    ...(badge ? { badge } : {}),
    ...(timestamp ? { timestamp } : {}),
    ...(body ? { body, markup: true } : {}),
    ...(originGuildId ? { guildId: originGuildId } : {}),
    ...(images.length > 0 ? { images } : {}),
    ...(chips.length > 0 ? { chips } : {}),
    jumpUrl,
  };
}

async function renderCardsForSource(
  source: Phoenix.Message,
): Promise<Phoenix.Rendered> {
  const content = source.content;
  if (!content || !content.includes("/channels/")) return null;

  const links = extractMessageLinks(content);
  if (links.length === 0) return null;

  const sourceChannelId = source.channel_id ?? null;
  const rawGuildId = (source as Phoenix.GatewayMessage).guild_id;
  const sourceGuildId = typeof rawGuildId === "string" ? rawGuildId : null;
  const cap = Math.max(
    1,
    Math.min(4, Math.floor(settings.maxLinks || DEFAULT_MAX_LINKS)),
  );

  const eligible: ParsedMessageLink[] = [];
  for (const link of links) {
    if (link.channelId === sourceChannelId && link.messageId === source.id) {
      continue;
    }
    if (
      !isAllowedByFilter(
        link,
        sourceChannelId,
        sourceGuildId,
        source.author?.id,
      )
    ) {
      continue;
    }
    eligible.push(link);
    if (eligible.length >= cap) break;
  }

  if (eligible.length === 0) return null;

  const resolved = await Promise.all(
    eligible.map(async (link) => ({
      link,
      msg: await resolveLinkedMessage(link),
    })),
  );

  const cards: Phoenix.RenderedCard[] = [];
  for (const { link, msg } of resolved) {
    if (!msg) continue;
    if (
      !isAllowedByFilter(
        link,
        sourceChannelId,
        sourceGuildId,
        msg.author?.id,
      )
    ) {
      continue;
    }
    cards.push(await buildMessageCard(msg, link));
  }

  if (cards.length === 0) return null;
  return { cards };
}

if (phoenix.gateway.messageCreate) {
  phoenix.on(phoenix.gateway.messageCreate, (msg) => {
    if (!msg?.id) return;
    sourceMessages.set(msg.id, msg);
  });
}

if (phoenix.gateway.messageUpdate) {
  phoenix.on(phoenix.gateway.messageUpdate, (msg) => {
    if (!msg?.id || typeof msg.content !== "string") return;
    sourceMessages.set(msg.id, msg);
    if (msg.content.includes("/channels/")) {
      removeAccessory.update?.(msg.id);
    }
  });
}

const removeAccessory = phoenix.ui.addMessageAccessory({
  placement: "content",
  priority: 20,
  render(ctx) {
    const known = ctx.message ?? sourceMessages.get(ctx.messageId);
    if (known && (!known.content || !known.content.includes("/channels/"))) {
      return null;
    }
    return (async (): Promise<Phoenix.Rendered> => {
      const source = known ?? (await resolveSourceMessage(ctx));
      if (!source) return null;
      return renderCardsForSource(source);
    })();
  },
});

phoenix.onAccountSwitch(() => {
  cache.clear();
  sourceMessages.clear();
  channelMetaCache.clear();
  guildMetaCache.clear();
  memberMetaCache.clear();
  userMetaCache.clear();
  inFlight.clear();
});

phoenix.onUnload(() => {
  removeAccessory();
  cache.clear();
  sourceMessages.clear();
  channelMetaCache.clear();
  guildMetaCache.clear();
  memberMetaCache.clear();
  userMetaCache.clear();
  inFlight.clear();
});
