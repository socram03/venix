//! The General and Updater tabs: Sunbird's own switches and its update state.

use std::sync::{
   Arc,
   OnceLock,
};

use phoenix_runtime::{
   PluginInfo,
   update::{
      self,
      Channel,
   },
};

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   ChannelStep,
   RELEASE,
   RawDiv,
   SunbirdSection,
   UiState,
   chrome,
   page,
};
#[cfg(any(windows, target_os = "linux"))]
use std::sync::PoisonError;
#[cfg(any(windows, target_os = "linux"))]
use super::{
   DiscordStep,
   SELECT_FN_VTBL,
   UI_STATE,
   fraction,
   native_select,
   register_action,
};

pub(super) const SERVER_INVITE: &str = "https://discord.gg/HuJbSbZctZ";

pub(super) fn render_tab(
   b: &Builder,
   mut root: RawDiv,
   ui: &UiState,
   all: &[PluginInfo],
) -> RawDiv {
   let total = all.len();
   let enabled = all.iter().filter(|plugin| plugin.state.is_on()).count();
   let sub = if total == 0 {
      format!("v{RELEASE} · No plugins installed yet")
   } else {
      format!("v{RELEASE} · {enabled} of {total} plugins on")
   };

   if !crate::settings::has_expandable_subnav() {
      // Some builds support native sidebar pages but lack the custom entry
      // needed for nested rows. Keep the same sections reachable in-page.
      let mut bar = b.h_row(chrome::SPACE_SM, false);
      for section in SunbirdSection::ALL {
         let variant = if section == ui.sunbird_section {
            BtnVariant::Primary
         } else {
            BtnVariant::Secondary
         };
         bar = b.push_button(
            bar,
            &format!("sunbird-section-{}", section.label()),
            section.label(),
            variant,
            BtnSize::Small,
            Action::SetSection(section),
         );
      }
      root = b.push_div(root, bar);
   }

   match ui.sunbird_section {
      SunbirdSection::Overview => {
         root = b.push_div(root, page::page_header(b, "Sunbird", Some(&sub)));
         if let Some(notice) = page::status_notice(b, true) {
            root = b.push_div(root, notice);
         }
         root = heading(b, root, "Updates");
         root = b.push_div(root, updates_card(b));
         root = heading(b, root, "Community");
         b.push_div(root, community_card(b))
      },
      SunbirdSection::Startup => {
         root = b.push_div(
            root,
            page::page_header(
               b,
               "Startup",
               Some("Launch behavior and patch health on this Discord build"),
            ),
         );
         if let Some(notice) = page::status_notice(b, false) {
            root = b.push_div(root, notice);
         }
         b.push_div(root, startup_card(b))
      },
      SunbirdSection::Developer => {
         root = b.push_div(
            root,
            page::page_header(
               b,
               "Developer",
               Some("Runtime tools, staff unlock, prerelease channels, and build controls"),
            ),
         );
         root = heading(b, root, "Runtime & Tools");
         root = b.push_div(root, developer_card(b));
         root = heading(b, root, "Release Channel & Builds");
         b.push_div(root, release_channel_card(b, ui))
      },
   }
}

/// A muted heading above a card, so a long tab reads as groups.
fn heading(b: &Builder, mut root: RawDiv, title: &str) -> RawDiv {
   if let Some(label) = page::section_heading(b, title) {
      root = b.push_div(root, label);
   }
   root
}

