import { parseCsvIds } from "../../../shared/discord";

const ACK_BATCH_SIZE = 100;
const ACK_CONCURRENCY = 3;
const MAX_RATE_LIMIT_RETRIES = 4;
const MAX_RETRY_WAIT_MS = 10_000;
const READ_STATE_CHANNEL = 0;
const READ_STATE_GUILD_EVENT = 1;
const READ_STATE_NOTIFICATION_CENTER = 2;

interface UnreadRow {
  channel_id: string | null;
  guild_id: string | null;
  message_id: string | null;
}

interface GuildSettingsRow {
  guild_id: string | null;
  v: string | null;
}

interface MetaRow {
  k: string | null;
  v: string | null;
}

interface NonChannelReadStateEntry {
  id?: string | number | null;
  read_state_type?: number;
  last_id?: string | number | null;
  ack_id?: string | number | null;
  ack_fallback?: string | number | null;
  mention_count?: number;
  badge_count?: number;
}

interface NotificationCenterItem {
  id?: string | number | null;
  acked?: boolean;
  guild_id?: string | number | null;
}

interface GuildSettingsPayload {
  muted?: boolean;
  mute_config?: { end_time?: string | null } | null;
  channel_overrides?: {
    channel_id?: string;
    muted?: boolean;
    mute_config?: { end_time?: string | null } | null;
  }[];
}

// Like the desktop Mark As Read plugin, use the channel and its read state.
// The fifth channel_access field can be false even with pending mentions.
const UNREAD_SQL = `
SELECT
  json_extract(CAST(c.v AS TEXT), '$.id') AS channel_id,
  json_extract(CAST(c.v AS TEXT), '$.guild_id') AS guild_id,
  CASE
    WHEN CAST(coalesce(json_extract(CAST(c.v AS TEXT), '$.last_message_id'), '0') AS INTEGER)
      >= CAST(coalesce(json_extract(CAST(r.v AS TEXT), '$.last_message_id'), '0') AS INTEGER)
    THEN coalesce(
      json_extract(CAST(c.v AS TEXT), '$.last_message_id'),
      json_extract(CAST(r.v AS TEXT), '$.last_message_id'),
      json_extract(CAST(r.v AS TEXT), '$.ack_message_id')
    )
    ELSE json_extract(CAST(r.v AS TEXT), '$.last_message_id')
  END AS message_id
FROM channels c
LEFT JOIN read_states r ON r.k = substr(c.k, -20)
LEFT JOIN guilds g ON g.k = substr(c.k, 1, 20)
WHERE
  coalesce(json_extract(CAST(c.v AS TEXT), '$.type'), 0) NOT IN (4, 14)
  AND (
    max(
      CAST(coalesce(json_extract(CAST(c.v AS TEXT), '$.last_message_id'), '0') AS INTEGER),
      CAST(coalesce(json_extract(CAST(r.v AS TEXT), '$.last_message_id'), '0') AS INTEGER)
    ) > CAST(
      coalesce(
        json_extract(CAST(r.v AS TEXT), '$.ack_message_id'),
        CASE
          WHEN json_extract(CAST(c.v AS TEXT), '$.guild_id') IS NOT NULL
          THEN max(0, coalesce(json_extract(CAST(g.v AS TEXT), '$.joined_at_ms'), 0) - 1420070400000) * 4194304
          ELSE 0
        END
      ) AS INTEGER
    )
    OR coalesce(json_extract(CAST(r.v AS TEXT), '$.mention_count'), 0) > 0
    OR coalesce(json_extract(CAST(r.v AS TEXT), '$.badge_count'), 0) > 0
  )
`;

const GUILD_SETTINGS_SQL = `
SELECT
  coalesce(json_extract(CAST(v AS TEXT), '$.guild_id'), ltrim(k, '0')) AS guild_id,
  CAST(v AS TEXT) AS v
FROM user_guild_settings
`;

const META_NOTIFICATIONS_SQL = `
SELECT k, CAST(v AS TEXT) AS v
FROM meta
WHERE k IN ('domain.non_channel_read_states', 'domain.notification_center')
`;

const settings = phoenix.settings.define({
  includeMuted: {
    type: "switch",
    title: "Include muted servers & channels",
    description: "Mark channels in muted servers and muted channels as read too",
    default: true,
  },
  includeNotifications: {
    type: "switch",
    title: "Include notifications & events",
    description: "Also clear unread Notification Center badges and server event badges",
    default: true,
  },
  includeDms: {
    type: "switch",
    title: "Include DMs",
    description: "Also mark unread direct messages and group DMs as read",
    default: false,
  },
  blacklistedGuildIds: {
    type: "text",
    title: "Blacklisted server IDs",
    description: "Comma or space separated server IDs to skip",
    default: "",
  },
});

