//! The Plugins tab: search, filter, Manage menu, and a single-column Discord-
//! style grouped list where clicking a row's text opens its settings modal and
//! the right-hand switch stays an independent sibling.

use std::sync::Arc;

use phoenix_runtime::PluginInfo;

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   DesktopCompat,
   OpenMenu,
   PluginFilter,
   RawDiv,
   UiState,
   chrome,
   matches_query,
   page,
};

/// Settings' gear, for a row whose plugin or theme has settings.
pub(super) const GEAR_SVG: &str =
   "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path fill-rule=\"evenodd\" \
    d=\"M19.90 9.81 L22.64 10.17 L22.64 13.83 L19.90 14.19 L19.13 16.04 L20.82 18.23 L18.23 20.82 \
    L16.04 19.13 L14.19 19.90 L13.83 22.64 L10.17 22.64 L9.81 19.90 L7.96 19.13 L5.77 20.82 L3.18 \
    18.23 L4.87 16.04 L4.10 14.19 L1.36 13.83 L1.36 10.17 L4.10 9.81 L4.87 7.96 L3.18 5.77 L5.77 \
    3.18 L7.96 4.87 L9.81 4.10 L10.17 1.36 L13.83 1.36 L14.19 4.10 L16.04 4.87 L18.23 3.18 L20.82 \
    5.77 L19.13 7.96Z M12 8.6 A3.4 3.4 0 1 0 12 15.4 A3.4 3.4 0 1 0 12 8.6Z\"/></svg>";

/// An `i` in a ring, for a row whose plugin has only details.
const INFO_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\"><path \
                        fill-rule=\"evenodd\" d=\"M12 2 A10 10 0 1 0 12 22 A10 10 0 1 0 12 2Z M12 \
                        3.8 A8.2 8.2 0 1 1 12 20.2 A8.2 8.2 0 1 1 12 3.8Z M10.9 10.5 H13.1 V17 \
                        H10.9Z M12 6.4 A1.35 1.35 0 1 0 12 9.1 A1.35 1.35 0 1 0 12 6.4Z\"/></svg>";

/// Header, conditional Safe Mode notice, toolbar + Manage menu, and the
/// single-column grouped plugin list.
pub(super) fn render_tab(
   b: &Builder,
   mut root: RawDiv,
   plugins: &[PluginInfo],
   ui: &UiState,
   search: Option<crate::modal::PageField>,
) -> RawDiv {
   const FILTERS: [PluginFilter; 3] = [
      PluginFilter::All,
      PluginFilter::Enabled,
      PluginFilter::Disabled,
   ];

   let total = plugins.len();
   let enabled = plugins.iter().filter(|plugin| plugin.state.is_on()).count();
   let subtitle = if total == 0 {
      "No plugins installed yet. Open Discover to browse available plugins.".to_owned()
   } else {
      format!("{enabled} of {total} enabled · click any row to configure")
   };
   root = b.push_div(root, page::page_header(b, "Plugins", Some(&subtitle)));
   if let Some(notice) = page::status_notice(b, false) {
      root = b.push_div(root, notice);
   }

   let dropdown = page::Dropdown {
      label:   ui.filter.label(),
      open:    ui.is_open(OpenMenu::PluginFilter),
      toggle:  Action::ToggleFilterMenu,
      options: FILTERS
         .into_iter()
         .map(|filter| {
            (
               filter.label(),
               filter == ui.filter,
               Action::SetFilter(filter),
            )
         })
         .collect(),
   };
   let (mut root, query) =
      page::toolbar(b, root, search, Some(&dropdown), toolbar_actions(b, ui));
   if ui.is_open(OpenMenu::PluginManage) {
      root = b.push_div(root, manage_drawer(b));
   }

   let listed = listed_plugins(plugins, ui.filter, &query);
   let bulk = (!listed.is_empty()).then(|| {
      let names = listed.iter().map(|plugin| plugin.name.clone()).collect();
      bulk_actions(b, names)
   });
   let rows = listed
      .into_iter()
      .map(|plugin| plugin_row(b, plugin))
      .collect();
   let (empty_title, empty_body) = if plugins.is_empty() {
      ("No plugins installed", "Open Discover to install plugins.")
   } else {
      ("No matching plugins", "Try clearing your search or filter.")
   };
   b.push_div(
      root,
      page::grouped_list(b, "Installed", rows, empty_title, empty_body, bulk),
   )
}