/// Discord's staff switches, Sunbird's developer mode, and the runtime
/// controls.
fn developer_card(b: &Builder) -> RawDiv {
   let mut dev_card = b.card(12.0, 16.0, chrome::RADIUS_CARD, 0.22);
   dev_card = b.push_div(
      dev_card,
      b.switch_row(
         "sunbird-staff-unlock",
         "Staff Unlock",
         Some("Unlock Discord staff-only settings, experiments, and internal developer menus."),
         phoenix_runtime::staff_enabled(),
         Action::ToggleStaff,
      ),
   );
   dev_card = b.push_div(dev_card, b.divider());
   dev_card = b.push_div(
      dev_card,
      b.switch_row(
         "sunbird-developer-mode",
         "Developer Mode",
         Some(
            "Unlock unsupported options such as installing any Windows Discord build from \
             manifests. You will not receive support while this is enabled.",
         ),
         crate::config::load().developer_mode,
         Action::ToggleDeveloperMode,
      ),
   );
   dev_card = b.push_div(dev_card, b.divider());
   dev_card = b.push_div(
      dev_card,
      b.action_row(
         "sunbird-reload-all",
         "Reload All Plugins",
         "Re-evaluate every enabled plugin without restarting Discord.",
         "Reload All",
         BtnVariant::Secondary,
         BtnSize::Medium,
         Action::ReloadAll,
      ),
   );
   dev_card = b.push_div(dev_card, b.divider());
   dev_card = b.push_div(
      dev_card,
      b.action_row(
         "sunbird-open-devtools",
         "Runtime Console & DevTools",
         &format!(
            "Evaluate JavaScript in QuickJS and view live runtime logs ({}).",
            phoenix_ui_desktop::DEVTOOLS_SHORTCUT
         ),
         "Open DevTools",
         BtnVariant::Secondary,
         BtnSize::Medium,
         Action::OpenDevTools,
      ),
   );
   dev_card = b.push_div(dev_card, b.divider());
   let (desc, button, action) = if crate::safe_mode::reason().is_some() {
      (
         "Plugins are off for this start. Restart to load them again.",
         "Restart Normally",
         Action::RestartSunbird,
      )
   } else {
      (
         "Restart Discord with every plugin off for one start, to find one that crashes or \
          freezes it. Your plugin choices are kept.",
         "Restart Without Plugins",
         Action::RestartWithoutPlugins,
      )
   };
   dev_card = b.push_div(
      dev_card,
      b.action_row(
         "sunbird-safe-mode",
         "Safe Mode",
         desc,
         button,
         BtnVariant::Secondary,
         BtnSize::Medium,
         action,
      ),
   );
   dev_card
}

/// How the launcher starts Sunbird (`launcher.conf`), and what failed to hook.
fn startup_card(b: &Builder) -> RawDiv {
   let config = crate::config::load();
   let mut start_card = b.card(12.0, 16.0, chrome::RADIUS_CARD, 0.22);
   start_card = b.push_div(
      start_card,
      b.switch_row(
         "sunbird-auto-start",
         "Start Sunbird on login",
         Some("Open Discord with Sunbird when you sign in to your computer."),
         config.auto_start,
         Action::SetStartupSetting(|config, on| config.auto_start = on),
      ),
   );
   #[cfg(windows)]
   {
      start_card = b.push_div(start_card, b.divider());
      start_card = b.push_div(
         start_card,
         b.switch_row(
            "sunbird-start-minimized",
            "Start minimized on login",
            Some("Open Discord in the system tray when Sunbird starts at Windows sign-in."),
            config.start_minimized,
            Action::SetStartupSetting(|config, on| config.start_minimized = on),
         ),
      );
      start_card = b.push_div(start_card, b.divider());
      start_card = b.push_div(
         start_card,
         b.switch_row(
            "sunbird-redirect-discord",
            "Open Discord links and login entries with Sunbird",
            Some(
               "After restart, rewrite discord:// and Discord login entries in the Windows \
                registry and remove duplicate login entries. Turning this off stops future \
                changes after restart. It won't restore previous entries.",
            ),
            config.redirect_discord,
            Action::SetDiscordRedirect,
         ),
      );
   }
   let failed = crate::health::snapshot().feature_failures();
   if !failed.is_empty() {
      let names = failed
         .iter()
         .map(|patch| patch.name)
         .collect::<Vec<_>>()
         .join(", ");
      start_card = b.push_div(start_card, b.divider());
      start_card = b.push_div(
         start_card,
         b.text_block(
            "Patch Health",
            &format!(
               "Some features did not hook on this Discord build and are off: {names}. The rest \
                of Sunbird works."
            ),
         ),
      );
   }
   start_card
}

