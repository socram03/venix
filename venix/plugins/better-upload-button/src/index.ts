const release = phoenix.ui.enableBetterUploadButton?.();

if (!release) {
  phoenix.log.warn(
    "better-upload-button: enableBetterUploadButton is unavailable on this Sunbird runtime",
  );
}

phoenix.onUnload(() => {
  release?.();
});
