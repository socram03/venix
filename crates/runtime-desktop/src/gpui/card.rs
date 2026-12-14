//! Native GPUI embedded message card rendered under a message row (e.g.
//! `MessageLinkEmbeds`). Matches Discord / Vencord's embedded message card
//! anatomy: an optional top `Server - [Server › #channel]` header pill, a
//! full-size 40px circular avatar, server-colored author name, optional role
//! icon, clan/guild tag pill, bot badge, timestamp, full native markup (with
//! syntax-highlighted wrapping codeblocks + copy button), inline image
//! attachments, metadata chips, and an optional bottom footer.

use std::{
   collections::{
      HashMap,
      hash_map::DefaultHasher,
   },
   ffi::c_void,
   hash::{
      Hash,
      Hasher,
   },
   ptr,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      PoisonError,
   },
};

use super::{
   Builder,
   CURSOR_POINTING_HAND,
   RawDiv,
   RcFnVtbl,
   W_FULL,
   argb_to_hsla,
   gpui_px,
   image_sized,
   markup,
};

const ALIGN_START: u8 = 2;
const ALIGN_CENTER: u8 = 4;
const FLEX_WRAP: u8 = 1;
const OVERFLOW_HIDDEN: u8 = 2;
const MEDIUM: f32 = 500.0;
const SEMIBOLD: f32 = 600.0;
const BOLD: f32 = 700.0;
/// Discord blurple for `APP` / `BOT` pills.
const BLURPLE: u32 = 0xFF58_65F2;
const WHITE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
/// Body markup scale inside a quote card (~15.2px text / 21px line height).
const CARD_MARKUP_SCALE: f32 = 0.95;
/// Bound on cached clickable card URLs so scrolling never grows memory.
const MAX_URLS: usize = 512;

/// One inline image preview inside a [`MessageCard`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CardImage {
   pub uri:    Arc<str>,
   pub width:  Option<u32>,
   pub height: Option<u32>,
}

/// A native GPUI message-quote card drawn under a message row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageCard {
   pub header_server:   Option<String>,
   pub header_channel:  Option<String>,
   pub header_icon_uri: Option<Arc<str>>,
   pub author:          String,
   pub author_color:    Option<u32>,
   pub avatar_uri:      Option<Arc<str>>,
   pub role_icon_uri:   Option<Arc<str>>,
   pub tag:             Option<String>,
   pub tag_icon_uri:    Option<Arc<str>>,
   pub badge:           Option<String>,
   pub timestamp:       Option<String>,
   pub body_markup:     Option<Arc<crate::markup::Prepared>>,
   pub body_text:       String,
   pub images:          Vec<CardImage>,
   pub chips:           Vec<String>,
   pub footer:          Option<String>,
   pub footer_icon_uri: Option<Arc<str>>,
   pub jump_url:        Option<Arc<str>>,
}

static URLS: LazyLock<Mutex<HashMap<u64, Arc<str>>>> = LazyLock::new(Mutex::default);
static LINK_PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(link_press as *const c_void);

fn register_url(url: &Arc<str>) -> u64 {
   let mut hasher = DefaultHasher::new();
   url.hash(&mut hasher);
   let key = hasher.finish() | 1;
   let mut map = URLS.lock().unwrap_or_else(PoisonError::into_inner);
   if map.len() >= MAX_URLS && !map.contains_key(&key) {
      map.clear();
   }
   map.insert(key, Arc::clone(url));
   key
}

fn attach_open_url(b: &Builder, div: &mut RawDiv, url: &Arc<str>) {
   b.style_div(div, |s| s.set(s.at.mouse_cursor, CURSOR_POINTING_HAND));
   let key = register_url(url);
   let data = ptr::with_exposed_provenance_mut::<u8>(usize::try_from(key).unwrap_or(1));
   crate::modal::listen_mouse_down(div, data, &LINK_PRESS_VTBL);
}