/// Rows and bulk actions share the same snapshot, including the search query.
fn listed_plugins<'a>(
   plugins: &'a [PluginInfo],
   filter: PluginFilter,
   query: &str,
) -> Vec<&'a PluginInfo> {
   plugins
      .iter()
      .filter(|plugin| {
         filter.keeps(plugin)
            && matches_query(&plugin.name, plugin.header.description.as_deref(), query)
      })
      .collect()
}

/// Neutral Secondary bulk controls beside the installed plugin count.
fn bulk_actions(b: &Builder, names: Arc<[String]>) -> RawDiv {
   let mut actions = b.h_row(chrome::SPACE_SM, false);
   actions = b.push_button(
      actions,
      "sunbird-plugins-enable-all",
      "Enable All",
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::SetPlugins(Arc::clone(&names), true),
   );
   b.push_button(
      actions,
      "sunbird-plugins-disable-all",
      "Disable All",
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::SetPlugins(names, false),
   )
}

/// Shows Sunbird's plugins folder in the file manager. The opener waits for
/// its child, so it runs off Discord's UI thread.
pub(super) fn open_folder() {
   let Some(dir) = phoenix_runtime::state().map(phoenix_runtime::State::plugins_dir) else {
      return;
   };
   std::thread::spawn(move || crate::gpui_theme::open_dir(&dir));
}

/// Copies the plugin list to the clipboard, as there is no save dialog to
/// write it with.
pub(super) fn export_list() {
   let copied = phoenix_runtime::plugin_list::export()
      .map_err(|err| err.to_string())
      .and_then(|json| phoenix_ui_desktop::copy(&json).map_err(|err| err.to_string()));
   match copied {
      Ok(()) => {
         phoenix_ui_desktop::toast(&format!(
            "Copied your plugin list, paste it into {} to share it",
            phoenix_runtime::plugin_list::FILE_NAME
         ));
      },
      Err(err) => {
         log::warn!("sunbird settings: export plugin list: {err}");
         phoenix_ui_desktop::toast(&format!("Export failed: {err}"));
      },
   }
}

/// Applies a plugin list the user picks. The picker and the import's dialog
/// both wait, so it runs off Discord's UI thread.
pub(super) fn import_list() {
   let Some(path) = phoenix_ui_desktop::pick_path(&phoenix_ui_desktop::Pick::PLUGIN_LIST) else {
      return;
   };
   let imported = std::fs::read(&path)
      .map_err(|err| err.to_string())
      .and_then(|bytes| {
         phoenix_runtime::plugin_list::import(&bytes).map_err(|err| err.to_string())
      });
   match imported {
      Ok(Some(done)) => {
         log::info!("sunbird settings: {done}");
         phoenix_ui_desktop::toast(&done.to_string());
         crate::settings::refresh();
      },
      Ok(None) => {},
      Err(err) => {
         log::warn!("sunbird settings: import plugin list: {err}");
         phoenix_ui_desktop::toast(&format!("Import failed: {err}"));
      },
   }
}

/// Right-hand toolbar controls: one primary Install action plus a Manage
/// menu holding secondary file/folder/list utilities.
fn toolbar_actions(b: &Builder, ui: &UiState) -> RawDiv {
   let mut actions = b.h_row(chrome::SPACE_SM, false);
   actions = b.push_button(
      actions,
      "sunbird-plugins-install-url",
      "Install URL",
      BtnVariant::Primary,
      BtnSize::Small,
      Action::OpenInstallUrl,
   );
   b.push_button(
      actions,
      "sunbird-plugins-manage",
      if ui.is_open(OpenMenu::PluginManage) {
         "Manage \u{25b4}"
      } else {
         "Manage \u{25be}"
      },
      BtnVariant::Secondary,
      BtnSize::Small,
      Action::ToggleManageMenu,
   )
}

