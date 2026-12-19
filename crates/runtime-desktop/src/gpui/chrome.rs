//! The Sunbird page's palette and metrics, so every tab, card, row, and modal
//! draws from one live theme instead of re-reading Discord's tokens ad hoc.

use crate::mana_theme::{
   color_to_hsla,
   sunbird_palette,
};

/// The widest the content column grows, in logical pixels. Discord's settings
/// pane is much wider on a large window, and a full-width form reads badly.
pub(super) const CONTENT_WIDTH: f32 = 920.0;

/// Unified corner radii across settings groups, dialogs, and tags.
pub const RADIUS_CARD: f32 = 8.0;
pub const RADIUS_PILL: f32 = 6.0;

/// Spacing scale (4 / 8 / 12 / 16 / 24).
pub(super) const SPACE_SM: f32 = 8.0;
pub(super) const SPACE_MD: f32 = 12.0;
pub(super) const SPACE_LG: f32 = 16.0;

/// Type scale matching Discord's Settings hierarchy.
pub(super) const TYPE_TITLE: f32 = 20.0;
pub(super) const TYPE_SECTION: f32 = 16.0;
pub(super) const TYPE_ROW: f32 = 14.0;
pub(super) const TYPE_SUPPORT: f32 = 12.0;

pub(super) const WEIGHT_SEMIBOLD: f32 = 600.0;
pub(super) const WEIGHT_MEDIUM: f32 = 500.0;

/// Fallback border opacity when Discord's border token is opaque.
const BORDER_FALLBACK_ALPHA: f32 = 0.22;
/// Faint lift off the transparent settings pane across dark and light themes.
const SURFACE_TINT_ALPHA: f32 = 0.03;

/// Discord's live palette as GPUI `[h, s, l, a]` colors, read once per frame.
#[derive(Clone, Copy)]
pub struct Theme {
   pub text:     [f32; 4],
   pub muted:    [f32; 4],
   pub accent:   [f32; 4],
   pub danger:   [f32; 4],
   pub positive: [f32; 4],
   pub warning:  [f32; 4],
   pub border:   [f32; 4],
   pub surface:  [f32; 4],
   pub code:     [f32; 4],
}

impl Theme {
   /// The palette Discord paints with right now.
   pub fn live() -> Self {
      let pal = sunbird_palette();
      Self {
         text:     color_to_hsla(pal.text, None),
         muted:    color_to_hsla(pal.text_muted, None),
         accent:   color_to_hsla(pal.accent, None),
         danger:   color_to_hsla(pal.danger, None),
         positive: color_to_hsla(pal.positive, None),
         warning:  color_to_hsla(pal.warning, None),
         border:   color_to_hsla(pal.border, None),
         surface:  color_to_hsla(pal.bg_surface, None),
         code:     color_to_hsla(pal.bg_code, None),
      }
   }

   /// `color` with only its alpha replaced — for painting translucent tints
   /// from opaque semantic colors (`accent`, `danger`, `warning`, `text`).
   #[must_use]
   pub const fn tint(color: [f32; 4], alpha: f32) -> [f32; 4] {
      [color[0], color[1], color[2], alpha]
   }

   /// Subtle card/divider border respecting Discord's live token alpha.
   #[must_use]
   pub fn border_subtle(self) -> [f32; 4] {
      if self.border[3] < 0.99 {
         self.border
      } else {
         Self::tint(self.border, BORDER_FALLBACK_ALPHA)
      }
   }

   /// Unified faint surface tint for grouped rows and cards.
   #[must_use]
   pub const fn surface_tint(self) -> [f32; 4] {
      Self::tint(self.text, SURFACE_TINT_ALPHA)
   }
}
