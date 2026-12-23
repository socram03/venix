<img src="venix/assets/icon.png" width="72" height="72" alt="venix">

# venix

Self-hosted [Sunbird](https://github.com/sunbird-tools/sunbird) fork and Vencord-inspired plugin suite for Discord's native Rust client (**Phoenix**) on macOS (`arm64`) and Windows (`x86_64`).

This monorepo keeps Sunbird at the root (for clean `git merge upstream/main` syncs) and all Venix TypeScript plugins, tests, and sync tooling under [`venix/`](venix/).

## Install

### 1. Install the Venix Sunbird loader

- **macOS (`arm64`):**
  ```sh
  curl -fsSL https://socram03.github.io/venix/plugins/sunbird-macos.sh | sh
  ```
- **Windows (`x86_64`):** download and run [`sunbird-windows-x86_64.exe`](https://github.com/socram03/venix/releases/latest/download/sunbird-windows-x86_64.exe).

Both launchers auto-update the loader and themselves from `https://socram03.github.io/venix/` and GitHub Releases (`latest`), while keeping official upstream `.wasm` plugins (`assets.sunbird.tools` / `plugins.sunbird.tools`) and Discord build pins (`update.sunbird.tools/discord.json`) synced from upstream Sunbird.

### 2. Sync plugins & settings

Install the full plugin set (`venix/profile.json`: 18 Venix JS plugins + 11 official WASM plugins), register the rolling `venix-latest` repository in Sunbird's `repos.json`, and enable auto-updates:

```sh
cd venix
bun install --frozen-lockfile
bun run build
bun run sync:local -- --auto-update
```

Or add the plugin repository manually in **Settings -> Sunbird -> Repositories**:

```text
https://github.com/socram03/venix/releases/download/venix-latest/external.json
```

## Venix Plugins

| Plugin | Permissions | Description |
| --- | --- | --- |
| `always-trust` | none | Automatically trusts external domains and URL protocols to skip Discord's "Leaving Discord / Trust this domain" confirmation modal. |
| `better-upload-button` | none | Single-click `+` opens the native file picker directly; Shift+click or right-click opens the attachment menu. |
| `copy-user-urls` | none | Adds **Copy User URL** to user context menus. |
| `favorite-emoji-first` | none | Prioritizes configured favorite emojis at the top of `:` autocomplete. |
| `fix-images-quality` | `gateway`, `discord` | Loads original still images from Discord's CDN by default and requests lossless quality for proxy previews. |
| `fix-notification-badge` | — | Shows only unread mentions on the macOS Dock or Windows taskbar. DMs require an explicit mention in a cached message. |
| `force-owner-crown` | `gateway` | Always shows the guild owner crown even when hoisted roles hide it. |
| `message-link-embeds` | `gateway`, `discord` | Renders linked Discord messages as native GPUI message cards with origin server header, role color, avatar, clan tag, syntax-highlighted codeblocks, and inline images. |
| `message-logger` | `gateway`, `discord`, `messages` | Vencord-style message logger: keeps deleted messages (Red text or Red overlay + Toggle Deleted Highlight), inline edit history, removed attachments, Edit History viewer, and instant per-message/channel clear without confirmation dialogs. |
| `mutual-group-dms` | `gateway` | Lists mutual group DMs on user profiles from Phoenix's local SQLite cache. |
| `no-screenshare-preview` | `discord` | Blocks periodic `POST /streams/*/preview` screenshare thumbnail uploads. |
| `preview-message` | `gateway`, `messages` | One-click composer button and `/preview` command to render an ephemeral local preview as yourself. |
| `quick-reply` | `gateway` | Cycle recent messages with `Cmd/Ctrl+Up/Down` to reply or `Cmd/Ctrl+Shift+Up` to edit (double-click is handled by Sunbird's `taptap`). |
| `read-all` | `gateway`, `discord` | Adds a **Read All** button under Home in the server list to bulk-ack unread servers (and optionally DMs) via `/read-states/ack-bulk`. |
| `shiki-codeblocks` | none | Truecolor syntax highlighting for chat codeblocks with 10 built-in themes and custom scope overrides. |
| `show-connections` | `discord`, `http` | Displays connected accounts on user profiles with Open and Copy actions. |
| `valid-reply` | `gateway`, `discord`, `messages` | Hydrates missing referenced messages on replies from local cache or Discord's API. |
| `voice-indicator` | `gateway` | Native clickable voice badge next to users in member list, DM list, and message headers with channel/server tooltip and click/double-click to join. |

## Custom Sunbird Desktop Extensions

On top of upstream `sunbird-tools/sunbird`, this fork adds:

- **Native GPUI message cards** (`crates/runtime-desktop/src/gpui/card.rs`) for `message-link-embeds`, including syntax-highlighted codeblocks with copy buttons and clickable origin pills.
- **Truecolor codeblock highlighter** (`setCodeHighlightTheme`) with Shiki-compatible themes.
- **Composer & input hooks:** `enableBetterUploadButton` (left-click picker / Shift+click & right-click menu), `getComposerText`, `insertComposer`, `triggerMessageAction`, and an attachment tile quick-toggle button for `anonymise-file-names`.
- **Link trust, autocomplete & media hooks:** `setAlwaysTrust` (domain/protocol trust bypass for `always-trust`), ARM64 + Win64 autocomplete hook with `setFavoriteEmojis`, and `setLosslessMedia`.
- **UX tweaks:** native context-menu section integration, Venix first-party catalog badge, immediate install progress/toast feedback in the Plugin Catalog, compact plain toasts (`280px`, `2.5s`), and instant `message-logger` **Clear Message Logs**.
- **Self-hosted auto-updater:** points loader/launcher updates at `socram03.github.io/venix` and `socram03/venix` releases while preserving upstream plugin catalogs.

## Repository Layout & Development

- `crates/`, `scripts/`, `wit/`, `plugins/` — Sunbird Rust workspace (upstream layout preserved at root).
- `venix/` — Venix TypeScript plugins (`venix/plugins/`), shared helpers (`venix/shared/`), build/sync scripts (`venix/scripts/`), tests (`venix/tests/`), and machine profile (`venix/profile.json`).

```sh
# Venix plugins (TypeScript / Bun)
cd venix
bun install
bun run typecheck
bun run build
bun test

# Sunbird runtime & locators (Rust)
cargo clippy -p phoenix-loader -p phoenix-runtime -p phoenix-runtime-desktop -p phoenix-sigs -p phoenix-hook -- -D warnings
cargo test -p phoenix-runtime -p phoenix-sigs --lib
```

## Automated Releases & Upstream Sync

- **[`venix-plugins.yml`](.github/workflows/venix-plugins.yml):** triggers on `venix/**` changes (~15s), validates & builds all 18 JS bundles, and updates the rolling `venix-latest` GitHub Release.
- **[`venix-release.yml`](.github/workflows/venix-release.yml):** triggers on Rust/loader/script changes (ignores `venix/**` and `*.md`), compiles native `macos-latest` (`arm64`) + `windows-latest` (`x86_64`), publishes `v<version>` as `latest`, and deploys `https://socram03.github.io/venix/`.
- **[`upstream-sync.yml`](.github/workflows/upstream-sync.yml):** runs weekly on Mondays, merges `sunbird-tools/sunbird` `main` into `main`, runs Clippy (`-D warnings`) + unit tests, pushes on success, and triggers `venix-release.yml` (or opens an Issue on conflicts/failures).