/// Collapsible utility bar toggled by the Manage button so file, folder, and
/// import/export actions stay accessible without cryptic icon-only clutter.
fn manage_drawer(b: &Builder) -> RawDiv {
   let bar = b.card(chrome::SPACE_SM, chrome::SPACE_MD, chrome::RADIUS_CARD, 0.22);
   let mut row = b.h_row(chrome::SPACE_SM, false);
   for (id, label, action) in [
      (
         "sunbird-manage-install-file",
         "Install from File",
         Action::InstallFromFile,
      ),
      (
         "sunbird-manage-open-folder",
         "Open Folder",
         Action::OpenPluginsFolder,
      ),
      (
         "sunbird-manage-import",
         "Import List",
         Action::ImportPlugins,
      ),
      (
         "sunbird-manage-export",
         "Export List",
         Action::ExportPlugins,
      ),
   ] {
      row = b.push_button(row, id, label, BtnVariant::Secondary, BtnSize::Small, action);
   }
   b.push_div(bar, row)
}

/// One plugin row: left clickable text block (name + author/version + single
/// status badge + 1-line description), right sibling gear/info icon and switch.
fn plugin_row(b: &Builder, plugin: &PluginInfo) -> RawDiv {
   let mut desc = plugin.header.description.clone().unwrap_or_default();
   if let Some(err) = plugin.state.error().and_then(|err| err.lines().next()) {
      if !desc.is_empty() {
         desc.push_str(" · ");
      }
      desc.push_str("Error: ");
      desc.push_str(err);
   }
   let meta = match (&plugin.header.version, &plugin.header.author) {
      (Some(ver), Some(author)) => Some(format!("v{ver} · {author}")),
      (Some(ver), None) => Some(format!("v{ver}")),
      (None, Some(author)) => Some(author.clone()),
      (None, None) => None,
   };
   let broken = plugin.state.is_on() && !crate::holds::missing(&plugin.name).is_empty();
   let badge = if broken {
      b.chip("Broken on this build", b.theme.danger, 0.18)
   } else {
      b.compat_badge(DesktopCompat::of(&plugin.name, &plugin.header.platform))
   };
   let body = page::row_text(b, &plugin.name, meta.as_deref(), &desc, badge);

   let mut controls = b.h_row(8.0, false);
   let (svg, fallback, label) = if plugin.settings.is_empty() {
      (INFO_SVG, "i", "Info")
   } else {
      (GEAR_SVG, "\u{2699}", "Settings")
   };
   if let Some(mut icon) = b.icon_button(
      &format!("sunbird-plugin-open-{}", plugin.name),
      svg,
      fallback,
      label,
      Action::OpenPlugin(plugin.name.clone()),
   ) {
      b.push_any(&mut controls, &mut icon);
   }
   if plugin.state.supported() {
      controls = b.push_div(
         controls,
         b.switch_row(
            &format!("sunbird-plugin-{}", plugin.name),
            "",
            None,
            plugin.state.is_on(),
            Action::TogglePlugin(plugin.name.clone()),
         ),
      );
   }
   page::list_row(b, body, controls, Some(Action::OpenPlugin(plugin.name.clone())))
}

#[test]
fn bulk_selection_respects_both_search_and_state() {
   let plugin = |name: &str, state| {
      PluginInfo {
         name: name.to_owned(),
         state,
         installed: true,
         header: phoenix_runtime::Header::default(),
         settings: vec![],
         permissions: vec![],
      }
   };
   let plugins = [
      plugin("read-all", phoenix_runtime::PluginState::On),
      plugin("read-later", phoenix_runtime::PluginState::Off),
      plugin("voice-indicator", phoenix_runtime::PluginState::On),
   ];
   let listed = listed_plugins(&plugins, PluginFilter::Enabled, "read");
   assert_eq!(listed.len(), 1);
   assert_eq!(listed[0].name, "read-all");
   assert!(listed_plugins(&plugins, PluginFilter::Disabled, "voice").is_empty());
}
