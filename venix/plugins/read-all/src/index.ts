import { parseCsvIds } from "../../../shared/discord";

const ACK_BATCH_SIZE = 100;
const BATCH_SPACING_MS = 1100;
const MAX_RATE_LIMIT_RETRIES = 6;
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
let generation = 0;
let retryAt = 0;

phoenix.onAccountSwitch(() => {
  generation++;
  retryAt = 0;
  busy = false;
  serverButton?.update({ label: "Read All" });
});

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

function pickSnowflake(...values: (string | number | null | undefined)[]): string | null {
  for (const value of values) {
    if (value == null) continue;
    const text = String(value);
    if (/^\d+$/.test(text) && text !== "0") return text;
  }
  return null;
}

async function postWithRetry(
  run: number,
  path: string,
  body: object,
  progress: string,
  allowNotFound = false,
): Promise<void> {
  for (let attempt = 0; run === generation; attempt++) {
    const wait = retryAt - Date.now();
    if (wait > 0) {
      serverButton?.update({ label: `Wait ${Math.ceil(wait / 1000)}s` });
      await phoenix.sleep(wait);
      if (run !== generation) return;
    }
    serverButton?.update({ label: progress });
    const res = await phoenix.discord.post(path, body);
    if (run !== generation || res.ok || (allowNotFound && res.status === 404)) return;
    if (res.status !== 429) throw new Error(`HTTP ${res.status}`);

    // One queue for this account. A longer Discord cooldown always wins.
    let delay = 1000 * 2 ** attempt;
    try {
      const seconds = res.json<{ retry_after?: number }>().retry_after;
      if (typeof seconds === "number" && Number.isFinite(seconds) && seconds > 0) {
        delay = Math.max(delay, Math.ceil(seconds * 1000));
      }
    } catch {
      // A non-JSON 429 still needs backoff.
    }
    retryAt = Date.now() + delay + 150;
    if (attempt >= MAX_RATE_LIMIT_RETRIES || delay > 120_000) {
      throw new Error("Rate limited");
    }
  }
}

async function markAllRead(): Promise<void> {
  if (busy) return;
  const run = generation;
  if (retryAt > Date.now()) {
    phoenix.ui.toast(`Read All: try again in ${Math.ceil((retryAt - Date.now()) / 1000)}s`);
    return;
  }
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

    const batches = Math.ceil(ackItems.length / ACK_BATCH_SIZE);
    const total = batches + notificationItemIds.length;
    for (let index = 0; index < total && run === generation; index++) {
      if (index > 0 && index !== batches) await phoenix.sleep(BATCH_SPACING_MS);
      const progress = `${index + 1}/${total}`;
      if (index < batches) {
        const start = index * ACK_BATCH_SIZE;
        await postWithRetry(run, "/read-states/ack-bulk", {
          read_states: ackItems.slice(start, start + ACK_BATCH_SIZE),
        }, progress);
      } else {
        const id = notificationItemIds[index - batches]!;
        await postWithRetry(run, `/users/@me/notification-center/items/${id}/ack`, {}, progress, true);
      }
    }
  } catch (err) {
    if (run !== generation) return;
    const reason = err instanceof Error && /^HTTP \d{3}$/.test(err.message) ? err.message : "request failed";
    const seconds = Math.ceil((retryAt - Date.now()) / 1000);
    const message = seconds > 0 ? `rate limited, try again in ${seconds}s` : reason;
    phoenix.log.warn(`read-all: ${message}`);
    phoenix.ui.toast(`Read All incomplete (${message})`);
  } finally {
    if (run !== generation) return;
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
  generation++;
  serverButton?.();
  busy = false;
});
