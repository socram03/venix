//! The Sunbird page shell: content column, native-style page headers,
//! conditional status notices, per-tab toolbars, and shared single-column
//! grouped list rows.

use std::{
   collections::HashSet,
   ffi::c_void,
};

use phoenix_runtime::{
   PluginInfo,
   update,
};

use super::{
   Action,
   BtnSize,
   BtnVariant,
   Builder,
   RawAnyElement,
   RawDiv,
   SELECT_FN_VTBL,
   Tab,
   UiState,
   W_FULL,
   catalog,
   chrome,
   general,
   gpui_px,
   native_select,
   plugins,
   register_action,
   themes,
};
use crate::modal::{
   PageField,
   SearchScope,
};

/// Draws the active Sunbird page into `sret`, centred in Discord's settings
/// pane.
pub(super) fn render(
   b: &Builder,
   ui: &UiState,
   all: &[PluginInfo],
   sret: *mut RawAnyElement,
   window: *mut c_void,
   app: *mut c_void,
) {
   const ALIGN_CENTER: u8 = 4;
   let mut page = b.v_stack(0.0);
   b.style_div(&mut page, |s| {
      s.length(s.at.size[0], W_FULL);
      s.set(s.at.align_items, ALIGN_CENTER);
   });
   let mut column = b.v_stack(chrome::SPACE_LG);
   b.style_div(&mut column, |s| {
      s.length(s.at.size[0], W_FULL);
      s.length(s.at.max_size[0], gpui_px(chrome::CONTENT_WIDTH));
   });

   if !crate::settings::has_sidebar_pages() {
      column = b.push_div(column, tabs(b, ui));
      column = b.push_div(column, b.divider());
   }

   column = match ui.tab {
      Tab::General => general::render_tab(b, column, ui, all),
      Tab::Plugins => {
         let search = crate::modal::search_field(app, window, SearchScope::Plugins);
         plugins::render_tab(b, column, all, ui, search)
      },
      Tab::Catalog => {
         let search = crate::modal::search_field(app, window, SearchScope::Catalog);
         let installed: HashSet<String> = all.iter().map(|plugin| plugin.name.clone()).collect();
         catalog::render_tab(b, column, &installed, ui, search)
      },
      Tab::Themes => {
         let search = crate::modal::search_field(app, window, SearchScope::Themes);
         themes::render_tab(b, column, search)
      },
   };

   page = b.push_div(page, column);
   b.write_any(page, sret);
}

/// Plain Discord-style page title with an optional muted subtitle — no heavy
/// hero card wrapper.
pub(super) fn page_header(b: &Builder, title: &str, subtitle: Option<&str>) -> RawDiv {
   let mut stack = b.v_stack(4.0);
   match (
      b.text_line_weighted(
         title,
         b.theme.text,
         chrome::TYPE_TITLE,
         Some(chrome::WEIGHT_SEMIBOLD),
      ),
      subtitle.and_then(|sub| b.text_line(sub, b.theme.muted, chrome::TYPE_SUPPORT)),
   ) {
      (Some(heading), Some(sub)) => {
         stack = b.push_div(stack, heading);
         stack = b.push_div(stack, sub);
      },
      (Some(heading), None) => {
         stack = b.push_div(stack, heading);
      },
      _ => {
         stack = b.push_div(stack, b.text_block(title, subtitle.unwrap_or_default()));
      },
   }
   stack
}

/// Muted group heading placed above a settings card.
pub(super) fn section_heading(b: &Builder, title: &str) -> Option<RawDiv> {
   b.text_line_weighted(
      title,
      b.theme.muted,
      chrome::TYPE_SUPPORT,
      Some(chrome::WEIGHT_SEMIBOLD),
   )
}

