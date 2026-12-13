import { describe, expect, test } from "bun:test";
import {
  loadBuiltPlugin,
  readExternalIndex,
  sha256File,
} from "./harness";

const EXPECTED_PLUGINS = [
  "better-upload-button",
  "copy-user-urls",
  "favorite-emoji-first",
  "fix-images-quality",
  "force-owner-crown",
  "message-link-embeds",
  "mutual-group-dms",
  "no-screenshare-preview",
  "preview-message",
  "quick-mention",
  "quick-reply",
  "shiki-codeblocks",
  "show-connections",
  "valid-reply",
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

describe("copy-user-urls", () => {
  test("copies formatted user URL and respects angleBrackets toggle", () => {
    const h = loadBuiltPlugin("copy-user-urls");
    expect(h.banner.platform).toEqual(["desktop"]);
    expect(h.banner.permissions.size).toBe(0);
    expect(h.menuActions).toHaveLength(1);

    const action = h.menuActions[0]!;
    expect(action.target).toBe("user");

    action.onPress?.({
      target: "user",
      id: "123456789012345678",
      userId: "123456789012345678",
      currentUserId: "999999999999999999",
    });
    expect(h.copied).toEqual(["<https://discord.com/users/123456789012345678>"]);
    expect(h.toasts).toEqual(["Copied user URL"]);

    h.settingsValues.angleBrackets = false;
    action.onPress?.({
      target: "user",
      id: "123456789012345678",
      currentUserId: null,
    });
    expect(h.copied[1]).toBe("https://discord.com/users/123456789012345678");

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
  test("composer toggle intercepts next send and /preview renders local message", () => {
    const h = loadBuiltPlugin("preview-message");
    const button = h.composerButtons[0]!;
    const onSend = h.sendInterceptors[0]!;
    const cmd = h.commands[0]!;

    const ctx: Phoenix.UiContext = {
      channelId: "400000000000000001",
      currentUserId: "999",
      reply: () => "",
    };

    // Pass-through when preview mode is off.
    expect(onSend("hello world", ctx)).toBeUndefined();
    expect(h.localMessages).toHaveLength(0);

    // Enable preview mode and send.
    button.options.onPress(ctx);
    expect(onSend("**bold preview**", ctx)).toBe(false);
    expect(h.localMessages).toHaveLength(1);
    expect(h.localMessages[0]?.content).toBe("**bold preview**");

    // One-shot turned preview mode back off.
    expect(onSend("real send", ctx)).toBeUndefined();

    // /preview replaces previous preview in same channel.
    cmd.execute("second preview", {
      ...ctx,
      options: { content: "second preview" },
    });
    expect(h.deletedLocalMessages).toHaveLength(1);
    expect(h.localMessages).toHaveLength(2);
    expect(h.localMessages[1]?.content).toBe("second preview");

    // Dismiss action only visible on preview messages.
    const dismiss = h.messageActions[0]!;
    expect(
      dismiss.visible?.({ ...ctx, messageId: h.localMessages[1]!.id }),
    ).toBe(true);
    expect(dismiss.visible?.({ ...ctx, messageId: "other" })).toBe(false);

    h.unload();
  });
});

describe("message-link-embeds", () => {
  test("resolves cached links from SQLite without API calls and fetches uncached links once", async () => {
    const h = loadBuiltPlugin("message-link-embeds");
    const acc = h.messageAccessories[0]!;

    const ch1 = "500000000000000001";
    const msg1 = "600000000000000001";
    const ch2 = "500000000000000002";
    const msg2 = "600000000000000002";

    h.db.run("INSERT INTO messages (k, v) VALUES (?, ?)", [
      `${pad(ch1)}:${pad(msg1)}`,
      JSON.stringify({
        id: msg1,
        channel_id: ch1,
        content: "cached hello from sqlite",
        author: { id: "111", username: "marcos", global_name: "Marcos" },
      }),
    ]);

    h.setApiRoute(`/channels/${ch2}/messages?limit=1&around=${msg2}`, {
      status: 200,
      body: [
        {
          id: msg2,
          channel_id: ch2,
          content: "fetched from discord api",
          author: { id: "222", username: "emilio", global_name: "Emilio" },
        },
      ],
    });

    const rendered = await acc.options.render({
      channelId: ch1,
      currentUserId: "999",
      messageId: "600000000000000099",
      message: {
        id: "600000000000000099",
        channel_id: ch1,
        content: `check https://discord.com/channels/100000000000000001/${ch1}/${msg1} and https://canary.discord.com/channels/100000000000000001/${ch2}/${msg2}`,
        author: { id: "333", username: "viewer", discriminator: "0", avatar: null },
      } as Phoenix.Message,
      reply: () => "",
    });

    expect(rendered && typeof rendered === "object" ? rendered.markup : false).toBe(true);
    const text = rendered && typeof rendered === "object" ? rendered.text ?? "" : "";
    expect(text).toContain("Marcos");
    expect(text).toContain("cached hello from sqlite");
    expect(text).toContain("Emilio");
    expect(text).toContain("fetched from discord api");
    expect(text).toContain(`<#${ch2}>`);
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

describe("quick-mention", () => {
  test("inserts <@id> into composer and falls back to clipboard when unavailable", () => {
    const h = loadBuiltPlugin("quick-mention");
    expect(h.menuActions).toHaveLength(1);
    expect(h.messageActions).toHaveLength(1);

    h.menuActions[0]!.onPress?.({
      target: "user",
      id: "123456789012345678",
      userId: "123456789012345678",
      currentUserId: "999",
    });
    expect(h.composerInserts).toEqual(["<@123456789012345678> "]);
    expect(h.copied).toEqual([]);

    h.composerInsertResult = false;
    h.messageActions[0]!.onPress?.({
      channelId: "1",
      currentUserId: "999",
      messageId: "2",
      message: {
        id: "2",
        channel_id: "1",
        author: { id: "888888888888888888", username: "bob", discriminator: "0", avatar: null },
      } as Phoenix.Message,
      reply: () => "",
    });
    expect(h.copied).toEqual(["<@888888888888888888> "]);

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

    // Tracker learns active channel & currentUserId.
    h.messageAccessories[0]!.options.render({
      channelId: ch,
      currentUserId: me,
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
  test("upgrades still image proxy URLs to lossless or original CDN without touching GIFs", async () => {
    const h = loadBuiltPlugin("fix-images-quality");
    expect(h.losslessMediaModes).toEqual(["lossless"]);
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
            proxy_url: "https://media.discordapp.net/attachments/1/2/photo.png?ex=1&format=webp",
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
      "https://media.discordapp.net/attachments/1/2/photo.png?ex=1&format=webp&quality=lossless",
    );
    expect(msgs[0]?.attachments?.[1]?.proxy_url).toBe(
      "https://media.discordapp.net/attachments/1/2/anim.gif",
    );

    // Switch to originalImagesInChat and verify gateway hook swaps to cdn.discordapp.com.
    h.setSetting("originalImagesInChat", true);
    expect(h.losslessMediaModes).toEqual(["original"]);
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
      "https://cdn.discordapp.com/attachments/1/2/shot.jpg?ex=2",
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