/// Sunbird's own update check and auto-update toggle.
fn updates_card(b: &Builder) -> RawDiv {
   let config = crate::config::load();
   let (desc, button, variant, action) = update_state();
   let mut card = b.card(12.0, 16.0, chrome::RADIUS_CARD, 0.22);
   card = b.push_div(
      card,
      b.action_row(
         "sunbird-updates",
         "Sunbird Updates",
         &desc,
         button,
         variant,
         BtnSize::Medium,
         action,
      ),
   );
   card = b.push_div(card, b.divider());
   card = b.push_div(
      card,
      b.switch_row(
         "sunbird-auto-update",
         "Auto-update Sunbird on launch",
         Some("Download the newest Sunbird loader each time the launcher starts Discord."),
         config.auto_update,
         Action::SetStartupSetting(|config, on| config.auto_update = on),
      ),
   );
   #[cfg(target_os = "macos")]
   if let Some(row) = discord_info_row(b) {
      card = b.push_div(b.push_div(card, b.divider()), row);
   }
   card
}

/// Prerelease channel and Discord build/manifest controls shown under
/// `Sunbird -> Developer`.
fn release_channel_card(b: &Builder, ui: &UiState) -> RawDiv {
   let config = crate::config::load();
   let card = b.card(12.0, 16.0, chrome::RADIUS_CARD, 0.22);
   let card = b.push_div(card, channel_row(b));
   push_build_rows(b, card, ui, config)
}

fn push_build_rows(
   b: &Builder,
   mut card: RawDiv,
   ui: &UiState,
   config: crate::config::LauncherConfig,
) -> RawDiv {
   #[cfg(any(windows, target_os = "linux"))]
   {
      let staging = matches!(
         crate::channel_gate::gate(),
         crate::channel_gate::Gate::Staging(_)
      );
      let active_download = matches!(
         crate::discord_update::state(),
         crate::discord_update::State::Downloading { .. }
            | crate::discord_update::State::Unpacking(_)
            | crate::discord_update::State::Ready(_)
            | crate::discord_update::State::Failed(_)
      );
      let expanded = ui.discord_build_open || active_download;
      card = b.push_div(card, b.divider());
      card = b.push_div(
         card,
         b.action_row(
            "sunbird-discord-build-toggle",
            "Discord Build",
            "Manage Discord Phoenix updates and developer manifest installs.",
            if expanded { "Hide" } else { "Show" },
            BtnVariant::Secondary,
            BtnSize::Small,
            Action::ToggleDiscordBuild,
         ),
      );
      if expanded {
         if !staging {
            card = b.push_div(b.push_div(card, b.divider()), discord_row(b));
         }
         if config.developer_mode {
            card = b.push_div(b.push_div(card, b.divider()), discord_manifest_row(b));
         }
      }
   }
   #[cfg(target_os = "macos")]
   {
      let _ = (ui, config);
      if let Some(row) = discord_info_row(b) {
         card = b.push_div(b.push_div(card, b.divider()), row);
      }
   }
   card
}

fn community_card(b: &Builder) -> RawDiv {
   let mut card = b.card(12.0, 16.0, chrome::RADIUS_CARD, 0.22);
   card = b.push_div(card, server_row(b));
   card
}

/// The Stable/Prerelease switch. The launcher fetches the chosen channel's
/// loader when it next starts Discord, and this run keeps the channel it
/// started with until then, so a switch shows a restart. A switch to
/// prerelease waits for the Discord build prerelease needs
/// (`channel_gate`), and the switch stays off meanwhile.
fn channel_row(b: &Builder) -> RawDiv {
   use crate::channel_gate::Gate;

   let chosen = crate::config::load().channel;
   let active = update::channel();
   let gate = crate::channel_gate::gate();
   let desc = match (&gate, chosen, active) {
      (Gate::Checking, ..) => "Checking which Discord build Prerelease needs...".to_owned(),
      (_, Channel::Stable, Channel::Stable) => {
         "Get Sunbird builds from the prerelease branch before they reach a release. They can \
          break: if one won't start, run Sunbird's installer or launcher with --channel stable."
            .to_owned()
      },
      (_, Channel::Prerelease, Channel::Prerelease) => {
         format!(
            "On the prerelease channel (build {}). Turn this off to go back to Stable.",
            update::VERSION
         )
      },
      _ => {
         format!(
            "On {} until Discord restarts, then {}.",
            active.label(),
            chosen.label()
         )
      },
   };
   let switch = b.switch_row(
      "sunbird-prerelease",
      "Prerelease Channel",
      Some(&desc),
      chosen == Channel::Prerelease,
      Action::SetPrerelease,
   );
   let mut stack = b.v_stack(8.0);
   stack = b.push_div(stack, switch);
   stack = channel_prompt(b, stack, &gate);
   if chosen == active {
      return stack;
   }
   // A Discord staged for the switch goes in through the launcher's own
   // restart, which a stale launcher wouldn't do.
   #[cfg(any(windows, target_os = "linux"))]
   let restart = if matches!(
      crate::discord_update::state(),
      crate::discord_update::State::Ready(_)
   ) {
      Action::DiscordUpdate(DiscordStep::Restart)
   } else {
      Action::RestartSunbird
   };
   #[cfg(not(any(windows, target_os = "linux")))]
   let restart = Action::RestartSunbird;
   b.push_div(
      stack,
      b.action_row(
         "sunbird-channel-restart",
         "Restart Needed",
         &format!(
            "The launcher fetches Sunbird from {} when it starts Discord again.",
            chosen.label()
         ),
         "Restart Discord",
         BtnVariant::Primary,
         BtnSize::Medium,
         restart,
      ),
   )
}

