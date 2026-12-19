//! A plugin's modal page: what it is and reaches, its actions, and its
//! settings while it is on.

use std::{
   ffi::c_void,
   ptr,
   sync::{
      Arc,
      Mutex,
      OnceLock,
      PoisonError,
   },
};

use phoenix_runtime::{
   Chosen,
   Control,
};

use super::{
   Action,
   DesktopCompat,
   run,
   supports_accessories,
};
use crate::modal::{
   ModalButton,
   ModalSection,
   OnPress,
   PageModalSpec,
   SettingField,
};

/// The plugin and shortcut key waiting for keys on a plugin's page.
static RECORDING: Mutex<Option<(String, String)>> = Mutex::new(None);

/// The page the last gear or info icon opened and its plugin, rebuilt after
/// each change on it.
static PLUGIN_PAGE: Mutex<Option<(u64, String)>> = Mutex::new(None);
/// The plugin and setting key whose dropdown is open on a plugin's page.
static OPEN_SELECT: Mutex<OpenSelect> = Mutex::new(OpenSelect {
   opened: 0,
   select: None,
});

struct OpenSelect {
   /// Counts plugin pages opened, so a toggle queued on a closed page does
   /// not open a dropdown on the next one.
   opened: u64,
   select: Option<(String, String)>,
}

/// Opens `name`'s settings page, or its details when it has no settings.
pub(super) fn open(name: &str, window: *mut c_void, app: *mut c_void) {
   // Without text elements every label and option on the page would be blank.
   if !supports_accessories() {
      log::warn!("desktop plugin page: GPUI text elements unavailable, not opening {name}");
      return;
   }
   crate::modal::refill_page_fields(&format!("sunbird-set-{name}-"));
   stop_recording();
   {
      let mut open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
      open.opened += 1;
      open.select = None;
   }
   if let Some(spec) = page(name) {
      crate::modal::prime_page(&spec, app, window);
      *PLUGIN_PAGE.lock().unwrap_or_else(PoisonError::into_inner) =
         Some((crate::modal::open_page(spec), name.to_owned()));
   }
}

/// The open plugin page's id, if it is `name`'s. A press handled after
/// another plugin's page opened must leave that page alone.
fn page_id(name: &str) -> Option<u64> {
   PLUGIN_PAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|(_, owner)| owner == name)
      .map(|(id, _)| *id)
}

/// Shows `name`'s page again with what changed, and the cards under it.
pub(super) fn refresh(name: &str) {
   if let (Some(id), Some(spec)) = (page_id(name), page(name)) {
      crate::modal::replace_page(id, spec);
   }
   #[cfg(any(x86_desktop, target_os = "macos"))]
   crate::redraw::invalidate_or_fallback(&[
      crate::redraw::Target::Settings,
      crate::redraw::Target::Overlays,
   ]);
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   crate::modal::force_redraw();
}

fn page_button(
   label: &str,
   primary: bool,
   on_press: impl Fn() + Send + Sync + 'static,
) -> ModalButton {
   ModalButton {
      label: label.to_owned(),
      icon: None,
      size: None,
      danger: false,
      primary,
      on_press: Arc::new(on_press),
   }
}

/// A plugin's modal: notice (when broken/errored), description, inline enable
/// switch, settings (native rows when on, read-only summary when off), About,
/// and pinned footer actions.
fn page(name: &str) -> Option<PageModalSpec> {
   let plugin = phoenix_runtime::plugins()
      .into_iter()
      .find(|p| p.name == name)?;
   Some(page_spec(&plugin))
}

