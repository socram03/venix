const release = phoenix.ui.mentionBadgeOnly?.();
if (!release) {
  phoenix.log.warn("fix-notification-badge requires a newer Sunbird desktop runtime");
}
phoenix.onUnload(() => release?.());