let busy = false;

function isMuteActive(
  muted: boolean | undefined,
  muteConfig: { end_time?: string | null } | null | undefined,
  nowMs: number,
): boolean {
  if (!muted) return false;
  const end = muteConfig?.end_time;
  if (!end) return true;
  const parsed = Date.parse(end);
  return Number.isNaN(parsed) || parsed > nowMs;
}

function formatError(err: unknown): string {
  if (err instanceof Error) return err.message;
  if (typeof err === "string") return err;
  try {
    const serialized = JSON.stringify(err);
    if (serialized && serialized !== "{}") return serialized;
  } catch {
    // ignore
  }
  return String(err);
}

function pickSnowflake(...values: (string | number | null | undefined)[]): string | null {
  for (const value of values) {
    if (value == null) continue;
    const text = String(value);
    if (/^\d+$/.test(text) && text !== "0") return text;
  }
  return null;
}

async function postWithRetry(
  path: string,
  body: object | string | undefined,
  allowNotFound = false,
): Promise<void> {
  for (let attempt = 0; attempt <= MAX_RATE_LIMIT_RETRIES; attempt += 1) {
    const res = await phoenix.discord.post(path, body);
    if (res.ok || (allowNotFound && res.status === 404)) return;
    if (res.status === 429 && attempt < MAX_RATE_LIMIT_RETRIES) {
      let waitMs = 1500;
      try {
        const parsed = res.json<{ retry_after?: number }>();
        if (typeof parsed?.retry_after === "number" && Number.isFinite(parsed.retry_after)) {
          waitMs = Math.ceil(parsed.retry_after * 1000) + 100;
        }
      } catch {
        // default wait
      }
      await phoenix.sleep(Math.min(Math.max(waitMs, 200), MAX_RETRY_WAIT_MS));
      continue;
    }
    const detail = res.text().slice(0, 240);
    throw new Error(`HTTP ${res.status}${detail ? `: ${detail}` : ""}`);
  }
}

async function sendBatchesFast(
  items: { channel_id: string; message_id: string; read_state_type: number }[],
): Promise<void> {
  const chunks: { channel_id: string; message_id: string; read_state_type: number }[][] = [];
  for (let i = 0; i < items.length; i += ACK_BATCH_SIZE) {
    chunks.push(items.slice(i, i + ACK_BATCH_SIZE));
  }
  let next = 0;
  const workers = Math.min(ACK_CONCURRENCY, chunks.length);
  await Promise.all(
    Array.from({ length: workers }, async () => {
      while (next < chunks.length) {
        const idx = next;
        next += 1;
        await postWithRetry("/read-states/ack-bulk", { read_states: chunks[idx]! });
      }
    }),
  );
}

async function ackNotificationCenterItems(itemIds: string[]): Promise<void> {
  let next = 0;
  const workers = Math.min(ACK_CONCURRENCY, itemIds.length);
  await Promise.all(
    Array.from({ length: workers }, async () => {
      while (next < itemIds.length) {
        const idx = next;
        next += 1;
        await postWithRetry(`/users/@me/notification-center/items/${itemIds[idx]!}/ack`, {}, true);
      }
    }),
  );
}