fn page_spec(plugin: &phoenix_runtime::PluginInfo) -> PageModalSpec {
   let mut sections = Vec::new();
   if let Some((title, text)) = plugin_notice(plugin) {
      sections.push(ModalSection::Notice {
         title,
         text,
         danger: true,
      });
   }
   if let Some(desc) = plugin
      .header
      .description
      .as_deref()
      .filter(|desc| !desc.is_empty())
   {
      sections.push(ModalSection::Text {
         title: None,
         text:  desc.to_owned(),
      });
   }
   if plugin.state.supported() {
      let owned = plugin.name.clone();
      sections.push(ModalSection::Switch {
         id:          format!("sunbird-modal-toggle-{}", plugin.name),
         label:       "Enabled".to_owned(),
         description: None,
         checked:     plugin.state.is_on(),
         on_toggle:   Arc::new(move |on| {
            run(
               Action::SetPluginEnabled(owned.clone(), on),
               ptr::null_mut(),
               ptr::null_mut(),
            );
            refresh(&owned);
         }),
      });
   }
   if !plugin.settings.is_empty() {
      if plugin.state.is_on() {
         sections.push(ModalSection::Settings);
         for setting in &plugin.settings {
            sections.push(setting_section(&plugin.name, setting));
         }
         sections.push(ModalSection::SettingsEnd);
      } else {
         sections.push(ModalSection::Text {
            title: Some("Settings (enable plugin to edit)".to_owned()),
            text:  readonly_settings_summary(&plugin.settings),
         });
      }
   }
   sections.push(ModalSection::Text {
      title: Some("About".to_owned()),
      text:  about(plugin),
   });
   sections.push(ModalSection::Footer(page_actions(plugin)));
   PageModalSpec {
      title: plugin.name.clone(),
      sections,
      frames: Vec::new(),
   }
}

/// Top notice when the plugin failed to run or misses required Discord hooks.
fn plugin_notice(plugin: &phoenix_runtime::PluginInfo) -> Option<(String, String)> {
   let broken = crate::holds::missing(&plugin.name);
   let mut lines = Vec::new();
   if plugin.state.is_on() && !broken.is_empty() {
      lines.push(format!(
         "Missing hooks on this Discord build: {}",
         broken.join(", ")
      ));
   }
   if let Some(err) = plugin.state.error() {
      lines.push(err.to_owned());
   }
   if lines.is_empty() {
      return None;
   }
   let title = if plugin.state.error().is_some() {
      "Plugin error"
   } else {
      "Broken on this Discord build"
   };
   Some((title.to_owned(), lines.join("\n")))
}

/// Concise read-only summary of a disabled plugin's settings without exposing
/// secret values.
fn readonly_settings_summary(settings: &[phoenix_runtime::Setting]) -> String {
   settings
      .iter()
      .map(|setting| {
         let value = match &setting.control {
            Control::Switch(on) => {
               if *on { "On" } else { "Off" }.to_owned()
            },
            Control::Select { options, chosen } => {
               options
                  .iter()
                  .find(|opt| opt.value == *chosen)
                  .map_or_else(|| chosen.clone(), |opt| opt.label.clone())
            },
            Control::Multi { options, chosen } => {
               let labels: Vec<&str> = options
                  .iter()
                  .filter(|opt| chosen.contains(&opt.value))
                  .map(|opt| opt.label.as_str())
                  .collect();
               if labels.is_empty() {
                  "None".to_owned()
               } else {
                  labels.join(", ")
               }
            },
            Control::Button => "Action".to_owned(),
            Control::Shortcut { keys, .. } => {
               if keys.is_empty() {
                  "Unset".to_owned()
               } else {
                  keys.to_uppercase()
               }
            },
            Control::Text(value) => {
               if value.is_empty() {
                  "Empty".to_owned()
               } else {
                  value.clone()
               }
            },
            Control::Number(value) => value.to_string(),
            Control::Notice { .. } => setting.description.clone().unwrap_or_default(),
            Control::Secret(value) => {
               if value.is_empty() { "Not set" } else { "Set" }.to_owned()
            },
         };
         format!("{}: {value}", setting.title)
      })
      .collect::<Vec<_>>()
      .join("\n")
}

