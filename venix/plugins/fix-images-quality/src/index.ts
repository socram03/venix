const MESSAGES_PATH_RE = /^\/channels\/\d{17,20}\/messages(?:\?|$)/;
const MEDIA_PROXY_PREFIX = "https://media.discordapp.net/";
const IMAGE_EXT_RE = /\.(?:png|jpe?g|webp|avif)(?:$|\?)/i;

let releaseNativeQuality: Phoenix.Remover | null = null;

function syncNativeQuality(): void {
  releaseNativeQuality?.();
  releaseNativeQuality = null;
  if (!phoenix.ui.setLosslessMedia) return;
  if (settings.originalImagesInChat) {
    releaseNativeQuality = phoenix.ui.setLosslessMedia("original");
  } else if (settings.losslessProxy) {
    releaseNativeQuality = phoenix.ui.setLosslessMedia("lossless");
  }
}

const settings = phoenix.settings.define({
  originalImagesInChat: {
    type: "switch",
    title: "Load original CDN images in chat",
    description:
      "Replace media.discordapp.net proxy URLs with original cdn.discordapp.com URLs for still images",
    default: false,
    onChange() {
      syncNativeQuality();
    },
  },
  losslessProxy: {
    type: "switch",
    title: "Force lossless proxy quality",
    description: "Add quality=lossless to media.discordapp.net image proxy URLs",
    default: true,
    onChange() {
      syncNativeQuality();
    },
  },
});

syncNativeQuality();

function isStillImage(url: string, contentType?: string): boolean {
  if (contentType) {
    const lower = contentType.toLowerCase();
    if (lower === "image/gif") return false;
    return lower.startsWith("image/");
  }
  return IMAGE_EXT_RE.test(url);
}

function setQueryParam(url: string, key: string, value: string): string {
  const hashIdx = url.indexOf("#");
  const base = hashIdx >= 0 ? url.slice(0, hashIdx) : url;
  const hash = hashIdx >= 0 ? url.slice(hashIdx) : "";
  const qIdx = base.indexOf("?");
  if (qIdx < 0) {
    return `${base}?${key}=${value}${hash}`;
  }
  const path = base.slice(0, qIdx);
  const query = base.slice(qIdx + 1);
  const parts = query.split("&").filter((p) => p.length > 0);
  let replaced = false;
  for (let i = 0; i < parts.length; i++) {
    const part = parts[i]!;
    const eq = part.indexOf("=");
    const name = eq >= 0 ? part.slice(0, eq) : part;
    if (name === key) {
      parts[i] = `${key}=${value}`;
      replaced = true;
    }
  }
  if (!replaced) {
    parts.push(`${key}=${value}`);
  }
  return `${path}?${parts.join("&")}${hash}`;
}

function upgradeMediaUrl(
  proxyUrl: string | undefined,
  originalUrl: string | undefined,
  contentType?: string,
): string | null {
  if (!proxyUrl || !proxyUrl.startsWith(MEDIA_PROXY_PREFIX)) return null;
  if (!isStillImage(originalUrl ?? proxyUrl, contentType)) return null;

  if (
    settings.originalImagesInChat &&
    originalUrl &&
    originalUrl.startsWith("https://cdn.discordapp.com/")
  ) {
    return originalUrl;
  }

  if (settings.losslessProxy) {
    const upgraded = setQueryParam(proxyUrl, "quality", "lossless");
    return upgraded !== proxyUrl ? upgraded : null;
  }

  return null;
}

function rewriteMessage(msg: Phoenix.Message): boolean {
  let changed = false;

  if (Array.isArray(msg.attachments)) {
    for (const att of msg.attachments) {
      const next = upgradeMediaUrl(att.proxy_url, att.url, att.content_type);
      if (next) {
        att.proxy_url = next;
        changed = true;
      }
    }
  }

  if (Array.isArray(msg.embeds)) {
    for (const embed of msg.embeds) {
      if (embed.image) {
        const next = upgradeMediaUrl(embed.image.proxy_url, embed.image.url);
        if (next) {
          embed.image.proxy_url = next;
          changed = true;
        }
      }
      if (embed.thumbnail) {
        const next = upgradeMediaUrl(embed.thumbnail.proxy_url, embed.thumbnail.url);
        if (next) {
          embed.thumbnail.proxy_url = next;
          changed = true;
        }
      }
    }
  }

  return changed;
}

const removeResponseHook = phoenix.discord.onResponse(
  { method: "GET", pathSuffix: "/messages" },
  (res) => {
    if (res.status !== 200 || !MESSAGES_PATH_RE.test(res.path)) return undefined;
    const parsed = res.json<unknown>();
    if (!Array.isArray(parsed)) return undefined;

    let mutated = false;
    for (const item of parsed) {
      if (item && typeof item === "object" && rewriteMessage(item as Phoenix.Message)) {
        mutated = true;
      }
    }
    return mutated ? { body: parsed } : undefined;
  },
);

if (phoenix.gateway.messageCreate) {
  phoenix.hook(phoenix.gateway.messageCreate, {
    before(msg) {
      if (rewriteMessage(msg)) return msg;
      return undefined;
    },
  });
}

if (phoenix.gateway.messageUpdate) {
  phoenix.hook(phoenix.gateway.messageUpdate, {
    before(msg) {
      if (rewriteMessage(msg)) return msg;
      return undefined;
    },
  });
}

phoenix.onUnload(() => {
  releaseNativeQuality?.();
  releaseNativeQuality = null;
  removeResponseHook();
});
