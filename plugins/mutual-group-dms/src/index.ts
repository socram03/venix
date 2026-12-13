import {
  padSnowflake,
  parseCompositeKey,
  parseJson,
  unpadSnowflake,
} from "../../../shared/cache";

const GROUP_DM_TYPE = 3;

interface GroupDmRow {
  k: string;
  name: string | null;
  recipient_ids: string | null;
  recipients: string | null;
  icon: string | null;
}

interface UserNameRow {
  k: string;
  username: string | null;
  global_name: string | null;
}

interface MutualGroup {
  channelId: string;
  name: string;
  memberCount: number;
  memberNames: string[];
  iconUrl?: string;
}

const settings = phoenix.settings.define({
  showSection: {
    type: "switch",
    title: "Show summary on profile",
    description: "Display mutual group DMs directly on the main profile tab",
    default: true,
  },
  showTab: {
    type: "switch",
    title: "Show Mutual Groups tab",
    description: "Add a Mutual Groups tab with quick Open and Copy Link actions",
    default: true,
  },
});

function extractRecipientIds(row: GroupDmRow): string[] {
  const ids = parseJson<unknown>(row.recipient_ids);
  if (Array.isArray(ids)) {
    return ids.filter((id): id is string => typeof id === "string");
  }
  const recipients = parseJson<unknown>(row.recipients);
  if (Array.isArray(recipients)) {
    const out: string[] = [];
    for (const item of recipients) {
      if (item && typeof item === "object" && typeof (item as { id?: unknown }).id === "string") {
        out.push((item as { id: string }).id);
      }
    }
    return out;
  }
  return [];
}

async function resolveUserNames(userIds: string[]): Promise<Map<string, string>> {
  const names = new Map<string, string>();
  const unique = [...new Set(userIds)];
  if (unique.length === 0) return names;

  const CHUNK_SIZE = 400;
  for (let i = 0; i < unique.length; i += CHUNK_SIZE) {
    const chunk = unique.slice(i, i + CHUNK_SIZE);
    const placeholders = chunk.map(() => "?").join(",");
    const keys = chunk.map(padSnowflake);

    try {
      const rows = await phoenix.stores.sql<UserNameRow>(
        `SELECT k, json_extract(CAST(v AS TEXT), '$.username') AS username, json_extract(CAST(v AS TEXT), '$.global_name') AS global_name FROM users WHERE k IN (${placeholders})`,
        ...keys,
      );
      for (const row of rows) {
        if (typeof row.k !== "string") continue;
        const id = unpadSnowflake(row.k);
        const display = row.global_name || row.username;
        if (display) names.set(id, display);
      }
    } catch (err) {
      phoenix.log.warn("mutual-group-dms: failed to resolve user names:", err);
    }
  }
  return names;
}

async function findMutualGroups(
  targetUserId: string,
  currentUserId: string | null,
): Promise<MutualGroup[]> {
  if (currentUserId && targetUserId === currentUserId) return [];

  let rows: GroupDmRow[];
  try {
    rows = await phoenix.stores.sql<GroupDmRow>(
      `SELECT k,
              json_extract(CAST(v AS TEXT), '$.name') AS name,
              json_extract(CAST(v AS TEXT), '$.recipient_ids') AS recipient_ids,
              json_extract(CAST(v AS TEXT), '$.recipients') AS recipients,
              json_extract(CAST(v AS TEXT), '$.icon') AS icon
       FROM channels
       WHERE json_extract(CAST(v AS TEXT), '$.type') = ${GROUP_DM_TYPE}`,
    );
  } catch (err) {
    phoenix.log.warn("mutual-group-dms: failed to query group DMs:", err);
    return [];
  }

  const matched: {
    channelId: string;
    rawName: string | null;
    recipientIds: string[];
    icon: string | null;
  }[] = [];
  const allMemberIds: string[] = [];

  for (const row of rows) {
    if (typeof row.k !== "string") continue;
    const recipientIds = extractRecipientIds(row);
    if (!recipientIds.includes(targetUserId)) continue;

    const parsed = parseCompositeKey(row.k);
    const channelId = parsed ? parsed[1] : unpadSnowflake(row.k);
    matched.push({
      channelId,
      rawName: typeof row.name === "string" && row.name.trim() ? row.name.trim() : null,
      recipientIds,
      icon: typeof row.icon === "string" && row.icon.length > 0 ? row.icon : null,
    });
    allMemberIds.push(...recipientIds);
  }

  if (matched.length === 0) return [];

  const namesById = await resolveUserNames(allMemberIds);

  return matched
    .map((group): MutualGroup => {
      const memberNames = group.recipientIds.map(
        (id) => namesById.get(id) ?? id,
      );
      const fallbackName =
        memberNames.length > 0 ? memberNames.join(", ") : `Group ${group.channelId}`;
      const memberCount =
        currentUserId && !group.recipientIds.includes(currentUserId)
          ? group.recipientIds.length + 1
          : group.recipientIds.length;
      const iconUrl = group.icon
        ? `https://cdn.discordapp.com/channel-icons/${group.channelId}/${group.icon}.png?size=128`
        : undefined;

      return {
        channelId: group.channelId,
        name: group.rawName ?? fallbackName,
        memberCount,
        memberNames,
        iconUrl,
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}

const removeSection = phoenix.ui.addProfileSection({
  title: "Mutual Group DMs",
  priority: 16,
  async render(ctx) {
    if (!settings.showSection || !ctx.userId) return null;
    const groups = await findMutualGroups(ctx.userId, ctx.currentUserId);
    if (groups.length === 0) return null;
    return groups.map((g) => `${g.name} (${g.memberCount})`).join("\n");
  },
});

const removeTab = phoenix.ui.addProfileTab({
  title: "Mutual Groups",
  priority: 16,
  async render(ctx) {
    if (!settings.showTab || !ctx.userId) return [];
    const groups = await findMutualGroups(ctx.userId, ctx.currentUserId);
    if (groups.length === 0) {
      return [{ type: "text", text: "No mutual group DMs." }];
    }

    return groups.map((group): Phoenix.ProfileBlock => {
      const actions: Phoenix.ProfileAction[] = [];

      if (phoenix.ui.openUrl) {
        actions.push({
          label: "Open",
          onPress() {
            phoenix.ui.openUrl?.(`discord://-/channels/@me/${group.channelId}`);
          },
        });
      }

      actions.push({
        label: "Copy Link",
        onPress() {
          phoenix.ui.copy(`https://discord.com/channels/@me/${group.channelId}`);
          phoenix.ui.toast(`Copied link to ${group.name}`);
        },
      });

      return {
        type: "entry",
        avatar: group.iconUrl,
        title: group.name,
        subtitle: `${group.memberCount} members`,
        text: group.memberNames.join(", "),
        actions,
      };
    });
  },
});

phoenix.onUnload(() => {
  removeSection();
  removeTab();
});
