import { describe, expect, test } from "bun:test";
import { withMenuIcon } from "../shared/menu";
import {
  loadBuiltPlugin,
  readExternalIndex,
  sha256File,
} from "./harness";

const EXPECTED_PLUGINS = [
  "always-trust",
  "better-upload-button",
  "copy-user-urls",
  "favorite-emoji-first",
  "fix-images-quality",
  "fix-notification-badge",
  "force-owner-crown",
  "message-link-embeds",
  "message-logger",
  "mutual-group-dms",
  "no-screenshare-preview",
  "preview-message",
  "quick-reply",
  "read-all",
  "shiki-codeblocks",
  "show-connections",
  "valid-reply",
  "voice-indicator",
];

function pad(id: string): string {
  return id.padStart(20, "0");
}

describe("build artifacts & Sunbird repository index", () => {
  test("external.json lists every plugin with matching sha256", () => {
    const index = readExternalIndex();
    expect(index.map((entry) => entry.name)).toEqual(EXPECTED_PLUGINS);
    for (const entry of index) {
      expect(entry.url).toBe(`${entry.name}.js`);
      expect(entry.sha256).toBe(sha256File(entry.name));
      expect(entry.description.length).toBeGreaterThan(5);
      expect(entry.version).toMatch(/^\d+\.\d+\.\d+$/);
    }
  });
});

describe("Venix menu icons", () => {
  test("keeps the plugin's icon and leaves submenu rows alone", () => {
    const custom = { label: "Copy", icon: "res://ic_mana_link" };
    expect(withMenuIcon(custom, "windows")).toEqual(custom);
    const submenu = { label: "More", children: [{ label: "Copy", onPress() {} }] };
    expect(withMenuIcon(submenu, "windows")).toEqual({
      ...submenu,
      icon: "res://ic_venix",
    });
    expect(withMenuIcon(submenu, "android")).toBe(submenu);
    expect(withMenuIcon(submenu, "ios")).toBe(submenu);
  });
});

describe("copy-user-urls", () => {
  test("copies formatted user URL and respects angleBrackets toggle", () => {
    const h = loadBuiltPlugin("copy-user-urls");
    expect(h.banner.platform).toEqual(["desktop"]);
    expect(h.banner.permissions.size).toBe(0);
    expect(h.menuActions).toHaveLength(1);

    const action = h.menuActions[0]!;
    expect(action.target).toBe("user");
    expect(action.icon).toBe("res://ic_venix");

    action.onPress?.({
      target: "user",
      id: "123456789012345678",
      userId: "123456789012345678",
      currentUserId: "999999999999999999",
    });
    expect(h.copied).toEqual(["<https://discord.com/users/123456789012345678>"]);
    expect(h.toasts).toEqual([]);

    h.settingsValues.angleBrackets = false;
    h.settingsValues.showToast = true;
    action.onPress?.({
      target: "user",
      id: "123456789012345678",
      currentUserId: null,
    });
    expect(h.copied[1]).toBe("https://discord.com/users/123456789012345678");
    expect(h.toasts).toEqual(["Copied user URL"]);

    h.unload();
    expect(h.menuActions).toHaveLength(0);
  });
});

describe("force-owner-crown", () => {
  test("shows crown only for active guild owner and switches cleanly across guilds", async () => {
    const h = loadBuiltPlugin("force-owner-crown");
    const guildA = "100000000000000001";
    const guildB = "100000000000000002";
    const ownerA = "200000000000000001";
    const ownerB = "200000000000000002";
    const chanA = "300000000000000001";
    const dmChan = "300000000000000099";

    h.emitGateway("guildCreate", { id: guildA, properties: { owner_id: ownerA } });
    h.emitGateway("guildCreate", { id: guildB, owner_id: ownerB });
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad(guildA)}:${pad(chanA)}`,
      JSON.stringify({ id: chanA, type: 0 }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad("0")}:${pad(dmChan)}`,
      JSON.stringify({ id: dmChan, type: 1 }),
    ]);

    const memberDeco = h.memberDecorations[0]!;
    const headerAcc = h.messageAccessories[0]!;

    // No active guild yet: nobody gets crowned.
    expect(memberDeco.options.render({ userId: ownerA })).toBeNull();

    // Open a message in guild A (without guild_id on message -> resolved via SQLite).
    await headerAcc.options.render({
      channelId: chanA,
      currentUserId: "999",
      messageId: "500000000000000001",
      reply: () => "",
    });

    const renderedA = memberDeco.options.render({ userId: ownerA });
    expect(renderedA).toBeTruthy();
    expect(memberDeco.options.render({ userId: ownerB })).toBeNull();
    expect(memberDeco.updates).toContain(ownerA);

    // Switch to guild B via gateway guild_id on message.
    await headerAcc.options.render({
      channelId: "300000000000000002",
      currentUserId: "999",
      messageId: "500000000000000002",
      message: {
        id: "500000000000000002",
        channel_id: "300000000000000002",
        guild_id: guildB,
      } as unknown as Phoenix.Message,
      reply: () => "",
    });
    expect(memberDeco.options.render({ userId: ownerA })).toBeNull();
    expect(memberDeco.options.render({ userId: ownerB })).toBeTruthy();

    // Switch to DM: no crown shown.
    await headerAcc.options.render({
      channelId: dmChan,
      currentUserId: "999",
      messageId: "500000000000000003",
      reply: () => "",
    });
    expect(memberDeco.options.render({ userId: ownerB })).toBeNull();

    h.unload();
  });
});

describe("preview-message", () => {
  test("composer button previews draft immediately as current user without intercepting sends", async () => {
    const h = loadBuiltPlugin("preview-message");
    const button = h.composerButtons[0]!;
    const cmd = h.commands[0]!;

    // Never intercepts real sends (avoids Clyde delivery errors).
    expect(h.sendInterceptors).toHaveLength(0);

    const ch = "400000000000000001";
    h.activeChannel = ch;
    h.composerText = "**bold preview**";
    h.db.run("INSERT INTO meta (k, v) VALUES (?, ?)", [
      "me",
      JSON.stringify({
        id: "100000000000000001",
        username: "socram03",
        global_name: "Socram03",
        avatar: "abc123avatar",
      }),
    ]);

    const ctx: Phoenix.UiContext = {
      channelId: ch,
      currentUserId: "100000000000000001",
      reply: () => "",
    };

    // Background multi-account READY must never override active meta 'me'.
    h.emitGateway("ready", {
      user: {
        id: "999999999999999999",
        username: "other_account",
        global_name: "OtherAccount",
        avatar: "wrongavatar",
      },
    });

    // Single click immediately posts ephemeral local preview as current user.
    button.options.onPress(ctx);
    await Bun.sleep(10);
    expect(h.localMessages).toHaveLength(1);
    expect(h.localMessages[0]?.content).toBe("**bold preview**");
    expect(h.localMessages[0]?.author).toBe("Socram03");
    expect(h.localMessages[0]?.authorId).toBe("100000000000000001");
    expect(h.localMessages[0]?.username).toBe("socram03");
    expect(h.localMessages[0]?.avatar).toBe("abc123avatar");
    expect(h.localMessages[0]?.bot).toBe(false);

    // /preview replaces previous preview in same channel.
    cmd.execute("second preview", {
      ...ctx,
      options: { content: "second preview" },
    });
    await Bun.sleep(10);
    expect(h.deletedLocalMessages).toHaveLength(1);
    expect(h.localMessages).toHaveLength(2);
    expect(h.localMessages[1]?.content).toBe("second preview");
    expect(h.localMessages[1]?.bot).toBe(false);

    // Dismiss action only visible on preview messages.
    const dismiss = h.messageActions[0]!;
    expect(dismiss.icon).toBe("res://ic_venix");
    expect(
      dismiss.visible?.({ ...ctx, messageId: h.localMessages[1]!.id }),
    ).toBe(true);
    expect(dismiss.visible?.({ ...ctx, messageId: "other" })).toBe(false);

    h.unload();
  });
});

