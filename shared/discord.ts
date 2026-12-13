export interface ParsedMessageLink {
  url: string;
  guildId: string | null;
  channelId: string;
  messageId: string;
}

const MESSAGE_LINK_RE =
  /https?:\/\/(?:(?:ptb|canary)\.)?discord(?:app)?\.com\/channels\/(@me|\d{17,20})\/(\d{17,20})\/(\d{17,20})(?=[^\d]|$)/g;

const DISCORD_EPOCH_MS = 1_420_070_400_000n;

export function extractMessageLinks(content: string): ParsedMessageLink[] {
  const results: ParsedMessageLink[] = [];
  const seen = new Set<string>();
  MESSAGE_LINK_RE.lastIndex = 0;

  let match: RegExpExecArray | null;
  while ((match = MESSAGE_LINK_RE.exec(content)) !== null) {
    const [url, rawGuild, channelId, messageId] = match;
    if (!channelId || !messageId) continue;
    const dedupKey = `${channelId}:${messageId}`;
    if (seen.has(dedupKey)) continue;
    seen.add(dedupKey);
    results.push({
      url,
      guildId: rawGuild === "@me" ? null : (rawGuild ?? null),
      channelId,
      messageId,
    });
  }

  return results;
}

export function formatDisplayName(
  user: Pick<Phoenix.User, "username" | "global_name">,
  nick?: string | null,
): string {
  return nick || user.global_name || user.username;
}

export function truncateText(text: string, maxChars: number): string {
  if (text.length <= maxChars) return text;
  if (maxChars <= 1) return "…";
  return `${text.slice(0, maxChars - 1).trimEnd()}…`;
}

export function snowflakeToUnixSeconds(id: string): number | null {
  if (!/^\d{17,20}$/.test(id)) return null;
  try {
    const ms = (BigInt(id) >> 22n) + DISCORD_EPOCH_MS;
    return Math.floor(Number(ms) / 1000);
  } catch {
    return null;
  }
}

export function parseCsvIds(raw: string): Set<string> {
  const ids = new Set<string>();
  for (const part of raw.split(/[\s,]+/)) {
    const trimmed = part.trim();
    if (/^\d{17,20}$/.test(trimmed)) ids.add(trimmed);
  }
  return ids;
}
