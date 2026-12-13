const ACTIVE_TINT = 0xFF5865F2;
const EYE_SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 5C6.5 5 2.1 8.4 1 12c1.1 3.6 5.5 7 11 7s9.9-3.4 11-7c-1.1-3.6-5.5-7-11-7zm0 11a4 4 0 1 1 0-8 4 4 0 0 1 0 8zm0-6.4a2.4 2.4 0 1 0 0 4.8 2.4 2.4 0 0 0 0-4.8z"/></svg>';

const settings = phoenix.settings.define({
  oneShot: {
    type: "switch",
    title: "Turn off preview mode after one send",
    description: "Automatically disable composer preview mode after previewing a message",
    default: true,
  },
  replacePrevious: {
    type: "switch",
    title: "Replace previous preview in channel",
    description: "Remove the previous local preview in the same channel before showing a new one",
    default: true,
  },
});

let previewMode = false;
const previewIdsByChannel = new Map<string, string>();
const allPreviewIds = new Set<string>();

function dismissChannelPreview(channelId: string): void {
  const existing = previewIdsByChannel.get(channelId);
  if (!existing) return;
  phoenix.messages.deleteLocal(channelId, existing);
  previewIdsByChannel.delete(channelId);
  allPreviewIds.delete(existing);
}

function showPreview(channelId: string, content: string): void {
  if (settings.replacePrevious) {
    dismissChannelPreview(channelId);
  }
  const id = phoenix.messages.addLocal(channelId, content, {
    author: "Message Preview (local only)",
  });
  previewIdsByChannel.set(channelId, id);
  allPreviewIds.add(id);
}

function setPreviewMode(enabled: boolean): void {
  previewMode = enabled;
  composerButton.update({
    tint: enabled ? ACTIVE_TINT : null,
    label: enabled ? "Preview Mode: ON (Enter previews locally)" : "Preview next message",
  });
}

const composerButton = phoenix.ui.addComposerButton({
  icon: EYE_SVG,
  label: "Preview next message",
  onPress() {
    setPreviewMode(!previewMode);
    phoenix.ui.toast(
      previewMode
        ? "Preview mode ON: next send renders locally"
        : "Preview mode OFF",
    );
  },
});

const removeOnSend = phoenix.messages.onSend((text, ctx) => {
  if (!previewMode) return;
  if (!ctx.channelId) return;
  if (!text.trim()) return;

  showPreview(ctx.channelId, text);
  if (settings.oneShot) {
    setPreviewMode(false);
  }
  return false;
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
    showPreview(ctx.channelId, content);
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
  removeOnSend();
  removePreviewCommand();
  removeDismissAction();
  for (const [channelId, id] of previewIdsByChannel) {
    phoenix.messages.deleteLocal(channelId, id);
  }
  previewIdsByChannel.clear();
  allPreviewIds.clear();
  previewMode = false;
});
