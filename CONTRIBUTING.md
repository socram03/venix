# Contributing to Venix

Thanks for contributing to Venix! This repository is a monorepo combining our desktop-focused fork of the Sunbird/Phoenix runtime (`crates/`) with the Venix TypeScript plugin suite (`venix/`).

Read [AGENTS.md](AGENTS.md) for the crate layout, build commands, and binary-locator / safety rules.

## Workflow

All changes go through standard **GitHub Pull Requests** against `main`:

1. Fork or create a feature branch from `main` (e.g., `feat/my-plugin` or `fix/tooltip-offset`).
2. Make your changes and run the relevant checks locally.
3. Open a pull request on GitHub with a clear summary of what changed, why, and which platform(s) and Discord Phoenix build(s) you tested on.

## Adding or Editing a Plugin (`venix/`)

Venix plugins are written in **TypeScript**, bundled to standalone ES modules for QuickJS with **Bun**, and tested against an in-memory SQLite + Gateway harness.

### Structure

```text
venix/plugins/<plugin-name>/
├── manifest.ts   # description, version (semver), author, platform, permissions
└── src/
    └── index.ts  # plugin entrypoint using the `phoenix` global
```

### Checklist for a new plugin

1. Create `venix/plugins/<name>/manifest.ts` and `venix/plugins/<name>/src/index.ts`.
   - Request only the minimum `permissions` needed (`"gateway"`, `"discord"`, `"http"`, `"messages"`, `"hooks"`).
   - Register context menus with `addMenuAction` or `addMessageAction` from `venix/shared/menu.ts`. Pass `icon` for a native Mana icon or omit it for the Venix V on desktop. Submenu entries keep their own icons.
   - Clean up all UI registrations, listeners, and timers in `phoenix.onUnload(...)`.
   - Bump `version` in `manifest.ts` whenever a change should auto-update installed clients.
2. Add the plugin name to `venix/profile.json` if it should be part of the default sync profile.
3. Add tests in `venix/tests/plugins.test.ts` covering its main behavior and unload cleanup.
4. Run validation:
   ```sh
   cd venix
   bun run typecheck
   bun run build
   bun test
   ```
5. Test it live in Discord Phoenix (copy `venix/dist/<name>.js` into Sunbird's `plugins/` folder or run `bun run sync`).

## Runtime, Hooks, and Locators (`crates/`)

Changes to the native Rust loader (`crates/loader`), desktop runtime (`crates/runtime-desktop`), or binary locators (`crates/sigs`) target **macOS (arm64)** and **Windows (x86_64)** Desktop Phoenix.

### Rules

- **No hardcoded binary offsets:** every Discord symbol, struct offset, or ABI check belongs in `crates/sigs` and must pass `sigscan check` on real Discord Phoenix binaries.
- **No panics in Discord's process:** never `.unwrap()` or index unchecked on data read from Discord memory or plugin JS.
- **Safety comments:** every `unsafe` block needs a short `// SAFETY:` comment stating the actual invariant.
- **Keep clippy clean:**
  ```sh
  cargo clippy -p phoenix-sigs -p sigscan -p phoenix-runtime -p phoenix-runtime-desktop -p phoenix-loader --all-targets -- -D warnings
  cargo test -p phoenix-sigs -p phoenix-runtime -p phoenix-runtime-desktop --lib
  ```
- **Verify live on a real client:** a clean build does not prove hooks or GPUI layouts work at runtime.
  - macOS: `cargo build --profile dev-fast -p phoenix-loader && sh scripts/dev-macos.sh launch dev-fast`
  - Windows: `.\scripts\dev.ps1 -Desktop`
  - Binary locators: `sigscan <path-to-Discord-binary> check`

## Privacy and Security

- Never commit, log, or post Discord tokens, `authorization` headers, cookies, emails, or private chat screenshots.
- Any credential-bearing plugin setting must use `type: "secret"` so the runtime scrubs it from logs.
- Never run account-mutating Discord API requests (friend adds, settings PATCHes, guild joins) as tests.

## Commit Style and PRs

- Use short, clear Conventional Commit subjects (e.g., `feat(venix): add voice-indicator plugin`, `fix(sigs): resolve clickable tooltip offset on macOS`).
- Include a screenshot or short clip in the PR description for visual/UI changes (with private chats/names blurred or on a test server).
- Do not commit build artifacts (`target/`, `venix/dist/`, `web/pkg/`).

## CI & Automated Releases

- **`Venix Plugins` (`.github/workflows/venix-plugins.yml`):** runs on `venix/**` pushes (~15s), executes `typecheck`, `build`, and `bun test`, and publishes the rolling `venix-latest` GitHub Release (`external.json` + `.js` bundles).
- **`Venix Fork Release` (`.github/workflows/venix-release.yml`):** runs on Rust/loader/script pushes, builds native `macos-arm64` and `windows-x86_64` artifacts, publishes the latest GitHub Release, and deploys the auto-update index to GitHub Pages (`https://socram03.github.io/venix/`).
- **[Sunbird review](.github/workflows/upstream-sync.yml)** runs on Mondays and on demand. It reads public Git history and writes only a job summary.

## Reviewing Sunbird changes

Keep Discord's native UI and the [desktop profile](venix/profile.json) as the baseline. Prioritize fixes for crashes, startup, updates, privacy, existing plugins and compatibility with supported Discord builds on macOS and Windows. Leave upstream redesigns, cosmetic options, mobile ports and new plugins out by default.

1. Open the latest **Sunbird review** summary. The desktop list is a shortlist. The comparison link includes dependencies, shared code and plugins outside that filter.
2. Fetch `sunbird-tools/sunbird` into an `upstream` remote and inspect candidates with `git show <sha>`. Check whether Venix already handles the case. For an independent fix, use `git cherry-pick -x <sha>` on a topic branch. For a mixed commit, port only the relevant behavior and tests and record the source SHA. Never merge the entire upstream branch.
3. Verify the affected behavior using the checks above. Keep Venix release endpoints, Discord pins and plugin defaults under separate review. When removing unused native code, check the desktop profile and public plugin API for callers first.
4. Once the range has been reviewed, record any deferred fixes and update `REVIEWED_THROUGH` in the workflow to the full upstream SHA shown in the summary. This records a review decision even for skipped commits. It does not change the release or imply the commits were merged.
