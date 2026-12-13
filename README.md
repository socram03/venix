<img src="assets/icon.svg" width="64" height="64" alt="">

# venix

Vencord plugins ported to [Sunbird](https://github.com/sunbird-tools/sunbird) for Discord's native Rust client (Phoenix).

## Plugins

| Plugin | Permissions | Description |
| --- | --- | --- |
| `better-upload-button` | none | Single-click `+` to open the native file picker directly, Shift+click opens the menu (requires Sunbird `enableBetterUploadButton` hook). |
| `copy-user-urls` | none | Adds "Copy User URL" to user context menus (Desktop). |
| `favorite-emoji-first` | none | Prioritizes configured favorite emojis in `:` autocomplete (requires Sunbird `setFavoriteEmojis` hook). |
| `fix-images-quality` | `gateway`, `discord` | Forces `quality=lossless` on media proxy URLs or original `cdn.discordapp.com` images in chat. |
| `force-owner-crown` | `gateway` | Always shows the guild owner crown even when hoisted roles hide it. |
| `message-link-embeds` | `gateway`, `discord` | Renders quoted previews beneath messages containing Discord message links. |
| `mutual-group-dms` | `gateway` | Lists mutual group DMs on user profiles from Phoenix's local cache. |
| `no-screenshare-preview` | `discord` | Blocks periodic `POST /streams/*/preview` screenshare thumbnail uploads. |
| `preview-message` | `messages` | Composer toggle and `/preview` command to render messages locally before sending. |
| `quick-mention` | none | Inserts `<@id>` straight into the composer from user/message menus (requires Sunbird `insertComposer` hook). |
| `quick-reply` | `gateway` | Cycles recent channel messages with `Cmd/Ctrl+Up/Down` to reply or `Cmd/Ctrl+Shift+Up` to edit (requires Sunbird `triggerMessageAction` hook). |
| `shiki-codeblocks` | none | Truecolor Shiki-style syntax highlighting for chat codeblocks with 10 built-in themes and custom scope colors (requires Sunbird `setCodeHighlightTheme` hook). |
| `show-connections` | `discord`, `http` | Displays connected accounts on user profiles with Open and Copy actions. |
| `valid-reply` | `gateway`, `discord`, `messages` | Hydrates missing referenced messages on replies from cache or Discord's API. |

## Build & Verify

```sh
bun install
bun run typecheck
bun run build
bun test
```

`bun run build` emits standalone Sunbird JS bundles to `dist/<plugin>.js` and a Sunbird repository index to `dist/external.json` (with SHA-256 hashes).

## Install in Sunbird

- **As a repository:** Add `socram03/venix` under **Settings → Sunbird → Repositories** (consumes `external.json` from the latest GitHub Release).
- **Single plugin:** Build locally with `bun run build`, then open Discord Phoenix via Sunbird → **Settings → Sunbird → Plugins → Install from file** and select `dist/<plugin>.js`.
- **Custom Sunbird hooks:** Six plugins (`better-upload-button`, `favorite-emoji-first`, `fix-images-quality`, `quick-mention`, `quick-reply`, `shiki-codeblocks`) rely on desktop hooks from [`socram03/sunbird` (`feat/venix-hooks`)](https://github.com/socram03/sunbird/tree/feat/venix-hooks). The remaining eight work on stock upstream Sunbird.
