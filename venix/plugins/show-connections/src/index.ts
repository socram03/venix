import { LruCache } from "../../../shared/cache";

const PROFILE_CACHE_LIMIT = 300;
const PROFILE_TTL_MS = 5 * 60_000;
const PROFILE_PATH_RE = /^\/users\/(\d{17,20})\/profile(?:\?|$)/;

interface ConnectedAccount {
  type: string;
  id: string;
  name: string;
  verified?: boolean;
}

interface ProfileResponse {
  connected_accounts?: ConnectedAccount[];
}

interface CachedConnections {
  accounts: ConnectedAccount[];
  expiresAt: number;
}

interface PlatformMeta {
  label: string;
  url?: (account: ConnectedAccount) => string | null;
}

const PLATFORMS: Record<string, PlatformMeta> = {
  github: {
    label: "GitHub",
    url: (a) => `https://github.com/${encodeURIComponent(a.name)}`,
  },
  twitter: {
    label: "X / Twitter",
    url: (a) => `https://x.com/${encodeURIComponent(a.name)}`,
  },
  spotify: {
    label: "Spotify",
    url: (a) => `https://open.spotify.com/user/${encodeURIComponent(a.id)}`,
  },
  steam: {
    label: "Steam",
    url: (a) => `https://steamcommunity.com/profiles/${encodeURIComponent(a.id)}`,
  },
  twitch: {
    label: "Twitch",
    url: (a) => `https://twitch.tv/${encodeURIComponent(a.name)}`,
  },
  youtube: {
    label: "YouTube",
    url: (a) => `https://www.youtube.com/channel/${encodeURIComponent(a.id)}`,
  },
  reddit: {
    label: "Reddit",
    url: (a) => `https://www.reddit.com/u/${encodeURIComponent(a.name)}`,
  },
  tiktok: {
    label: "TikTok",
    url: (a) => `https://www.tiktok.com/@${encodeURIComponent(a.name)}`,
  },
  instagram: {
    label: "Instagram",
    url: (a) => `https://www.instagram.com/${encodeURIComponent(a.name)}`,
  },
  bluesky: {
    label: "Bluesky",
    url: (a) => `https://bsky.app/profile/${encodeURIComponent(a.name)}`,
  },
  domain: {
    label: "Website",
    url: (a) => `https://${a.id}`,
  },
  facebook: {
    label: "Facebook",
    url: (a) => `https://www.facebook.com/${encodeURIComponent(a.id)}`,
  },
  ebay: {
    label: "eBay",
    url: (a) => `https://www.ebay.com/usr/${encodeURIComponent(a.name)}`,
  },
  roblox: {
    label: "Roblox",
    url: (a) => `https://www.roblox.com/users/${encodeURIComponent(a.id)}/profile`,
  },
  playstation: { label: "PlayStation" },
  xbox: { label: "Xbox" },
  battlenet: { label: "Battle.net" },
  epicgames: { label: "Epic Games" },
  leagueoflegends: { label: "League of Legends" },
  riotgames: { label: "Riot Games" },
  paypal: { label: "PayPal" },
  crunchyroll: { label: "Crunchyroll" },
  bungie: { label: "Bungie.net" },
  "amazon-music": { label: "Amazon Music" },
};

const settings = phoenix.settings.define({
  showSection: {
    type: "switch",
    title: "Show compact summary on profile",
    description: "Display a Connections summary section on the main profile tab",
    default: true,
  },
  showTab: {
    type: "switch",
    title: "Show Connections tab",
    description: "Add a Connections tab with open and copy buttons for each account",
    default: true,
  },
});

const cache = new LruCache<string, CachedConnections>(PROFILE_CACHE_LIMIT);
const inFlight = new Map<string, Promise<ConnectedAccount[]>>();

function platformLabel(type: string): string {
  const known = PLATFORMS[type];
  if (known) return known.label;
  return type.charAt(0).toUpperCase() + type.slice(1);
}

function connectionUrl(account: ConnectedAccount): string | null {
  const url = PLATFORMS[account.type]?.url?.(account) ?? null;
  if (!url) return null;
  return url.startsWith("https://") || url.startsWith("http://") ? url : null;
}

function storeConnections(userId: string, accounts: ConnectedAccount[]): void {
  cache.set(userId, {
    accounts,
    expiresAt: Date.now() + PROFILE_TTL_MS,
  });
}

async function getConnections(userId: string): Promise<ConnectedAccount[]> {
  const cached = cache.get(userId);
  if (cached && cached.expiresAt > Date.now()) {
    return cached.accounts;
  }

  const running = inFlight.get(userId);
  if (running) return running;

  const task = (async (): Promise<ConnectedAccount[]> => {
    try {
      const res = await phoenix.discord.get(
        `/users/${userId}/profile?with_mutual_guilds=false&with_mutual_friends_count=false`,
      );
      if (!res.ok) return [];
      const data = res.json<ProfileResponse | null>();
      const accounts = Array.isArray(data?.connected_accounts)
        ? data.connected_accounts
        : [];
      storeConnections(userId, accounts);
      return accounts;
    } catch (err) {
      phoenix.log.warn("show-connections: failed to fetch profile:", err);
      return [];
    }
  })();

  inFlight.set(userId, task);
  try {
    return await task;
  } finally {
    inFlight.delete(userId);
  }
}

const removeResponseHook = phoenix.discord.onResponse(
  { method: "GET", pathSuffix: "/profile" },
  (res) => {
    if (res.status !== 200) return;
    const match = PROFILE_PATH_RE.exec(res.path);
    const userId = match?.[1];
    if (!userId) return;

    const data = res.json<ProfileResponse | null>();
    if (!Array.isArray(data?.connected_accounts)) return;
    storeConnections(userId, data.connected_accounts);
  },
);

const removeSection = phoenix.ui.addProfileSection({
  title: "Connections",
  priority: 15,
  async render(ctx) {
    if (!settings.showSection || !ctx.userId) return null;
    const accounts = await getConnections(ctx.userId);
    if (accounts.length === 0) return null;

    const lines = accounts.map((acc) => {
      const badge = acc.verified ? " ✓" : "";
      return `${platformLabel(acc.type)}: ${acc.name}${badge}`;
    });
    return lines.join("\n");
  },
});

const removeTab = phoenix.ui.addProfileTab({
  title: "Connections",
  priority: 15,
  async render(ctx) {
    if (!settings.showTab || !ctx.userId) return [];
    const accounts = await getConnections(ctx.userId);
    if (accounts.length === 0) {
      return [{ type: "text", text: "No public connections." }];
    }

    return accounts.map((acc): Phoenix.ProfileBlock => {
      const url = connectionUrl(acc);
      const actions: Phoenix.ProfileAction[] = [];

      if (url && phoenix.ui.openUrl) {
        actions.push({
          label: "Open",
          onPress() {
            phoenix.ui.openUrl?.(url);
          },
        });
      }

      actions.push({
        label: url ? "Copy URL" : "Copy Name",
        onPress() {
          phoenix.ui.copy(url ?? acc.name);
          phoenix.ui.toast(`Copied ${platformLabel(acc.type)}`);
        },
      });

      return {
        type: "entry",
        title: `${platformLabel(acc.type)} — ${acc.name}`,
        subtitle: acc.verified ? "Verified" : undefined,
        text: url ?? acc.name,
        actions,
      };
    });
  },
});

phoenix.onAccountSwitch(() => {
  cache.clear();
  inFlight.clear();
});

phoenix.onUnload(() => {
  removeResponseHook();
  removeSection();
  removeTab();
  cache.clear();
  inFlight.clear();
});