async function markAllRead(): Promise<void> {
  if (busy) return;
  busy = true;
  serverButton?.update({ label: "..." });

  try {
    const unread = await phoenix.stores.sql<UnreadRow>(UNREAD_SQL);
    const blacklist = parseCsvIds(settings.blacklistedGuildIds);
    const mutedGuilds = new Set<string>();
    const mutedChannels = new Set<string>();

    if (!settings.includeMuted) {
      const nowMs = Date.now();
      const rows = await phoenix.stores.sql<GuildSettingsRow>(GUILD_SETTINGS_SQL);
      for (const row of rows) {
        if (!row.v) continue;
        let parsed: GuildSettingsPayload;
        try {
          parsed = JSON.parse(row.v) as GuildSettingsPayload;
        } catch {
          continue;
        }
        const gid = row.guild_id ? String(row.guild_id) : null;
        if (gid && isMuteActive(parsed.muted, parsed.mute_config, nowMs)) {
          mutedGuilds.add(gid);
        }
        for (const ov of parsed.channel_overrides ?? []) {
          if (ov?.channel_id && isMuteActive(ov.muted, ov.mute_config, nowMs)) {
            mutedChannels.add(String(ov.channel_id));
          }
        }
      }
    }

    const ackItems: { channel_id: string; message_id: string; read_state_type: number }[] = [];
    const seenReadStates = new Set<string>();
    const notificationItemIds: string[] = [];
    const seenNotificationItems = new Set<string>();

    for (const row of unread) {
      const channelId = pickSnowflake(row.channel_id);
      const messageId = pickSnowflake(row.message_id);
      const guildId = row.guild_id ? String(row.guild_id) : null;
      const key = `${READ_STATE_CHANNEL}:${channelId}`;
      if (!channelId || !messageId || seenReadStates.has(key)) continue;

      if (!guildId) {
        if (!settings.includeDms) {
          continue;
        }
        seenReadStates.add(key);
        ackItems.push({
          channel_id: channelId,
          message_id: messageId,
          read_state_type: READ_STATE_CHANNEL,
        });
        continue;
      }

      if (blacklist.has(guildId)) {
        continue;
      }
      if (mutedGuilds.has(guildId) || mutedChannels.has(channelId)) {
        continue;
      }

      seenReadStates.add(key);
      ackItems.push({
        channel_id: channelId,
        message_id: messageId,
        read_state_type: READ_STATE_CHANNEL,
      });
    }

    if (settings.includeNotifications) {
      const metaRows = await phoenix.stores.sql<MetaRow>(META_NOTIFICATIONS_SQL);
      for (const row of metaRows) {
        if (!row.k || !row.v) continue;
        let parsed: Record<string, unknown>;
        try {
          parsed = JSON.parse(row.v) as Record<string, unknown>;
        } catch {
          continue;
        }

        if (row.k === "domain.non_channel_read_states" && Array.isArray(parsed.entries)) {
          for (const raw of parsed.entries) {
            if (!raw || typeof raw !== "object") continue;
            const entry = raw as NonChannelReadStateEntry;
            const type = entry.read_state_type;
            if (type !== READ_STATE_GUILD_EVENT && type !== READ_STATE_NOTIFICATION_CENTER) {
              continue;
            }
            const hasBadge = (entry.badge_count ?? 0) > 0 || (entry.mention_count ?? 0) > 0;
            if (!hasBadge) continue;
            const id = pickSnowflake(entry.id);
            const messageId = pickSnowflake(entry.last_id, entry.ack_fallback, entry.ack_id);
            if (!id || !messageId) continue;
            if (type === READ_STATE_GUILD_EVENT && (blacklist.has(id) || mutedGuilds.has(id))) {
              continue;
            }
            const key = `${type}:${id}`;
            if (seenReadStates.has(key)) continue;
            seenReadStates.add(key);
            ackItems.push({ channel_id: id, message_id: messageId, read_state_type: type });
          }
        } else if (row.k === "domain.notification_center" && Array.isArray(parsed.items)) {
          for (const raw of parsed.items) {
            if (!raw || typeof raw !== "object") continue;
            const item = raw as NotificationCenterItem;
            if (item.acked !== false) continue;
            const id = pickSnowflake(item.id);
            if (!id || seenNotificationItems.has(id)) continue;
            const guildId = pickSnowflake(item.guild_id);
            if (guildId && (blacklist.has(guildId) || mutedGuilds.has(guildId))) {
              continue;
            }
            seenNotificationItems.add(id);
            notificationItemIds.push(id);
          }
        }
      }
    }

    if (ackItems.length === 0 && notificationItemIds.length === 0) {
      return;
    }

    if (ackItems.length > 0) {
      await sendBatchesFast(ackItems);
    }
    if (notificationItemIds.length > 0) {
      await ackNotificationCenterItems(notificationItemIds);
    }
  } catch (err) {
    const reason = formatError(err);
    phoenix.log.warn(`read-all: failed to mark as read: ${reason}`);
    phoenix.ui.toast(`Couldn't mark channels as read (${reason.slice(0, 60)})`);
  } finally {
    busy = false;
    serverButton?.update({ label: "Read All" });
  }
}

const serverButton = phoenix.ui.addServerListButton?.({
  label: "Read All",
  onPress() {
    void markAllRead();
  },
});

phoenix.onUnload(() => {
  serverButton?.();
  busy = false;
});