struct Alert {
   title:   String,
   body:    String,
   tint:    [f32; 4],
   button:  Option<(&'static str, BtnVariant, Action)>,
}

/// Conditional one-slot status notice, worst state first with a `+N more`
/// counter. Returns `None` when healthy so normal pages carry zero banner
/// noise.
pub(super) fn status_notice(b: &Builder, include_all: bool) -> Option<RawDiv> {
   let mut alerts = Vec::new();
   if crate::safe_mode::reason().is_some() {
      alerts.push(Alert {
         title:  "Safe mode is active".to_owned(),
         body:   "Plugins are off for this start. Your choices are preserved.".to_owned(),
         tint:   b.theme.danger,
         button: Some(("Restart Normally", BtnVariant::Primary, Action::RestartSunbird)),
      });
   }
   if include_all {
      let failed = crate::health::snapshot().feature_failures().len();
      if failed > 0 {
         let plural = if failed == 1 { "patch" } else { "patches" };
         alerts.push(Alert {
            title:  format!("{failed} {plural} off on this Discord build"),
            body:   "Some features did not hook; see Patch Health under Startup below.".to_owned(),
            tint:   b.theme.warning,
            button: None,
         });
      }
      if let Some(found) = update::found() {
         let (title, body, label, action) = if crate::update_is_staged(&found) {
            (
               "Update ready to apply",
               "Restart Discord to finish updating Sunbird.",
               "Restart Sunbird",
               Action::RestartSunbird,
            )
         } else {
            (
               "Sunbird update available",
               "A newer Sunbird release or plugin update is ready to install.",
               "Apply Updates",
               Action::ApplyUpdates,
            )
         };
         alerts.push(Alert {
            title:  title.to_owned(),
            body:   body.to_owned(),
            tint:   b.theme.positive,
            button: Some((label, BtnVariant::Primary, action)),
         });
      }
   }
   let extra = alerts.len().saturating_sub(1);
   let top = alerts.into_iter().next()?;

   let mut card = b.h_row(chrome::SPACE_MD, true);
   b.style_div(&mut card, |s| {
      s.length(s.at.size[0], W_FULL);
      s.pad_xy(14.0, 12.0);
      s.lengths(&s.at.corner_radii, gpui_px(chrome::RADIUS_CARD));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.hsla(s.at.border_color, chrome::Theme::tint(top.tint, 0.38));
      s.solid_background(chrome::Theme::tint(top.tint, 0.10));
   });

   let mut text = b.v_stack(2.0);
   b.style_div(&mut text, |s| {
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.float(s.at.flex_shrink, 1.0);
      if let Some(grow) = s.at.flex_grow {
         s.float(grow, 1.0);
      }
   });
   let mut title_row = b.h_row(chrome::SPACE_SM, false);
   if let Some(heading) = b.text_line_weighted(
      &top.title,
      b.theme.text,
      chrome::TYPE_ROW,
      Some(chrome::WEIGHT_SEMIBOLD),
   ) {
      title_row = b.push_div(title_row, heading);
      if extra > 0
         && let Some(pill) = b.chip(&format!("+{extra} more"), b.theme.muted, 0.16)
      {
         title_row = b.push_div(title_row, pill);
      }
      text = b.push_div(text, title_row);
      if let Some(body) = b.text_line(&top.body, b.theme.muted, chrome::TYPE_SUPPORT) {
         text = b.push_div(text, body);
      }
   } else {
      text = b.push_div(text, b.text_block(&top.title, &top.body));
   }
   card = b.push_div(card, text);

   if let Some((label, variant, action)) = top.button {
      let mut btn_wrap = b.h_row(0.0, false);
      b.style_div(&mut btn_wrap, |s| s.float(s.at.flex_shrink, 0.0));
      btn_wrap = b.push_button(
         btn_wrap,
         "sunbird-status-notice-action",
         label,
         variant,
         BtnSize::Small,
         action,
      );
      card = b.push_div(card, btn_wrap);
   }
   Some(card)
}

/// The tab row shown when the native sidebar cannot host Sunbird's pages.
fn tabs(b: &Builder, ui: &UiState) -> RawDiv {
   let mut bar = b.h_row(chrome::SPACE_SM, false);
   for tab in Tab::ALL.into_iter().filter(|tab| tab.shown()) {
      let variant = if ui.tab == tab {
         BtnVariant::Primary
      } else {
         BtnVariant::Secondary
      };
      bar = b.push_button(
         bar,
         tab.id(),
         tab.title(),
         variant,
         BtnSize::Small,
         Action::SetTab(tab),
      );
   }
   bar
}

/// A dropdown above a list: its label, whether its menu shows, and each option
/// with whether it is the chosen one.
pub(super) struct Dropdown {
   pub(super) label:   &'static str,
   pub(super) open:    bool,
   pub(super) toggle:  Action,
   pub(super) options: Vec<(&'static str, bool, Action)>,
}

/// Compact toolbar above a list: full-width native search box, then filter
/// picker on the left and tab actions on the right.
pub(super) fn toolbar(
   b: &Builder,
   root: RawDiv,
   search: Option<PageField>,
   dropdown: Option<&Dropdown>,
   actions: RawDiv,
) -> (RawDiv, String) {
   let mut bar = b.v_stack(10.0);
   let mut query = String::new();
   if let Some(mut field) = search {
      let mut wrap = b.raw_div();
      b.style_div(&mut wrap, |s| s.length(s.at.size[0], W_FULL));
      if b.push_any(&mut wrap, &mut field.element) {
         bar = b.push_div(bar, wrap);
         query = field.text;
      }
   }

   let mut row = b.h_row(10.0, dropdown.is_some());
   let mut menu = None;
   if let Some(dropdown) = dropdown {
      let mut native = false;
      let names: Vec<&str> = dropdown.options.iter().map(|&(label, ..)| label).collect();
      let chosen = dropdown.options.iter().position(|&(_, chosen, _)| chosen);
      let choose = register_action(Action::Choose(
         dropdown
            .options
            .iter()
            .map(|(.., action)| action.clone())
            .collect(),
      ));
      let id = match dropdown.toggle {
         Action::ToggleCatalogFilterMenu => "sunbird-catalog-filter",
         _ => "sunbird-plugin-filter",
      };
      if b.sym.div_push_any.is_some()
         && let Some(mut select) =
            native_select(id, &names, chosen, &raw const SELECT_FN_VTBL, choose)
      {
         let mut wrap = b.raw_div();
         b.style_div(&mut wrap, |s| s.length(s.at.size[0], gpui_px(180.0)));
         if b.push_any(&mut wrap, &mut select) {
            row = b.push_div(row, wrap);
            native = true;
         }
      }
      if !native {
         let labels: Vec<(&str, bool)> = dropdown
            .options
            .iter()
            .map(|&(label, chosen, _)| (label, chosen))
            .collect();
         let (mut picker, picker_menu) =
            b.dropdown(dropdown.label, dropdown.open, &labels, false, |div, at| {
               let action = at.map_or_else(
                  || dropdown.toggle.clone(),
                  |at| dropdown.options[at].2.clone(),
               );
               b.clickable(div, action)
            });
         b.style_div(&mut picker, |s| s.length(s.at.size[0], gpui_px(180.0)));
         row = b.push_div(row, picker);
         menu = picker_menu;
      }
   }
   row = b.push_div(row, actions);
   bar = b.push_div(bar, row);

   if let Some(mut menu) = menu {
      b.style_div(&mut menu, |s| s.length(s.at.size[0], gpui_px(180.0)));
      bar = b.push_div(bar, menu);
   }
   (b.push_div(root, bar), query)
}

/// A single-column Discord-style grouped list: section title + count header,
/// then one rounded surface container with inset 1px dividers between rows,
/// or a quiet empty card when `rows` is empty.
pub(super) fn grouped_list(
   b: &Builder,
   title: &str,
   rows: Vec<RawDiv>,
   empty_title: &str,
   empty_body: &str,
   header_end: Option<RawDiv>,
) -> RawDiv {
   let mut body = b.v_stack(10.0);
   let mut head = b.h_row(chrome::SPACE_MD, true);
   if let Some(label) = b.text_line_weighted(
      &format!("{title} ({})", rows.len()),
      b.theme.text,
      chrome::TYPE_SECTION,
      Some(chrome::WEIGHT_SEMIBOLD),
   ) {
      head = b.push_div(head, label);
   }
   if let Some(end) = header_end {
      head = b.push_div(head, end);
   }
   body = b.push_div(body, head);

   if rows.is_empty() {
      let mut message = b.card(8.0, 16.0, chrome::RADIUS_CARD, 0.22);
      message = b.push_div(message, b.text_block(empty_title, empty_body));
      return b.push_div(body, message);
   }

   let mut container = b.v_stack(0.0);
   b.style_div(&mut container, |s| {
      s.length(s.at.size[0], W_FULL);
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.lengths(&s.at.corner_radii, gpui_px(chrome::RADIUS_CARD));
      s.hsla(s.at.border_color, b.theme.border_subtle());
      s.solid_background(b.theme.surface_tint());
   });
   for (index, row) in rows.into_iter().enumerate() {
      if index > 0 {
         container = b.push_div(container, inset_divider(b));
      }
      container = b.push_div(container, row);
   }
   b.push_div(body, container)
}

/// 1px inset divider matching Discord Settings grouped rows.
fn inset_divider(b: &Builder) -> RawDiv {
   let mut div = b.divider();
   b.style_div(&mut div, |s| {
      s.length(s.at.margin[1], gpui_px(14.0));
      s.length(s.at.margin[3], gpui_px(14.0));
   });
   div
}

/// One row inside [`grouped_list`]: `body` on the left, `controls` as a sibling
/// on the right. When `on_body_click` is set, only the left `body` becomes
/// clickable so right-hand switches/buttons never bubble into a row click.
pub(super) fn list_row(
   b: &Builder,
   mut body: RawDiv,
   mut controls: RawDiv,
   on_body_click: Option<Action>,
) -> RawDiv {
   let mut row = b.h_row(chrome::SPACE_MD, true);
   b.style_div(&mut row, |s| {
      s.length(s.at.size[0], W_FULL);
      s.pad_xy(14.0, 12.0);
   });
   b.style_div(&mut body, |s| {
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.float(s.at.flex_shrink, 1.0);
      if let Some(grow) = s.at.flex_grow {
         s.float(grow, 1.0);
      }
   });
   if let Some(action) = on_body_click {
      body = b.clickable(body, action);
   }
   b.style_div(&mut controls, |s| s.float(s.at.flex_shrink, 0.0));
   row = b.push_div(row, body);
   b.push_div(row, controls)
}

/// Compact two-line row body: title + optional muted meta + optional single
/// badge on line 1, muted 12px description on line 2. Falls back to Discord's
/// required `text_block` on builds missing optional text symbols.
pub(super) fn row_text(
   b: &Builder,
   name: &str,
   meta: Option<&str>,
   desc: &str,
   badge: Option<RawDiv>,
) -> RawDiv {
   let mut col = b.v_stack(3.0);
   if let Some(title) = b.text_line_weighted(
      name,
      b.theme.text,
      chrome::TYPE_ROW,
      Some(chrome::WEIGHT_MEDIUM),
   ) {
      let mut title_row = b.h_row(chrome::SPACE_SM, false);
      title_row = b.push_div(title_row, title);
      if let Some(meta) = meta.filter(|m| !m.is_empty())
         && let Some(meta_line) = b.text_line(meta, b.theme.muted, chrome::TYPE_SUPPORT)
      {
         title_row = b.push_div(title_row, meta_line);
      }
      if let Some(badge) = badge {
         title_row = b.push_div(title_row, badge);
      }
      col = b.push_div(col, title_row);
      if !desc.is_empty()
         && let Some(line) = b.text_line(desc, b.theme.muted, chrome::TYPE_SUPPORT)
      {
         col = b.push_div(col, line);
      }
   } else {
      col = b.push_div(col, b.text_block(name, desc));
      if let Some(badge) = badge {
         col = b.push_div(col, badge);
      }
   }
   col
}
