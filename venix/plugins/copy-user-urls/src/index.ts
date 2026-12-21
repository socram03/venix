import { addMenuAction } from "../../../shared/menu";

const settings = phoenix.settings.define({
  angleBrackets: {
    type: "switch",
    title: "Wrap in angle brackets",
    description: "Copy <https://discord.com/users/id> to suppress embeds when pasting",
    default: true,
  },
  showToast: {
    type: "switch",
    title: "Show toast confirmation",
    description: "Display a brief notification after copying the URL",
    default: false,
  },
});

function formatUserUrl(userId: string): string {
  const url = `https://discord.com/users/${userId}`;
  return settings.angleBrackets ? `<${url}>` : url;
}

const removeAction = addMenuAction({
  target: "user",
  label: "Copy User URL",
  onPress(ctx) {
    const userId = ctx.userId ?? ctx.id;
    if (!userId) return;
    const formatted = formatUserUrl(userId);
    phoenix.ui.copy(formatted);
    if (settings.showToast) {
      phoenix.ui.toast("Copied user URL");
    }
  },
});

if (!removeAction) {
  phoenix.log.warn("copy-user-urls: addMenuAction is unavailable on this Sunbird runtime");
}

phoenix.onUnload(() => {
  removeAction?.();
});
