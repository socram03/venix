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
const DEFAULT_MAX_CHARS = 320;
const QUOTE_COLOR = 0xFFB5BAC1;

interface CachedEntry {
  message: Phoenix.Message | null;
  expiresAt: number;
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
    description: "Maximum number of message links to preview on a single message",
    default: DEFAULT_MAX_LINKS,
  },
  maxLength: {
    type: "number",
    title: "Max preview characters",
    description: "Truncate quoted message content beyond this length",
    default: DEFAULT_MAX_CHARS,
  },
});

const cache = new LruCache<string, CachedEntry>(MAX_CACHE_ENTRIES);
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

function summarizeExtras(msg: Phoenix.Message): string[] {
  const extras: string[] = [];
  const attachments = msg.attachments?.length ?? 0;
  if (attachments > 0) {
    extras.push(
      attachments === 1
        ? `[attachment: ${msg.attachments?.[0]?.filename ?? "file"}]`
        : `[${attachments} attachments]`,
    );
  }
  const embeds = msg.embeds?.length ?? 0;
  if (embeds > 0) {
    const firstTitle = msg.embeds?.[0]?.title;
    extras.push(
      embeds === 1 && firstTitle
        ? `[embed: ${truncateText(firstTitle, 60)}]`
        : `[${embeds} embed${embeds === 1 ? "" : "s"}]`,
    );
  }
  const stickers = msg.sticker_items?.length ?? 0;
  if (stickers > 0) {
    extras.push(`[sticker: ${msg.sticker_items?.[0]?.name ?? "sticker"}]`);
  }
  return extras;
}

function formatQuote(
  msg: Phoenix.Message,
  link: ParsedMessageLink,
  sourceChannelId: string | null,
): string {
  const author = formatDisplayName(msg.author);
  const ts = snowflakeToUnixSeconds(msg.id);
  const headerParts = [`**${author}**`];
  if (link.channelId !== sourceChannelId) {
    headerParts.push(`in <#${link.channelId}>`);
  }
  if (ts !== null) {
    headerParts.push(`<t:${ts}:R>`);
  }

  const maxChars = Math.max(
    40,
    Math.min(1500, Math.floor(settings.maxLength || DEFAULT_MAX_CHARS)),
  );
  const bodyParts: string[] = [];
  const trimmed = msg.content.trim();
  if (trimmed.length > 0) {
    bodyParts.push(truncateText(trimmed, maxChars));
  }
  bodyParts.push(...summarizeExtras(msg));

  const body = bodyParts.length > 0 ? bodyParts.join(" ") : "*[empty message]*";
  const quotedBody = body
    .split("\n")
    .map((line) => `> ${line}`)
    .join("\n");

  return `> ${headerParts.join(" · ")}\n${quotedBody}`;
}

const removeAccessory = phoenix.ui.addMessageAccessory({
  placement: "content",
  priority: 20,
  async render(ctx) {
    const content = ctx.message?.content;
    if (!content || !content.includes("/channels/")) return null;

    const links = extractMessageLinks(content);
    if (links.length === 0) return null;

    const rawGuildId = (ctx.message as Phoenix.GatewayMessage | undefined)?.guild_id;
    const sourceGuildId = typeof rawGuildId === "string" ? rawGuildId : null;
    const cap = Math.max(
      1,
      Math.min(10, Math.floor(settings.maxLinks || DEFAULT_MAX_LINKS)),
    );

    const eligible: ParsedMessageLink[] = [];
    for (const link of links) {
      if (link.channelId === ctx.channelId && link.messageId === ctx.messageId) {
        continue;
      }
      if (
        !isAllowedByFilter(
          link,
          ctx.channelId,
          sourceGuildId,
          ctx.message?.author?.id,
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

    const quotes: string[] = [];
    for (const { link, msg } of resolved) {
      if (!msg) continue;
      if (
        !isAllowedByFilter(
          link,
          ctx.channelId,
          sourceGuildId,
          msg.author?.id,
        )
      ) {
        continue;
      }
      quotes.push(formatQuote(msg, link, ctx.channelId));
    }

    if (quotes.length === 0) return null;

    return {
      text: quotes.join("\n\n"),
      color: QUOTE_COLOR,
      markup: true,
    };
  },
});

phoenix.onAccountSwitch(() => {
  cache.clear();
  inFlight.clear();
});

phoenix.onUnload(() => {
  removeAccessory();
  cache.clear();
  inFlight.clear();
});
