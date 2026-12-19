//! Native rich GPUI tooltips rendered inside Discord's own Mana `Tooltip`
//! bubble (`leyline::tooltip_view::Tooltip::render`).
//!
//! Plugins attach a [`RichTooltip`] to an interactive icon (e.g., Vencord's
//! `VoiceChannelTooltip`: bold heading, `#channel`, speaker icon + circular
//! user avatars). We pass an invisible zero-width-encoded registry key in
//! `Clickable`'s label followed by a plain-text fallback. When Mana renders the
//! tooltip bubble, our detour recognizes the key, temporarily installs a static
//! `Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>` into `Tooltip.custom_content`,
//! lets Discord draw its full native bubble (surface, border, caret, shadow,
//! fade animation, edge clamping), and restores the original bytes on return.

use std::{
   cell::Cell,
   collections::HashMap,
   ffi::c_void,
   hash::{
      DefaultHasher,
      Hash,
      Hasher,
   },
   ptr,
   sync::{
      Arc,
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::tooltip::TooltipRender;

use crate::gpui::{
   self,
   RawAnyElement,
   RcFnVtbl,
   RcInner,
   SharedString,
};

/// Rich structured body drawn inside Discord's native Mana tooltip bubble.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RichTooltip {
   /// Bold heading line (e.g. `"In Voice Chat"`, `"In a DM Call"`).
   pub title:       Arc<str>,
   /// Primary channel/subtext line (e.g. `"#General"`).
   pub subtitle:    Option<Arc<str>>,
   /// Optional muted context shown beside `subtitle` (e.g. server name).
   pub context:     Option<Arc<str>>,
   /// Optional built-in Discord SVG asset (`"icons/VoiceNormal.svg"`) at the
   /// start of the participant row.
   pub icon_asset:  Option<&'static str>,
   /// Circular user avatar URLs (`cdn.discordapp.com/...`) rendered in a row.
   pub avatars:     Vec<Arc<str>>,
   /// Additional participants beyond `avatars`, rendered as a `+N` pill.
   pub extra_count: u32,
}

/// `fn(out: *mut RawAnyElement, args: *const RenderArgs) -> *mut RawAnyElement`.
type RenderFn2 =
   unsafe extern "C" fn(*mut RawAnyElement, *const RenderArgs) -> *mut RawAnyElement;

/// `fn(out: *mut RawAnyElement, flag: usize, args: *const RenderArgs) -> *mut RawAnyElement`.
type RenderFn3 =
   unsafe extern "C" fn(*mut RawAnyElement, usize, *const RenderArgs) -> *mut RawAnyElement;

#[derive(Clone, Copy)]
enum OriginalRender {
   Two(RenderFn2),
   Three(RenderFn3),
}

#[repr(C)]
struct RenderArgs {
   tooltip: *mut u8,
   cx_ptr:  *const *mut c_void,
   window:  *mut c_void,
}

struct HookState {
   original:   OriginalRender,
   text_off:   usize,
   custom_off: usize,
   rc_data:    usize,
   vtbl:       RcFnVtbl,
}

/// Invisible zero-width marker preceding the 16-bit rich tooltip id.
const MAGIC_PREFIX: &str = "\u{200D}\u{FEFF}";
const BIT_ZERO: char = '\u{200B}';
const BIT_ONE: char = '\u{200C}';
const MAGIC_END: char = '\u{200D}';
const MAX_ENTRIES: usize = 512;

static HOOK: OnceLock<HookState> = OnceLock::new();
static INSTALLED: AtomicBool = AtomicBool::new(false);
static REGISTRY: LazyLock<Mutex<HashMap<u16, RichTooltip>>> = LazyLock::new(Mutex::default);

thread_local! {
   /// Rich tooltip id active for the current synchronous `Tooltip::render` call.
   static ACTIVE_ID: Cell<Option<u16>> = const { Cell::new(None) };
}

/// Whether the native `Tooltip::render` rich-content hook is active.
pub fn active() -> bool {
   INSTALLED.load(Ordering::Acquire)
}

/// Registers `spec` and returns the label string to pass to Mana `Clickable`:
/// an invisible zero-width prefix encoding the registry key followed by
/// `fallback` (shown cleanly if the rich hook is unavailable).
pub fn register(spec: &RichTooltip, fallback: &str) -> String {
   let mut hasher = DefaultHasher::new();
   spec.hash(&mut hasher);
   // Avoid 0 so any uninitialized slot can never collide.
   let mut id = (hasher.finish() & 0xFFFF) as u16;
   if id == 0 {
      id = 1;
   }
   let mut map = REGISTRY.lock().unwrap_or_else(PoisonError::into_inner);
   if map.len() >= MAX_ENTRIES && !map.contains_key(&id) {
      map.clear();
   }
   // Linear probe on rare 16-bit hash collision with a different payload.
   for _ in 0..16 {
      match map.get(&id) {
         Some(existing) if existing == spec => break,
         Some(_) => {
            id = id.wrapping_add(1);
            if id == 0 {
               id = 1;
            }
         },
         None => {
            map.insert(id, spec.clone());
            break;
         },
      }
   }
   drop(map);
   encode_label(id, fallback)
}

/// Encodes `id` as 16 invisible zero-width characters ahead of `fallback`.
fn encode_label(id: u16, fallback: &str) -> String {
   let mut out = String::with_capacity(
      MAGIC_PREFIX.len() + 16 * 3 + MAGIC_END.len_utf8() + fallback.len(),
   );
   out.push_str(MAGIC_PREFIX);
   for bit in (0..16).rev() {
      out.push(if (id >> bit) & 1 != 0 { BIT_ONE } else { BIT_ZERO });
   }
   out.push(MAGIC_END);
   out.push_str(fallback);
   out
}

/// Decodes the invisible zero-width prefix emitted by [`encode_label`].
fn decode_id(text: &str) -> Option<u16> {
   let rest = text.strip_prefix(MAGIC_PREFIX)?;
   let mut chars = rest.chars();
   let mut id = 0u16;
   for _ in 0..16 {
      let bit = match chars.next()? {
         BIT_ZERO => 0u16,
         BIT_ONE => 1u16,
         _ => return None,
      };
      id = (id << 1) | bit;
   }
   (chars.next()? == MAGIC_END && id != 0).then_some(id)
}

/// Hooks `leyline::tooltip_view::Tooltip::render` before Discord's threads run.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   if !gpui::supports_accessories() {
      log::warn!("rich tooltip: GPUI text/push primitives unavailable, skipping");
      return;
   }
   gpui::locate_svg(ix);
   gpui::locate_img(ix);
   let found: TooltipRender = match crate::located::TOOLTIP_RENDER.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("rich tooltip: {err}");
         return;
      },
   };
   let build_fn = build_custom_content as *const () as usize;
   let Some(call_addr) = (if crate::X86_CODE {
      Some(build_fn)
   } else {
      phoenix_hook::image::sret_callee(build_fn)
   }) else {
      log::warn!("rich tooltip: no executable memory for sret thunk");
      return;
   };
   let call_ptr = ptr::with_exposed_provenance::<c_void>(call_addr);
   let vtbl = RcFnVtbl::sized(call_ptr, size_of::<u64>(), align_of::<u64>());
   // Single immortal `RcInner` reused across synchronous renders (zero per-frame
   // allocation; Discord increments before calling and decrements right after).
   let rc_data = gpui::pinned_rc_u64(0) as usize;
   // SAFETY: runs before Discord's threads; `found.render` was entry-checked
   // and ABI-verified for either 2-arg or 3-arg `Tooltip::render`.
   let original = match found.args_arg {
      1 => {
         let hooked = unsafe { image.hook_entry(found.render, render_detour_2 as *const () as usize) };
         let Some(orig) = (unsafe { crate::typed::<RenderFn2>(hooked, "rich tooltip") }) else {
            return;
         };
         OriginalRender::Two(orig)
      },
      2 => {
         let hooked = unsafe { image.hook_entry(found.render, render_detour_3 as *const () as usize) };
         let Some(orig) = (unsafe { crate::typed::<RenderFn3>(hooked, "rich tooltip") }) else {
            return;
         };
         OriginalRender::Three(orig)
      },
      other => {
         log::warn!("rich tooltip: unsupported args_arg {other}, skipping");
         return;
      },
   };
   let _ = HOOK.set(HookState {
      original,
      text_off: found.text,
      custom_off: found.custom_content,
      rc_data,
      vtbl,
   });
   INSTALLED.store(true, Ordering::Release);
   log::info!(
      "rich tooltip: hooked @ {:#x} (args_arg={}), text +{:#x}, custom_content +{:#x}",
      found.render,
      found.args_arg,
      found.text,
      found.custom_content
   );
}