/// Rust ABI matching GPUI's mouse-down listener slot (`gpui::element_press`).
unsafe fn link_press(
   data: *const u8,
   _event: *mut u8,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == crate::modal::PHASE_BUBBLE && crate::modal::hovered(hitbox, window) {
         let key = data.addr() as u64;
         let url = URLS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned();
         if let Some(url) = url
            && let Err(err) = phoenix_ui_desktop::open_url(&url)
         {
            log::warn!("desktop card: failed to open url: {err}");
         }
      }
   });
}

/// Computes aspect-ratio-preserving preview bounds in logical pixels.
fn fit_image(width: Option<u32>, height: Option<u32>, multi: bool) -> (f32, f32) {
   let (max_w, max_h, def_w, def_h) = if multi {
      (220.0_f32, 180.0_f32, 200.0_f32, 140.0_f32)
   } else {
      (440.0_f32, 300.0_f32, 300.0_f32, 190.0_f32)
   };
   let (Some(w), Some(h)) = (width.filter(|&v| v > 0), height.filter(|&v| v > 0)) else {
      return (def_w, def_h);
   };
   #[expect(
      clippy::cast_precision_loss,
      reason = "image dimensions fit well within f32 precision"
   )]
   let (w, h) = (w as f32, h as f32);
   let scale = (max_w / w).min(max_h / h).min(1.0);
   ((w * scale).max(48.0), (h * scale).max(48.0))
}

/// Draws `card` as a native GPUI message card under `message`.
pub(super) fn draw(b: &Builder, card: &MessageCard, message: u64) -> RawDiv {
   let palette = crate::markup::palette();
   let border = [palette.border[0], palette.border[1], palette.border[2], 0.28];

   let mut root = b.v_stack(12.0);
   b.style_div(&mut root, |s| {
      s.solid_background(palette.card_bg);
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.hsla(s.at.border_color, border);
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.pad_xy(16.0, 12.0);
      s.length(s.at.margin[0], gpui_px(4.0));
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.max_size[0], (b.size)(620.0));
      s.set(s.at.overflow_x, OVERFLOW_HIDDEN);
   });

   if let Some(source_header) = draw_source_header(b, card, &palette) {
      root = b.push_div(root, source_header);
   }

   // Main message row: 40px circular avatar on the left, header + body + media on the right.
   let mut row = b.h_row_gap((b.size)(12.0), false);
   b.style_div(&mut row, |s| {
      s.set(s.at.align_items, ALIGN_START);
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.min_size[0], gpui_px(0.0));
      if card.header_server.is_some() || card.header_channel.is_some() {
         s.length(s.at.padding[3], gpui_px(6.0));
      }
   });

   if let Some(uri) = card.avatar_uri.as_deref()
      && let Some(mut avatar) = image_sized(uri, (b.size)(40.0), (b.size)(40.0), (b.size)(20.0))
   {
      let mut slot = b.raw_div();
      b.style_div(&mut slot, |s| {
         s.float(s.at.flex_shrink, 0.0);
         s.length(s.at.margin[0], gpui_px(2.0));
      });
      if b.push_any(&mut slot, &mut avatar) {
         row = b.push_div(row, slot);
      }
   }

   let mut content = b.v_stack(4.0);
   b.style_div(&mut content, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.float(s.at.flex_shrink, 1.0);
   });

   content = b.push_div(content, draw_header(b, card, &palette));

   if let Some(prepared) = card.body_markup.as_deref() {
      let mut body = markup::draw_scaled(b, prepared, message, None, CARD_MARKUP_SCALE);
      b.style_div(&mut body, |s| {
         s.length(s.at.size[0], W_FULL);
         s.length(s.at.min_size[0], gpui_px(0.0));
      });
      content = b.push_div(content, body);
   } else if !card.body_text.is_empty() {
      for subline in card.body_text.lines() {
         let shown = if subline.is_empty() { " " } else { subline };
         if let Some(el) = b.text_line_sized(
            shown,
            palette.text,
            (b.size)(15.0),
            (b.size)(21.0),
            None,
         ) {
            content = b.push_div(content, el);
         }
      }
   }

   if !card.images.is_empty() {
      content = b.push_div(content, draw_images(b, &card.images));
   }

   if !card.chips.is_empty() {
      content = b.push_div(content, draw_chips(b, &card.chips, &palette));
   }

   row = b.push_div(row, content);
   root = b.push_div(root, row);

   if let Some(footer) = draw_footer(b, card, &palette) {
      root = b.push_div(root, footer);
   }

   root
}