/// What a switch to prerelease waits on or found, under the switch.
fn channel_prompt(b: &Builder, mut stack: RawDiv, gate: &crate::channel_gate::Gate) -> RawDiv {
   use crate::channel_gate::Gate;

   match gate {
      Gate::Offer(pin) => {
         let (title, body) = crate::channel_gate::offer_text(pin);
         stack = b.push_div(stack, b.text_block(&title, &body));
         let mut buttons = b.h_row(8.0, false);
         buttons = b.push_button(
            buttons,
            "sunbird-channel-download",
            "Download",
            BtnVariant::Primary,
            BtnSize::Medium,
            Action::ChannelStep(ChannelStep::Download),
         );
         buttons = b.push_button(
            buttons,
            "sunbird-channel-cancel",
            "Cancel",
            BtnVariant::Secondary,
            BtnSize::Medium,
            Action::ChannelStep(ChannelStep::Cancel),
         );
         stack = b.push_div(stack, buttons);
      },
      #[cfg(any(windows, target_os = "linux"))]
      Gate::Staging(pin) => {
         let (line, fraction) =
            crate::discord_update::describe(&crate::discord_update::state());
         stack = b.push_div(
            stack,
            b.action_row(
               "sunbird-channel-staging",
               &format!("Downloading Discord {} for Prerelease", pin.version),
               &line,
               "Cancel",
               BtnVariant::Secondary,
               BtnSize::Medium,
               Action::ChannelStep(ChannelStep::Cancel),
            ),
         );
         stack = b.push_div(stack, b.progress_bar(fraction.unwrap_or(0.0)));
      },
      Gate::Refused(why) => {
         stack = b.push_div(stack, b.text_block("Channel not switched", why));
      },
      Gate::Note(note) => {
         stack = b.push_div(stack, b.text_block("Discord", note));
      },
      _ => {},
   }
   stack
}

/// Asks for explicit confirmation before enabling Sunbird Developer Mode.
pub(super) fn confirm_developer_mode() {
   use crate::modal::{
      ModalButton,
      ModalSection,
      PageModalSpec,
   };

   let page_id = Arc::new(OnceLock::<u64>::new());
   let close_id = Arc::clone(&page_id);
   let id = crate::modal::open_page(PageModalSpec {
      title:    "Enable Sunbird Developer Mode?".to_owned(),
      sections: vec![
         ModalSection::Text {
            title: Some("No support while enabled".to_owned()),
            text:  "Developer Mode unlocks unsupported tools such as installing unverified or \
                    older Discord builds from manifests. Builds installed this way can break \
                    Sunbird patches or crash Discord.\n\nYou will not receive support while \
                    Developer Mode is enabled."
               .to_owned(),
         },
         ModalSection::Footer(vec![ModalButton {
            label:    "Enable Developer Mode".to_owned(),
            icon:     None,
            size:     None,
            danger:   true,
            primary:  false,
            on_press: Arc::new(move || {
               if let Some(&id) = close_id.get() {
                  crate::modal::close_page(id);
               }
               crate::config::update(|config| config.developer_mode = true);
               std::thread::spawn(crate::config::save_or_report);
               log::warn!("sunbird developer mode enabled");
               crate::settings::refresh();
            }),
         }]),
      ],
      frames:   Vec::new(),
   });
   let _ = page_id.set(id);
}