/// RAII guard restoring `Tooltip.custom_content` and `ACTIVE_ID` even on panic.
struct RestoreCustom {
   slot:    *mut u8,
   saved:   [u8; 2 * size_of::<usize>()],
   prev_id: Option<u16>,
}

impl Drop for RestoreCustom {
   fn drop(&mut self) {
      ACTIVE_ID.with(|cell| cell.set(self.prev_id));
      // SAFETY: `slot` points to `Tooltip.custom_content` which stays alive for
      // the duration of `Tooltip::render`.
      unsafe {
         ptr::copy_nonoverlapping(self.saved.as_ptr(), self.slot, self.saved.len());
      }
   }
}

unsafe fn inject_custom(hook: &HookState, args: *const RenderArgs) -> Option<RestoreCustom> {
   if args.is_null() {
      return None;
   }
   // SAFETY: `args` is a valid `RenderArgs` passed by Mana's tooltip render wrapper.
   let tooltip = unsafe { (*args).tooltip };
   if tooltip.is_null() {
      return None;
   }
   let id = unsafe { read_rich_id(tooltip.add(hook.text_off)) }?;
   // SAFETY: `custom_off` was located as the 16-byte `Option<Rc<dyn Fn>>` fat
   // pointer inside `Tooltip`; only mutate when currently `None` (null data).
   let slot = unsafe { tooltip.add(hook.custom_off) };
   let mut saved = [0u8; 2 * size_of::<usize>()];
   unsafe {
      ptr::copy_nonoverlapping(slot, saved.as_mut_ptr(), saved.len());
   }
   let mut data_bytes = [0u8; size_of::<usize>()];
   data_bytes.copy_from_slice(&saved[..size_of::<usize>()]);
   if usize::from_ne_bytes(data_bytes) != 0 {
      return None;
   }
   let prev_id = ACTIVE_ID.with(|cell| cell.replace(Some(id)));
   let vtbl_addr = (&raw const hook.vtbl) as usize;
   let mut injected = [0u8; 2 * size_of::<usize>()];
   injected[..size_of::<usize>()].copy_from_slice(&hook.rc_data.to_ne_bytes());
   injected[size_of::<usize>()..].copy_from_slice(&vtbl_addr.to_ne_bytes());
   unsafe {
      ptr::copy_nonoverlapping(injected.as_ptr(), slot, injected.len());
   }
   Some(RestoreCustom {
      slot,
      saved,
      prev_id,
   })
}