describe("message-link-embeds", () => {
  test("renders linked messages as native GPUI cards with origin server role color, nick, avatar, clan tag, codeblocks, and images", async () => {
    const h = loadBuiltPlugin("message-link-embeds");
    const acc = h.messageAccessories[0]!;

    const guildId = "100000000000000001";
    const ch1 = "500000000000000001";
    const msg1 = "600000000000000001";
    const ch2 = "500000000000000002";
    const msg2 = "600000000000000002";

    h.db.run("INSERT INTO guilds (k, v) VALUES (?, ?)", [
      pad(guildId),
      JSON.stringify({
        id: guildId,
        properties: { name: "Seyfert", icon: "guildicon1" },
        roles: [
          { id: "r1", position: 2, color: 0x3498db, icon: null },
          { id: "r2", position: 5, color: 0xe74c3c, icon: "roleicon2" },
        ],
      }),
    ]);
    h.db.run("INSERT INTO members (k, v) VALUES (?, ?)", [
      `${pad(guildId)}:${pad("111")}`,
      JSON.stringify({
        nick: "Socram (Server)",
        avatar: "srvav111",
        roles: ["r1", "r2"],
      }),
    ]);
    h.db.run("INSERT INTO users (k, v) VALUES (?, ?)", [
      pad("111"),
      JSON.stringify({
        id: "111",
        username: "marcos",
        global_name: "Marcos",
        avatar: "av111",
        primary_guild: {
          identity_guild_id: "999",
          identity_enabled: true,
          tag: "CLIP",
          badge: "clipbadge",
        },
      }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad(guildId)}:${pad(ch1)}`,
      JSON.stringify({ id: ch1, guild_id: guildId, name: "general" }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad(guildId)}:${pad(ch2)}`,
      JSON.stringify({ id: ch2, guild_id: guildId, name: "dev" }),
    ]);
    h.db.run("INSERT INTO messages (k, v) VALUES (?, ?)", [
      `${pad(ch1)}:${pad(msg1)}`,
      JSON.stringify({
        id: msg1,
        channel_id: ch1,
        content: "```ts\nconst ok = true;\n```",
        author: { id: "111", username: "marcos", global_name: "Marcos", avatar: "av111" },
        attachments: [
          {
            id: "att1",
            filename: "shot.png",
            content_type: "image/png",
            width: 1200,
            height: 800,
            url: "https://cdn.discordapp.com/attachments/1/2/shot.png",
          },
          {
            id: "att2",
            filename: "spec.pdf",
            size: 2048,
            url: "https://cdn.discordapp.com/attachments/1/2/spec.pdf",
          },
        ],
      }),
    ]);

    h.setApiRoute(`/channels/${ch2}/messages?limit=1&around=${msg2}`, {
      status: 200,
      body: [
        {
          id: msg2,
          channel_id: ch2,
          content: "fetched from discord api",
          author: { id: "222", username: "emilio", global_name: "Emilio", avatar: null, bot: true },
        },
      ],
    });

    const sourceMsgId = "600000000000000099";
    h.db.run("INSERT INTO messages (k, v) VALUES (?, ?)", [
      `${pad(ch1)}:${pad(sourceMsgId)}`,
      JSON.stringify({
        id: sourceMsgId,
        channel_id: ch1,
        content: `check https://discord.com/channels/${guildId}/${ch1}/${msg1} and https://canary.discord.com/channels/${guildId}/${ch2}/${msg2}`,
        author: { id: "333", username: "viewer", discriminator: "0", avatar: null },
      }),
    ]);

    // Simulate Desktop Sunbird: channelId is null and message is omitted.
    const rendered = await acc.options.render({
      channelId: null,
      currentUserId: null,
      messageId: sourceMsgId,
      reply: () => "",
    });
    expect(rendered && typeof rendered === "object" && "cards" in rendered).toBe(true);
    const cards = (rendered as { cards: Phoenix.RenderedCard[] }).cards;
    expect(cards).toHaveLength(2);
    expect(cards[0]?.author).toBe("Socram (Server)");
    expect(cards[0]?.authorColor).toBe(0xffe74c3c);
    expect(cards[0]?.avatarUri).toBe(
      `https://cdn.discordapp.com/guilds/${guildId}/users/111/avatars/srvav111.png?size=64`,
    );
    expect(cards[0]?.roleIconUri).toBe(
      "https://cdn.discordapp.com/role-icons/r2/roleicon2.png?size=32",
    );
    expect(cards[0]?.tag).toBe("CLIP");
    expect(cards[0]?.tagIconUri).toBe(
      "https://cdn.discordapp.com/clan-badges/999/clipbadge.png?size=32",
    );
    expect(cards[0]?.body).toBe("```ts\nconst ok = true;\n```");
    expect(cards[0]?.markup).toBe(true);
    expect(cards[0]?.guildId).toBe(guildId);
    expect(cards[0]?.images).toEqual([
      {
        uri: "https://cdn.discordapp.com/attachments/1/2/shot.png",
        width: 1200,
        height: 800,
      },
    ]);
    expect(cards[0]?.chips).toEqual(["spec.pdf (2.0 KB)"]);
    expect(cards[0]?.headerServer).toBe("Seyfert");
    expect(cards[0]?.headerChannel).toBe("general");
    expect(cards[0]?.headerIconUri).toBe(
      `https://cdn.discordapp.com/icons/${guildId}/guildicon1.png?size=32`,
    );
    expect(cards[0]?.jumpUrl).toBe(`discord://-/channels/${guildId}/${ch1}/${msg1}`);

    expect(cards[1]?.author).toBe("Emilio");
    expect(cards[1]?.badge).toBe("APP");
    expect(cards[1]?.body).toBe("fetched from discord api");
    expect(cards[1]?.headerServer).toBe("Seyfert");
    expect(cards[1]?.headerChannel).toBe("dev");
    expect(h.updatedLocalMessages).toHaveLength(0);
    // Only the uncached message hit the API.
    expect(h.apiCalls).toHaveLength(1);
    expect(h.apiCalls[0]?.path).toBe(`/channels/${ch2}/messages?limit=1&around=${msg2}`);

    h.unload();
  });
});

