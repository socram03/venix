type MenuAction = Parameters<NonNullable<Phoenix.Ui["addMenuAction"]>>[0];
type MessageAction = Parameters<Phoenix.Ui["addMessageAction"]>[0];

export function withMenuIcon<T extends MenuAction | MessageAction>(
  action: T,
  platform: Phoenix.Platform,
): T & { icon?: Phoenix.Icon } {
  if (action.icon != null || platform === "android" || platform === "ios") return action;
  return { ...action, icon: "res://ic_venix" };
}

export function addMenuAction(action: MenuAction) {
  return phoenix.ui.addMenuAction?.(withMenuIcon(action, phoenix.platform));
}

export function addMessageAction(action: MessageAction) {
  return phoenix.ui.addMessageAction(withMenuIcon(action, phoenix.platform));
}
