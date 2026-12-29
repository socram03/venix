# AGENTS.md

Venix (`socram03/venix`) is a monorepo combining a desktop-first fork of the Sunbird/Phoenix runtime (`crates/`) with the Venix TypeScript plugin suite (`venix/`). "Phoenix" is Discord's native Rust/GPUI desktop client; the runtime, loader crates, and plugin global are named `phoenix`.

## Hard Rules

- **Credentials & privacy:** Phoenix HTTP requests carry the user's `authorization` header. Never log, print, commit, or save tokens, auth headers, cookies, emails, or private chat logs/screenshots. Credential-bearing plugin settings must use `type: "secret"` so `console.rs` scrubs them.
- **No account mutations in tests:** Never send account-mutating Discord API requests (friend adds, settings PATCHes, guild joins) to test code, and never inject fake messages into real channels.
- **Typed boundaries & locators:** Never hardcode Discord binary offsets or raw addresses. Every symbol/offset lookup lives in `crates/sigs`, returns `Found<T>`, and must pass `sigscan check` on real Discord Phoenix binaries (macOS arm64 and Windows x86_64). If a locator misses, degrade that feature cleanly instead of crashing.
- **No panics inside Discord:** Any panic reachable from Discord memory or plugin JS crashes the client. Validate pointers, lengths, and indices; return errors or bail out with `log::warn!`.
- **No committed build output:** Never commit `target/`, `venix/dist/`, `web/pkg/`, or `web/plugins/lib*.so`.
- **Test on a real client:** A clean build does not verify hooks, ABIs, or GPUI layouts. Test desktop changes live and verify `sigscan check` before pushing.

## Repository Layout

| Path | What |
|---|---|
| `venix/plugins/<name>/` | Venix TypeScript plugins (`manifest.ts` + `src/index.ts`), bundled with Bun to QuickJS ES modules and published to `venix-latest`. |
| `venix/types/phoenix.d.ts` | Plugin API TypeScript declarations (keep in sync with `crates/runtime/phoenix.d.ts`). |
| `venix/profile.json` | Default plugin set and settings used by `venix/scripts/sync.ts`. |
| `venix/tests/` | Bun test suite (`plugins.test.ts`) + in-memory SQLite/Gateway/UI test harness (`harness.ts`). |
| `crates/loader` | `libphoenix.dylib` (macOS) / `phoenix.dll` (Windows) — constructor initializes the runtime inside Discord Phoenix. |
| `crates/inject` | Windows `sunbird.exe` injector/launcher (APC `LoadLibraryW` injection, auto-updater against `socram03.github.io/venix`). |
| `crates/runtime` | QuickJS plugin runtime, `phoenix` global API, permissions (`permissions.rs`), gateway/HTTP plumbing, plugin registry (`plugin_registry.rs`), debug shell on `127.0.0.1:4242` (`remote.rs`). |
| `crates/runtime-desktop` | Desktop Phoenix hooks and UI extensions: access gate, GPUI builder (`gpui.rs`, `gpui/card.rs`), native modals (`modal.rs`), rich native tooltips (`tooltip.rs`), server tooltips (`server_tooltip.rs`), message headers/accessories (`headers.rs`, `accessories.rs`), composer & MiniPopover (`composer.rs`), voice join guard (`voice_join.rs`), context menus (`context_menu.rs`), themes (`mana_theme.rs`), per-OS helpers (`os.rs`). |
| `crates/ui-desktop` | OS primitives (clipboard, URL opening, notifications, tray, GPUI surface helpers). |
| `crates/hook` | Image scanner, inline hooking (`sunhook-sys`), and arm64 `sret_caller`/`sret_callee` thunks. Unique mode: a second hook on the same function is refused. |
| `crates/sigs`, `crates/sigscan` | Typed binary index (`Index`/`Op`/`Step`/`flow`), ABI verification, and desktop/mobile locators (`crates/sigs/src/locate/`). `sigscan <binary> check` validates every locator (exit 1 on any miss). |
| `crates/themes` | Semantic theme engine and palette tokens. |
| `scripts/dev-macos.sh` | macOS dev loop: relaunches `Sunbird.app` with local `libphoenix.dylib` and wraps debug-shell endpoints (`health`, `plugins`, `logs`, `eval`). |
| `scripts/dev.ps1` | Windows dev loop (`-Desktop`, `-Test`, `-Sigscan`). |
| `scripts/sunbird-macos.sh`, `scripts/sunbird-linux.sh` | Desktop auto-updating launchers served from GitHub Pages (`socram03.github.io/venix`). |

## Dev & Test Commands

### Venix Plugins (TypeScript / Bun)
```sh
cd venix
bun run typecheck
bun run build
bun test
bun run sync   # installs plugins & updates Sunbird repos.json locally
```

### Rust Checks & Tests
```sh
cargo clippy -p phoenix-sigs -p sigscan -p phoenix-runtime -p phoenix-runtime-desktop -p phoenix-loader --all-targets -- -D warnings
cargo test -p phoenix-sigs -p phoenix-runtime -p phoenix-runtime-desktop --lib
```

