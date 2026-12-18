interface VoiceCall {
  guildId: string | null;
  channelId: string;
  muted: boolean;
  deafened: boolean;
  streaming: boolean;
  video: boolean;
}

interface UserAvatarInfo {
  avatar: string | null;
  discriminator: string | null;
}

interface ChannelMeta {
  name: string | null;
  type: number | null;
}

const MAX_TOOLTIP_AVATARS = 13;
const GREEN = 0xff23a55a;
const RED = 0xfff23f43;

// Fallback SVGs matching Discord's sidebar voice icons when built-in assets are unavailable.
const SPEAKER_SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 3a1 1 0 0 0-1-1h-.06a1 1 0 0 0-.74.32L5.92 7H3a1 1 0 0 0-1 1v8a1 1 0 0 0 1 1h2.92l4.28 4.68a1 1 0 0 0 .74.32H11a1 1 0 0 0 1-1V3Zm3.1 14.3a1 1 0 0 1-.2-1.4A4.98 4.98 0 0 0 16 12a4.98 4.98 0 0 0-1.1-3.9 1 1 0 1 1 1.6-1.2A6.98 6.98 0 0 1 18 12a6.98 6.98 0 0 1-1.5 5.1 1 1 0 0 1-1.4.2Zm3.1 2.4a1 1 0 0 1-.2-1.4A8.96 8.96 0 0 0 20 12c0-2.4-.8-4.6-2-6.3a1 1 0 1 1 1.6-1.2A10.96 10.96 0 0 1 22 12c0 2.9-1 5.6-2.4 7.5a1 1 0 0 1-1.4.2Z"/></svg>';

const MUTED_SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 2a4 4 0 0 0-4 4v5a4 4 0 0 0 6.53 3.1l-1.43-1.43A2 2 0 0 1 10 11V6a2 2 0 0 1 4 0v2.59l2 2V6a4 4 0 0 0-4-4Zm7 9a1 1 0 1 0-2 0 5 5 0 0 1-.46 2.1l1.5 1.5A6.96 6.96 0 0 0 19 11Zm-4.08 6.45-1.5-1.5A5 5 0 0 1 7 11a1 1 0 1 0-2 0 7 7 0 0 0 6 6.92V21H8a1 1 0 1 0 0 2h8a1 1 0 1 0 0-2h-3v-3.08c.68-.1 1.33-.26 1.92-.47ZM3.7 2.3a1 1 0 0 0-1.4 1.4l18 18a1 1 0 0 0 1.4-1.4l-18-18Z"/></svg>';

const DEAFENED_SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 3a9 9 0 0 0-9 9v7a2 2 0 0 0 2 2h2a2 2 0 0 0 2-2v-4a2 2 0 0 0-2-2H5v-1a7 7 0 0 1 11.46-5.38l1.42-1.42A8.96 8.96 0 0 0 12 3Zm8.59 4.59-1.42 1.42A6.96 6.96 0 0 1 19 12v1h-2a2 2 0 0 0-1.72.98l4.57 4.57c.7-.33 1.15-1.03 1.15-1.85v-4.7a8.96 8.96 0 0 0-.41-4.41ZM3.7 2.3a1 1 0 0 0-1.4 1.4l18 18a1 1 0 0 0 1.4-1.4l-18-18Z"/></svg>';

const STREAMING_SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M4 4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h6v2H7a1 1 0 1 0 0 2h10a1 1 0 1 0 0-2h-3v-2h6a2 2 0 0 0 2-2V6a2 2 0 0 0-2-2H4Zm6 4.5 5 3-5 3v-6Z"/></svg>';

const VIDEO_SVG =
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M4 6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-2.2l4.45 2.67A1 1 0 0 0 22 15.61V8.39a1 1 0 0 0-1.55-.86L16 10.2V8a2 2 0 0 0-2-2H4Z"/></svg>';

const calls = new Map<string, VoiceCall>();
const channelMeta = new Map<string, ChannelMeta>();
const guildNames = new Map<string, string>();
const userAvatars = new Map<string, UserAvatarInfo>();
const memberAvatars = new Map<string, string | null>();
const resolvingChannels = new Set<string>();
const resolvingGuilds = new Set<string>();
const resolvingUsers = new Set<string>();
const resolvingMembers = new Set<string>();

let memberDec: Phoenix.Remover | null = null;
let headerDec: Phoenix.Remover | null = null;