/// Top source header bar matching Vencord's `MessageLinkEmbeds`:
/// `[24px icon] Server - [14px icon Server Name › # channel]`
fn draw_source_header(
   b: &Builder,
   card: &MessageCard,
   palette: &crate::markup::Palette,
) -> Option<RawDiv> {
   let server = card.header_server.as_deref().filter(|t| !t.is_empty());
   let channel = card.header_channel.as_deref().filter(|t| !t.is_empty());
   if server.is_none() && channel.is_none() {
      return None;
   }

   let mut bar = b.raw_div();
   b.style_div(&mut bar, |s| {
      s.set(s.at.display, 1);
      s.set(s.at.flex_wrap, FLEX_WRAP);
      s.set(s.at.align_items, ALIGN_CENTER);
      s.lengths(&s.at.gap, (b.size)(6.0));
   });

   if let Some(uri) = card.header_icon_uri.as_deref()
      && let Some(mut icon) = image_sized(uri, (b.size)(24.0), (b.size)(24.0), (b.size)(12.0))
   {
      let mut slot = b.raw_div();
      b.style_div(&mut slot, |s| s.float(s.at.flex_shrink, 0.0));
      if b.push_any(&mut slot, &mut icon) {
         bar = b.push_div(bar, slot);
      }
   }

   let prefix = if server.is_some() { "Server -" } else { "DM -" };
   if let Some(el) = b.text_line_sized(
      prefix,
      palette.text,
      (b.size)(13.0),
      (b.size)(18.0),
      Some(MEDIUM),
   ) {
      bar = b.push_div(bar, el);
   }

   // Clickable blurple jump pill: `[mini icon] Server › # channel`
   let mut pill = b.h_row_gap((b.size)(5.0), false);
   b.style_div(&mut pill, |s| {
      s.solid_background(palette.mention_bg);
      s.lengths(&s.at.corner_radii, gpui_px(4.0));
      s.pad_xy(6.0, 2.0);
   });

   if let Some(uri) = card.header_icon_uri.as_deref()
      && let Some(mut mini) = image_sized(uri, (b.size)(14.0), (b.size)(14.0), (b.size)(7.0))
   {
      let mut slot = b.raw_div();
      b.style_div(&mut slot, |s| s.float(s.at.flex_shrink, 0.0));
      if b.push_any(&mut slot, &mut mini) {
         pill = b.push_div(pill, slot);
      }
   }

   let pill_label = match (server, channel) {
      (Some(s), Some(c)) => format!("{s} \u{203a} # {c}"),
      (Some(s), None) => s.to_owned(),
      (None, Some(c)) => c.to_owned(),
      (None, None) => String::new(),
   };
   if !pill_label.is_empty()
      && let Some(el) = b.text_line_sized(
         &pill_label,
         palette.mention_fg,
         (b.size)(13.0),
         (b.size)(17.0),
         Some(MEDIUM),
      )
   {
      pill = b.push_div(pill, el);
   }

   if let Some(url) = card.jump_url.as_ref() {
      attach_open_url(b, &mut pill, url);
   }
   bar = b.push_div(bar, pill);

   Some(bar)
}

