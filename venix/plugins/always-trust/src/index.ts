let release: Phoenix.Remover | null = null;

function sync(): void {
  release?.();
  release = null;
  if (!phoenix.ui.setAlwaysTrust) {
    phoenix.log.warn("always-trust: setAlwaysTrust is unavailable on this Sunbird runtime");
    return;
  }
  if (settings.domain || settings.protocol) {
    release = phoenix.ui.setAlwaysTrust({
      domain: settings.domain,
      protocol: settings.protocol,
    });
  }
}

const settings = phoenix.settings.define({
  domain: {
    type: "switch",
    title: "Trust website domains",
    description: "Skip the 'Leaving Discord / Trust this domain' modal for http/https links",
    default: true,
    onChange() {
      sync();
    },
  },
  protocol: {
    type: "switch",
    title: "Trust custom protocols",
    description: "Skip confirmation when opening app protocol links (e.g. steam://, vscode://)",
    default: true,
    onChange() {
      sync();
    },
  },
});

sync();

phoenix.onUnload(() => {
  release?.();
  release = null;
});