const settings = phoenix.settings.define({
  memberList: {
    type: "switch",
    title: "Show in member & DM list",
    description: "Show a clickable voice icon next to users in the member list and DM list",
    default: true,
    onChange() {
      syncDecorations();
    },
  },
  messageHeaders: {
    type: "switch",
    title: "Show in message headers",
    description: "Show a clickable voice icon next to message authors in chat",
    default: true,
    onChange() {
      syncDecorations();
    },
  },
  coloredIcons: {
    type: "switch",
    title: "Color voice status icons",
    description: "Tint icons green/red by voice state instead of using Discord's neutral icon color",
    default: false,
    onChange() {
      invalidateAll();
    },
  },
  iconSize: {
    type: "number",
    title: "Icon size (px)",
    description: "Size of the voice indicator icon in member & DM list (14 to 24 px)",
    default: 16,
    min: 14,
    max: 24,
    onChange() {
      invalidateAll();
    },
  },
});

function asId(val: unknown): string | null {
  if (typeof val === "string" && /^\d+$/.test(val)) return val;
  if (typeof val === "number" && Number.isFinite(val)) return String(val);
  return null;
}

function asBool(val: unknown): boolean {
  return val === true;
}

function asNonEmptyString(val: unknown): string | null {
  return typeof val === "string" && val.trim().length > 0 ? val.trim() : null;
}

function padId(id: string): string {
  return id.padStart(20, "0");
}

function invalidateUser(userId: string): void {
  memberDec?.update?.(userId);
  headerDec?.update?.(userId);
}

function invalidateAll(): void {
  memberDec?.update?.();
  headerDec?.update?.();
}

function invalidateChannelUsers(channelId: string): void {
  for (const [uid, call] of calls) {
    if (call.channelId === channelId) {
      invalidateUser(uid);
    }
  }
}

function invalidateGuildUsers(guildId: string): void {
  for (const [uid, call] of calls) {
    if (call.guildId === guildId) {
      invalidateUser(uid);
    }
  }
}

function defaultAvatarUrl(userId: string, discriminator: string | null): string {
  let index = 0;
  if (discriminator && discriminator !== "0" && /^\d+$/.test(discriminator)) {
    index = Number(discriminator) % 5;
  } else {
    try {
      index = Number((BigInt(userId) >> 22n) % 6n);
    } catch {
      index = 0;
    }
  }
  return `https://cdn.discordapp.com/embed/avatars/${index}.png`;
}

function avatarUrlFor(userId: string, guildId: string | null, channelId: string): string {
  if (guildId) {
    const mKey = `${guildId}:${userId}`;
    const guildHash = memberAvatars.get(mKey);
    if (guildHash) {
      return `https://cdn.discordapp.com/guilds/${guildId}/users/${userId}/avatars/${guildHash}.png?size=64`;
    }
    if (guildHash === undefined) {
      ensureMemberAvatar(guildId, userId, channelId);
    }
  }
  const info = userAvatars.get(userId);
  if (info === undefined) {
    ensureUserAvatar(userId, channelId);
    return defaultAvatarUrl(userId, null);
  }
  if (info.avatar) {
    return `https://cdn.discordapp.com/avatars/${userId}/${info.avatar}.png?size=64`;
  }
  return defaultAvatarUrl(userId, info.discriminator);
}

function ensureChannelMeta(guildId: string | null, channelId: string): void {
  if (channelMeta.has(channelId) || resolvingChannels.has(channelId)) return;
  resolvingChannels.add(channelId);
  const key = `${padId(guildId ?? "0")}:${padId(channelId)}`;
  void phoenix.stores
    .sql<{ name: string | null; type: number | null }>(
      "SELECT json_extract(CAST(v AS TEXT), '$.name') AS name, json_extract(CAST(v AS TEXT), '$.type') AS type FROM channels WHERE k = ? LIMIT 1",
      key,
    )
    .then((rows) => {
      const row = rows[0];
      channelMeta.set(channelId, {
        name: asNonEmptyString(row?.name),
        type: typeof row?.type === "number" ? row.type : null,
      });
      invalidateChannelUsers(channelId);
    })
    .catch(() => {})
    .finally(() => {
      resolvingChannels.delete(channelId);
    });
}

function ensureGuildName(guildId: string): void {
  if (guildNames.has(guildId) || resolvingGuilds.has(guildId)) return;
  resolvingGuilds.add(guildId);
  const key = padId(guildId);
  void phoenix.stores
    .sql<{ name: string | null }>(
      "SELECT coalesce(json_extract(CAST(v AS TEXT), '$.properties.name'), json_extract(CAST(v AS TEXT), '$.name')) AS name FROM guilds WHERE k = ? LIMIT 1",
      key,
    )
    .then((rows) => {
      const name = asNonEmptyString(rows[0]?.name);
      if (name) {
        guildNames.set(guildId, name);
        invalidateGuildUsers(guildId);
      }
    })
    .catch(() => {})
    .finally(() => {
      resolvingGuilds.delete(guildId);
    });
}

