<img src="venix/assets/icon.png" width="72" height="72" alt="">

# Venix

Venix is an unofficial desktop fork of [Sunbird](https://github.com/sunbird-tools/sunbird) for **Discord Phoenix**, Discord’s native Rust client. It keeps Discord’s layout and adds small conveniences where you already work. Mark servers as read from the server list, preview a message in the composer, or keep the Dock quiet until someone mentions you.

[Latest stable release](https://github.com/socram03/venix/releases/latest) · [Plugin catalog](venix/plugins/) · [Contributing](CONTRIBUTING.md)

## Install

Venix supports **Apple silicon Macs** and **64-bit Intel or AMD Windows PCs**. It needs Phoenix. The classic Electron client cannot load these plugins.

Quit Discord before installing. The launcher, app and settings are called **Sunbird**. Open Sunbird when you want to use Venix.

### macOS

Install Discord Phoenix first. Download [sunbird-macos.sh](https://socram03.github.io/venix/plugins/sunbird-macos.sh) to Downloads, then run this in Terminal.

```sh
sh "$HOME/Downloads/sunbird-macos.sh"
```

If the installer cannot find Phoenix, pass the path to the app as the last argument, for example `"/Applications/Discord Development.app"`. Open **Sunbird** from Spotlight. It runs a separately signed copy of Phoenix, so Discord may ask you to sign in again.

### Windows

Download and run [sunbird-windows-x86_64.exe](https://github.com/socram03/venix/releases/latest/download/sunbird-windows-x86_64.exe). Choose the Phoenix installation you use. If the launcher cannot find one, it offers to download Phoenix. Choose the build recommended for Stable.

The launcher installs under `%LOCALAPPDATA%\Sunbird` and adds a Start menu shortcut. To route `discord://` links and standard Discord login commands through Sunbird, enable **Open Discord links and login entries with Sunbird** under **Startup** and restart. This is off by default. Turning it off stops future registry changes after restart and leaves any previous changes in place. **Start Sunbird on login** is a separate setting.

## Choose your plugins

Installing the launcher gives you the runtime. Add the Venix catalog once, then install only the plugins you want.

1. Open Discord’s **User Settings** and find **Discover** in the Sunbird section.
2. Click **+ Repository**, paste the URL below and confirm **Add Repository**.
3. Open a plugin, check its source and desktop support, then click **Install**. Choose **Venix** if two entries share a name.
4. Use **Plugins** to configure or disable installed plugins. **Enable All** and **Disable All** apply to the current search and filter.

```text
https://github.com/socram03/venix/releases/download/venix-latest/external.json
```

Plugins run inside your Discord session. Only add repositories you trust. Adding a repository lists its plugins without installing them.

Venix uses Discord’s colors and fonts by default. Enable **Desktop Themes** for a color preset or a local `.theme.css` or `.theme.json` palette. Enable **Font Changer** to choose separate installed fonts for text and code. Each plugin prepares its own hooks at launch, so restart when prompted after enabling one. Disabling a plugin restores Discord’s defaults for that plugin. Shiki’s highlighting themes work independently.

### A good starting set

| Plugin | What changes |
| --- | --- |
| [Read All](venix/plugins/read-all/) | A button under Home marks unread servers as read. DMs and group DMs stay unread unless you enable **Include DMs**. |
| [Fix Notification Badge](venix/plugins/fix-notification-badge/) | The Dock or taskbar counts mentions. DMs count only when a cached message explicitly mentions you. Discord’s own unread indicators stay intact. |
| [Quick Reply](venix/plugins/quick-reply/) | Hold **⌘** on Mac or **Ctrl** on Windows and press **↑/↓** to choose a reply target. Use **⌘/Ctrl + Shift + ↑** to edit your own messages. |
| [Preview Message](venix/plugins/preview-message/) | Use the composer button or `/preview` to see a draft locally before sending it. |
| [Fix Images Quality](venix/plugins/fix-images-quality/) | Loads original still images from Discord’s CDN and requests lossless proxy previews. |
| [No Screenshare Preview](venix/plugins/no-screenshare-preview/) | Stops Discord from uploading periodic screen share thumbnails. |

<details>
<summary>More Venix plugins</summary>

- **Messages** — [Message Link Embeds](venix/plugins/message-link-embeds/) shows linked messages inline. [Valid Reply](venix/plugins/valid-reply/) retrieves missing messages referenced by replies. [Shiki Codeblocks](venix/plugins/shiki-codeblocks/) adds syntax highlighting themes.
- **Composer** — [Better Upload Button](venix/plugins/better-upload-button/) opens the file picker in one click. [Favorite Emoji First](venix/plugins/favorite-emoji-first/) prioritizes the emoji you configure.
- **People** — [Copy User URLs](venix/plugins/copy-user-urls/), [Mutual Group DMs](venix/plugins/mutual-group-dms/), [Show Connections](venix/plugins/show-connections/), [Voice Indicator](venix/plugins/voice-indicator/) and [Force Owner Crown](venix/plugins/force-owner-crown/) add context to menus, profiles and user names.
- **Message history** — [Message Logger](venix/plugins/message-logger/) retains deleted messages and edits in memory. Saving them to disk is off by default.
- **External links** — [Always Trust](venix/plugins/always-trust/) skips Discord’s confirmation prompts for websites and custom app protocols. Leave it off to keep those prompts.

</details>

## Updates and troubleshooting

**Sunbird → Overview → Updates** checks for runtime and plugin updates. Use **Check for Updates**, then **Apply Updates** when offered. Restart through Sunbird when prompted.

- **A plugin needs a newer Sunbird.** Update the runtime first. The upstream plugin catalog can publish a plugin before a compatible Venix build is available.
- **A patch is off.** Check **Sunbird → Startup → Patch Health** for the affected feature. Compare your Phoenix version with the [Stable builds](https://socram03.github.io/venix/discord.json) before switching builds.
- **A plugin is missing.** Check its source in **Discover** and clear the search and filter in **Plugins**. **Plugins → Manage → Open Folder** opens the plugin directory for the running client.

Use **Restart Without Plugins** in the tray menu to troubleshoot a crash. Safe mode skips JavaScript, WebAssembly and previously approved native plugin libraries for one launch. It also kicks in after two consecutive failed starts.

Spotify Tweaks, Stream Codec Selector, Disable Call Idle, Notification Volume and Custom Sounds need native hooks at startup. Restart after installing or re-enabling them if prompted. For third-party plugins that use the same hooks under other names, launch with `SUNBIRD_MEDIA_HOOKS=1`. Safe mode takes precedence.

Stable is the default. To try upcoming builds, turn on **Sunbird → Developer → Prerelease Channel**. If a prerelease stops launching, quit Discord and run the command for your platform to return to Stable.

**macOS** · Terminal, using the installer downloaded above

```sh
sh "$HOME/Downloads/sunbird-macos.sh" --channel stable
```

**Windows** · PowerShell

```powershell
& "$env:LOCALAPPDATA\Sunbird\sunbird.exe" --channel stable
```

## Development

The [desktop runtime](crates/runtime-desktop/) hosts the native UI integrations. [Venix plugins](venix/plugins/) are TypeScript modules bundled with Bun for QuickJS. Sunbird’s WebAssembly plugins use a [separate interface](wit/).

From the repository root, build and test the JavaScript plugins without changing your Discord installation.

```sh
cd venix
bun install --frozen-lockfile
bun run typecheck
bun run build
bun test
```

<details>
<summary>Sync the full development profile</summary>

Review [the profile](venix/profile.json) and [sync script](venix/scripts/sync-local.ts) first. Sync copies local bundles, fetches upstream WebAssembly plugins, registers the catalog and writes settings. The profile includes 18 JavaScript and 11 WebAssembly plugins. Sync sets Shiki’s theme to Tokyo Night and preserves your Staff Unlock and remote shell preferences. The desktop debug listener starts separately when you open DevTools or launch with `SUNBIRD_DEVTOOLS`.

Quit Discord and back up your Sunbird data first. From `venix/`, replace the example path with the **parent** of the `plugins` folder you opened in Sunbird. Without `--home`, sync checks `LIBDISCORD_DATA_DIR` first. On Windows, automatic detection requires exactly one existing Sunbird data directory.

```sh
bun run sync:local -- --home "/path/to/sunbird"
```

Sync leaves unrelated installed plugins in place. Removing an entry from the profile does not uninstall it.

</details>

Venix publishes [desktop releases](https://github.com/socram03/venix/releases/latest) and [JavaScript plugins](https://github.com/socram03/venix/releases/tag/venix-latest) independently. The [weekly Sunbird review](.github/workflows/upstream-sync.yml) lists upstream changes for maintainers. Maintainers [select fixes individually](CONTRIBUTING.md#reviewing-sunbird-changes), prioritizing stability, privacy and compatibility with the native desktop client.

[Development guide](CONTRIBUTING.md) · [EUPL 1.2](LICENSE)