/// What the plugin is, reaches, and supports on desktop.
fn about(plugin: &phoenix_runtime::PluginInfo) -> String {
   let mut about = Vec::new();
   match (&plugin.header.version, &plugin.header.author) {
      (Some(version), Some(author)) => about.push(format!("v{version} by {author}")),
      (Some(version), None) => about.push(format!("v{version}")),
      (None, Some(author)) => about.push(format!("By {author}")),
      (None, None) => {},
   }
   if plugin.permissions.is_empty() {
      about.push("No permissions".to_owned());
   } else {
      let labels = plugin
         .permissions
         .iter()
         .map(|permission| permission.label());
      about.push(format!("Reaches {}", labels.collect::<Vec<_>>().join(", ")));
   }
   match DesktopCompat::of(&plugin.name, &plugin.header.platform) {
      DesktopCompat::Full => {},
      DesktopCompat::Partial => about.push("Partial desktop support".to_owned()),
      DesktopCompat::Unsupported => about.push("Unsupported on this platform".to_owned()),
   }
   about.join("\n")
}

/// Asks before uninstalling `name`, distinguishing permanently removed plugins
/// from installed overrides that restore a bundled copy.
fn confirm_uninstall(name: String) {
   let restores_bundled = phoenix_runtime::bundled(&name).is_some();
   let (title, body, confirm_label) = if restores_bundled {
      (
         format!("Restore bundled {name}?"),
         "Removes the installed copy and restores the bundled plugin with your current settings."
            .to_owned(),
         "Restore Bundled",
      )
   } else {
      (
         format!("Remove {name}?"),
         "Removes the plugin file from your plugins folder. You can reinstall it later from Discover."
            .to_owned(),
         "Remove",
      )
   };
   let confirm_id = Arc::new(OnceLock::<u64>::new());
   let close_confirm = Arc::clone(&confirm_id);
   let id = crate::modal::open_page(PageModalSpec {
      title,
      sections: vec![
         ModalSection::Text {
            title: None,
            text:  body,
         },
         ModalSection::Footer(vec![ModalButton {
            label:    confirm_label.to_owned(),
            icon:     None,
            size:     None,
            danger:   true,
            primary:  false,
            on_press: Arc::new(move || {
               if let Some(&id) = close_confirm.get() {
                  crate::modal::close_page(id);
               }
               if let Some(id) = page_id(&name) {
                  crate::modal::close_page(id);
               }
               // Removing a plugin does not touch the GPUI window or app context.
               run(
                  Action::UninstallPlugin(name.clone()),
                  ptr::null_mut(),
                  ptr::null_mut(),
               );
            }),
         }]),
      ],
      frames: Vec::new(),
   });
   let _ = confirm_id.set(id);
}

/// Edit Code, Reload while the plugin runs, and Remove (with confirmation)
/// whenever an installed copy exists.
fn page_actions(plugin: &phoenix_runtime::PluginInfo) -> Vec<ModalButton> {
   let mut actions = Vec::new();
   // A wasm plugin has no JS source to edit.
   if !phoenix_runtime::runs_wasm(&plugin.name) {
      let owned = plugin.name.clone();
      actions.push(page_button("Edit Code", false, move || {
         // Edit Code does not touch the GPUI window or app context.
         run(
            Action::EditPluginCode(owned.clone()),
            ptr::null_mut(),
            ptr::null_mut(),
         );
      }));
   }
   if plugin.state.is_on() && plugin.installed {
      let owned = plugin.name.clone();
      actions.push(page_button("Reload", false, move || {
         phoenix_runtime::reload(&owned);
         refresh(&owned);
      }));
   }
   if plugin.installed {
      let owned = plugin.name.clone();
      let label = if phoenix_runtime::bundled(&plugin.name).is_some() {
         "Restore Bundled"
      } else {
         "Remove"
      };
      actions.push(ModalButton {
         label:    label.to_owned(),
         icon:     None,
         size:     None,
         danger:   true,
         primary:  false,
         on_press: Arc::new(move || confirm_uninstall(owned.clone())),
      });
   }
   actions
}