#[cfg(any(windows, target_os = "linux"))]
pub(super) fn run_discord_step(step: DiscordStep) {
   use crate::discord_update as discord;
   match step {
      DiscordStep::Check => discord::check(),
      DiscordStep::Download => discord::download(),
      DiscordStep::Cancel => discord::cancel(),
      DiscordStep::Restart => discord::restart(),
      DiscordStep::RefreshManifests => discord::refresh_manifests(),
      DiscordStep::SelectManifest(index) => {
         UI_STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .manifest_open = false;
         discord::select_manifest(index);
      },
      DiscordStep::ToggleManifestMenu => {
         let mut ui = UI_STATE.lock().unwrap_or_else(PoisonError::into_inner);
         ui.manifest_open = !ui.manifest_open;
         drop(ui);
         crate::settings::refresh();
      },
      DiscordStep::InstallSelected => discord::install_selected_manifest(),
      DiscordStep::CustomManifest => open_custom_manifest_prompt(),
   }
}

/// Developer-mode inline select and controls to install any Discord
/// build from live manifests or a custom channel/version.
#[cfg(any(windows, target_os = "linux"))]
fn discord_manifest_row(b: &Builder) -> RawDiv {
   use crate::discord_update::{
      self as discord,
      ManifestState,
   };

   let state = discord::manifests();
   if matches!(state, ManifestState::Unchecked) {
      discord::refresh_manifests();
   }
   let busy = discord::busy();
   let mut stack = b.v_stack(10.0);

   match state {
      ManifestState::Unchecked | ManifestState::Loading => {
         b.push_div(
            stack,
            b.action_row(
               "sunbird-discord-manifest-loading",
               "Discord Manifest Builds",
               "Fetching live Discord manifests (canary, development, ptb, stable) and Sunbird's \
                pinned build...",
               "Loading...",
               BtnVariant::Secondary,
               BtnSize::Medium,
               Action::DiscordUpdate(DiscordStep::RefreshManifests),
            ),
         )
      },
      ManifestState::Loaded { catalog, selected } => {
         let desc = "Developer Mode: select any Discord build from live manifests (including \
                     downgrades and channel switches) or enter a custom channel and version.";
         stack = b.push_div(stack, b.text_block("Discord Manifest Builds", desc));
         let actions = discord_manifest_actions(b, !catalog.entries.is_empty(), busy);
         if catalog.entries.is_empty() {
            return b.push_div(stack, actions);
         }
         discord_manifest_picker(b, stack, &catalog.entries, selected, actions)
      },
   }
}

#[cfg(any(windows, target_os = "linux"))]
fn discord_manifest_actions(b: &Builder, has_entries: bool, busy: bool) -> RawDiv {
   let mut actions = b.h_row(8.0, true);
   if has_entries {
      let install_label = if busy { "Working..." } else { "Install" };
      actions = b.push_button(
         actions,
         "sunbird-discord-manifest-install",
         install_label,
         BtnVariant::Primary,
         BtnSize::Medium,
         Action::DiscordUpdate(DiscordStep::InstallSelected),
      );
   }
   actions = b.push_button(
      actions,
      "sunbird-discord-manifest-custom",
      "Custom...",
      BtnVariant::Secondary,
      BtnSize::Medium,
      Action::DiscordUpdate(DiscordStep::CustomManifest),
   );
   b.push_button(
      actions,
      "sunbird-discord-manifest-refresh",
      "Refresh",
      BtnVariant::Secondary,
      BtnSize::Medium,
      Action::DiscordUpdate(DiscordStep::RefreshManifests),
   )
}

