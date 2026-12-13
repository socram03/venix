import { LruCache, padSnowflake, parseJson } from "../../../shared/cache";

const MAX_CACHE_ENTRIES = 600;
const MISS_TTL_MS = 120_000;
const MAX_BATCH_FETCHES = 5;
const MESSAGES_PATH_RE = /^\/channels\/\d{17,20}\/messages(?:\?|$)/;

interface CacheEntry {
  message: Phoenix.Message | null;
  expiresAt: number;
}

const settings = phoenix.settings.define({
  retryDeleted: {
    type: "switch",
    title: "Also check null replies",
    description: "Attempt a lookup even when Discord explicitly marked a reply as deleted (null)",
    default: false,
  },
});

const cache = new LruCache<string, CacheEntry>(MAX_CACHE_ENTRIES);
const inFlight = new Map<string, Promise<Phoenix.Message | null>>();

function getReplyTarget(
  msg: Phoenix.Message,
): { channelId: string; messageId: string } | null {
  const ref = msg.message_reference;
  if (!ref?.message_id) return null;
  // type 1 is a forwarded message snapshot, not a reply.
  if (ref.type !== undefined && ref.type !== 0) return null;

  const hasRef = Object.prototype.hasOwnProperty.call(msg, "referenced_message");
  if (hasRef && msg.referenced_message !== null && msg.referenced_message !== undefined) {
    return null;
  }
  if (hasRef && msg.referenced_message === null && !settings.retryDeleted) {
    return null;
  }

  return {
    channelId: ref.channel_id ?? msg.channel_id,
    messageId: ref.message_id,
  };
}

async function readFromStore(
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
    phoenix.log.warn("valid-reply: store lookup failed:", err);
    return null;
  }
}

async function fetchFromApi(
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
    phoenix.log.warn("valid-reply: API lookup failed:", err);
    return null;
  }
}

async function resolveReferencedMessage(
  channelId: string,
  messageId: string,
): Promise<Phoenix.Message | null> {
  const key = `${channelId}:${messageId}`;
  const now = Date.now();
  const cached = cache.get(key);
  if (cached && (cached.message !== null || cached.expiresAt > now)) {
    return cached.message;
  }

  const running = inFlight.get(key);
  if (running) return running;

  const task = (async (): Promise<Phoenix.Message | null> => {
    let msg = await readFromStore(channelId, messageId);
    if (!msg) {
      msg = await fetchFromApi(channelId, messageId);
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

const removeResponseHook = phoenix.discord.onResponse(
  { method: "GET", pathSuffix: "/messages" },
  async (res) => {
    if (res.status !== 200) return;
    if (!MESSAGES_PATH_RE.test(res.path)) return;
    // Skip our own single-message around lookups to avoid recursion.
    if (res.path.includes("limit=1&around=")) return;

    const parsed = res.json<unknown>();
    if (!Array.isArray(parsed) || parsed.length === 0) return;

    const messages = parsed as Phoenix.Message[];
    const byKey = new Map<string, Phoenix.Message>();
    for (const msg of messages) {
      if (msg?.id && msg?.channel_id) {
        byKey.set(`${msg.channel_id}:${msg.id}`, msg);
      }
    }

    const missing: { msg: Phoenix.Message; channelId: string; messageId: string }[] = [];
    let mutated = false;

    for (const msg of messages) {
      const target = getReplyTarget(msg);
      if (!target) continue;

      const sameBatch = byKey.get(`${target.channelId}:${target.messageId}`);
      if (sameBatch) {
        msg.referenced_message = sameBatch;
        mutated = true;
        continue;
      }

      if (missing.length < MAX_BATCH_FETCHES) {
        missing.push({ msg, ...target });
      }
    }

    if (missing.length > 0) {
      const resolved = await Promise.all(
        missing.map(async (item) => ({
          item,
          found: await resolveReferencedMessage(item.channelId, item.messageId),
        })),
      );
      for (const { item, found } of resolved) {
        if (!found) continue;
        item.msg.referenced_message = found;
        mutated = true;
      }
    }

    if (mutated) {
      return { body: messages };
    }
    return undefined;
  },
);

if (phoenix.gateway.messageCreate) {
  phoenix.on(phoenix.gateway.messageCreate, (msg) => {
    cache.set(`${msg.channel_id}:${msg.id}`, {
      message: msg,
      expiresAt: Number.POSITIVE_INFINITY,
    });

    const target = getReplyTarget(msg);
    if (!target) return;

    void resolveReferencedMessage(target.channelId, target.messageId).then(
      (found) => {
        if (!found) return;
        phoenix.messages.updateLocal({
          ...msg,
          referenced_message: found,
        });
      },
    );
  });
}

phoenix.onAccountSwitch(() => {
  cache.clear();
  inFlight.clear();
});

phoenix.onUnload(() => {
  removeResponseHook();
  cache.clear();
  inFlight.clear();
});
