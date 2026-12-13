import { padSnowflake, parseJson } from "../../../shared/cache";

const MAX_RECENT_PER_CHANNEL = 64;

interface RecentMessage {
  id: string;
  authorId: string | null;
}

const settings = phoenix.settings.define({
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
let activeChannelId: string | null = null;
let currentUserId: string | null = null;
let selectedIndex = -1;

function recordMessage(channelId: string, id: string, authorId: string | null): void {
  let list = recentByChannel.get(channelId);
  if (!list) {
    list = [];
    recentByChannel.set(channelId, list);
  }
  if (list.some((item) => item.id === id)) return;
  list.push({ id, authorId });
  list.sort((a, b) => {
    if (a.id.length !== b.id.length) return b.id.length - a.id.length;
    return b.id.localeCompare(a.id);
  });
  if (list.length > MAX_RECENT_PER_CHANNEL) {
    list.length = MAX_RECENT_PER_CHANNEL;
  }
}

async function loadChannelMessages(channelId: string): Promise<RecentMessage[]> {
  const cap = Math.max(5, Math.min(MAX_RECENT_PER_CHANNEL, Math.floor(settings.maxHistory || 25)));
  try {
    const prefix = `${padSnowflake(channelId)}:`;
    const rows = await phoenix.stores.sql<{ v: string }>(
      "SELECT CAST(v AS TEXT) AS v FROM messages WHERE k LIKE ? ORDER BY k DESC LIMIT ?",
      `${prefix}%`,
      cap,
    );
    const out: RecentMessage[] = [];
    for (const row of rows) {
      const msg = parseJson<Phoenix.Message>(row.v);
      if (!msg?.id) continue;
      out.push({ id: msg.id, authorId: msg.author?.id ?? null });
    }
    if (out.length > 0) {
      recentByChannel.set(channelId, out);
    }
  } catch (err) {
    phoenix.log.warn("quick-reply: failed to load channel messages:", err);
  }
  return recentByChannel.get(channelId) ?? [];
}

async function cycle(delta: 1 | -1, action: "reply" | "edit"): Promise<void> {
  if (!phoenix.ui.triggerMessageAction) {
    phoenix.ui.toast("QuickReply requires the Sunbird message-action hook");
    return;
  }
  const channelId = activeChannelId;
  if (!channelId) return;

  const list = await loadChannelMessages(channelId);
  const candidates = list.filter((item) => {
    if (action === "edit") {
      return currentUserId !== null && item.authorId === currentUserId;
    }
    if (!settings.includeSelf && currentUserId !== null && item.authorId === currentUserId) {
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
      if (ctx.channelId !== activeChannelId) {
        activeChannelId = ctx.channelId;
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
    if (msg.channel_id === activeChannelId && selectedIndex >= 0) {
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

phoenix.onAccountSwitch((userId) => {
  currentUserId = userId;
  activeChannelId = null;
  selectedIndex = -1;
  recentByChannel.clear();
});

phoenix.onUnload(() => {
  removeTracker();
  removeUp?.();
  removeDown?.();
  removeEditUp?.();
  recentByChannel.clear();
  activeChannelId = null;
  selectedIndex = -1;
});