#[cfg(any(windows, target_os = "linux"))]
fn discord_manifest_picker(
   b: &Builder,
   mut stack: RawDiv,
   entries: &[crate::discord_update::ManifestEntry],
   selected: usize,
   actions: RawDiv,
) -> RawDiv {
   let chosen = selected.min(entries.len().saturating_sub(1));
   let names: Vec<&str> = entries.iter().map(|entry| entry.label.as_str()).collect();
   let choose = register_action(Action::Choose(
      (0..entries.len())
         .map(|idx| Action::DiscordUpdate(DiscordStep::SelectManifest(idx)))
         .collect(),
   ));

   let mut controls = b.h_row(12.0, true);
   if b.sym.div_push_any.is_some()
      && let Some(mut select) = native_select(
         "sunbird-discord-manifest-select",
         &names,
         Some(chosen),
         &raw const SELECT_FN_VTBL,
         choose,
      )
   {
      let mut wrap = b.raw_div();
      b.style_div(&mut wrap, |s| s.length(s.at.size[0], fraction(0.55)));
      if b.push_any(&mut wrap, &mut select) {
         controls = b.push_div(controls, wrap);
         controls = b.push_div(controls, actions);
         return b.push_div(stack, controls);
      }
   }

   let open = UI_STATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .manifest_open;
   let labels: Vec<(&str, bool)> = names
      .iter()
      .enumerate()
      .map(|(idx, &label)| (label, idx == chosen))
      .collect();
   let current_label = names.get(chosen).copied().unwrap_or("Select build");
   let (picker, menu) = b.dropdown(current_label, open, &labels, false, |div, at| {
      let action = at.map_or(
         Action::DiscordUpdate(DiscordStep::ToggleManifestMenu),
         |idx| Action::DiscordUpdate(DiscordStep::SelectManifest(idx)),
      );
      b.clickable(div, action)
   });
   controls = b.push_div(controls, picker);
   controls = b.push_div(controls, actions);
   stack = b.push_div(stack, controls);
   if let Some(menu) = menu {
      stack = b.push_div(stack, menu);
   }
   stack
}

#[cfg(any(windows, target_os = "linux"))]
fn open_custom_manifest_prompt() {
   use crate::modal::Prompt;

   if crate::discord_update::busy() {
      phoenix_ui_desktop::toast("A Discord download is already in progress.");
      return;
   }
   let known = crate::discord_update::known_manifests();
   crate::modal::open_prompt(Prompt {
      title:     "Channel & version (e.g. canary 2.0.100809 or development 2.0.1)".to_owned(),
      on_submit: Arc::new(move |text| {
         match crate::discord_update::parse_custom_manifest(&text, &known) {
            Ok(entry) => crate::discord_update::install_manifest(entry),
            Err(err) => phoenix_ui_desktop::toast(&err),
         }
      }),
   });
}

/// Discord's own update: the pinned build, downloaded only on a press, with
/// a bar while it downloads.
#[cfg(any(windows, target_os = "linux"))]
fn discord_row(b: &Builder) -> RawDiv {
   use crate::discord_update::{
      self as discord,
      State,
   };
   let state = discord::state();
   if matches!(state, State::Unchecked) {
      discord::check();
   }
   let (line, fraction) = discord::describe(&state);
   let (label, variant, step) = match state {
      State::Unchecked | State::Checking => {
         ("Checking...", BtnVariant::Secondary, DiscordStep::Check)
      },
      State::Current => ("Check Again", BtnVariant::Secondary, DiscordStep::Check),
      #[cfg(target_os = "linux")]
      State::Unmanaged => ("Check Again", BtnVariant::Secondary, DiscordStep::Check),
      #[cfg(windows)]
      State::ChannelInstall => ("Check Again", BtnVariant::Secondary, DiscordStep::Check),
      State::Available(_) => ("Download", BtnVariant::Primary, DiscordStep::Download),
      State::Downloading { .. } => ("Cancel", BtnVariant::Secondary, DiscordStep::Cancel),
      State::Unpacking(_) => ("Working...", BtnVariant::Secondary, DiscordStep::Check),
      State::Ready(_) => ("Restart Discord", BtnVariant::Primary, DiscordStep::Restart),
      State::Failed(_) => ("Try Again", BtnVariant::Secondary, DiscordStep::Check),
   };
   let row = b.action_row(
      "sunbird-discord-update",
      "Discord",
      &line,
      label,
      variant,
      BtnSize::Medium,
      Action::DiscordUpdate(step),
   );
   let Some(fraction) = fraction else {
      return row;
   };
   let mut stack = b.v_stack(8.0);
   stack = b.push_div(stack, row);
   b.push_div(stack, b.progress_bar(fraction))
}