function ensureUserAvatar(userId: string, channelId: string): void {
  if (userAvatars.has(userId) || resolvingUsers.has(userId)) return;
  resolvingUsers.add(userId);
  void phoenix.stores
    .sql<{ avatar: string | null; discriminator: string | null }>(
      "SELECT json_extract(CAST(v AS TEXT), '$.avatar') AS avatar, json_extract(CAST(v AS TEXT), '$.discriminator') AS discriminator FROM users WHERE k = ? LIMIT 1",
      padId(userId),
    )
    .then((rows) => {
      const row = rows[0];
      userAvatars.set(userId, {
        avatar: asNonEmptyString(row?.avatar),
        discriminator: asNonEmptyString(row?.discriminator),
      });
      invalidateChannelUsers(channelId);
    })
    .catch(() => {})
    .finally(() => {
      resolvingUsers.delete(userId);
    });
}

function ensureMemberAvatar(guildId: string, userId: string, channelId: string): void {
  const mKey = `${guildId}:${userId}`;
  if (memberAvatars.has(mKey) || resolvingMembers.has(mKey)) return;
  resolvingMembers.add(mKey);
  void phoenix.stores
    .sql<{ avatar: string | null }>(
      "SELECT json_extract(CAST(v AS TEXT), '$.avatar') AS avatar FROM members WHERE k = ? LIMIT 1",
      `${padId(guildId)}:${padId(userId)}`,
    )
    .then((rows) => {
      const hash = asNonEmptyString(rows[0]?.avatar);
      memberAvatars.set(mKey, hash);
      if (hash) invalidateChannelUsers(channelId);
    })
    .catch(() => {})
    .finally(() => {
      resolvingMembers.delete(mKey);
    });
}

function cacheMemberIdentity(
  obj: Record<string, unknown>,
  userId: string,
  guildId: string | null,
): void {
  const member = obj.member as Record<string, unknown> | undefined;
  if (!member || typeof member !== "object") return;
  if (guildId && "avatar" in member) {
    memberAvatars.set(`${guildId}:${userId}`, asNonEmptyString(member.avatar));
  }
  const user = member.user as Record<string, unknown> | undefined;
  if (user && typeof user === "object") {
    const avatar = asNonEmptyString(user.avatar);
    const discriminator = asNonEmptyString(user.discriminator);
    if (avatar !== null || discriminator !== null || !userAvatars.has(userId)) {
      userAvatars.set(userId, { avatar, discriminator });
    }
  }
}

function channelParticipantIds(call: VoiceCall, primaryUserId: string): string[] {
  const others: string[] = [];
  let hasPrimary = false;
  for (const [uid, other] of calls) {
    if (other.channelId !== call.channelId) continue;
    if (uid === primaryUserId) {
      hasPrimary = true;
    } else {
      others.push(uid);
    }
  }
  others.sort();
  return hasPrimary ? [primaryUserId, ...others] : others;
}

function parseCall(state: Record<string, unknown>, fallbackGuild: string | null): VoiceCall | null {
  const channelId = asId(state.channel_id);
  if (!channelId) return null;
  const guildId = asId(state.guild_id) ?? fallbackGuild;
  return {
    guildId,
    channelId,
    muted: asBool(state.self_mute) || asBool(state.mute),
    deafened: asBool(state.self_deaf) || asBool(state.deaf),
    streaming: asBool(state.self_stream),
    video: asBool(state.self_video),
  };
}

function callsEqual(a: VoiceCall | undefined, b: VoiceCall | null): boolean {
  if (!a && !b) return true;
  if (!a || !b) return false;
  return (
    a.guildId === b.guildId &&
    a.channelId === b.channelId &&
    a.muted === b.muted &&
    a.deafened === b.deafened &&
    a.streaming === b.streaming &&
    a.video === b.video
  );
}

function track(userId: string, next: VoiceCall | null): void {
  const prev = calls.get(userId);
  if (callsEqual(prev, next)) return;
  const oldChannel = prev?.channelId ?? null;
  if (next) {
    calls.set(userId, next);
    ensureChannelMeta(next.guildId, next.channelId);
    if (next.guildId) ensureGuildName(next.guildId);
    ensureUserAvatar(userId, next.channelId);
    if (next.guildId) ensureMemberAvatar(next.guildId, userId, next.channelId);
  } else {
    calls.delete(userId);
  }
  invalidateUser(userId);
  if (oldChannel && oldChannel !== next?.channelId) {
    invalidateChannelUsers(oldChannel);
  }
  if (next && oldChannel !== next.channelId) {
    invalidateChannelUsers(next.channelId);
  }
}

