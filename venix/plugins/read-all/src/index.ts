import { parseCsvIds } from "../../../shared/discord";

const ACK_BATCH_SIZE = 100;
const ACK_CONCURRENCY = 3;
const MAX_RATE_LIMIT_RETRIES = 4;
const MAX_RETRY_WAIT_MS = 10_000;

interface UnreadRow {
  channel_id: string | null;
  guild_id: string | null;
  message_id: string | null;
}

interface GuildSettingsRow {
  guild_id: string | null;
  v: string | null;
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

const UNREAD_SQL = `
SELECT
  json_extract(CAST(c.v AS TEXT), '$.id') AS channel_id,
  json_extract(CAST(c.v AS TEXT), '$.guild_id') AS guild_id,
  coalesce(
    json_extract(CAST(c.v AS TEXT), '$.last_message_id'),
    json_extract(CAST(r.v AS TEXT), '$.last_message_id'),
    json_extract(CAST(r.v AS TEXT), '$.ack_message_id')
  ) AS message_id
FROM channels c
JOIN read_states r ON r.k = substr(c.k, -20)
LEFT JOIN channel_access a ON a.k = c.k
WHERE
  coalesce(json_extract(CAST(c.v AS TEXT), '$.type'), 0) NOT IN (4, 14)
  AND coalesce(json_extract(CAST(a.v AS TEXT), '$[4]'), 1) != 0
  AND (
    CAST(json_extract(CAST(c.v AS TEXT), '$.last_message_id') AS INTEGER)
      > CAST(coalesce(json_extract(CAST(r.v AS TEXT), '$.ack_message_id'), '0') AS INTEGER)
    OR coalesce(json_extract(CAST(r.v AS TEXT), '$.mention_count'), 0) > 0
  )
`;

const GUILD_SETTINGS_SQL = `
SELECT
  coalesce(json_extract(CAST(v AS TEXT), '$.guild_id'), ltrim(k, '0')) AS guild_id,
  CAST(v AS TEXT) AS v
FROM user_guild_settings
`;

const settings = phoenix.settings.define({
  includeMuted: {
    type: "switch",
    title: "Include muted servers & channels",
    description: "Mark channels in muted servers and muted channels as read too",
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

function plural(count: number, word: string): string {
  return `${count} ${word}${count === 1 ? "" : "s"}`;
}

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

async function postAckBatch(
  chunk: { channel_id: string; message_id: string; read_state_type: number }[],
): Promise<void> {
  for (let attempt = 0; attempt <= MAX_RATE_LIMIT_RETRIES; attempt += 1) {
    const res = await phoenix.discord.post("/read-states/ack-bulk", {
      read_states: chunk,
    });
    if (res.ok) return;
    if (res.status === 429 && attempt < MAX_RATE_LIMIT_RETRIES) {
      let waitMs = 1500;
      try {
        const body = res.json<{ retry_after?: number }>();
        if (typeof body?.retry_after === "number" && Number.isFinite(body.retry_after)) {
          waitMs = Math.ceil(body.retry_after * 1000) + 100;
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
        await postAckBatch(chunks[idx]!);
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
    const seenChannels = new Set<string>();
    const markedGuilds = new Set<string>();
    let markedDms = 0;
    let skippedDms = 0;
    const skippedBlacklisted = new Set<string>();
    const skippedMuted = new Set<string>();

    for (const row of unread) {
      const channelId = row.channel_id ? String(row.channel_id) : null;
      const messageId = row.message_id ? String(row.message_id) : null;
      const guildId = row.guild_id ? String(row.guild_id) : null;
      if (!channelId || !messageId || seenChannels.has(channelId)) continue;
      if (!/^\d+$/.test(channelId) || !/^\d+$/.test(messageId) || messageId === "0") continue;

      if (!guildId) {
        if (!settings.includeDms) {
          skippedDms += 1;
          continue;
        }
        seenChannels.add(channelId);
        ackItems.push({ channel_id: channelId, message_id: messageId, read_state_type: 0 });
        markedDms += 1;
        continue;
      }

      if (blacklist.has(guildId)) {
        skippedBlacklisted.add(guildId);
        continue;
      }
      if (mutedGuilds.has(guildId) || mutedChannels.has(channelId)) {
        skippedMuted.add(guildId);
        continue;
      }

      seenChannels.add(channelId);
      ackItems.push({ channel_id: channelId, message_id: messageId, read_state_type: 0 });
      markedGuilds.add(guildId);
    }

    const skippedNotes: string[] = [];
    if (skippedBlacklisted.size > 0) {
      skippedNotes.push(`${skippedBlacklisted.size} blacklisted`);
    }
    if (skippedMuted.size > 0) {
      skippedNotes.push(`${skippedMuted.size} muted`);
    }

    if (ackItems.length === 0) {
      if (skippedNotes.length > 0) {
        phoenix.ui.toast(`No servers marked as read (${skippedNotes.join(", ")})`);
      } else if (skippedDms > 0) {
        phoenix.ui.toast(`No unread servers (${plural(skippedDms, "unread DM")} left untouched)`);
      } else {
        phoenix.ui.toast("Nothing unread");
      }
      return;
    }

    await sendBatchesFast(ackItems);

    const parts: string[] = [];
    if (markedGuilds.size > 0) parts.push(plural(markedGuilds.size, "server"));
    if (markedDms > 0) parts.push(plural(markedDms, "DM"));
    const suffix = skippedNotes.length > 0 ? ` (${skippedNotes.join(", ")} skipped)` : "";
    phoenix.ui.toast(`Marked ${parts.join(" and ")} as read${suffix}`);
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