describe("valid-reply", () => {
  test("hydrates missing replies from batch, cache, and API without recursing or touching forwards", async () => {
    const h = loadBuiltPlugin("valid-reply");
    const ch = "700000000000000001";
    const inBatchId = "800000000000000001";
    const inDbId = "800000000000000002";
    const inApiId = "800000000000000003";

    h.db.run("INSERT INTO messages (k, v) VALUES (?, ?)", [
      `${pad(ch)}:${pad(inDbId)}`,
      JSON.stringify({ id: inDbId, channel_id: ch, content: "from db" }),
    ]);

    h.setApiRoute(`/channels/${ch}/messages?limit=1&around=${inApiId}`, {
      status: 200,
      body: [{ id: inApiId, channel_id: ch, content: "from api" }],
    });

    const res = await h.triggerResponseHooks("GET", `/channels/${ch}/messages?limit=50`, 200, [
      { id: inBatchId, channel_id: ch, content: "in batch" },
      {
        id: "800000000000000010",
        channel_id: ch,
        content: "reply to batch",
        message_reference: { channel_id: ch, message_id: inBatchId },
      },
      {
        id: "800000000000000011",
        channel_id: ch,
        content: "reply to db",
        message_reference: { channel_id: ch, message_id: inDbId },
      },
      {
        id: "800000000000000012",
        channel_id: ch,
        content: "reply to api",
        message_reference: { channel_id: ch, message_id: inApiId },
      },
      {
        id: "800000000000000013",
        channel_id: ch,
        content: "forwarded message",
        message_reference: { type: 1, channel_id: ch, message_id: "800000000000000099" },
      },
      {
        id: "800000000000000014",
        channel_id: ch,
        content: "deleted reply",
        message_reference: { channel_id: ch, message_id: "800000000000000098" },
        referenced_message: null,
      },
    ]);

    const list = res.body as Phoenix.Message[];
    expect(list[1]?.referenced_message?.content).toBe("in batch");
    expect(list[2]?.referenced_message?.content).toBe("from db");
    expect(list[3]?.referenced_message?.content).toBe("from api");
    expect(list[4]?.referenced_message).toBeUndefined();
    expect(list[5]?.referenced_message).toBeNull();
    expect(h.apiCalls).toHaveLength(1);

    // Ensure our own around lookup is ignored by onResponse.
    const selfRes = await h.triggerResponseHooks(
      "GET",
      `/channels/${ch}/messages?limit=1&around=${inApiId}`,
      200,
      [{ id: inApiId, channel_id: ch, content: "from api" }],
    );
    expect(selfRes.status).toBe(200);
    expect(h.apiCalls).toHaveLength(1);

    // Live gateway MESSAGE_CREATE with missing referenced_message triggers updateLocal.
    h.emitGateway("messageCreate", {
      id: "800000000000000020",
      channel_id: ch,
      content: "live reply",
      message_reference: { channel_id: ch, message_id: inDbId },
    });
    await Bun.sleep(10);
    expect(h.updatedLocalMessages).toHaveLength(1);
    expect(
      (h.updatedLocalMessages[0] as { referenced_message?: { content: string } })
        .referenced_message?.content,
    ).toBe("from db");

    h.unload();
  });
});

describe("show-connections", () => {
  test("uses passive profile response cache and opens/copies connection URLs", async () => {
    const h = loadBuiltPlugin("show-connections");
    const uid = "123456789012345678";

    await h.triggerResponseHooks("GET", `/users/${uid}/profile?with_mutual_guilds=true`, 200, {
      connected_accounts: [
        { type: "github", id: "1", name: "socram03", verified: true },
        { type: "playstation", id: "2", name: "socram_ps", verified: false },
      ],
    });

    const section = await h.profileSections[0]!.render({
      channelId: null,
      currentUserId: "999",
      userId: uid,
      reply: () => "",
    });
    expect(section).toContain("GitHub: socram03 ✓");
    expect(section).toContain("PlayStation: socram_ps");
    // Served from passive response cache -> zero extra API calls.
    expect(h.apiCalls).toHaveLength(0);

    const blocks = await h.profileTabs[0]!.render({
      channelId: null,
      currentUserId: "999",
      userId: uid,
      reply: () => "",
    });
    expect(blocks).toHaveLength(2);
    const ghBlock = blocks[0] as Extract<Phoenix.ProfileBlock, { type: "entry" }>;
    expect(ghBlock.actions).toHaveLength(2);
    ghBlock.actions?.[0]?.onPress?.();
    ghBlock.actions?.[1]?.onPress?.();
    expect(h.openedUrls).toEqual(["https://github.com/socram03"]);
    expect(h.copied).toEqual(["https://github.com/socram03"]);

    h.unload();
  });
});

describe("mutual-group-dms", () => {
  test("lists mutual group DMs from SQLite, resolves unnamed groups, and links with discord://", async () => {
    const h = loadBuiltPlugin("mutual-group-dms");
    const me = "100000000000000000";
    const friend = "200000000000000001";
    const other = "200000000000000002";
    const g1 = "900000000000000001";
    const g2 = "900000000000000002";

    h.db.run("INSERT INTO users (k, v) VALUES (?, ?)", [
      pad(friend),
      JSON.stringify({ id: friend, username: "alice", global_name: "Alice" }),
    ]);
    h.db.run("INSERT INTO users (k, v) VALUES (?, ?)", [
      pad(other),
      JSON.stringify({ id: other, username: "bob", global_name: null }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad("0")}:${pad(g1)}`,
      JSON.stringify({
        type: 3,
        name: "Clip Squad",
        recipient_ids: [friend, other],
        icon: "abc123",
      }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad("0")}:${pad(g2)}`,
      JSON.stringify({
        type: 3,
        name: null,
        recipient_ids: [friend, other],
        icon: null,
      }),
    ]);

    const section = await h.profileSections[0]!.render({
      channelId: null,
      currentUserId: me,
      userId: friend,
      reply: () => "",
    });
    expect(section).toBe("Alice, bob (3)\nClip Squad (3)");

    const blocks = await h.profileTabs[0]!.render({
      channelId: null,
      currentUserId: me,
      userId: friend,
      reply: () => "",
    });
    expect(blocks).toHaveLength(2);
    const clipEntry = blocks[1] as Extract<Phoenix.ProfileBlock, { type: "entry" }>;
    expect(clipEntry.title).toBe("Clip Squad");
    expect(clipEntry.avatar).toBe(
      `https://cdn.discordapp.com/channel-icons/${g1}/abc123.png?size=128`,
    );

    // Open uses discord:// (no http permission required).
    clipEntry.actions?.[0]?.onPress?.();
    clipEntry.actions?.[1]?.onPress?.();
    expect(h.openedUrls).toEqual([`discord://-/channels/@me/${g1}`]);
    expect(h.copied).toEqual([`https://discord.com/channels/@me/${g1}`]);

    // Own profile returns empty.
    const selfBlocks = await h.profileTabs[0]!.render({
      channelId: null,
      currentUserId: me,
      userId: me,
      reply: () => "",
    });
    expect(selfBlocks).toEqual([{ type: "text", text: "No mutual group DMs." }]);

    h.unload();
  });
});