function clearMatching(predicate: (call: VoiceCall) => boolean): void {
  const gone: string[] = [];
  for (const [uid, call] of calls) {
    if (predicate(call)) gone.push(uid);
  }
  for (const uid of gone) {
    track(uid, null);
  }
}

function cacheGuildMetadata(obj: Record<string, unknown>, guildId: string): void {
  const props = obj.properties as Record<string, unknown> | undefined;
  const name = asNonEmptyString(props?.name) ?? asNonEmptyString(obj.name);
  if (name) guildNames.set(guildId, name);
  const channels = obj.channels;
  if (Array.isArray(channels)) {
    for (const ch of channels) {
      if (!ch || typeof ch !== "object") continue;
      const rec = ch as Record<string, unknown>;
      const cid = asId(rec.id);
      const cname = asNonEmptyString(rec.name);
      const ctype = typeof rec.type === "number" ? rec.type : null;
      if (cid && (cname || ctype !== null)) {
        channelMeta.set(cid, { name: cname, type: ctype });
      }
    }
  }
}

function readVoiceTree(value: unknown, fallbackGuild: string | null): void {
  if (Array.isArray(value)) {
    for (const item of value) readVoiceTree(item, fallbackGuild);
    return;
  }
  if (!value || typeof value !== "object") return;
  const obj = value as Record<string, unknown>;
  const guildId = asId(obj.guild_id) ?? asId(obj.id) ?? fallbackGuild;

  if (guildId && (obj.properties || obj.channels || typeof obj.name === "string")) {
    cacheGuildMetadata(obj, guildId);
  }

  const userId = asId(obj.user_id);
  if (userId) {
    cacheMemberIdentity(obj, userId, guildId);
    track(userId, parseCall(obj, guildId));
  }
  if (Array.isArray(obj.voice_states)) {
    readVoiceTree(obj.voice_states, guildId);
  }
  if (Array.isArray(obj.guilds)) {
    readVoiceTree(obj.guilds, null);
  }
}

function buildTooltip(
  userId: string,
  call: VoiceCall,
): { fallback: string; rich: Phoenix.RenderedRichTooltip } {
  const meta = channelMeta.get(call.channelId);
  const gName = call.guildId ? guildNames.get(call.guildId) ?? undefined : undefined;
  const isGroupCall = !call.guildId && meta?.type === 3;

  const title = call.guildId
    ? "In Voice Chat"
    : isGroupCall
      ? "In a Group Call"
      : "In a DM Call";

  let subtitle: string | undefined;
  if (call.guildId) {
    subtitle = meta?.name ? `#${meta.name}` : "Voice Channel";
  } else if (meta?.name) {
    subtitle = meta.name;
  }

  const participantIds = channelParticipantIds(call, userId);
  const shown = participantIds.slice(0, MAX_TOOLTIP_AVATARS);
  const avatars = shown.map((uid) => avatarUrlFor(uid, call.guildId, call.channelId));
  const extraCount = Math.max(0, participantIds.length - shown.length);

  const fallback = subtitle
    ? gName
      ? `${title} · ${subtitle} (${gName})`
      : `${title} · ${subtitle}`
    : title;

  return {
    fallback,
    rich: {
      title,
      subtitle,
      context: gName,
      iconAsset: "icons/VoiceNormal.svg",
      avatars,
      extraCount,
    },
  };
}

function pickAppearance(call: VoiceCall): {
  asset: string;
  svg: string;
  tint: number;
  fallback: string;
} {
  if (call.deafened) {
    return {
      asset: "icons/HeadphonesSlash.svg",
      svg: DEAFENED_SVG,
      tint: RED,
      fallback: "\u{1F507}",
    };
  }
  if (call.muted) {
    return {
      asset: "icons/MicrophoneSlash.svg",
      svg: MUTED_SVG,
      tint: RED,
      fallback: "\u{1F507}",
    };
  }
  if (call.streaming) {
    return {
      asset: "icons/ScreenStream.svg",
      svg: STREAMING_SVG,
      tint: GREEN,
      fallback: "\u{1F4FA}",
    };
  }
  if (call.video) {
    return {
      asset: "icons/Video.svg",
      svg: VIDEO_SVG,
      tint: GREEN,
      fallback: "\u{1F4F9}",
    };
  }
  return {
    asset: "icons/VoiceNormal.svg",
    svg: SPEAKER_SVG,
    tint: GREEN,
    fallback: "\u{1F50A}",
  };
}

