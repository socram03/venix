//! Controls and tree IDs for plugin settings.

use std::sync::atomic::{
   AtomicU64,
   Ordering,
};

use phoenix_runtime::{
   Align,
   PageControl,
   PageKind,
   PageNode,
   Platform as _,
   Space,
   TextStyle,
};
use phoenix_themes::params::{
   parse_hex,
   to_hex,
};

/// Tree ids for settings dialogs, far above the ones wasm pages count up
/// from 1, so their sliders and fields never meet.
static NEXT_TREE: AtomicU64 = AtomicU64::new(1 << 62);
/// Node keys per parameter, so a key tells which one it belongs to.
pub(super) const KEYS: u32 = 8;

pub(super) fn next_tree() -> u64 {
   NEXT_TREE.fetch_add(1, Ordering::Relaxed)
}

/// A plugin specifies its own step, including how many decimals it needs.
pub(super) fn snap_step(number: f64, min: f64, max: f64, step: f64) -> f64 {
   let places = written_decimals(step);
   let snapped = ((number - min) / step).round().mul_add(step, min);
   let places = places.max(written_decimals(min)).max(written_decimals(max));
   format!("{snapped:.places$}").parse().unwrap_or(snapped)
}

/// The decimals `number` is written with: 3 for 0.125, 0 for 100.
fn written_decimals(number: f64) -> usize {
   number
      .to_string()
      .split_once('.')
      .map_or(0, |(_, decimals)| decimals.len())
}

/// Whether a slider, which takes f32, can still tell the steps of
/// `min..max` apart: 1..1.00000001 collapses to one value, so it gets a
/// field instead.
fn slider_fits(min: f64, max: f64, step: f64) -> bool {
   let (low, high) = (single(min), single(max));
   let step = single(step);
   (high - low).is_finite()
      && low < high
      && step.is_finite()
      && low + step > low
      && high - step < high
}

pub(super) fn can_slide(min: f64, max: f64, step: f64) -> bool {
   slider_fits(min, max, step) && drawn(PageControl::Slider)
}

/// `number` as a slider takes it.
#[expect(clippy::cast_possible_truncation, reason = "the slider takes f32")]
const fn single(number: f64) -> f32 {
   number as f32
}

pub(super) const fn slider(key: u32, value: f64, min: f64, max: f64, step: f64) -> PageNode {
   node(key + 1, PageKind::Slider {
      min:   single(min),
      max:   single(max),
      step:  single(step),
      value: single(value),
      marks: Vec::new(),
   })
}

pub(super) fn color(key: u32, hex: String, default: [u8; 3]) -> PageNode {
   let [r, g, b] = parse_hex(&hex).unwrap_or(default);
   let mut row = node(key + 2, PageKind::Row {
      gap:   Space::Sm,
      align: Align::Center,
      wrap:  false,
   });
   // The swatch shows the color where this build has Discord's badge.
   if drawn(PageControl::Badge) {
      row.children.push(node(key + 3, PageKind::Badge {
         text:  hex.clone(),
         color: Some(u32::from_be_bytes([0, r, g, b])),
      }));
   }
   row.children.push(field(key + 1, hex, to_hex(default)));
   row
}

pub(super) fn labelled(
   key: u32,
   label: String,
   description: Option<&str>,
   control: PageNode,
) -> PageNode {
   let mut column = node(key, PageKind::Column {
      gap:   Space::Xs,
      align: Align::Stretch,
   });
   column.children.push(node(key + 4, PageKind::Text {
      text:  label,
      style: if description.is_some() {
         TextStyle::Body
      } else {
         TextStyle::Label
      },
      color: None,
   }));
   if let Some(description) = description {
      column.children.push(node(key + 5, PageKind::Text {
         text:  description.to_owned(),
         style: TextStyle::Muted,
         color: None,
      }));
   }
   column.children.push(control);
   column
}

/// A text box holding `text`, or `text` alone where this build can't draw
/// one, so the setting still shows its value instead of a bare label.
fn field(key: u32, text: String, placeholder: String) -> PageNode {
   if crate::modal::has_entities() {
      node(key, PageKind::Input {
         text,
         placeholder,
         search: false,
         multiline: false,
      })
   } else {
      let value = if text.is_empty() { placeholder } else { text };
      node(key, PageKind::Text {
         text:  format!("{value} (this Discord build can't edit it here)"),
         style: TextStyle::Muted,
         color: None,
      })
   }
}

/// Whether this Discord build draws `control`, which a setting otherwise
/// swaps for a field or a select, as a plugin's page would.
fn drawn(control: PageControl) -> bool {
   crate::Desktop.page_control(control).is_ok()
}

const fn node(key: u32, kind: PageKind) -> PageNode {
   PageNode {
      key,
      kind,
      children: Vec::new(),
   }
}

#[cfg(test)]
mod tests {
   use super::slider_fits;

   #[test]
   fn plugin_sliders_snap_relative_to_the_minimum() {
      for (number, min, max, step, expected) in [
         (3.109, 1.0, 50.0, 0.25, 3.0),
         (3.13, 1.0, 50.0, 0.25, 3.25),
         (0.300_000_01, 0.1, 5.0, 0.1, 0.3),
         (1.123_45, 1.0, 2.0, 0.123_45, 1.123_45),
      ] {
         assert!((super::snap_step(number, min, max, step) - expected).abs() < f64::EPSILON);
      }
      assert!(!slider_fits(1.0, 2.0, 1.0e-10));
   }

   #[test]
   fn sliders_need_ranges_f32_can_tell_apart() {
      let fits = |min, max| slider_fits(min, max, (max - min) / 100.0);
      assert!(fits(0.0, 1.0));
      assert!(fits(0.0, 0.000_000_01));
      // Both ends round to the same f32.
      assert!(!fits(1.0, 1.000_000_01));
      assert!(!fits(0.0, f64::MAX));
   }
}