describe("quick-reply", () => {
  test("cycles recent channel messages on Cmd/Ctrl+Up and Cmd/Ctrl+Down", async () => {
    const h = loadBuiltPlugin("quick-reply");
    const ch = "555000000000000001";
    const me = "100000000000000001";
    const m1 = "900000000000000001";
    const m2 = "900000000000000002";
    const m3 = "900000000000000003";

    h.activeChannel = ch;
    h.db.run("INSERT INTO meta (k, v) VALUES (?, ?)", [
      "me",
      JSON.stringify({ id: me, username: "socram03" }),
    ]);
    h.db.run("INSERT INTO messages (k, v) VALUES (?, ?)", [
      `${pad(ch)}:${pad(m1)}`,
      JSON.stringify({ id: m1, channel_id: ch, author: { id: me } }),
    ]);
    h.db.run("INSERT INTO messages (k, v) VALUES (?, ?)", [
      `${pad(ch)}:${pad(m2)}`,
      JSON.stringify({ id: m2, channel_id: ch, author: { id: "200000000000000002" } }),
    ]);
    h.db.run("INSERT INTO messages (k, v) VALUES (?, ?)", [
      `${pad(ch)}:${pad(m3)}`,
      JSON.stringify({ id: m3, channel_id: ch, author: { id: "200000000000000003" } }),
    ]);

    // Simulate Desktop Sunbird where accessory ctx omits channelId & currentUserId.
    h.messageAccessories[0]!.options.render({
      channelId: null,
      currentUserId: null,
      messageId: m3,
      reply: () => "",
    });

    const up = h.shortcuts.find((s) => s.key === "up" && s.ctrl && !s.shift)!;
    const down = h.shortcuts.find((s) => s.key === "down" && s.ctrl && !s.shift)!;
    const editUp = h.shortcuts.find((s) => s.key === "up" && s.ctrl && s.shift)!;

    up.run();
    await Bun.sleep(10);
    up.run();
    await Bun.sleep(10);
    down.run();
    await Bun.sleep(10);

    expect(h.triggeredActions).toEqual([
      { messageId: m3, action: "reply" },
      { messageId: m2, action: "reply" },
      { messageId: m3, action: "reply" },
    ]);

    // Shift+Ctrl+Up selects own message for edit.
    editUp.run();
    await Bun.sleep(10);
    expect(h.triggeredActions[3]).toEqual({ messageId: m1, action: "edit" });

    // Double-click is left to Sunbird's built-in taptap plugin.
    expect(h.uiEvents.find((e) => e.event === "rowDoubleTap")).toBeUndefined();

    h.unload();
  });
});

test("fix-notification-badge releases the app icon without acknowledging messages", () => {
  const h = loadBuiltPlugin("fix-notification-badge");
  expect(h.mentionBadgeOnly).toBe(true);
  h.unload();
  expect(h.mentionBadgeOnly).toBe(false);
  expect(h.apiCalls).toEqual([]);
});

