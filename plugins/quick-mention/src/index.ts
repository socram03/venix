const settings = phoenix.settings.define({
  trailingSpace: {
    type: "switch",
    title: "Add trailing space",
    description: "Append a space after inserting <@id> into the message box",
    default: true,
  },
  fallbackCopy: {
    type: "switch",
    title: "Copy when composer is unavailable",
    description: "Copy the mention to the clipboard if inserting into the message box fails",
    default: true,
  },
});

function insertMention(userId: string): void {
  const text = settings.trailingSpace ? `<@${userId}> ` : `<@${userId}>`;
  if (phoenix.ui.insertComposer?.(text)) {
    return;
  }
  if (settings.fallbackCopy) {
    phoenix.ui.copy(text);
    phoenix.ui.toast("Copied mention (no active composer)");
  }
}

const removeUserMenu = phoenix.ui.addMenuAction?.({
  target: "user",
  label: "Mention",
  onPress(ctx) {
    const userId = ctx.userId ?? ctx.id;
    if (!userId) return;
    insertMention(userId);
  },
});

const removeMessageAction = phoenix.ui.addMessageAction({
  label: "Mention Author",
  visible(ctx) {
    return Boolean(ctx.message?.author?.id);
  },
  onPress(ctx) {
    const authorId = ctx.message?.author?.id;
    if (!authorId) return;
    insertMention(authorId);
  },
});

phoenix.onUnload(() => {
  removeUserMenu?.();
  removeMessageAction();
});
