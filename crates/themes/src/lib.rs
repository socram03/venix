//! Palette resolution for the optional Desktop Themes plugin.

pub mod aliases;
pub mod color;
pub mod css;
mod manifest;
pub mod params;
mod read;
pub mod spec;
mod store;

pub use color::{
   Color,
   Hsla,
   parse_css_color,
};
pub use css::{
   ThemeMeta,
   ThemeMode,
};
pub use manifest::ThemeManifest;
pub use params::{
   Param,
   ParamKind,
   Picked,
};
pub use spec::{
   ResolvedPalette,
   ThemeSpec,
};
pub use store::{
   InstalledTheme,
   list_themes,
   read_contained_theme,
   valid_theme_file,
};