describe("read-all", () => {
  function unreadChannels(h: ReturnType<typeof loadBuiltPlugin>, count: number) {
    for (let i = 1; i <= count; i++) {
      const id = String(i);
      h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
        `${pad("42")}:${pad(id)}`, JSON.stringify({ id, guild_id: "42", last_message_id: "500" }),
      ]);
    }
  }

  test("a 429 pauses the whole queue and retries only the failed batch", async () => {
    const waits: number[] = [];
    const gate = Promise.withResolvers<void>();
    const h = loadBuiltPlugin("read-all", async (ms) => {
      waits.push(ms);
      if (waits.length === 1) await gate.promise;
    });
    unreadChannels(h, 101);
    const path = "/read-states/ack-bulk";
    h.setApiRoute(path, { status: 429, body: { retry_after: 12.5 } });
    const button = h.serverListButtons[0]!;
    button.options.onPress();
    await Bun.sleep(0);
    button.options.onPress();
    expect(h.apiCalls).toHaveLength(1);
    expect(waits[0]).toBeGreaterThanOrEqual(12500);
    expect(button.patches.at(-1)?.label).toMatch(/^Wait /);
    h.setApiRoute(path, { status: 204, body: null });
    gate.resolve();
    await Bun.sleep(0);
    expect(h.apiCalls).toHaveLength(3);
    expect(h.apiCalls[1]).toEqual(h.apiCalls[0]);
    expect(h.apiCalls.map(call => (call.body as { read_states: unknown[] }).read_states.length))
      .toEqual([100, 100, 1]);
    expect(button.patches.at(-1)?.label).toBe("Read All");
    expect(h.toasts).toEqual([]);
    h.unload();
  });

  test("repeated 429s back off and stop before later batches", async () => {
    const waits: number[] = [];
    const h = loadBuiltPlugin("read-all", async ms => { waits.push(ms); });
    unreadChannels(h, 101);
    h.setApiRoute("/read-states/ack-bulk", { status: 429, body: "non-JSON error" });
    const button = h.serverListButtons[0]!;
    button.options.onPress();
    await Bun.sleep(0);
    expect(waits).toHaveLength(6);
    expect(waits.every((ms, i) => ms >= 1000 * 2 ** i)).toBe(true);
    expect(h.apiCalls).toHaveLength(7);
    for (const call of h.apiCalls) expect(call).toEqual(h.apiCalls[0]!);
    expect(h.toasts[0]).toContain("rate limited");
    expect(button.patches.at(-1)?.label).toBe("Read All");
    h.unload();
  });

  test("a deleted notification is skipped and a later HTTP failure stays private", async () => {
    const h = loadBuiltPlugin("read-all", async () => {});
    h.db.run("INSERT INTO meta (k, v) VALUES (?, ?)", [
      "domain.notification_center",
      JSON.stringify({ items: [{ id: "101", acked: false }, { id: "102", acked: false }] }),
    ]);
    const path = "/users/@me/notification-center/items";
    h.setApiRoute(`${path}/101/ack`, { status: 404, body: null });
    h.setApiRoute(`${path}/102/ack`, { status: 403, body: "private" });
    h.serverListButtons[0]!.options.onPress();
    await Bun.sleep(0);
    expect(h.apiCalls.map(call => call.path)).toEqual([`${path}/101/ack`, `${path}/102/ack`]);
    expect(h.toasts).toEqual(["Read All incomplete (HTTP 403)"]);
    h.unload();
  });

  test("account switches cancel queued retries", async () => {
    const gate = Promise.withResolvers<void>();
    const h = loadBuiltPlugin("read-all", () => gate.promise);
    unreadChannels(h, 1);
    h.setApiRoute("/read-states/ack-bulk", { status: 429, body: { retry_after: 0.979 } });
    h.serverListButtons[0]!.options.onPress();
    await Bun.sleep(0);
    h.emitAccountSwitch("99");
    gate.resolve();
    await Bun.sleep(0);
    expect(h.apiCalls).toHaveLength(1);
    expect(h.toasts).toEqual([]);
    h.unload();
  });

  test("long cooldowns survive another press and do not expose the response", async () => {
    const h = loadBuiltPlugin("read-all");
    unreadChannels(h, 1);
    h.setApiRoute("/read-states/ack-bulk", { status: 429, body: { retry_after: 300, message: "private" } });
    const button = h.serverListButtons[0]!;
    button.options.onPress();
    await Bun.sleep(0);
    button.options.onPress();
    expect(h.apiCalls).toHaveLength(1);
    expect(h.toasts).toHaveLength(2);
    for (const toast of h.toasts) expect(toast).toMatch(/try again in 30[01]s\)?$/);
    h.unload();
  });

  test("includes mentions, unread messages and badge-only channels even when the access tuple ends in false", async () => {
    const h = loadBuiltPlugin("read-all");
    const guild = "100000000000000031";
    const ping = "200000000000000031";
    const unread = "200000000000000032";
    const badge = "200000000000000033";
    const read = "200000000000000034";
    for (const id of [ping, unread, badge, read]) {
      const key = `${pad(guild)}:${pad(id)}`;
      h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
        key, JSON.stringify({ id, guild_id: guild, type: 0, last_message_id: "500" }),
      ]);
      h.db.run("INSERT INTO channel_access (k, v) VALUES (?, ?)", [
        key, JSON.stringify([66560, 66560, null, 0, false]),
      ]);
      h.db.run("INSERT INTO read_states (k, v) VALUES (?, ?)", [
        pad(id), JSON.stringify({
          ack_message_id: "500",
          last_message_id: id === unread ? "600" : "500",
          mention_count: id === ping ? 1 : 0,
          badge_count: id === badge ? 1 : 0,
        }),
      ]);
    }

    h.serverListButtons[0]!.options.onPress();
    await Bun.sleep(0);
    expect(h.apiCalls).toEqual([{
      method: "POST",
      path: "/read-states/ack-bulk",
      body: {
        read_states: [
          { channel_id: ping, message_id: "500", read_state_type: 0 },
          { channel_id: unread, message_id: "600", read_state_type: 0 },
          { channel_id: badge, message_id: "500", read_state_type: 0 },
        ],
      },
    }]);
    h.unload();
  });

  test("marks unread servers as read via ack-bulk while respecting blacklist, muted, and DM settings", async () => {
    const h = loadBuiltPlugin("read-all");
    const btn = h.serverListButtons[0]!;
    expect(btn.options.label).toBe("Read All");

    const g1 = "100000000000000001";
    const g2 = "100000000000000002";
    const g3 = "100000000000000003";
    const c1 = "200000000000000001";
    const c2 = "200000000000000002";
    const c3 = "200000000000000003";
    const dm = "200000000000000099";

    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad(g1)}:${pad(c1)}`,
      JSON.stringify({ id: c1, guild_id: g1, last_message_id: "500" }),
    ]);
    h.db.run("INSERT INTO read_states (k, v) VALUES (?, ?)", [
      pad(c1),
      JSON.stringify({ ack_message_id: "400", mention_count: 0 }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad(g2)}:${pad(c2)}`,
      JSON.stringify({ id: c2, guild_id: g2, last_message_id: "600" }),
    ]);
    h.db.run("INSERT INTO read_states (k, v) VALUES (?, ?)", [
      pad(c2),
      JSON.stringify({ ack_message_id: "500", mention_count: 1 }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad(g3)}:${pad(c3)}`,
      JSON.stringify({ id: c3, guild_id: g3, last_message_id: "700" }),
    ]);
    h.db.run("INSERT INTO read_states (k, v) VALUES (?, ?)", [
      pad(c3),
      JSON.stringify({ ack_message_id: "650", mention_count: 0 }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad("0")}:${pad(dm)}`,
      JSON.stringify({ id: dm, type: 1, last_message_id: "800" }),
    ]);
    h.db.run("INSERT INTO read_states (k, v) VALUES (?, ?)", [
      pad(dm),
      JSON.stringify({ ack_message_id: "700", mention_count: 1 }),
    ]);
    h.db.run("INSERT INTO user_guild_settings (k, v) VALUES (?, ?)", [
      pad(g3),
      JSON.stringify({ guild_id: g3, muted: true }),
    ]);

    h.setSetting("includeMuted", false);
    h.setSetting("blacklistedGuildIds", g2);

    btn.options.onPress();
    await Bun.sleep(15);

    expect(h.apiCalls).toHaveLength(1);
    expect(h.apiCalls[0]?.method).toBe("POST");
    expect(h.apiCalls[0]?.path).toBe("/read-states/ack-bulk");
    expect(h.apiCalls[0]?.body).toEqual({
      read_states: [{ channel_id: c1, message_id: "500", read_state_type: 0 }],
    });
    expect(h.toasts).toEqual([]);

    h.unload();
    expect(h.serverListButtons).toHaveLength(0);
  });

  test("clears unread Notification Center badges, guild event badges, and unacked notification items", async () => {
    const h = loadBuiltPlugin("read-all");
    const btn = h.serverListButtons[0]!;

    const meId = "300000000000000001";
    const g1 = "100000000000000011";
    const gBlocked = "100000000000000012";
    const itemUnread = "900000000000000001";
    const itemAcked = "900000000000000002";
    const itemBlocked = "900000000000000003";

    h.db.run("INSERT INTO meta (k, v) VALUES (?, ?)", [
      "domain.non_channel_read_states",
      JSON.stringify({
        entries: [
          {
            id: meId,
            read_state_type: 2,
            last_id: "999000000000000001",
            ack_id: "888000000000000001",
            mention_count: 0,
            badge_count: 1,
          },
          {
            id: g1,
            read_state_type: 1,
            last_id: "999000000000000002",
            ack_id: "888000000000000002",
            mention_count: 2,
            badge_count: 0,
          },
          {
            id: gBlocked,
            read_state_type: 1,
            last_id: "999000000000000003",
            ack_id: "888000000000000003",
            mention_count: 1,
            badge_count: 0,
          },
          {
            id: "100000000000000013",
            read_state_type: 1,
            last_id: "999000000000000004",
            ack_id: "999000000000000004",
            mention_count: 0,
            badge_count: 0,
          },
        ],
      }),
    ]);

    h.db.run("INSERT INTO meta (k, v) VALUES (?, ?)", [
      "domain.notification_center",
      JSON.stringify({
        items: [
          { id: itemUnread, acked: false, guild_id: g1 },
          { id: itemAcked, acked: true, guild_id: g1 },
          { id: itemBlocked, acked: false, guild_id: gBlocked },
        ],
      }),
    ]);

    h.setSetting("blacklistedGuildIds", gBlocked);

    btn.options.onPress();
    await Bun.sleep(15);

    expect(h.apiCalls).toEqual([
      {
        method: "POST",
        path: "/read-states/ack-bulk",
        body: {
          read_states: [
            { channel_id: meId, message_id: "999000000000000001", read_state_type: 2 },
            { channel_id: g1, message_id: "999000000000000002", read_state_type: 1 },
          ],
        },
      },
      {
        method: "POST",
        path: `/users/@me/notification-center/items/${itemUnread}/ack`,
        body: {},
      },
    ]);
    expect(h.toasts).toEqual([]);

    h.apiCalls.length = 0;
    h.setSetting("includeNotifications", false);
    btn.options.onPress();
    await Bun.sleep(15);
    expect(h.apiCalls).toHaveLength(0);

    h.unload();
  });

  test("includes never-opened channels without a read_states row and read_states ahead of cached channel last_message_id", async () => {
    const h = loadBuiltPlugin("read-all");
    const btn = h.serverListButtons[0]!;

    const g1 = "100000000000000021";
    const joinedAtMs = 1700000000000;
    const joinedSnowflake = (BigInt(joinedAtMs - 1420070400000) << 22n).toString();
    const newerThanJoin = (BigInt(joinedSnowflake) + 5000n).toString();
    const olderThanJoin = (BigInt(joinedSnowflake) - 5000n).toString();

    const chNeverOpenedNew = "200000000000000021";
    const chNeverOpenedOld = "200000000000000022";
    const chLaggingCache = "200000000000000023";

    h.db.run("INSERT INTO guilds (k, v) VALUES (?, ?)", [
      pad(g1),
      JSON.stringify({ id: g1, joined_at_ms: joinedAtMs }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad(g1)}:${pad(chNeverOpenedNew)}`,
      JSON.stringify({ id: chNeverOpenedNew, guild_id: g1, last_message_id: newerThanJoin }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad(g1)}:${pad(chNeverOpenedOld)}`,
      JSON.stringify({ id: chNeverOpenedOld, guild_id: g1, last_message_id: olderThanJoin }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad(g1)}:${pad(chLaggingCache)}`,
      JSON.stringify({ id: chLaggingCache, guild_id: g1, last_message_id: "100" }),
    ]);
    h.db.run("INSERT INTO read_states (k, v) VALUES (?, ?)", [
      pad(chLaggingCache),
      JSON.stringify({ ack_message_id: "100", last_message_id: "250", mention_count: 0 }),
    ]);

    btn.options.onPress();
    await Bun.sleep(15);

    expect(h.apiCalls).toEqual([
      {
        method: "POST",
        path: "/read-states/ack-bulk",
        body: {
          read_states: [
            { channel_id: chNeverOpenedNew, message_id: newerThanJoin, read_state_type: 0 },
            { channel_id: chLaggingCache, message_id: "250", read_state_type: 0 },
          ],
        },
      },
    ]);

    h.unload();
  });
});

describe("favorite-emoji-first", () => {
  test("parses and updates favorite emoji list on setting change and cleans up on unload", () => {
    const h = loadBuiltPlugin("favorite-emoji-first");
    expect(h.favoriteEmojiSets).toHaveLength(0);

    h.setSetting("favorites", "pepeHands\n:fire:, <:clippy:123>, pepeHands");
    expect(h.favoriteEmojiSets).toEqual([["pepeHands", ":fire:", "<:clippy:123>"]]);

    h.setSetting("favorites", "heart");
    expect(h.favoriteEmojiSets).toEqual([["heart"]]);

    h.unload();
    expect(h.favoriteEmojiSets).toHaveLength(0);
  });
});

describe("fix-images-quality", () => {
  test("loads originals by default, keeps GIFs intact and uses lossless previews when disabled", async () => {
    const h = loadBuiltPlugin("fix-images-quality");
    expect(h.losslessMediaModes).toEqual(["original"]);
    const ch = "777000000000000001";

    const res = await h.triggerResponseHooks("GET", `/channels/${ch}/messages?limit=50`, 200, [
      {
        id: "1",
        channel_id: ch,
        attachments: [
          {
            id: "a1",
            filename: "photo.png",
            content_type: "image/png",
            url: "https://cdn.discordapp.com/attachments/1/2/photo.png?ex=1",
            proxy_url: "https://media.discordapp.net/attachments/1/2/photo.png?ex=1&format=webp&width=320",
          },
          {
            id: "a2",
            filename: "anim.gif",
            content_type: "image/gif",
            url: "https://cdn.discordapp.com/attachments/1/2/anim.gif",
            proxy_url: "https://media.discordapp.net/attachments/1/2/anim.gif",
          },
        ],
      },
    ]);

    const msgs = res.body as Phoenix.Message[];
    expect(msgs[0]?.attachments?.[0]?.proxy_url).toBe(
      "https://cdn.discordapp.com/attachments/1/2/photo.png?ex=1",
    );
    expect(msgs[0]?.attachments?.[1]?.proxy_url).toBe(
      "https://media.discordapp.net/attachments/1/2/anim.gif",
    );

    h.setSetting("originalImagesInChat", false);
    expect(h.losslessMediaModes).toEqual(["lossless"]);
    const live = h.runGatewayBeforeHooks("messageCreate", {
      id: "2",
      channel_id: ch,
      attachments: [
        {
          id: "a3",
          filename: "shot.jpg",
          content_type: "image/jpeg",
          url: "https://cdn.discordapp.com/attachments/1/2/shot.jpg?ex=2",
          proxy_url: "https://media.discordapp.net/attachments/1/2/shot.jpg?ex=2",
        },
      ],
    });
    expect(live && (live as Phoenix.Message).attachments?.[0]?.proxy_url).toBe(
      "https://media.discordapp.net/attachments/1/2/shot.jpg?ex=2&quality=lossless",
    );

    h.unload();
  });
});

describe("no-screenshare-preview", () => {
  test("short-circuits POST /streams/*/preview with HTTP 204 without touching GET", async () => {
    const h = loadBuiltPlugin("no-screenshare-preview");
    const postRes = await h.triggerRequestHooks(
      "POST",
      "/streams/guild:1:2:3/preview",
      { thumbnail: "data:image/jpeg;base64,..." },
    );
    expect(postRes).toEqual({ response: { status: 204, body: "" } });

    const getRes = await h.triggerRequestHooks(
      "GET",
      "/streams/guild:1:2:3/preview?version=123",
    );
    expect(getRes).toBeUndefined();

    h.unload();
    expect(h.requestHooks).toHaveLength(0);
  });
});

describe("always-trust", () => {
  test("enables domain and protocol link trust, reacts to setting changes, and releases on unload", () => {
    const h = loadBuiltPlugin("always-trust");
    expect(h.banner.platform).toEqual(["desktop"]);
    expect(h.banner.permissions.size).toBe(0);
    expect(h.alwaysTrustConfigs).toEqual([{ domain: true, protocol: true }]);

    h.setSetting("protocol", false);
    expect(h.alwaysTrustConfigs).toEqual([{ domain: true, protocol: false }]);

    h.setSetting("domain", false);
    expect(h.alwaysTrustConfigs).toEqual([]);

    h.setSetting("domain", true);
    expect(h.alwaysTrustConfigs).toEqual([{ domain: true, protocol: false }]);

    h.unload();
    expect(h.alwaysTrustConfigs).toEqual([]);
  });
});

describe("voice-indicator", () => {
  test("renders interactive tooltipped voice badges with channel info and click/double-click join hint", async () => {
    const h = loadBuiltPlugin("voice-indicator");
    expect(h.banner.platform).toEqual(["desktop"]);
    expect([...h.banner.permissions]).toEqual(["gateway"]);
    expect(h.memberDecorations).toHaveLength(1);
    expect(h.messageHeaderDecorations).toHaveLength(1);

    const gid = "700000000000000001";
    const cid = "800000000000000001";
    const uid = "111111111111111111";
    const peer = "222222222222222222";

    h.db.run("INSERT INTO guilds (k, v) VALUES (?, ?)", [
      pad(gid),
      JSON.stringify({ id: gid, properties: { name: "ClipThat" } }),
    ]);
    h.db.run("INSERT INTO channels (k, v) VALUES (?, ?)", [
      `${pad(gid)}:${pad(cid)}`,
      JSON.stringify({ id: cid, guild_id: gid, type: 2, name: "General" }),
    ]);
    h.db.run("INSERT INTO users (k, v) VALUES (?, ?)", [
      pad(uid),
      JSON.stringify({ id: uid, username: "alice", avatar: "alicehash", discriminator: "0" }),
    ]);
    h.db.run("INSERT INTO users (k, v) VALUES (?, ?)", [
      pad(peer),
      JSON.stringify({ id: peer, username: "bob", avatar: "bobhash", discriminator: "0" }),
    ]);

    h.emitGateway("voiceStateUpdate", {
      guild_id: gid,
      channel_id: cid,
      user_id: uid,
      self_mute: false,
      self_deaf: false,
      self_stream: false,
      member: {
        avatar: "aliceguildhash",
        user: { id: uid, username: "alice", avatar: "alicehash", discriminator: "0" },
      },
    });
    h.emitGateway("voiceStateUpdate", {
      guild_id: gid,
      channel_id: cid,
      user_id: peer,
      self_mute: false,
      self_deaf: false,
      member: { nick: "Bobby", user: { id: peer, username: "bob", avatar: "bobhash", discriminator: "0" } },
    });
    await Bun.sleep(15);

    const rendered = h.memberDecorations[0]!.options.render({ userId: uid }) as {
      icons?: {
        id?: string;
        asset?: string;
        color?: number;
        size?: number;
        tooltip?: string;
        richTooltip?: {
          title: string;
          subtitle?: string;
          context?: string;
          iconAsset?: string;
          avatars?: string[];
          extraCount?: number;
        };
        voiceJoin?: { guildId?: string | null; channelId: string };
      }[];
    };
    expect(rendered.icons).toHaveLength(1);
    expect(rendered.icons![0]?.id).toBe(`m:${uid}`);
    expect(rendered.icons![0]?.asset).toBe("icons/VoiceNormal.svg");
    expect(rendered.icons![0]?.color).toBeUndefined();
    expect(rendered.icons![0]?.size).toBe(16);
    expect(rendered.icons![0]?.tooltip).toBe("In Voice Chat · #General (ClipThat)");
    expect(rendered.icons![0]?.richTooltip).toEqual({
      title: "In Voice Chat",
      subtitle: "#General",
      context: "ClipThat",
      iconAsset: "icons/VoiceNormal.svg",
      avatars: [
        `https://cdn.discordapp.com/guilds/${gid}/users/${uid}/avatars/aliceguildhash.png?size=64`,
        `https://cdn.discordapp.com/avatars/${peer}/bobhash.png?size=64`,
      ],
      extraCount: 0,
    });
    expect(rendered.icons![0]?.voiceJoin).toEqual({ guildId: gid, channelId: cid });

    // Message header icon is larger (18px), muted swaps to MicrophoneSlash, and coloredIcons tints it
    h.setSetting("coloredIcons", true);
    h.emitGateway("voiceStateUpdate", {
      guild_id: gid,
      channel_id: cid,
      user_id: uid,
      self_mute: true,
      self_deaf: false,
    });
    const muted = h.messageHeaderDecorations[0]!.options.render({ userId: uid }) as {
      icons?: { id?: string; asset?: string; size?: number; color?: number }[];
    };
    expect(muted.icons![0]?.id).toBe(`h:${uid}`);
    expect(muted.icons![0]?.asset).toBe("icons/MicrophoneSlash.svg");
    expect(muted.icons![0]?.size).toBe(18);
    expect(muted.icons![0]?.color).toBe(0xfff23f43);

    // Leaving voice removes badge
    h.emitGateway("voiceStateUpdate", {
      guild_id: gid,
      channel_id: null,
      user_id: uid,
    });
    expect(h.memberDecorations[0]!.options.render({ userId: uid })).toBeNull();

    h.unload();
    expect(h.memberDecorations).toHaveLength(0);
    expect(h.messageHeaderDecorations).toHaveLength(0);
  });
});

