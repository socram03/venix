import { padSnowflake, parseJson } from "../../../shared/cache";

const MAX_RECENT_PER_CHANNEL = 64;

interface RecentMessage {
  id: string;
  authorId: string | null;
}

const settings = phoenix.settings.define({
  doubleClickReply: {
    type: "switch",
    title: "Double-click message to reply",
    description: "Double-click any message in chat to start replying to it",
    default: true,
  },
  doubleClickEditOwn: {
    type: "switch",
    title: "Double-click own message to edit",
    description: "Double-click your own messages to edit them instead of replying",
    default: true,
  },
  includeSelf: {
    type: "switch",
    title: "Include your own messages when replying",
    description: "Allow Cmd/Ctrl+Up to select your own messages for replies",
    default: true,
  },
  maxHistory: {
    type: "number",
    title: "Messages to cycle",
    description: "How many recent messages in the active channel Cmd/Ctrl+Up can step through",
    default: 25,
  },
});

const recentByChannel = new Map<string, RecentMessage[]>();
let lastChannelId: string | null = null;
let currentUserId: string | null = null;
let selectedIndex = -1;

function compareSnowflakesDesc(a: string, b: string): number {
  if (a.length !== b.length) return b.length - a.length;
  return b.localeCompare(a);
}

function recordMessage(channelId: string, id: string, authorId: string | null): void {
  let list = recentByChannel.get(channelId);
  if (!list) {
    list = [];
    recentByChannel.set(channelId, list);
  }
  const existing = list.find((item) => item.id === id);
  if (existing) {
    if (!existing.authorId && authorId) existing.authorId = authorId;
    return;
  }
  list.push({ id, authorId });
  list.sort((a, b) => compareSnowflakesDesc(a.id, b.id));
  if (list.length > MAX_RECENT_PER_CHANNEL) {
    list.length = MAX_RECENT_PER_CHANNEL;
  }
}

async function resolveActiveChannel(): Promise<string | null> {
  const live = phoenix.ui.getActiveChannel?.();
  if (live) return live;
  try {
    const rows = await phoenix.stores.sql<{ v: string }>(
      "SELECT CAST(v AS TEXT) AS v FROM meta WHERE k = 'selected' LIMIT 1",
    );
    const parsed = parseJson<{ channel_id?: string }>(rows[0]?.v);
    if (parsed?.channel_id) return parsed.channel_id;
  } catch (err) {
    phoenix.log.warn("quick-reply: failed to read selected channel:", err);
  }
  return lastChannelId;
}

async function resolveCurrentUserId(): Promise<string | null> {
  if (currentUserId) return currentUserId;
  try {
    const rows = await phoenix.stores.sql<{ v: string }>(
      "SELECT CAST(v AS TEXT) AS v FROM meta WHERE k = 'me' LIMIT 1",
    );
    const parsed = parseJson<{ id?: string }>(rows[0]?.v);
    if (parsed?.id) {
      currentUserId = parsed.id;
      return currentUserId;
    }
  } catch (err) {
    phoenix.log.warn("quick-reply: failed to read current user:", err);
  }
  return null;
}

async function loadChannelMessages(channelId: string): Promise<RecentMessage[]> {
  const cap = Math.max(5, Math.min(MAX_RECENT_PER_CHANNEL, Math.floor(settings.maxHistory || 25)));
  const merged = new Map<string, RecentMessage>();
  for (const item of recentByChannel.get(channelId) ?? []) {
    merged.set(item.id, item);
  }
  try {
    const prefix = `${padSnowflake(channelId)}:`;
    const rows = await phoenix.stores.sql<{ v: string }>(
      "SELECT CAST(v AS TEXT) AS v FROM messages WHERE k LIKE ? ORDER BY k DESC LIMIT ?",
      `${prefix}%`,
      cap,
    );
    for (const row of rows) {
      const msg = parseJson<Phoenix.Message>(row.v);
      if (!msg?.id) continue;
      merged.set(msg.id, { id: msg.id, authorId: msg.author?.id ?? null });
    }
  } catch (err) {
    phoenix.log.warn("quick-reply: failed to load channel messages:", err);
  }
  const sorted = [...merged.values()].sort((a, b) => compareSnowflakesDesc(a.id, b.id));
  if (sorted.length > MAX_RECENT_PER_CHANNEL) {
    sorted.length = MAX_RECENT_PER_CHANNEL;
  }
  recentByChannel.set(channelId, sorted);
  return sorted;
}

