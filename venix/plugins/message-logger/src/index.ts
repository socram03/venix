import { parseCsvIds, snowflakeToUnixSeconds } from "../../../shared/discord";

const RED_TEXT = 0xfff04747;
const RED_OVERLAY = 0xfff23f43;
const MUTED_EDIT = 0xff949ba4;

const MAX_SEEN = 8192;
const MAX_EDITS_PER_MESSAGE = 50;
const MAX_SAVED_ENTRIES = 512;
const STORAGE_PREFIX = "ml:v1:";

const MESSAGES_GET_RE = /^\/channels\/(\d{17,20})\/messages(?:\?|$)/;
const MESSAGE_DELETE_PATH_RE = /^\/channels\/(\d{17,20})\/messages\/(\d{17,20})$/;

interface EditEntry {
  content: string;
  timestamp: number;
}

interface MessageRecord {
  id: string;
  channelId: string;
  guildId: string | null;
  authorId: string | null;
  authorName: string | null;
  bot: boolean;
  content: string;
  createdAt: number;
  attachments: Phoenix.Attachment[];
  deletedAttachments: Phoenix.Attachment[];
  edits: EditEntry[];
  deletedAt: number | null;
  highlightHidden: boolean;
  snapshot: Record<string, unknown> | null;
}

interface PersistedRecord {
  id: string;
  channelId: string;
  guildId: string | null;
  authorId: string | null;
  authorName: string | null;
  bot: boolean;
  content: string;
  createdAt: number;
  attachments: Phoenix.Attachment[];
  deletedAttachments: Phoenix.Attachment[];
  edits: EditEntry[];
  deletedAt: number | null;
  snapshot: Record<string, unknown> | null;
}

interface SqlRow {
  v: string | null;
}

const STRIP_MESSAGE_FIELDS = new Set([
  "member",
  "reactions",
  "interaction",
  "interaction_metadata",
  "components",
  "resolved",
  "thread",
  "application",
  "activity",
  "call",
]);

const STRIP_AUTHOR_FIELDS = new Set([
  "avatar_decoration_data",
  "collectibles",
  "display_name_styles",
  "primary_guild",
  "clan",
]);

const seen = new Map<string, MessageRecord>();
let currentUserId: string | null = null;
let hydratedAccount: string | null = null;
let unloaded = false;

const settings = phoenix.settings.define({
  deleteStyle: {
    type: "select",
    title: "Deleted message style",
    description: "How deleted messages are highlighted in chat (matches Vencord)",
    options: [
      { value: "text", label: "Red text" },
      { value: "overlay", label: "Red overlay" },
    ],
    default: "text",
    onChange() {
      redrawAllDeleted();
    },
  },
  logDeletes: {
    type: "switch",
    title: "Log deleted messages",
    description: "Keep deleted messages visible in chat",
    default: true,
    onChange() {
      redrawAllDeleted();
    },
  },
  logEdits: {
    type: "switch",
    title: "Log edited messages",
    description: "Record previous versions of edited messages",
    default: true,
    onChange() {
      redrawAllEdits();
    },
  },
  logDeletedAttachments: {
    type: "switch",
    title: "Log deleted attachments",
    description: "Keep attachments removed when a message is edited",
    default: true,
  },
  inlineEdits: {
    type: "switch",
    title: "Inline edit history",
    description: "Display previous edits inline below the message content",
    default: true,
    onChange() {
      redrawAllEdits();
    },
  },
  showDeletedTimestamp: {
    type: "switch",
    title: "Show deleted timestamp",
    description: "Show a subtle 'Deleted' time note under deleted messages",
    default: false,
    onChange() {
      redrawAllDeleted();
    },
  },
  ignoreBots: {
    type: "switch",
    title: "Ignore bots",
    description: "Do not log edits or deletes from bot accounts",
    default: true,
  },
  ignoreSelf: {
    type: "switch",
    title: "Ignore my messages",
    description: "Do not log edits or deletes on your own messages",
    default: false,
  },
  ignoreUsers: {
    type: "text",
    title: "Ignored user IDs",
    description: "Comma, space, or newline separated user IDs to ignore",
    multiline: true,
    default: "",
  },
  ignoreChannels: {
    type: "text",
    title: "Ignored channel IDs",
    description: "Comma, space, or newline separated channel IDs to ignore",
    multiline: true,
    default: "",
  },
  ignoreGuilds: {
    type: "text",
    title: "Ignored server IDs",
    description: "Comma, space, or newline separated server IDs to ignore",
    multiline: true,
    default: "",
  },
  keepAcrossRestarts: {
    type: "switch",
    title: "Keep history across restarts",
    description:
      "Persist logged deletes and edits on disk (off by default like Vencord; turning off erases saved data)",
    default: false,
    onChange(enabled) {
      if (enabled) {
        savePersisted();
      } else {
        erasePersisted();
      }
    },
  },
  clearAllLogs: {
    type: "button",
    title: "Clear all message logs",
    description: "Immediately remove all kept deleted messages and edit history",
    onPress() {
      clearAllHistory();
    },
  },
});