describe("better-upload-button", () => {
  test("enables native upload button hook and releases on unload", () => {
    const h = loadBuiltPlugin("better-upload-button");
    expect(h.banner.platform).toEqual(["desktop"]);
    expect(h.banner.permissions.size).toBe(0);
    expect(h.betterUploadEnabled).toBe(true);

    h.unload();
    expect(h.betterUploadEnabled).toBe(false);
  });
});

describe("shiki-codeblocks", () => {
  test("registers Shiki theme config, updates live on setting change, parses overrides, and releases on unload", () => {
    const h = loadBuiltPlugin("shiki-codeblocks");
    expect(h.banner.permissions.size).toBe(0);
    expect(h.codeHighlightConfigs).toEqual([
      { theme: "one-dark-pro", italicComments: true, boldKeywords: false },
    ]);

    h.setSetting("theme", "catppuccin-mocha");
    h.setSetting("boldKeywords", true);
    h.setSetting("customColors", '{"keyword":"#ff79c6","bad":"not-a-hex"}');
    expect(h.codeHighlightConfigs).toEqual([
      {
        theme: "catppuccin-mocha",
        italicComments: true,
        boldKeywords: true,
        colors: { keyword: "#ff79c6" },
      },
    ]);

    h.unload();
    expect(h.codeHighlightConfigs).toHaveLength(0);
  });
});