unsafe extern "C" fn render_detour_2(
   out: *mut RawAnyElement,
   args: *const RenderArgs,
) -> *mut RawAnyElement {
   let Some(hook) = HOOK.get() else {
      return out;
   };
   let OriginalRender::Two(orig) = hook.original else {
      return out;
   };
   let _guard = unsafe { inject_custom(hook, args) };
   // SAFETY: calls Discord's original `Tooltip::render` with unmodified arguments.
   unsafe { orig(out, args) }
}

unsafe extern "C" fn render_detour_3(
   out: *mut RawAnyElement,
   flag: usize,
   args: *const RenderArgs,
) -> *mut RawAnyElement {
   let Some(hook) = HOOK.get() else {
      return out;
   };
   let OriginalRender::Three(orig) = hook.original else {
      return out;
   };
   let _guard = unsafe { inject_custom(hook, args) };
   // SAFETY: calls Discord's original `Tooltip::render` with unmodified arguments.
   unsafe { orig(out, flag, args) }
}

/// Reads the `SharedString` at `at` and extracts a Sunbird rich-tooltip id if
/// present.
unsafe fn read_rich_id(at: *const u8) -> Option<u16> {
   // SAFETY: caller guarantees `at` points to `Tooltip.text` (24 readable bytes).
   let (ptr, len) = unsafe { SharedString::text_at(at)? };
   // Fast reject: encoded strings are at least MAGIC_PREFIX (6) + 16*3 (48) + MAGIC_END (3) = 57 bytes.
   let prefix_len = MAGIC_PREFIX.len() + 16 * 3 + MAGIC_END.len_utf8();
   if len < prefix_len || ptr.is_null() {
      return None;
   }
   // Only inspect the prefix bytes so we never scan long tooltip bodies.
   let bytes = unsafe { std::slice::from_raw_parts(ptr, prefix_len) };
   let head = std::str::from_utf8(bytes).ok()?;
   decode_id(head)
}

/// Closure invoked synchronously by `Tooltip::render` through `RcFnVtbl.call`:
/// `fn(&self, window: &mut Window, app: &mut App) -> AnyElement`.
/// On arm64, `sret_callee` adapts `x8` into `out` (arg 0).
unsafe extern "C" fn build_custom_content(
   out: *mut RawAnyElement,
   _data: *const RcInner,
   _window: *mut c_void,
   app: *mut c_void,
) -> *mut RawAnyElement {
   let built = std::panic::catch_unwind(|| {
      let id = ACTIVE_ID.with(Cell::get)?;
      let spec = REGISTRY
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get(&id)
         .cloned()?;
      gpui::with_app(app, || gpui::build_rich_tooltip(&spec))
   })
   .ok()
   .flatten();

   if let Some(element) = built {
      // SAFETY: `out` is the caller's uninitialized `AnyElement` return slot.
      unsafe { out.write(element) };
   } else if let Some(empty) = gpui::empty_any_element() {
      // SAFETY: always initialize `out` so Discord never drops uninit memory.
      unsafe { out.write(empty) };
   }
   out
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn encode_decode_roundtrip_and_fallback() {
      for id in [1u16, 42, 0x00FF, 0xA55A, 0xFFFF] {
         let encoded = encode_label(id, "In Voice Chat · #General");
         assert_eq!(decode_id(&encoded), Some(id));
         assert!(encoded.ends_with("In Voice Chat · #General"));
         // All prefix chars must be invisible zero-width code points.
         let prefix = encoded.strip_suffix("In Voice Chat · #General").unwrap();
         assert!(prefix.chars().all(|c| matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}')));
      }
   }

   #[test]
   fn plain_text_is_never_misdecoded() {
      assert_eq!(decode_id(""), None);
      assert_eq!(decode_id("Mute"), None);
      assert_eq!(decode_id("\u{200D}\u{FEFF}short"), None);
      assert_eq!(decode_id(&encode_label(0, "zero-disallowed")), None);
   }
}