/// One setting on a plugin's modal. Each change shows the page again.
fn setting_section(plugin: &str, setting: &phoenix_runtime::Setting) -> ModalSection {
   let (plugin, key) = (plugin.to_owned(), setting.key.clone());
   match &setting.control {
      Control::Switch(checked) => {
         ModalSection::Switch {
            id:          format!("sunbird-set-{plugin}-{key}"),
            label:       setting.title.clone(),
            description: setting.description.clone(),
            checked:     *checked,
            on_toggle:   Arc::new(move |on| {
               phoenix_runtime::set_setting(&plugin, &key, Chosen::Switch(on));
               refresh(&plugin);
            }),
         }
      },
      Control::Select { options, chosen } => {
         select_section(&plugin, &key, setting, options, Picked::One(chosen))
      },
      Control::Multi { options, chosen } => {
         select_section(&plugin, &key, setting, options, Picked::Many(chosen))
      },
      Control::Button => {
         let (label, description, action) = button_labels(setting);
         ModalSection::SettingAction {
            label:       label.to_owned(),
            description: description.map(str::to_owned),
            button:      page_button(action, false, move || {
               phoenix_runtime::press(&plugin, &key);
            }),
         }
      },
      Control::Shortcut { keys, default } => shortcut_section(plugin, key, setting, keys, default),
      Control::Notice { danger } => {
         ModalSection::Notice {
            title:  setting.title.clone(),
            text:   setting.description.clone().unwrap_or_default(),
            danger: *danger,
         }
      },
      Control::Text(value) => {
         ModalSection::Field {
            id:          format!("sunbird-set-{plugin}-{key}"),
            label:       setting.title.clone(),
            description: setting.description.clone(),
            initial:     value.clone(),
            keep_text:   false,
            multiline:   setting.multiline,
            on_change:   Arc::new(move |text| {
               phoenix_runtime::set_setting(&plugin, &key, Chosen::Text(text));
            }),
         }
      },
      Control::Number(value) => {
         ModalSection::Field {
            id:          format!("sunbird-set-{plugin}-{key}"),
            label:       setting.title.clone(),
            description: setting.description.clone(),
            initial:     value.to_string(),
            keep_text:   false,
            multiline:   false,
            // Text that is not a number yet waits for the next change.
            on_change:   Arc::new(move |text| {
               if let Ok(number) = text.trim().parse::<f64>()
                  && number.is_finite()
               {
                  phoenix_runtime::set_setting(&plugin, &key, Chosen::Number(number));
               }
            }),
         }
      },
      Control::Secret(value) => {
         let owner = plugin.clone();
         ModalSection::Secret {
            field:       SettingField {
               plugin,
               key,
               title: setting.title.clone(),
               then: Arc::new(move || refresh(&owner)),
            },
            description: setting.description.clone(),
            set:         !value.is_empty(),
            editor:      None,
         }
      },
   }
}

/// The current spec has one title for the action. A two-line description
/// gives it a separate heading and explanation. Otherwise keep the original
/// title and description together (some plugins put an entire message here).
fn button_labels(setting: &phoenix_runtime::Setting) -> (&str, Option<&str>, &str) {
   let copy = setting.description.as_deref();
   if let Some((heading, body)) = copy.and_then(|text| text.split_once('\n')) {
      (heading, Some(body), &setting.title)
   } else {
      (&setting.title, copy, "Run")
   }
}

/// A definition can change after an async button press. Read it on the page
/// worker, outside the plugin's call into the host.
pub fn refresh_open() {
   if !crate::modal::is_open() {
      return;
   }
   let current = PLUGIN_PAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clone();
   if let Some((id, name)) = current {
      crate::modal::page_work(move || {
         if let Some(spec) = page(&name) {
            crate::modal::replace_page(id, spec);
         }
      });
   }
}