fn draw_header(b: &Builder, card: &MessageCard, palette: &crate::markup::Palette) -> RawDiv {
   let mut header = b.raw_div();
   b.style_div(&mut header, |s| {
      s.set(s.at.display, 1);
      s.set(s.at.flex_wrap, FLEX_WRAP);
      s.set(s.at.align_items, ALIGN_CENTER);
      s.lengths(&s.at.gap, (b.size)(6.0));
   });

   let author_color = card.author_color.map_or(palette.text, argb_to_hsla);
   if !card.author.is_empty()
      && let Some(name) = b.text_line_sized(
         &card.author,
         author_color,
         (b.size)(15.5),
         (b.size)(20.0),
         Some(SEMIBOLD),
      )
   {
      header = b.push_div(header, name);
   }

   if let Some(uri) = card.role_icon_uri.as_deref()
      && let Some(mut role_icon) =
         image_sized(uri, (b.size)(16.0), (b.size)(16.0), (b.size)(2.0))
   {
      let mut slot = b.raw_div();
      b.style_div(&mut slot, |s| s.float(s.at.flex_shrink, 0.0));
      if b.push_any(&mut slot, &mut role_icon) {
         header = b.push_div(header, slot);
      }
   }

   if let Some(tag) = card.tag.as_deref().filter(|t| !t.is_empty()) {
      let mut pill = b.h_row_gap((b.size)(4.0), false);
      let pill_border = [palette.border[0], palette.border[1], palette.border[2], 0.25];
      b.style_div(&mut pill, |s| {
         s.solid_background(palette.tag_bg);
         s.lengths(&s.at.border_widths, gpui_px(1.0));
         s.hsla(s.at.border_color, pill_border);
         s.lengths(&s.at.corner_radii, gpui_px(4.0));
         s.pad_xy(5.0, 2.0);
         s.float(s.at.flex_shrink, 0.0);
      });
      if let Some(uri) = card.tag_icon_uri.as_deref()
         && let Some(mut icon) = image_sized(uri, (b.size)(13.0), (b.size)(13.0), (b.size)(2.0))
      {
         let _ = b.push_any(&mut pill, &mut icon);
      }
      if let Some(label) = b.text_line_sized(
         tag,
         palette.text,
         (b.size)(11.5),
         (b.size)(14.0),
         Some(SEMIBOLD),
      ) {
         pill = b.push_div(pill, label);
      }
      header = b.push_div(header, pill);
   }

   if let Some(badge) = card.badge.as_deref().filter(|t| !t.is_empty())
      && let Some(mut pill) = b.text_line_sized(
         badge,
         WHITE,
         (b.size)(10.0),
         (b.size)(13.0),
         Some(BOLD),
      )
   {
      b.style_div(&mut pill, |s| {
         s.solid_background(argb_to_hsla(BLURPLE));
         s.lengths(&s.at.corner_radii, gpui_px(3.0));
         s.pad_xy(4.0, 1.0);
         s.float(s.at.flex_shrink, 0.0);
      });
      header = b.push_div(header, pill);
   }

   if let Some(ts) = card.timestamp.as_deref().filter(|t| !t.is_empty())
      && let Some(el) = b.text_line_sized(
         ts,
         palette.muted,
         (b.size)(12.0),
         (b.size)(16.0),
         None,
      )
   {
      header = b.push_div(header, el);
   }

   header
}

fn draw_images(b: &Builder, images: &[CardImage]) -> RawDiv {
   let multi = images.len() > 1;
   let mut row = b.raw_div();
   b.style_div(&mut row, |s| {
      s.set(s.at.display, 1);
      s.set(s.at.flex_wrap, FLEX_WRAP);
      s.set(s.at.align_items, ALIGN_START);
      s.lengths(&s.at.gap, (b.size)(6.0));
      s.length(s.at.margin[0], gpui_px(4.0));
   });
   for img in images.iter().take(4) {
      let (w, h) = fit_image(img.width, img.height, multi);
      let Some(mut el) = image_sized(&img.uri, (b.size)(w), (b.size)(h), (b.size)(6.0)) else {
         continue;
      };
      let mut holder = b.raw_div();
      b.style_div(&mut holder, |s| s.float(s.at.flex_shrink, 0.0));
      attach_open_url(b, &mut holder, &img.uri);
      if b.push_any(&mut holder, &mut el) {
         row = b.push_div(row, holder);
      }
   }
   row
}

