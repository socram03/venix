//! Optional plugin hooks must be installed before Discord starts its threads.
//! Keep the ordinary launch free of these scans. A plugin installed during
//! the session can use the existing restart prompt.

use std::{
   path::Path,
   sync::OnceLock,
};

use phoenix_hook::image::Image;

use crate::{
   call_idle,
   codecs,
   custom_sounds,
   gpui_font,
   health::feature,
   located::LazyIndex,
   mana_theme,
   sound_volume,
   spotify,
};

const SPOTIFY: &str = "spotify-tweaks";
const CODECS: &str = "stream-codec-selector";
const IDLE: &str = "disable-call-idle";
const VOLUME: &str = "notification-volume";
const SOUNDS: &str = "custom-sounds";
const THEMES: &str = "desktop-themes";
const FONTS: &str = "font-changer";
const MEDIA: [&str; 5] = [SPOTIFY, CODECS, IDLE, VOLUME, SOUNDS];
const PROVIDERS: [&str; 7] = [SPOTIFY, CODECS, IDLE, VOLUME, SOUNDS, THEMES, FONTS];

static PREPARED: OnceLock<Vec<&str>> = OnceLock::new();

fn selected(home: &Path, safe: bool, all_media: bool) -> Vec<&'static str> {
   if safe {
      return Vec::new();
   }
   let plugins = home.join("plugins");
   let mut names: Vec<_> = PROVIDERS
      .into_iter()
      .filter(|name| plugins.join(format!("{name}.wasm")).is_file())
      .collect();
   if !names.is_empty() {
      phoenix_runtime::wasm::retain_enabled(&home.join("plugins.json"), &mut names);
   }
   if all_media {
      names.retain(|name| !MEDIA.contains(name));
      names.extend(MEDIA);
   }
   names
}

pub fn install(home: &Path, image: &Image<'static>, ix: &LazyIndex<'_>) {
   let names = PREPARED.get_or_init(|| {
      // External plugins may request these same tweaks under a different name.
      selected(
         home,
         phoenix_runtime::safe_mode(),
         std::env::var_os("SUNBIRD_MEDIA_HOOKS").is_some_and(|value| value == "1"),
      )
   });
   if names.contains(&FONTS) {
      feature("gpui_font", || gpui_font::install(image, ix));
   }
   feature("mana_theme", || {
      mana_theme::install(image, ix, names.contains(&THEMES));
   });
   if names.contains(&SPOTIFY) {
      feature("spotify", || spotify::install(ix));
   }
   if names.contains(&CODECS) {
      feature("codecs", || codecs::install(image, ix));
   }
   if names.contains(&IDLE) {
      feature("call_idle_dm", || call_idle::install_dm(image, ix));
      feature("call_idle_afk", || call_idle::install_guild_afk(image, ix));
   }
   if names.contains(&VOLUME) {
      feature("sound_volume", || sound_volume::install(image, ix));
   }
   if names.contains(&SOUNDS) {
      feature("custom_sounds", || custom_sounds::install(image, ix));
   }
}

pub fn plugins_changed() {
   let Some(prepared) = PREPARED.get() else {
      return;
   };
   let plugins = phoenix_runtime::plugins();
   for name in PROVIDERS {
      if prepared.contains(&name) {
         continue;
      }
      if plugins.iter().any(|p| p.name == name && p.state.is_on()) {
         phoenix_runtime::request_restart(name);
      } else {
         phoenix_runtime::cancel_restart(name);
      }
   }
}

#[cfg(test)]
mod tests {
   use std::fs;

   use super::*;

   #[test]
   fn optional_hooks_follow_installed_components_and_safe_mode_wins() {
      let home = std::env::temp_dir().join(format!("venix-media-{}", std::process::id()));
      let plugins = home.join("plugins");
      fs::create_dir_all(&plugins).unwrap();
      fs::write(plugins.join("read-all.js"), "").unwrap();
      assert_eq!(selected(&home, false, false), Vec::<&str>::new());
      for name in [SPOTIFY, SOUNDS] {
         fs::write(plugins.join(format!("{name}.wasm")), "").unwrap();
      }
      assert_eq!(selected(&home, false, false), [SPOTIFY, SOUNDS]);
      fs::write(
         home.join("plugins.json"),
         r#"{"disabled":["spotify-tweaks"],"enabled":["disable-call-idle"]}"#,
      )
      .unwrap();
      assert_eq!(selected(&home, false, false), [SOUNDS]);
      assert_eq!(selected(&home, false, true), MEDIA);
      fs::write(plugins.join("desktop-themes.wasm"), "").unwrap();
      assert_eq!(selected(&home, false, false), [SOUNDS, THEMES]);
      fs::write(plugins.join("font-changer.wasm"), "").unwrap();
      assert_eq!(selected(&home, false, false), [SOUNDS, THEMES, FONTS]);
      fs::write(
         home.join("plugins.json"),
         r#"{"disabled":["desktop-themes"]}"#,
      )
      .unwrap();
      assert_eq!(selected(&home, false, false), [SPOTIFY, SOUNDS, FONTS]);
      fs::write(
         home.join("plugins.json"),
         r#"{"disabled":["desktop-themes","font-changer"]}"#,
      )
      .unwrap();
      assert_eq!(selected(&home, false, true), MEDIA);
      assert_eq!(selected(&home, true, true), Vec::<&str>::new());
      fs::remove_dir_all(home).unwrap();
   }
}