function renderIndicator(userId: string, surface: "m" | "h"): Phoenix.Rendered {
  const call = calls.get(userId);
  if (!call) return null;
  ensureChannelMeta(call.guildId, call.channelId);
  if (call.guildId) ensureGuildName(call.guildId);

  const { asset, svg, tint, fallback } = pickAppearance(call);
  const baseSize = Math.max(14, Math.min(24, Math.round(settings.iconSize || 16)));
  const size = surface === "h" ? Math.min(24, baseSize + 2) : baseSize;
  const color = settings.coloredIcons ? tint : undefined;
  const { fallback: tooltip, rich: richTooltip } = buildTooltip(userId, call);

  return {
    text: fallback,
    ...(color !== undefined ? { color } : {}),
    icons: [
      {
        id: `${surface}:${userId}`,
        asset,
        svg,
        ...(color !== undefined ? { color } : {}),
        size,
        tooltip,
        richTooltip,
        voiceJoin: {
          guildId: call.guildId,
          channelId: call.channelId,
        },
      },
    ],
  };
}

function syncDecorations(): void {
  if (settings.memberList && !memberDec) {
    memberDec =
      phoenix.ui.addMemberDecoration?.({
        priority: 5,
        render: ({ userId }) => renderIndicator(userId, "m"),
      }) ?? null;
  } else if (!settings.memberList && memberDec) {
    memberDec();
    memberDec = null;
  }

  if (settings.messageHeaders && !headerDec) {
    headerDec =
      phoenix.ui.addMessageHeaderDecoration?.({
        priority: 5,
        render: ({ userId }) => renderIndicator(userId, "h"),
      }) ?? null;
  } else if (!settings.messageHeaders && headerDec) {
    headerDec();
    headerDec = null;
  }
}

function listenGateway(name: string, fn: (payload: unknown) => void): void {
  const gw = phoenix.gateway as unknown as Record<string, unknown>;
  const sig = gw[name];
  if (!sig) return;
  phoenix.on(sig as never, fn as never);
}

listenGateway("voiceStateUpdate", (payload) => readVoiceTree(payload, null));
listenGateway("voiceStateUpdateBatch", (payload) => readVoiceTree(payload, null));
listenGateway("guildCreate", (payload) => readVoiceTree(payload, null));
listenGateway("initialGuild", (payload) => readVoiceTree(payload, null));
listenGateway("callCreate", (payload) => readVoiceTree(payload, null));
listenGateway("callUpdate", (payload) => readVoiceTree(payload, null));
listenGateway("readySupplemental", (payload) => {
  clearMatching((c) => c.guildId !== null);
  readVoiceTree(payload, null);
});
listenGateway("passiveUpdateV2", (payload) => {
  if (!payload || typeof payload !== "object") return;
  const obj = payload as Record<string, unknown>;
  const guildId = asId(obj.guild_id);
  if (!guildId) return;
  if (Array.isArray(obj.updated_voice_states)) {
    for (const vs of obj.updated_voice_states) {
      if (!vs || typeof vs !== "object") continue;
      const rec = vs as Record<string, unknown>;
      const uid = asId(rec.user_id);
      if (uid) {
        cacheMemberIdentity(rec, uid, guildId);
        track(uid, parseCall(rec, guildId));
      }
    }
  }
  if (Array.isArray(obj.removed_voice_states)) {
    for (const rawUid of obj.removed_voice_states) {
      const uid = asId(rawUid);
      if (uid && calls.get(uid)?.guildId === guildId) {
        track(uid, null);
      }
    }
  }
});
listenGateway("guildDelete", (payload) => {
  if (!payload || typeof payload !== "object") return;
  const obj = payload as Record<string, unknown>;
  if (obj.unavailable === true) return;
  const guildId = asId(obj.id);
  if (guildId) clearMatching((c) => c.guildId === guildId);
});
listenGateway("callDelete", (payload) => {
  if (!payload || typeof payload !== "object") return;
  const obj = payload as Record<string, unknown>;
  if (obj.unavailable === true) return;
  const channelId = asId(obj.channel_id);
  if (channelId) clearMatching((c) => c.channelId === channelId);
});

syncDecorations();

phoenix.onUnload(() => {
  memberDec?.();
  memberDec = null;
  headerDec?.();
  headerDec = null;
  calls.clear();
});