/// A shortcut as Discord's keybind field: Edit Keybind records the next keys
/// pressed with Ctrl or Alt, Stop Recording gives up, and Reset goes back to
/// the default.
fn shortcut_section(
   plugin: String,
   key: String,
   setting: &phoenix_runtime::Setting,
   keys: &str,
   default: &str,
) -> ModalSection {
   let recording = RECORDING
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|(owner, held)| *owner == plugin && *held == key);
   let on_edit: crate::modal::OnPress = if recording {
      let owner = plugin.clone();
      Arc::new(move || {
         stop_recording();
         refresh(&owner);
      })
   } else {
      let (owner, held) = (plugin.clone(), key.clone());
      Arc::new(move || {
         *RECORDING.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((owner.clone(), held.clone()));
         let (recorder, held) = (owner.clone(), held.clone());
         crate::shortcuts::record(move |pressed| {
            let owner = recorder;
            // A recording left behind by a page that closed takes nothing.
            let shown = crate::modal::is_open() && page_id(&owner).is_some();
            RECORDING.lock().unwrap_or_else(PoisonError::into_inner).take();
            if shown {
               phoenix_runtime::set_setting(&owner, &held, Chosen::Text(pressed.label()));
               refresh(&owner);
            }
            shown
         });
         refresh(&owner);
      })
   };
   let on_reset: Option<crate::modal::OnPress> = (keys != default && !recording).then(|| {
      let default = default.to_owned();
      Arc::new(move || {
         phoenix_runtime::set_setting(&plugin, &key, Chosen::Text(default.clone()));
         refresh(&plugin);
      }) as crate::modal::OnPress
   });
   ModalSection::Keybind {
      label: setting.title.clone(),
      description: setting.description.clone(),
      keys: keys.to_owned(),
      recording,
      on_edit,
      on_reset,
   }
}

fn stop_recording() {
   RECORDING.lock().unwrap_or_else(PoisonError::into_inner).take();
   crate::shortcuts::stop_recording();
}

/// What a select (one value) or multiselect (any number) setting holds.
#[derive(Clone, Copy)]
enum Picked<'a> {
   One(&'a str),
   Many(&'a [String]),
}

impl Picked<'_> {
   fn has(self, value: &str) -> bool {
      match self {
         Self::One(chosen) => chosen == value,
         Self::Many(chosen) => chosen.iter().any(|picked| picked == value),
      }
   }
}

/// A select or multiselect setting as a dropdown, open while [`OPEN_SELECT`]
/// names it. A multiselect's menu stays open while options are ticked.
fn select_section(
   plugin: &str,
   key: &str,
   setting: &phoenix_runtime::Setting,
   options: &[phoenix_runtime::Choice],
   picked: Picked<'_>,
) -> ModalSection {
   let this = (plugin.to_owned(), key.to_owned());
   let (opened, open) = {
      let open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
      (open.opened, open.select.as_ref() == Some(&this))
   };
   let labels: Vec<&str> = options
      .iter()
      .filter(|option| picked.has(&option.value))
      .map(|option| option.label.as_str())
      .collect();
   let shown = match (picked, labels.as_slice()) {
      (Picked::One(chosen), []) => chosen.to_owned(),
      (Picked::Many(_), []) => "None".to_owned(),
      (_, [one]) => (*one).to_owned(),
      (_, [first, second]) => format!("{first}, {second}"),
      (_, [first, rest @ ..]) => format!("{first} and {} more", rest.len()),
   };
   let many = matches!(picked, Picked::Many(_));
   let options = options
      .iter()
      .map(|option| {
         let (plugin, key, value) = (plugin.to_owned(), key.to_owned(), option.value.clone());
         // A second tick can land before the page rebuilds, so the press reads
         // what the setting holds then, and finds its option by value.
         let pick: OnPress = Arc::new(move || {
            if !many {
               let mut open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
               if open
                  .select
                  .as_ref()
                  .is_some_and(|(owner, open_key)| *owner == plugin && *open_key == key)
               {
                  open.select = None;
               }
               drop(open);
            }
            if let Some(next) = phoenix_runtime::plugins()
               .into_iter()
               .find(|info| info.name == plugin)
               .and_then(|info| info.settings.into_iter().find(|setting| setting.key == key))
               .and_then(|setting| {
                  let (Control::Select { options, .. } | Control::Multi { options, .. }) =
                     &setting.control
                  else {
                     return None;
                  };
                  let at = options.iter().position(|choice| choice.value == value)?;
                  setting.control.pick(at)
               })
            {
               phoenix_runtime::set_setting(&plugin, &key, next);
            }
            refresh(&plugin);
         });
         (option.label.clone(), picked.has(&option.value), pick)
      })
      .collect();
   ModalSection::Select {
      id: format!("sunbird-set-{plugin}-{key}"),
      label: setting.title.clone(),
      description: setting.description.clone(),
      chosen: shown,
      open,
      menu: None,
      checks: many,
      toggle: Arc::new(move || {
         let mut open = OPEN_SELECT.lock().unwrap_or_else(PoisonError::into_inner);
         if open.opened != opened {
            return;
         }
         open.select = if open.select.as_ref() == Some(&this) {
            None
         } else {
            Some(this.clone())
         };
         drop(open);
         refresh(&this.0);
      }),
      options,
   }
}
#[cfg(test)]
mod tests {
   use phoenix_runtime::{
      Control,
      Header,
      PluginInfo,
      PluginState,
      Setting,
   };