### Fast Desktop Loop (macOS)
```sh
# 1. Verify binary locators against installed Discord Phoenix
cargo build --profile dev-fast -p sigscan
./target/dev-fast/sigscan "/Users/socram/Applications/Discord Development.app/Contents/MacOS/Discord Development" check

# 2. Build dev-fast loader (~15-35s incremental) and relaunch Sunbird.app
cargo build --profile dev-fast -p phoenix-loader
sh scripts/dev-macos.sh launch dev-fast

# 3. Inspect live health, loaded plugins, and logs (debug shell on 127.0.0.1:4242)
sh scripts/dev-macos.sh health
sh scripts/dev-macos.sh plugins
sh scripts/dev-macos.sh logs
```

### Fast Desktop Loop (Windows)
```powershell
.\scripts\dev.ps1 -Test
.\scripts\dev.ps1 -Desktop
.\scripts\dev.ps1 -Sigscan check
```

## Code Style & Engineering Rules

- **Formatting:** Rust edition 2024, 3-space indent, max width 100 (`.rustfmt.toml`). Match surrounding formatting; do not reformat untouched code.
- **Lints:** Workspace enables clippy `pedantic` + `nursery` and denies `unsafe_op_in_unsafe_fn`. Fix warnings directly or scope `#[expect(lint, reason = "...")]` to the specific item.
- **Platform cfgs:** Gate arch-specific code with `x86_desktop`, `arm64_desktop`, and `desktop_locators` (set by `crates/platform.rs`). Keep shared helpers (like `RawAnyElement::zeroed`) un-gated if used on both `arm64` and `x86_64`.
- **Unsafe blocks:** Every `unsafe` block requires a `// SAFETY:` comment stating the actual memory/ABI invariant.
- **Locators (`crates/sigs`):** Match through typed `Index`, `Op`, `Step`, and `flow` — never match formatted disassembly text or raw register-hardcoded byte strings. Verify uniqueness (never `.first()` blindly) and check `entry_hookable` + `Abi` before returning a hook target.
- **QuickJS:** QuickJS lacks some browser globals like `URLSearchParams`; test plugins under Bun AND verify compatibility with QuickJS when adding new JS APIs.
- **Commits:** Clear Conventional Commits (`feat:`, `fix:`, `refactor:`, `docs:`). Never add AI co-author trailers.

## Desktop Host Facts

### macOS (`arm64`)
- `Discord Phoenix.app` uses hardened runtime (ignores `DYLD_INSERT_LIBRARIES`). `sunbird-macos.sh` APFS-clones it to `~/Library/Application Support/Sunbird/Sunbird.app`, injects `DYLD_INSERT_LIBRARIES` + `SUNBIRD` in `Info.plist`, and ad-hoc signs it (`krisp.rs` relaxes Krisp's signature check for the running bundle).
- Sunbird data lives in `~/Library/Application Support/libdiscord/sunbird/` (`plugins/`, `plugins.json`, `locators.json`, `repos.json`).
- `__TEXT` is non-writable (`vm_protect(VM_PROT_COPY)` via `Image::write_code`).
- **ABI:** For large sret structs (`AnyElement`, `Div`, `Clickable`), x86-64 passes `out` in arg 0 (`rcx`/`rdi`) while arm64 passes `out` in `x8`. Use `phoenix_hook::image::sret_caller` / `sret_callee` (or `crate::hook_sret`) for sret functions; plain pointer-returning functions that take `out` in `x0` use `image.hook_entry`.
- `locators.json` stores ASLR-slided runtime addresses (`sigscan` prints preferred-base addresses starting at `0x100000000`).
- Stream logs: `/usr/bin/log stream --predicate 'eventMessage CONTAINS "phoenix:"'`. Pass `-ApplePersistenceIgnoreState YES` on relaunches to avoid the macOS reopen-windows prompt.

### Windows (`x86_64`)
- `sunbird.exe` (`crates/inject`) launches `Discord.exe` suspended (`CREATE_SUSPENDED`), queues `LoadLibraryW(phoenix.dll)` via APC, and resumes it so hooks install before Discord's threads start.
- Data directory is `<DiscordData>\sunbird` (or `%LOCALAPPDATA%\DiscordPhoenix\sunbird` / junctioned to SSD install dir). Running `phoenix.dll` / `sunbird.exe` are renamed to `.old` during self-update.
- **ABI:** Win64 passes first 4 args in `rcx`, `rdx`, `r8`, `r9`, then stack `[rsp+0x28]`. Watch stack arity on detours (`locate::stack_arity`) — forwarding fewer args than Discord reads corrupts stack slots.
- **UI thread:** `ShellExecuteW`, message boxes, and file pickers must run off Discord's GPUI thread (they pump Win32 messages and re-enter GPUI). Shortcuts use a parked `WH_GETMESSAGE` thread; redraws use `WM_GPUI_FORCE_UPDATE_WINDOW`.
- `locators.json.base` is the first section base (`module_base + 0x1000`), not the PE image base (`0x140000000` preferred).

## CI & Releases

- **`.github/workflows/venix-plugins.yml`:** triggers on `venix/**`, builds & tests all JS plugins, updates the rolling `venix-latest` GitHub Release.
- **`.github/workflows/venix-release.yml`:** triggers on Rust/loader/script changes (ignores `venix/**` and `*.md`), builds native `macos-latest` (`arm64`) and `windows-latest` (`x86_64`), publishes the latest GitHub Release, and deploys `https://socram03.github.io/venix/`.
- **`.github/workflows/upstream-sync.yml`:** read-only Monday report on Sunbird desktop changes. Follow [the selection criteria](CONTRIBUTING.md#reviewing-sunbird-changes) and port individual fixes for existing Venix behavior. Never merge upstream wholesale.