/// The installed Discord and the builds Sunbird is tested with. Discord's
/// own updater keeps it current on macOS, so there is nothing to download.
#[cfg(target_os = "macos")]
fn discord_info_row(b: &Builder) -> Option<RawDiv> {
   static FETCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

   let Some(pins) = crate::discord_pins::last() else {
      if !FETCHING.swap(true, std::sync::atomic::Ordering::Relaxed) {
         std::thread::spawn(|| {
            if crate::discord_pins::fetch().is_ok() {
               crate::settings::refresh();
            }
         });
      }
      return None;
   };
   let line = pins.summary(crate::discord_version::installed().as_deref());
   (!line.is_empty()).then(|| b.text_block("Discord", &line))
}

fn server_row(b: &Builder) -> RawDiv {
   b.action_row(
      "sunbird-join-server",
      "Sunbird Discord Server",
      "Get help, report bugs, and follow new releases.",
      "Join Server",
      BtnVariant::Secondary,
      BtnSize::Medium,
      Action::JoinServer,
   )
}

fn update_state() -> (String, &'static str, BtnVariant, Action) {
   let status = update::status();
   if update::busy() {
      return (
         status.unwrap_or_else(|| "Checking for updates...".to_owned()),
         "Working...",
         BtnVariant::Secondary,
         Action::CheckUpdates,
      );
   }
   if let Some(found) = update::found() {
      if let Some(version) = &found.loader
         && crate::update_is_staged(&found)
      {
         return (
            format!("Sunbird {version} is ready. Restart to apply it."),
            "Restart Sunbird",
            BtnVariant::Primary,
            Action::RestartSunbird,
         );
      }
      if let Some(version) = &found.loader
         && let Some(why) = crate::managed::kept(version)
         && !crate::loader_is_installed(version)
      {
         return (
            status.unwrap_or_else(|| {
               format!(
                  "Sunbird {version} was installed, but the restart did not load it: {}.",
                  why.describe()
               )
            }),
            "Apply Updates",
            BtnVariant::Primary,
            Action::ApplyUpdates,
         );
      }
      if !found.plugins.is_empty() {
         let plugins = found.plugins.join(", ");
         let desc = found.loader.as_ref().map_or_else(
            || {
               development_note().map_or_else(
                  || format!("Plugin updates ready: {plugins}"),
                  |note| format!("Plugin updates ready: {plugins} · {note}"),
               )
            },
            |version| {
               let hint = if crate::loader_is_installed(version) {
                  " (restart to apply)"
               } else if crate::recovery::installs_loader() {
                  ""
               } else {
                  " (restart to update)"
               };
               format!("Plugin updates ready: {plugins} · Sunbird {version} available{hint}")
            },
         );
         return (
            status.unwrap_or(desc),
            "Apply Updates",
            BtnVariant::Primary,
            Action::ApplyUpdates,
         );
      }
      if let Some(version) = found.loader {
         if crate::recovery::installs_loader() {
            return (
               status.unwrap_or_else(|| format!("Sunbird {version} is available.")),
               "Apply Updates",
               BtnVariant::Primary,
               Action::ApplyUpdates,
            );
         }
         return (
            format!("Sunbird {version} is available — restart Sunbird to update."),
            "Check for Updates",
            BtnVariant::Secondary,
            Action::CheckUpdates,
         );
      }
   }
   (
      status.unwrap_or_else(|| {
         development_note().map_or_else(
            || {
               format!(
                  "Sunbird {RELEASE} is up to date (build {}).",
                  update::VERSION
               )
            },
            |note| format!("{note}. Sunbird {RELEASE} (build {}).", update::VERSION),
         )
      }),
      "Check for Updates",
      BtnVariant::Secondary,
      Action::CheckUpdates,
   )
}

/// The update page's line for a development build, which never takes the
/// site's loader.
fn development_note() -> Option<String> {
   crate::managed::loader().updates().development_note()
}