async function cycle(delta: 1 | -1, action: "reply" | "edit"): Promise<void> {
  if (!phoenix.ui.triggerMessageAction) {
    phoenix.ui.toast("QuickReply requires the Sunbird message-action hook");
    return;
  }
  const channelId = await resolveActiveChannel();
  if (!channelId) return;

  if (channelId !== lastChannelId) {
    lastChannelId = channelId;
    selectedIndex = -1;
  }

  const meId = await resolveCurrentUserId();
  const list = await loadChannelMessages(channelId);
  const candidates = list.filter((item) => {
    if (action === "edit") {
      return meId !== null && item.authorId === meId;
    }
    if (!settings.includeSelf && meId !== null && item.authorId === meId) {
      return false;
    }
    return true;
  });

  if (candidates.length === 0) return;

  const next =
    selectedIndex < 0
      ? delta > 0
        ? 0
        : -1
      : selectedIndex + delta;

  if (next < 0) {
    selectedIndex = -1;
    return;
  }
  const bounded = Math.min(next, candidates.length - 1);
  const target = candidates[bounded];
  if (!target) return;

  if (phoenix.ui.triggerMessageAction(target.id, action)) {
    selectedIndex = bounded;
  }
}

const removeTracker = phoenix.ui.addMessageAccessory({
  placement: "content",
  priority: 100,
  render(ctx) {
    if (ctx.currentUserId) currentUserId = ctx.currentUserId;
    if (ctx.channelId) {
      if (ctx.channelId !== lastChannelId) {
        lastChannelId = ctx.channelId;
        selectedIndex = -1;
      }
      if (ctx.messageId) {
        recordMessage(ctx.channelId, ctx.messageId, ctx.message?.author?.id ?? null);
      }
    }
    return null;
  },
});

if (phoenix.gateway.messageCreate) {
  phoenix.on(phoenix.gateway.messageCreate, (msg) => {
    recordMessage(msg.channel_id, msg.id, msg.author?.id ?? null);
    if (msg.channel_id === lastChannelId && selectedIndex >= 0) {
      selectedIndex += 1;
    }
  });
}

if (phoenix.gateway.ready) {
  phoenix.on(phoenix.gateway.ready, (ready) => {
    if (ready.user?.id) currentUserId = ready.user.id;
  });
}

const removeUp = phoenix.ui.addShortcut?.({
  key: "up",
  ctrl: true,
  run() {
    void cycle(1, "reply");
  },
});

const removeDown = phoenix.ui.addShortcut?.({
  key: "down",
  ctrl: true,
  run() {
    void cycle(-1, "reply");
  },
});

const removeEditUp = phoenix.ui.addShortcut?.({
  key: "up",
  ctrl: true,
  shift: true,
  run() {
    void cycle(1, "edit");
  },
});

const removeDoubleTap = phoenix.ui.onEvent("rowDoubleTap", (ev) => {
  if (!ev.press || !ev.messageId) return;
  if (ev.currentUserId) currentUserId = ev.currentUserId;
  const meId = ev.currentUserId ?? currentUserId;
  const authorId = ev.message?.author?.id ?? null;
  const isOwn = meId !== null && authorId !== null && authorId === meId;
  if (isOwn && settings.doubleClickEditOwn) {
    ev.press("edit");
  } else if (settings.doubleClickReply) {
    ev.press("reply");
  }
});

phoenix.onAccountSwitch((userId) => {
  currentUserId = userId;
  lastChannelId = null;
  selectedIndex = -1;
  recentByChannel.clear();
});

phoenix.onUnload(() => {
  removeTracker();
  removeUp?.();
  removeDown?.();
  removeEditUp?.();
  removeDoubleTap();
  recentByChannel.clear();
  lastChannelId = null;
  selectedIndex = -1;
});