function storageKey(accountId: string | null): string {
  return `${STORAGE_PREFIX}${accountId ?? "default"}`;
}

function parseTimestampMs(raw: string | null | undefined, fallbackId: string): number {
  if (raw) {
    const ms = Date.parse(raw);
    if (!Number.isNaN(ms)) return ms;
  }
  const sec = snowflakeToUnixSeconds(fallbackId);
  return sec !== null ? sec * 1000 : Date.now();
}

function compareSnowflakes(a: string, b: string): number {
  if (a.length !== b.length) return a.length < b.length ? -1 : 1;
  return a < b ? -1 : a > b ? 1 : 0;
}

function formatClock(ms: number): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

function escapeMarkdown(text: string): string {
  return text.replace(/([\\*_~|`<>[\]()#-])/g, "\\$1");
}

function appendNote(text: string, inlineNote: string, blockNote: string): string {
  const trimmed = text.trim();
  if (!trimmed) return blockNote;
  const lastLine = trimmed.split("\n").pop()?.trim() ?? "";
  if (lastLine.startsWith("#") || lastLine.startsWith("-# ") || lastLine.endsWith("```")) {
    return `${text}\n${blockNote}`;
  }
  return `${text} ${inlineNote}`;
}

function slimMessageSnapshot(raw: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(raw)) {
    if (STRIP_MESSAGE_FIELDS.has(k)) continue;
    if (k === "author" && v && typeof v === "object" && !Array.isArray(v)) {
      const authorOut: Record<string, unknown> = {};
      for (const [ak, av] of Object.entries(v as Record<string, unknown>)) {
        if (!STRIP_AUTHOR_FIELDS.has(ak)) authorOut[ak] = av;
      }
      out.author = authorOut;
    } else {
      out[k] = v;
    }
  }
  return out;
}

function hasHistory(record: MessageRecord | undefined): boolean {
  if (!record) return false;
  return (
    record.deletedAt !== null ||
    record.edits.length > 0 ||
    record.deletedAttachments.length > 0
  );
}

function isIgnoredTarget(params: {
  authorId?: string | null;
  channelId?: string | null;
  guildId?: string | null;
  bot?: boolean;
}): boolean {
  if (settings.ignoreBots && params.bot) return true;
  if (settings.ignoreSelf && params.authorId && currentUserId && params.authorId === currentUserId) {
    return true;
  }
  if (params.authorId && parseCsvIds(settings.ignoreUsers).has(params.authorId)) {
    return true;
  }
  if (params.channelId && parseCsvIds(settings.ignoreChannels).has(params.channelId)) {
    return true;
  }
  if (params.guildId && parseCsvIds(settings.ignoreGuilds).has(params.guildId)) {
    return true;
  }
  return false;
}

function isIgnoredRecord(record: MessageRecord): boolean {
  return isIgnoredTarget({
    authorId: record.authorId,
    channelId: record.channelId,
    guildId: record.guildId,
    bot: record.bot,
  });
}

function evictIfNeeded(): void {
  if (seen.size <= MAX_SEEN) return;
  // Evict oldest records without history first, then oldest overall.
  for (const [id, rec] of seen) {
    if (seen.size <= MAX_SEEN) return;
    if (!hasHistory(rec)) seen.delete(id);
  }
  for (const id of seen.keys()) {
    if (seen.size <= MAX_SEEN) return;
    seen.delete(id);
  }
}

function recordFromMessage(
  msg: Partial<Phoenix.GatewayMessage> & Record<string, unknown>,
  existing?: MessageRecord,
): MessageRecord | null {
  const id = typeof msg.id === "string" ? msg.id : existing?.id;
  const channelId = typeof msg.channel_id === "string" ? msg.channel_id : existing?.channelId;
  if (!id || !channelId) return null;

  const author = msg.author && typeof msg.author === "object" ? msg.author : undefined;
  const authorId = author?.id ?? existing?.authorId ?? null;
  const authorName =
    author?.global_name ?? author?.username ?? existing?.authorName ?? null;
  const bot = Boolean(author?.bot ?? existing?.bot ?? false);
  const guildId =
    typeof msg.guild_id === "string" ? msg.guild_id : (existing?.guildId ?? null);
  const content =
    typeof msg.content === "string" ? msg.content : (existing?.content ?? "");
  const attachments = Array.isArray(msg.attachments)
    ? (msg.attachments as Phoenix.Attachment[]).slice()
    : (existing?.attachments ?? []);
  const createdAt =
    existing?.createdAt ??
    parseTimestampMs(typeof msg.timestamp === "string" ? msg.timestamp : null, id);

  let snapshot = existing?.snapshot ?? null;
  if (typeof msg.timestamp === "string" && author) {
    snapshot = slimMessageSnapshot(msg);
  } else if (snapshot) {
    snapshot = {
      ...snapshot,
      content,
      attachments,
      ...(typeof msg.edited_timestamp === "string"
        ? { edited_timestamp: msg.edited_timestamp }
        : {}),
    };
  }

  return {
    id,
    channelId,
    guildId,
    authorId,
    authorName,
    bot,
    content,
    createdAt,
    attachments,
    deletedAttachments: existing?.deletedAttachments ?? [],
    edits: existing?.edits ?? [],
    deletedAt: existing?.deletedAt ?? null,
    highlightHidden: existing?.highlightHidden ?? false,
    snapshot,
  };
}

function rememberMessage(
  msg: Partial<Phoenix.GatewayMessage> & Record<string, unknown>,
): MessageRecord | null {
  const id = typeof msg.id === "string" ? msg.id : null;
  if (!id) return null;
  const existing = seen.get(id);
  const record = recordFromMessage(msg, existing);
  if (!record) return null;
  if (isIgnoredRecord(record) && !hasHistory(existing)) {
    // Keep minimal identity metadata so synchronous MESSAGE_DELETE / BULK hooks
    // can immediately let ignored messages (bots/users/self) pass through without flicker.
    seen.set(id, {
      ...record,
      content: "",
      attachments: [],
      deletedAttachments: [],
      edits: [],
      snapshot: null,
    });
    evictIfNeeded();
    return null;
  }
  seen.set(id, record);
  evictIfNeeded();
  return record;
}

function savePersisted(): void {
  if (!settings.keepAcrossRestarts) return;
  const entries: PersistedRecord[] = [];
  for (const rec of seen.values()) {
    if (!hasHistory(rec)) continue;
    entries.push({
      id: rec.id,
      channelId: rec.channelId,
      guildId: rec.guildId,
      authorId: rec.authorId,
      authorName: rec.authorName,
      bot: rec.bot,
      content: rec.content,
      createdAt: rec.createdAt,
      attachments: rec.attachments,
      deletedAttachments: rec.deletedAttachments,
      edits: rec.edits,
      deletedAt: rec.deletedAt,
      snapshot: rec.snapshot,
    });
  }
  entries.sort((a, b) => {
    const aAt = a.deletedAt ?? a.edits[a.edits.length - 1]?.timestamp ?? a.createdAt;
    const bAt = b.deletedAt ?? b.edits[b.edits.length - 1]?.timestamp ?? b.createdAt;
    return bAt - aAt;
  });
  const trimmed = entries.slice(0, MAX_SAVED_ENTRIES);
  try {
    phoenix.storage.set(storageKey(currentUserId), trimmed);
  } catch (err) {
    phoenix.log.warn("message-logger: failed to persist history", err);
  }
}

function erasePersisted(): void {
  try {
    for (const key of phoenix.storage.keys()) {
      if (key.startsWith(STORAGE_PREFIX)) {
        phoenix.storage.delete(key);
      }
    }
  } catch (err) {
    phoenix.log.warn("message-logger: failed to erase persisted history", err);
  }
}

function loadPersisted(accountId: string | null): void {
  if (!settings.keepAcrossRestarts) return;
  if (hydratedAccount === (accountId ?? "default")) return;
  hydratedAccount = accountId ?? "default";
  try {
    const stored = phoenix.storage.get<PersistedRecord[]>(storageKey(accountId));
    if (!Array.isArray(stored)) return;
    for (const item of stored) {
      if (!item?.id || !item.channelId || seen.has(item.id)) continue;
      seen.set(item.id, {
        ...item,
        attachments: Array.isArray(item.attachments) ? item.attachments : [],
        deletedAttachments: Array.isArray(item.deletedAttachments) ? item.deletedAttachments : [],
        edits: Array.isArray(item.edits) ? item.edits : [],
        highlightHidden: false,
      });
    }
  } catch (err) {
    phoenix.log.warn("message-logger: failed to load persisted history", err);
  }
}

async function readCachedMessage(
  id: string,
  channelId: string | null,
): Promise<(Partial<Phoenix.GatewayMessage> & Record<string, unknown>) | null> {
  const paddedId = id.padStart(20, "0");
  const queries: [string, string][] = [];
  if (channelId) {
    queries.push([
      "SELECT CAST(v AS TEXT) AS v FROM messages WHERE k = ? LIMIT 1",
      `${channelId.padStart(20, "0")}:${paddedId}`,
    ]);
  }
  queries.push([
    "SELECT CAST(v AS TEXT) AS v FROM messages WHERE k LIKE ? LIMIT 1",
    `%${paddedId}`,
  ]);

  for (const [sql, key] of queries) {
    try {
      const rows = await phoenix.stores.sql<SqlRow>(sql, key);
      const raw = rows[0]?.v;
      if (!raw) continue;
      const parsed = JSON.parse(raw) as Partial<Phoenix.GatewayMessage> & Record<string, unknown>;
      if (parsed && parsed.id === id) return parsed;
    } catch {
      // try next lookup
    }
  }
  return null;
}

function takeDownMessage(record: MessageRecord): void {
  try {
    phoenix.enqueue(phoenix.gateway.messageDelete, {
      id: record.id,
      channel_id: record.channelId,
      ...(record.guildId ? { guild_id: record.guildId } : {}),
    });
  } catch (err) {
    phoenix.log.warn(`message-logger: failed to remove deleted message ${record.id}`, err);
  }
}

function redrawMessage(id: string): void {
  deletedAccessory.update?.(id);
  editsAccessory.update?.(id);
}

function redrawAllDeleted(): void {
  for (const [id, rec] of seen) {
    if (rec.deletedAt !== null) {
      deletedAccessory.update?.(id);
      if (rec.edits.length > 0 || rec.deletedAttachments.length > 0) {
        editsAccessory.update?.(id);
      }
    }
  }
}

function redrawAllEdits(): void {
  for (const [id, rec] of seen) {
    if (rec.edits.length > 0 || rec.deletedAttachments.length > 0) {
      editsAccessory.update?.(id);
    }
  }
}

function clearMessageHistory(id: string, persist = true): boolean {
  const rec = seen.get(id);
  if (!rec || !hasHistory(rec)) return false;

  if (rec.deletedAt !== null) {
    seen.delete(id);
    takeDownMessage(rec);
    redrawMessage(id);
  } else {
    const hadDeletedAttachments = rec.deletedAttachments.length > 0;
    const removedIds = new Set(rec.deletedAttachments.map((a) => a.id));
    rec.edits = [];
    rec.deletedAttachments = [];
    if (hadDeletedAttachments) {
      rec.attachments = rec.attachments.filter((a) => !removedIds.has(a.id));
      if (rec.snapshot) {
        rec.snapshot = { ...rec.snapshot, attachments: rec.attachments };
      }
      try {
        phoenix.messages.updateLocal({
          id: rec.id,
          channel_id: rec.channelId,
          attachments: rec.attachments,
        });
      } catch {
        // best-effort attachment cleanup on live message
      }
    }
    redrawMessage(id);
  }

  if (persist) savePersisted();
  return true;
}

function clearChannelHistory(channelId: string): number {
  const ids: string[] = [];
  for (const [id, rec] of seen) {
    if (rec.channelId === channelId && hasHistory(rec)) {
      ids.push(id);
    }
  }
  let cleared = 0;
  for (const id of ids) {
    if (clearMessageHistory(id, false)) cleared += 1;
  }
  if (cleared > 0) savePersisted();
  return cleared;
}

function clearAllHistory(): number {
  const ids: string[] = [];
  for (const [id, rec] of seen) {
    if (hasHistory(rec)) ids.push(id);
  }
  let cleared = 0;
  for (const id of ids) {
    if (clearMessageHistory(id, false)) cleared += 1;
  }
  erasePersisted();
  return cleared;
}

async function hydrateDeletedFromCache(
  id: string,
  channelId: string,
  guildId: string | null,
): Promise<void> {
  const cached = await readCachedMessage(id, channelId);
  if (unloaded) return;
  const rec = seen.get(id);
  if (!rec || rec.deletedAt === null) return;

  if (cached) {
    const merged = recordFromMessage(
      { ...cached, ...(guildId && !cached.guild_id ? { guild_id: guildId } : {}) },
      rec,
    );
    if (merged) {
      seen.set(id, merged);
      if (isIgnoredRecord(merged)) {
        seen.delete(id);
        takeDownMessage(merged);
        redrawMessage(id);
        return;
      }
      redrawMessage(id);
      savePersisted();
    }
  }
}

function markDeleted(
  id: string,
  channelId: string,
  guildId: string | null,
): boolean {
  if (!settings.logDeletes) return false;
  const existing = seen.get(id);
  if (existing) {
    if (isIgnoredRecord(existing)) return false;
    if (existing.deletedAt === null) {
      existing.deletedAt = Date.now();
      if (guildId && !existing.guildId) existing.guildId = guildId;
      redrawMessage(id);
      savePersisted();
    }
    return true;
  }

  if (isIgnoredTarget({ channelId, guildId })) return false;

  const placeholder: MessageRecord = {
    id,
    channelId,
    guildId,
    authorId: null,
    authorName: null,
    bot: false,
    content: "",
    createdAt: parseTimestampMs(null, id),
    attachments: [],
    deletedAttachments: [],
    edits: [],
    deletedAt: Date.now(),
    highlightHidden: false,
    snapshot: null,
  };
  seen.set(id, placeholder);
  evictIfNeeded();
  redrawMessage(id);
  void hydrateDeletedFromCache(id, channelId, guildId);
  return true;
}

function formatEditHistoryMarkup(record: MessageRecord): string {
  const lines: string[] = [];
  if (settings.logEdits) {
    for (const edit of record.edits) {
      const sec = Math.floor(edit.timestamp / 1000);
      const inlineNote = `*(edited <t:${sec}:t>)*`;
      const blockNote = `-# (edited <t:${sec}:t>)`;
      lines.push(
        edit.content.trim()
          ? appendNote(edit.content, inlineNote, blockNote)
          : `*(empty)* ${inlineNote}`,
      );
    }
  }
  if (settings.logDeletedAttachments) {
    for (const att of record.deletedAttachments) {
      lines.push(`-# Removed attachment: ${escapeMarkdown(att.filename || att.id)}`);
    }
  }
  return lines.join("\n");
}

function formatHistorySheetText(record: MessageRecord): string {
  const sections: string[] = [];
  const totalVersions = record.edits.length + 1;

  for (let i = 0; i < record.edits.length; i += 1) {
    const edit = record.edits[i]!;
    const label = i === 0 ? "Original" : `Edit ${i}`;
    const ts = i === 0 ? record.createdAt : record.edits[i - 1]!.timestamp;
    sections.push(
      `[${label} · ${formatClock(ts)}]\n${edit.content || "(empty)"}`,
    );
  }

  const latestTs =
    record.edits.length > 0
      ? record.edits[record.edits.length - 1]!.timestamp
      : record.createdAt;
  const currentLabel = record.deletedAt !== null ? "Last before delete" : `Current (v${totalVersions})`;
  sections.push(
    `[${currentLabel} · ${formatClock(latestTs)}]\n${record.content || "(empty)"}`,
  );

  if (record.deletedAttachments.length > 0) {
    const names = record.deletedAttachments.map((a) => `- ${a.filename || a.id}`).join("\n");
    sections.push(`[Removed attachments]\n${names}`);
  }

  if (record.deletedAt !== null) {
    sections.push(`[Deleted · ${formatClock(record.deletedAt)}]`);
  }

  return sections.join("\n\n");
}

function parseQueryParams(path: string): Record<string, string> {
  const out: Record<string, string> = {};
  const qIdx = path.indexOf("?");
  if (qIdx === -1) return out;
  for (const part of path.slice(qIdx + 1).split("&")) {
    if (!part) continue;
    const eq = part.indexOf("=");
    const rawKey = eq === -1 ? part : part.slice(0, eq);
    const rawVal = eq === -1 ? "" : part.slice(eq + 1);
    try {
      out[decodeURIComponent(rawKey)] = decodeURIComponent(rawVal);
    } catch {
      out[rawKey] = rawVal;
    }
  }
  return out;
}

function keptDeletedForPage(
  channelId: string,
  page: Record<string, unknown>[],
  params: Record<string, string>,
): Record<string, unknown>[] {
  if (!settings.logDeletes) return [];
  const limitRaw = Number(params.limit ?? "50");
  const limit = Number.isFinite(limitRaw) && limitRaw > 0 ? limitRaw : 50;
  const full = page.length >= limit;

  const shown = new Set<string>();
  let oldest: string | null = null;
  let newest: string | null = null;
  for (const item of page) {
    const id = typeof item.id === "string" ? item.id : null;
    if (!id) continue;
    shown.add(id);
    if (oldest === null || compareSnowflakes(id, oldest) < 0) oldest = id;
    if (newest === null || compareSnowflakes(id, newest) > 0) newest = id;
  }

  const before = params.before ?? null;
  const after = params.after ?? null;
  const around = params.around ?? null;

  let low: string | null = full ? oldest : null;
  let high: string | null = null;
  if (after && /^\d+$/.test(after)) {
    low = after;
    high = full ? newest : null;
  } else if (before && /^\d+$/.test(before)) {
    high = before;
  } else if (around) {
    low = oldest;
    high = newest;
  }

  const kept: Record<string, unknown>[] = [];
  for (const rec of seen.values()) {
    if (rec.deletedAt === null || rec.channelId !== channelId || !rec.snapshot) continue;
    if (isIgnoredRecord(rec) || shown.has(rec.id)) continue;
    if (low !== null && compareSnowflakes(rec.id, low) <= 0) continue;
    if (high !== null && compareSnowflakes(rec.id, high) >= 0) continue;
    kept.push(rec.snapshot);
  }
  return kept;
}

// --- Message accessories (Vencord visual styling) ---

const deletedAccessory = phoenix.ui.addMessageAccessory({
  placement: "content",
  priority: 100,
  render(ctx) {
    if (!settings.logDeletes) return null;
    const rec = seen.get(ctx.messageId);
    if (!rec || rec.deletedAt === null || rec.highlightHidden || isIgnoredRecord(rec)) {
      return null;
    }
    const label = settings.showDeletedTimestamp
      ? `-# Deleted · <t:${Math.floor(rec.deletedAt / 1000)}:t>`
      : "";
    if (settings.deleteStyle === "overlay") {
      return {
        text: label,
        color: RED_TEXT,
        tint: RED_OVERLAY,
        ...(label ? { markup: true } : {}),
      };
    }
    return {
      text: label,
      color: RED_TEXT,
      textColor: RED_TEXT,
      ...(label ? { markup: true } : {}),
    };
  },
});

const editsAccessory = phoenix.ui.addMessageAccessory({
  placement: "content",
  priority: 90,
  render(ctx) {
    if (!settings.inlineEdits) return null;
    const rec = seen.get(ctx.messageId);
    if (!rec || isIgnoredRecord(rec)) return null;
    const hasVisibleEdits = settings.logEdits && rec.edits.length > 0;
    const hasVisibleAttachments =
      settings.logDeletedAttachments && rec.deletedAttachments.length > 0;
    if (!hasVisibleEdits && !hasVisibleAttachments) return null;
    const text = formatEditHistoryMarkup(rec);
    if (!text) return null;
    const isHighlightedDeleted = rec.deletedAt !== null && !rec.highlightHidden && settings.logDeletes;
    return {
      text,
      color: isHighlightedDeleted ? RED_TEXT : MUTED_EDIT,
      markup: true,
    };
  },
});

// --- Context menu actions (Vencord parity, instant without confirmation dialogs) ---

const toggleHighlightAction = phoenix.ui.addMessageAction({
  label: "Toggle Deleted Highlight",
  priority: 40,
  visible(ctx) {
    const rec = seen.get(ctx.messageId);
    return Boolean(rec && rec.deletedAt !== null && settings.logDeletes && !isIgnoredRecord(rec));
  },
  onPress(ctx) {
    const rec = seen.get(ctx.messageId);
    if (!rec || rec.deletedAt === null) return;
    rec.highlightHidden = !rec.highlightHidden;
    redrawMessage(ctx.messageId);
  },
});

const viewHistoryAction = phoenix.ui.addMessageAction({
  label: "View Edit History",
  priority: 41,
  visible(ctx) {
    const rec = seen.get(ctx.messageId);
    return Boolean(
      rec &&
        !isIgnoredRecord(rec) &&
        (rec.edits.length > 0 || rec.deletedAttachments.length > 0),
    );
  },
  onPress(ctx) {
    const rec = seen.get(ctx.messageId);
    if (!rec) return;
    const text = formatHistorySheetText(rec);
    void phoenix.ui
      .showSheet({
        title: "Message Edit History",
        text,
        options: ["Copy History", "Copy Original"],
      })
      .then((picked) => {
        if (picked === 0) {
          phoenix.ui.copy(text);
          phoenix.ui.toast("Copied edit history");
        } else if (picked === 1) {
          const original = rec.edits[0]?.content ?? rec.content;
          phoenix.ui.copy(original);
          phoenix.ui.toast("Copied original message");
        }
      });
  },
});

const clearMessageAction = phoenix.ui.addMessageAction({
  label: "Clear Message History",
  danger: true,
  priority: 42,
  visible(ctx) {
    const rec = seen.get(ctx.messageId);
    return Boolean(rec && hasHistory(rec) && !isIgnoredRecord(rec));
  },
  onPress(ctx) {
    clearMessageHistory(ctx.messageId);
  },
});

const clearChannelAction = phoenix.ui.addMenuAction?.({
  target: "channel",
  label: "Clear Message Log",
  danger: true,
  priority: 40,
  visible(ctx) {
    const cid = ctx.channelId ?? ctx.id;
    if (!cid) return false;
    for (const rec of seen.values()) {
      if (rec.channelId === cid && hasHistory(rec) && !isIgnoredRecord(rec)) {
        return true;
      }
    }
    return false;
  },
  onPress(ctx) {
    const cid = ctx.channelId ?? ctx.id;
    if (cid) clearChannelHistory(cid);
  },
});

// --- Gateway hooks ---

phoenix.on(phoenix.gateway.ready, (ready) => {
  if (ready?.user?.id) {
    currentUserId = ready.user.id;
    loadPersisted(currentUserId);
  }
});

phoenix.onAccountSwitch?.((userId) => {
  currentUserId = userId;
  seen.clear();
  hydratedAccount = null;
  loadPersisted(userId);
});

phoenix.hook(phoenix.gateway.messageCreate, {
  before(msg) {
    if (!msg?.id || !msg.channel_id) return;
    rememberMessage(msg as Partial<Phoenix.GatewayMessage> & Record<string, unknown>);
  },
});

phoenix.hook(phoenix.gateway.messageUpdate, {
  before(msg) {
    if (!msg?.id || !msg.channel_id) return;
    const raw = msg as Partial<Phoenix.GatewayMessage> & Record<string, unknown>;
    const existing = seen.get(msg.id);
    if (!existing) {
      rememberMessage(raw);
      return;
    }

    const authorId = msg.author?.id ?? existing.authorId;
    const bot = Boolean(msg.author?.bot ?? existing.bot);
    const guildId = msg.guild_id ?? existing.guildId;
    if (isIgnoredTarget({ authorId, channelId: msg.channel_id, guildId, bot })) {
      return;
    }

    let changed = false;
    let mutatedPayload = false;
    const at = parseTimestampMs(msg.edited_timestamp, msg.id);

    if (
      settings.logEdits &&
      typeof msg.content === "string" &&
      msg.content !== existing.content
    ) {
      existing.edits.push({
        content: existing.content,
        timestamp: at,
      });
      if (existing.edits.length > MAX_EDITS_PER_MESSAGE) {
        existing.edits.splice(0, existing.edits.length - MAX_EDITS_PER_MESSAGE);
      }
      existing.content = msg.content;
      changed = true;
    }

    if (Array.isArray(msg.attachments)) {
      const incomingIds = new Set(msg.attachments.map((a) => a.id));
      const newlyRemoved = existing.attachments.filter((a) => !incomingIds.has(a.id));

      if (settings.logDeletedAttachments && (newlyRemoved.length > 0 || existing.deletedAttachments.length > 0)) {
        const knownRemoved = new Map<string, Phoenix.Attachment>();
        for (const a of existing.deletedAttachments) knownRemoved.set(a.id, a);
        for (const a of newlyRemoved) knownRemoved.set(a.id, a);
        // If an attachment reappears, don't consider it deleted.
        for (const id of incomingIds) knownRemoved.delete(id);

        existing.deletedAttachments = [...knownRemoved.values()];
        if (existing.deletedAttachments.length > 0) {
          msg.attachments = [...msg.attachments, ...existing.deletedAttachments];
          mutatedPayload = true;
        }
        if (newlyRemoved.length > 0) changed = true;
      }

      existing.attachments = msg.attachments.slice();
    }

    if (guildId && !existing.guildId) existing.guildId = guildId;
    if (authorId && !existing.authorId) existing.authorId = authorId;
    if (msg.author?.global_name || msg.author?.username) {
      existing.authorName = msg.author.global_name ?? msg.author.username;
    }
    if (existing.snapshot) {
      existing.snapshot = {
        ...existing.snapshot,
        content: existing.content,
        attachments: existing.attachments,
        ...(msg.edited_timestamp ? { edited_timestamp: msg.edited_timestamp } : {}),
      };
    }

    if (changed) {
      editsAccessory.update?.(msg.id);
      savePersisted();
    }

    if (mutatedPayload) {
      return msg;
    }
    return undefined;
  },
});

phoenix.hook(phoenix.gateway.messageDelete, {
  before(payload) {
    if (!payload?.id || !payload.channel_id) return undefined;
    if (markDeleted(payload.id, payload.channel_id, payload.guild_id ?? null)) {
      return false;
    }
    return undefined;
  },
});

phoenix.hook(phoenix.gateway.messageDeleteBulk, {
  before(payload) {
    if (!payload?.channel_id || !Array.isArray(payload.ids)) return undefined;
    if (!settings.logDeletes) return undefined;

    const remaining: string[] = [];
    let marked = 0;
    for (const id of payload.ids) {
      if (markDeleted(id, payload.channel_id, payload.guild_id ?? null)) {
        marked += 1;
      } else {
        remaining.push(id);
      }
    }
    if (marked === 0) return undefined;
    if (remaining.length === 0) return false;
    return { ...payload, ids: remaining };
  },
});

// --- Discord HTTP response hooks (preserve deleted messages across channel switches & same-client deletes) ---

const messagesGetHook = phoenix.discord.onResponse(
  { method: "GET", pathPrefix: "/channels/" },
  (res) => {
    if (res.status < 200 || res.status >= 300) return;
    const match = MESSAGES_GET_RE.exec(res.path);
    if (!match) return;
    const channelId = match[1]!;

    const parsed = res.json<unknown>();
    if (!Array.isArray(parsed)) return;
    const page = parsed.filter(
      (item): item is Record<string, unknown> =>
        Boolean(item && typeof item === "object" && typeof (item as { id?: unknown }).id === "string"),
    );

    let modified = false;
    for (const item of page) {
      const id = String(item.id);
      const existing = seen.get(id);
      rememberMessage(item as Partial<Phoenix.GatewayMessage> & Record<string, unknown>);
      if (
        settings.logDeletedAttachments &&
        existing &&
        existing.deletedAttachments.length > 0 &&
        Array.isArray(item.attachments)
      ) {
        const currentIds = new Set(
          (item.attachments as Phoenix.Attachment[]).map((a) => a.id),
        );
        const missing = existing.deletedAttachments.filter((a) => !currentIds.has(a.id));
        if (missing.length > 0) {
          item.attachments = [...(item.attachments as Phoenix.Attachment[]), ...missing];
          modified = true;
        }
      }
    }

    const kept = keptDeletedForPage(channelId, page, parseQueryParams(res.path));
    if (kept.length === 0 && !modified) return;

    const merged = [...page, ...kept].sort((a, b) =>
      compareSnowflakes(String(b.id), String(a.id)),
    );
    return { body: merged };
  },
);

const deleteConfirmHook = phoenix.discord.onResponse(
  { method: "DELETE", pathPrefix: "/channels/" },
  async (res) => {
    const pathNoQuery = res.path.split("?")[0] ?? res.path;
    const match = MESSAGE_DELETE_PATH_RE.exec(pathNoQuery);
    if (!match) return;
    const channelId = match[1]!;
    const messageId = match[2]!;

    if (res.status < 200 || res.status >= 300) {
      if (res.status !== 404) {
        const rec = seen.get(messageId);
        if (rec && rec.deletedAt !== null) {
          rec.deletedAt = null;
          redrawMessage(messageId);
          savePersisted();
        }
      }
      return;
    }

    if (!settings.logDeletes) return;
    const existing = seen.get(messageId);
    if (existing && existing.deletedAt !== null) return;

    const cached = existing?.snapshot
      ? null
      : await readCachedMessage(messageId, channelId);
    if (unloaded) return;
    if (cached) {
      rememberMessage(cached);
    }
    const rec = seen.get(messageId);
    if (!rec || isIgnoredRecord(rec)) return;
    markDeleted(messageId, channelId, rec.guildId);
  },
);

// Hydrate signed-in user id & persisted logs on startup.
void phoenix.discord
  .me?.()
  .then((user) => {
    if (unloaded) return;
    if (user?.id) {
      currentUserId = user.id;
      loadPersisted(currentUserId);
    }
  })
  .catch(() => {
    loadPersisted(currentUserId);
  });

phoenix.onUnload(() => {
  unloaded = true;
  deletedAccessory();
  editsAccessory();
  toggleHighlightAction();
  viewHistoryAction();
  clearMessageAction();
  clearChannelAction?.();
  messagesGetHook();
  deleteConfirmHook();
  seen.clear();
});
