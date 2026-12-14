import { parseJson } from "../../../shared/cache";

const EYE_SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 5C6.5 5 2.1 8.4 1 12c1.1 3.6 5.5 7 11 7s9.9-3.4 11-7c-1.1-3.6-5.5-7-11-7zm0 11a4 4 0 1 1 0-8 4 4 0 0 1 0 8zm0-6.4a2.4 2.4 0 1 0 0 4.8 2.4 2.4 0 0 0 0-4.8z"/></svg>';

interface MeProfile {
  id: string;
  username: string;
  global_name?: string | null;
  avatar?: string | null;
}

const settings = phoenix.settings.define({
  replacePrevious: {
    type: "switch",
    title: "Replace previous preview in channel",
    description: "Remove the previous local preview in the same channel before showing a new one",
    default: true,
  },
});

const previewIdsByChannel = new Map<string, string>();
const allPreviewIds = new Set<string>();

async function resolveMe(): Promise<MeProfile | null> {
  try {
    const rows = await phoenix.stores.sql<{ v: string }>(
      "SELECT CAST(v AS TEXT) AS v FROM meta WHERE k = 'me' LIMIT 1",
    );
    const parsed = parseJson<MeProfile>(rows[0]?.v);
    if (parsed?.id && parsed.username) {
      return parsed;
    }
  } catch (err) {
    phoenix.log.warn("preview-message: failed to read current user:", err);
  }
  return null;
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
    phoenix.log.warn("preview-message: failed to read selected channel:", err);
  }
  return null;
}

function dismissChannelPreview(channelId: string): void {
  const existing = previewIdsByChannel.get(channelId);
  if (!existing) return;
  phoenix.messages.deleteLocal(channelId, existing);
  previewIdsByChannel.delete(channelId);
  allPreviewIds.delete(existing);
}

async function showPreview(channelId: string, content: string): Promise<void> {
  if (settings.replacePrevious) {
    dismissChannelPreview(channelId);
  }
  const me = await resolveMe();
  const options: Phoenix.LocalOptions = me
    ? {
        author: me.global_name?.trim() || me.username,
        authorId: me.id,
        username: me.username,
        avatar: me.avatar ?? null,
        bot: false,
      }
    : {
        author: "Message Preview",
        bot: false,
      };
  const id = phoenix.messages.addLocal(channelId, content, options);
  previewIdsByChannel.set(channelId, id);
  allPreviewIds.add(id);
}

const composerButton = phoenix.ui.addComposerButton({
  icon: EYE_SVG,
  label: "Preview message",
  onPress() {
    void (async () => {
      if (!phoenix.ui.getComposerText) {
        phoenix.ui.toast("Use /preview <text> on builds without composer read hook");
        return;
      }
      const channelId = await resolveActiveChannel();
      if (!channelId) return;
      const text = phoenix.ui.getComposerText();
      if (!text || !text.trim()) {
        phoenix.ui.toast("Nothing in the message box to preview");
        return;
      }
      await showPreview(channelId, text);
    })();
  },
});

const removePreviewCommand = phoenix.commands.register({
  name: "preview",
  description: "Preview a message locally without sending it",
  options: [
    {
      name: "content",
      description: "Markdown text to preview",
      type: "text",
      required: true,
    },
  ],
  execute(args, ctx) {
    const content =
      typeof ctx.options?.content === "string" ? ctx.options.content : args;
    if (!ctx.channelId || !content.trim()) {
      ctx.reply("Nothing to preview.");
      return;
    }
    void showPreview(ctx.channelId, content);
  },
});

const removeDismissAction = phoenix.ui.addMessageAction({
  label: "Dismiss Preview",
  visible(ctx) {
    return allPreviewIds.has(ctx.messageId);
  },
  onPress(ctx) {
    if (!ctx.channelId) return;
    phoenix.messages.deleteLocal(ctx.channelId, ctx.messageId);
    allPreviewIds.delete(ctx.messageId);
    if (previewIdsByChannel.get(ctx.channelId) === ctx.messageId) {
      previewIdsByChannel.delete(ctx.channelId);
    }
  },
});

phoenix.onUnload(() => {
  composerButton();
  removePreviewCommand();
  removeDismissAction();
  for (const [channelId, id] of previewIdsByChannel) {
    phoenix.messages.deleteLocal(channelId, id);
  }
  previewIdsByChannel.clear();
  allPreviewIds.clear();
});