describe("message-logger", () => {
  test("logs deletes in Vencord text/overlay styles, toggles highlight, and clears per-message and per-channel without dialogs", async () => {
    const h = loadBuiltPlugin("message-logger");
    expect([...h.banner.permissions].sort()).toEqual(["discord", "gateway", "messages"]);

    const [deletedAcc, editsAcc] = h.messageAccessories;
    expect(deletedAcc).toBeDefined();
    expect(editsAcc).toBeDefined();

    // Receive normal user message + bot message
    h.runGatewayBeforeHooks("messageCreate", {
      id: "1300000000000000010",
      channel_id: "500000000000000001",
      guild_id: "700000000000000001",
      content: "secret message",
      timestamp: "2026-12-15T10:00:00.000Z",
      edited_timestamp: null,
      author: { id: "111111111111111111", username: "alice", discriminator: "0", avatar: null },
      attachments: [],
    });
    h.runGatewayBeforeHooks("messageCreate", {
      id: "1300000000000000011",
      channel_id: "500000000000000001",
      guild_id: "700000000000000001",
      content: "bot msg",
      timestamp: "2026-12-15T10:00:01.000Z",
      edited_timestamp: null,
      author: { id: "222222222222222222", username: "bot", discriminator: "0", avatar: null, bot: true },
      attachments: [],
    });

    // Deleting normal message drops gateway delete; deleting bot message passes through (ignoreBots=true)
    const delUser = h.runGatewayBeforeHooks("messageDelete", {
      id: "1300000000000000010",
      channel_id: "500000000000000001",
      guild_id: "700000000000000001",
    });
    expect(delUser).toBe(false);

    // Default Vencord deleteStyle = "text" (red textColor, no background tint, no clutter label)
    const renderedText = deletedAcc!.options.render({
      messageId: "1300000000000000010",
      channelId: "500000000000000001",
      currentUserId: "999999999999999999",
      reply: () => "",
    }) as Record<string, unknown>;
    expect(renderedText.text).toBe("");
    expect(renderedText.textColor).toBe(0xfff04747);
    expect(renderedText.tint).toBeUndefined();

    // Switching deleteStyle to "overlay" applies row tint
    h.setSetting("deleteStyle", "overlay");
    const renderedOverlay = deletedAcc!.options.render({
      messageId: "1300000000000000010",
      channelId: "500000000000000001",
      currentUserId: "999999999999999999",
      reply: () => "",
    }) as Record<string, unknown>;
    expect(renderedOverlay.tint).toBe(0xfff23f43);

    // Toggle Deleted Highlight hides & restores highlight
    const toggleAction = h.messageActions.find((a) => a.label === "Toggle Deleted Highlight")!;
    expect(
      toggleAction.visible?.({
        messageId: "1300000000000000010",
        channelId: "500000000000000001",
        currentUserId: "999999999999999999",
        reply: () => "",
      }),
    ).toBe(true);
    toggleAction.onPress?.({
      messageId: "1300000000000000010",
      channelId: "500000000000000001",
      currentUserId: "999999999999999999",
      reply: () => "",
    });
    expect(
      deletedAcc!.options.render({
        messageId: "1300000000000000010",
        channelId: "500000000000000001",
        currentUserId: "999999999999999999",
        reply: () => "",
      }),
    ).toBeNull();

    // GET /channels/:id/messages re-injects kept deleted message in matching page window
    const pageRes = await h.triggerResponseHooks(
      "GET",
      "/channels/500000000000000001/messages?limit=50",
      200,
      [
        {
          id: "1300000000000000020",
          channel_id: "500000000000000001",
          content: "newer message",
          timestamp: "2026-12-15T10:05:00.000Z",
          author: { id: "111111111111111111", username: "alice", discriminator: "0", avatar: null },
          attachments: [],
        },
      ],
    );
    const mergedIds = (pageRes.body as { id: string }[]).map((m) => m.id);
    expect(mergedIds).toEqual(["1300000000000000020", "1300000000000000010"]);

    // Clear Message History removes deleted message immediately via enqueue(messageDelete)
    const clearAction = h.messageActions.find((a) => a.label === "Clear Message History")!;
    clearAction.onPress?.({
      messageId: "1300000000000000010",
      channelId: "500000000000000001",
      currentUserId: "999999999999999999",
      reply: () => "",
    });
    expect(h.enqueuedEvents).toContainEqual({
      event: "messageDelete",
      payload: {
        id: "1300000000000000010",
        channel_id: "500000000000000001",
        guild_id: "700000000000000001",
      },
    });

    // Bot delete passes through synchronously without needing cache hydration
    const delBot = h.runGatewayBeforeHooks("messageDelete", {
      id: "1300000000000000011",
      channel_id: "500000000000000001",
    });
    expect(delBot).not.toBe(false);

    // Unseen bot delete loaded only in SQLite cache hydrates and retroactively removes
    const botKey = `${pad("500000000000000001")}:${pad("1300000000000000012")}`;
    h.db
      .query("INSERT INTO messages (k, v) VALUES (?, ?)")
      .run(
        botKey,
        JSON.stringify({
          id: "1300000000000000012",
          channel_id: "500000000000000001",
          content: "cached bot msg",
          timestamp: "2026-12-15T10:00:02.000Z",
          author: { id: "222222222222222222", username: "bot", discriminator: "0", avatar: null, bot: true },
          attachments: [],
        }),
      );
    h.runGatewayBeforeHooks("messageDelete", {
      id: "1300000000000000012",
      channel_id: "500000000000000001",
    });
    await Bun.sleep(10);
    expect(h.enqueuedEvents.some((e) => (e.payload as { id?: string }).id === "1300000000000000012")).toBe(true);

    h.unload();
  });

  test("tracks inline edits, preserves removed attachments, opens edit history sheet, and clears channel log", async () => {
    const h = loadBuiltPlugin("message-logger");
    const [, editsAcc] = h.messageAccessories;

    h.runGatewayBeforeHooks("messageCreate", {
      id: "1300000000000000050",
      channel_id: "500000000000000002",
      guild_id: "700000000000000001",
      content: "first draft",
      timestamp: "2026-12-15T11:00:00.000Z",
      edited_timestamp: null,
      author: { id: "111111111111111111", username: "alice", discriminator: "0", avatar: null },
      attachments: [
        {
          id: "800000000000000001",
          filename: "proof.png",
          size: 1234,
          url: "https://cdn.discordapp.com/attachments/1/2/proof.png",
          proxy_url: "https://media.discordapp.net/attachments/1/2/proof.png",
        },
      ],
    });

    // Edit text and remove attachment
    const updated = h.runGatewayBeforeHooks("messageUpdate", {
      id: "1300000000000000050",
      channel_id: "500000000000000002",
      guild_id: "700000000000000001",
      content: "second draft",
      timestamp: "2026-12-15T11:00:00.000Z",
      edited_timestamp: "2026-12-15T11:02:00.000Z",
      author: { id: "111111111111111111", username: "alice", discriminator: "0", avatar: null },
      attachments: [],
    }) as { attachments: { id: string }[] };

    // Removed attachment is preserved on the updated payload
    expect(updated.attachments.map((a) => a.id)).toEqual(["800000000000000001"]);

    // Inline edit accessory renders previous content + removed attachment with markup
    const rendered = editsAcc!.options.render({
      messageId: "1300000000000000050",
      channelId: "500000000000000002",
      currentUserId: "999999999999999999",
      reply: () => "",
    }) as { text: string; markup: boolean; color: number };
    expect(rendered.markup).toBe(true);
    expect(rendered.text).toContain("first draft");
    expect(rendered.text).toContain("edited <t:");
    expect(rendered.text).toContain("proof.png");

    // View Edit History sheet shows Original + Current + Removed attachment
    const viewAction = h.messageActions.find((a) => a.label === "View Edit History")!;
    h.nextSheetPick = 1; // Copy Original
    viewAction.onPress?.({
      messageId: "1300000000000000050",
      channelId: "500000000000000002",
      currentUserId: "999999999999999999",
      reply: () => "",
    });
    await Bun.sleep(10);
    expect(h.sheets).toHaveLength(1);
    expect(h.sheets[0]!.text).toContain("first draft");
    expect(h.sheets[0]!.text).toContain("second draft");
    expect(h.copied).toEqual(["first draft"]);

    // Channel context menu "Clear Message Log" clears live message edit history without deleting the message
    const channelClear = h.menuActions.find(
      (a) => a.target === "channel" && a.label === "Clear Message Log",
    )!;
    expect(channelClear.icon).toBe("res://ic_venix");
    expect(
      channelClear.visible?.({
        target: "channel",
        id: "500000000000000002",
        channelId: "500000000000000002",
        currentUserId: "999999999999999999",
      }),
    ).toBe(true);
    channelClear.onPress?.({
      target: "channel",
      id: "500000000000000002",
      channelId: "500000000000000002",
      currentUserId: "999999999999999999",
    });
    expect(
      editsAcc!.options.render({
        messageId: "1300000000000000050",
        channelId: "500000000000000002",
        currentUserId: "999999999999999999",
        reply: () => "",
      }),
    ).toBeNull();
    expect(h.enqueuedEvents).toHaveLength(0);
    expect(h.updatedLocalMessages).toContainEqual({
      id: "1300000000000000050",
      channel_id: "500000000000000002",
      attachments: [],
    });

    h.unload();
  });

  test("bulk delete drops kept ids and forwards ignored channel/user ids", () => {
    const h = loadBuiltPlugin("message-logger");
    h.setSetting("ignoreUsers", "333333333333333333");

    h.runGatewayBeforeHooks("messageCreate", {
      id: "1300000000000000090",
      channel_id: "500000000000000003",
      content: "keep me",
      timestamp: "2026-12-15T12:00:00.000Z",
      author: { id: "111111111111111111", username: "alice", discriminator: "0", avatar: null },
      attachments: [],
    });
    h.runGatewayBeforeHooks("messageCreate", {
      id: "1300000000000000091",
      channel_id: "500000000000000003",
      content: "ignore me",
      timestamp: "2026-12-15T12:00:01.000Z",
      author: { id: "333333333333333333", username: "ignored", discriminator: "0", avatar: null },
      attachments: [],
    });

    const bulk = h.runGatewayBeforeHooks("messageDeleteBulk", {
      channel_id: "500000000000000003",
      ids: ["1300000000000000090", "1300000000000000091"],
    }) as { ids: string[] };
    expect(bulk.ids).toEqual(["1300000000000000091"]);

    h.unload();
  });
});
