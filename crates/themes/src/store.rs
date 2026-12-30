//! Theme files available to Desktop Themes. Plugin settings own the selection.

use std::{
   fs,
   path::Path,
};

use crate::{
   css::ThemeMeta,
   spec::ThemeSpec,
};

/// One installed `.theme.css` or `.theme.json` file discovered in `themes/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledTheme {
   pub file: String,
   pub meta: ThemeMeta,
}

fn strip_theme_ext(file: &str) -> Option<&str> {
   let lower = file.to_ascii_lowercase();
   if lower.ends_with(".theme.css") {
      Some(&file[..file.len() - ".theme.css".len()])
   } else if lower.ends_with(".theme.json") {
      Some(&file[..file.len() - ".theme.json".len()])
   } else {
      None
   }
}

/// Returns whether `file` is a safe single-segment theme filename.
#[must_use]
pub fn valid_theme_file(file: &str) -> bool {
   if file.is_empty()
      || file.contains(['/', '\\', ':', '\0'])
      || file.starts_with('.')
      || file.contains("..")
   {
      return false;
   }
   strip_theme_ext(file).is_some_and(|stem| !stem.is_empty())
}

/// Reads a validated theme file inside `dir`, canonicalizing both `dir` and
/// the target path so symlinks cannot escape the themes directory.
pub fn read_contained_theme(dir: &Path, file: &str) -> Result<String, String> {
   if !valid_theme_file(file) {
      return Err(format!("invalid theme file {file}"));
   }
   let canonical_dir = fs::canonicalize(dir).map_err(|err| format!("reading themes dir: {err}"))?;
   let canonical_file = fs::canonicalize(dir.join(file)).map_err(|_| format!("no theme {file}"))?;
   if !canonical_file.starts_with(&canonical_dir) || !canonical_file.is_file() {
      return Err(format!("no theme {file}"));
   }
   fs::read_to_string(&canonical_file).map_err(|err| format!("reading {file}: {err}"))
}

/// Lists all valid `*.theme.css` and `*.theme.json` files in `dir`, sorted by
/// filename.
#[must_use]
pub fn list_themes(dir: &Path) -> Vec<InstalledTheme> {
   let Ok(canonical_dir) = fs::canonicalize(dir) else {
      return Vec::new();
   };
   let mut out: Vec<InstalledTheme> = fs::read_dir(&canonical_dir)
      .into_iter()
      .flatten()
      .flatten()
      .filter_map(|entry| {
         let file = entry.file_name().into_string().ok()?;
         if !valid_theme_file(&file) {
            return None;
         }
         let canonical_file = fs::canonicalize(entry.path()).ok()?;
         if !canonical_file.starts_with(&canonical_dir) || !canonical_file.is_file() {
            return None;
         }
         let stem = strip_theme_ext(&file)?.to_owned();
         let mut meta = fs::read_to_string(&canonical_file)
            .ok()
            .and_then(|raw| ThemeSpec::parse_file(&file, &raw).ok())
            .map_or_default(|spec| spec.meta);
         if meta.name.is_empty() {
            meta.name = stem;
         }
         Some(InstalledTheme { file, meta })
      })
      .collect();
   out.sort_by(|a, b| a.file.cmp(&b.file));
   out
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn only_contained_theme_files_are_listed_and_read() {
      let root = std::env::temp_dir().join(format!("venix-theme-files-{}", std::process::id()));
      let dir = root.join("themes");
      fs::create_dir(&root).unwrap();
      fs::create_dir(&dir).unwrap();
      let css = "/* @name Midnight */ :root { --text-normal: #eef1fa; }";
      fs::write(dir.join("night.theme.css"), css).unwrap();
      fs::write(dir.join("ignored.css"), css).unwrap();
      let outside = root.join("outside.theme.css");
      fs::write(&outside, css).unwrap();
      #[cfg(unix)]
      std::os::unix::fs::symlink(outside, dir.join("escape.theme.css")).unwrap();
      let files = list_themes(&dir);
      assert_eq!(files.len(), 1);
      assert_eq!(files[0].meta.name, "Midnight");
      assert_eq!(read_contained_theme(&dir, "night.theme.css").unwrap(), css);
      for name in ["../outside.theme.css", "escape.theme.css", "ignored.css"] {
         assert!(read_contained_theme(&dir, name).is_err());
      }
      fs::remove_dir_all(root).unwrap();
   }
}