fn draw_chips(b: &Builder, chips: &[String], palette: &crate::markup::Palette) -> RawDiv {
   let mut row = b.raw_div();
   b.style_div(&mut row, |s| {
      s.set(s.at.display, 1);
      s.set(s.at.flex_wrap, FLEX_WRAP);
      s.set(s.at.align_items, ALIGN_CENTER);
      s.lengths(&s.at.gap, (b.size)(6.0));
      s.length(s.at.margin[0], gpui_px(3.0));
   });
   let chip_border = [palette.border[0], palette.border[1], palette.border[2], 0.28];
   for label in chips.iter().take(6) {
      if label.is_empty() {
         continue;
      }
      if let Some(mut chip) = b.text_line_sized(
         label,
         palette.muted,
         (b.size)(11.5),
         (b.size)(15.0),
         None,
      ) {
         b.style_div(&mut chip, |s| {
            s.solid_background(palette.code_bg);
            s.lengths(&s.at.border_widths, gpui_px(1.0));
            s.hsla(s.at.border_color, chip_border);
            s.lengths(&s.at.corner_radii, gpui_px(4.0));
            s.pad_xy(7.0, 2.0);
         });
         row = b.push_div(row, chip);
      }
   }
   row
}

fn draw_footer(
   b: &Builder,
   card: &MessageCard,
   palette: &crate::markup::Palette,
) -> Option<RawDiv> {
   let label = card.footer.as_deref().filter(|t| !t.is_empty())?;
   let mut footer = b.h_row_gap((b.size)(6.0), false);
   let divider = [palette.border[0], palette.border[1], palette.border[2], 0.2];
   b.style_div(&mut footer, |s| {
      s.length(s.at.border_widths[0], gpui_px(1.0));
      s.hsla(s.at.border_color, divider);
      s.length(s.at.padding[0], gpui_px(6.0));
      s.length(s.at.margin[0], gpui_px(2.0));
   });

   if let Some(uri) = card.footer_icon_uri.as_deref()
      && let Some(mut icon) = image_sized(uri, (b.size)(15.0), (b.size)(15.0), (b.size)(7.5))
   {
      let mut slot = b.raw_div();
      b.style_div(&mut slot, |s| s.float(s.at.flex_shrink, 0.0));
      if b.push_any(&mut slot, &mut icon) {
         footer = b.push_div(footer, slot);
      }
   }

   let shown = if card.jump_url.is_some() {
      format!("{label} \u{2197}")
   } else {
      label.to_owned()
   };
   if let Some(el) = b.text_line_sized(
      &shown,
      palette.muted,
      (b.size)(12.0),
      (b.size)(16.0),
      None,
   ) {
      footer = b.push_div(footer, el);
   }

   if let Some(url) = card.jump_url.as_ref() {
      attach_open_url(b, &mut footer, url);
   }

   Some(footer)
}

#[cfg(test)]
mod tests {
   use super::fit_image;

   #[test]
   fn fit_image_preserves_aspect_ratio_and_clamps_bounds() {
      let (w, h) = fit_image(Some(1920), Some(1080), false);
      assert!((w - 440.0).abs() < 0.01);
      assert!((h - 247.5).abs() < 0.1);

      let (w, h) = fit_image(Some(800), Some(1600), false);
      assert!((w - 150.0).abs() < 0.01);
      assert!((h - 300.0).abs() < 0.01);

      let (w, h) = fit_image(None, None, true);
      assert!((w - 200.0).abs() < 0.01);
      assert!((h - 140.0).abs() < 0.01);
   }
}