   use super::{
      ModalSection,
      button_labels,
      page_actions,
      page_spec,
      setting_section,
   };

   #[test]
   fn a_button_can_supply_row_copy_without_changing_its_action() {
      let mut setting = Setting {
         key:         "account".into(),
         title:       "Log in".into(),
         description: Some("Account\nNot logged in".into()),
         control:     Control::Button,
         multiline:   false,
      };
      assert_eq!(
         button_labels(&setting),
         ("Account", Some("Not logged in"), "Log in")
      );
      setting.description = Some("Continue in Discord".into());
      assert_eq!(
         button_labels(&setting),
         ("Log in", Some("Continue in Discord"), "Run")
      );
      setting.description = None;
      assert_eq!(button_labels(&setting), ("Log in", None, "Run"));
   }

   #[test]
   fn secrets_start_collapsed_and_only_expose_presence() {
      for value in ["", "example"] {
         let setting = Setting {
            key:         "secret".into(),
            title:       "API key".into(),
            description: None,
            control:     Control::Secret(value.into()),
            multiline:   false,
         };
         assert!(matches!(setting_section("test", &setting),
            ModalSection::Secret { set, editor: None, .. } if set != value.is_empty()));
      }
   }

   #[test]
   fn removal_depends_on_installation_not_on_the_switch() {
      let mut plugin = PluginInfo {
         name:        "example".to_owned(),
         state:       PluginState::On,
         installed:   true,
         header:      Header::default(),
         settings:    Vec::new(),
         permissions: Vec::new(),
      };
      let has = |plugin: &PluginInfo, label: &str| {
         page_actions(plugin)
            .iter()
            .any(|button| button.label == label)
      };
      assert!(has(&plugin, "Remove"));
      assert!(has(&plugin, "Reload"));

      plugin.state = PluginState::Off;
      assert!(has(&plugin, "Remove"));
      assert!(!has(&plugin, "Reload"));

      plugin.installed = false;
      assert!(!has(&plugin, "Remove"));
   }

   #[test]
   fn modal_places_notice_before_settings_and_about_after_settings_end() {
      let plugin = PluginInfo {
         name:        "demo".to_owned(),
         state:       PluginState::Failed("boom".to_owned()),
         installed:   true,
         header:      Header {
            description: Some("Demo plugin".to_owned()),
            ..Header::default()
         },
         settings:    vec![Setting {
            key:         "flag".into(),
            title:       "Flag".into(),
            description: None,
            control:     Control::Switch(true),
            multiline:   false,
         }],
         permissions: Vec::new(),
      };
      let spec = page_spec(&plugin);
      let notice_idx = spec
         .sections
         .iter()
         .position(|s| matches!(s, ModalSection::Notice { danger: true, .. }))
         .expect("error notice should appear first");
      let about_idx = spec
         .sections
         .iter()
         .position(|s| matches!(s, ModalSection::Text { title: Some(t), .. } if t == "About"))
         .expect("About section should appear");
      assert_eq!(notice_idx, 0);
      assert!(about_idx > notice_idx);
   }
}
