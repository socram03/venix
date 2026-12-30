//! Cross-platform `ManaTheme` semantic theming engine for Desktop Phoenix.
//!
//! Hooks `gpui::App::set_global::<ManaTheme>` on macOS, Windows, and Linux,
//! self-tests Discord's `SemanticColors::get_mut` against a scratch table
//! sized from the binary, snapshots Discord's unmodified `ManaTheme` with
//! balanced `Arc` refcounts, mutates an 8-byte-aligned `SemanticColors` table
//! from pre-resolved palettes into a fixed rotating ring of owned buffers, and
//! installs it via tag 0 (static reference) so GPUI's `PartialEq` invalidates
//! cached views with zero atomic refcount overhead or unbounded heap leaks.

use std::{
   cell::Cell,
   collections::BTreeMap,
   ffi::c_void,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU32,
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::mana_theme::{
   GradientLayout,
   ManaThemeLayout,
};
use phoenix_themes::{
   Color,
   ResolvedPalette,
   ThemeMode,
   ThemeSpec,
   spec::LOWEST_BACKGROUND,
};
use serde::Serialize;

/// Number of rotating owned `SemanticColors` buffers kept alive for tag-0
/// publication. Consecutive `set_global` calls always receive distinct
/// pointers so GPUI's `PartialEq` invalidates cached views while total memory
/// stays strictly bounded.
const COLOR_RING_SLOTS: usize = 8;

type SetGlobalFn = unsafe extern "C" fn(*mut c_void, *mut u8);
type PoolSetFn = unsafe extern "C" fn(usize, *mut u8, *mut c_void);
type SyncPoolFn = unsafe extern "C" fn(*const c_void, *mut c_void) -> bool;
type SyncThemeFn = unsafe extern "C" fn(*mut c_void);
type DropInPlaceFn = unsafe extern "C" fn(*mut u8);
type GetMutFn = unsafe extern "C" fn(*mut u8, *const u8, usize) -> *mut u32;

struct Hooks {
   overrides:       bool,
   orig_set_global: SetGlobalFn,
   sync_pool:       SyncPoolFn,
   sync_theme:      SyncThemeFn,
   drop_in_place:   DropInPlaceFn,
   get_mut:         GetMutFn,
   size:            usize,
   colors_size:     usize,
   layout:          ManaThemeLayout,
   gradient:        Option<GradientLayout>,
   /// Harmless static placeholder installed into `BaseSnapshot`'s tag-0 slot
   /// so snapshotting never allocates or leaks a color table on Discord theme
   /// switches.
   dummy_colors:    Box<[u64]>,
}

impl Hooks {
   fn dummy_colors_ptr(&self) -> usize {
      self.dummy_colors.as_ptr().cast::<u8>() as usize
   }
}

/// Published atomically right after `hook_entry` so an early detour can always
/// forward `incoming` even before `HOOKS` is populated.
static ORIG_SET_GLOBAL: AtomicUsize = AtomicUsize::new(0);
static HOOKS: OnceLock<Hooks> = OnceLock::new();
/// `pool_set`'s trampoline, published like [`ORIG_SET_GLOBAL`].
static ORIG_POOL_SET: AtomicUsize = AtomicUsize::new(0);
static PENDING_APPLY: AtomicBool = AtomicBool::new(false);
/// The color Discord's own gradient shows where the user area floats, packed
/// as `0xRRGGBBAA << 32 | share`, `0` for none. A Sunbird theme clears the
/// gradient, so [`SUNBIRD_THEMED`] turns it off.
static GRADIENT_TINT: AtomicU64 = AtomicU64::new(0);
/// Lock-free mirror of `ThemeState::patched_installed` for render passes.
static SUNBIRD_THEMED: AtomicBool = AtomicBool::new(false);
/// Lock-free cached `SunbirdPalette` RGBA words, refreshed once whenever
/// `active_colors` changes so GPUI render passes never lock `STATE` or call
/// `SemanticColors::get_mut`.
static PALETTE_CACHE: [AtomicU32; 10] = {
   let d = SunbirdPalette::DEFAULT.to_rgba_words();
   [
      AtomicU32::new(d[0]),
      AtomicU32::new(d[1]),
      AtomicU32::new(d[2]),
      AtomicU32::new(d[3]),
      AtomicU32::new(d[4]),
      AtomicU32::new(d[5]),
      AtomicU32::new(d[6]),
      AtomicU32::new(d[7]),
      AtomicU32::new(d[8]),
      AtomicU32::new(d[9]),
   ]
};

thread_local! {
   static IN_DETOUR: Cell<bool> = const { Cell::new(false) };
}

/// RAII guard that restores `IN_DETOUR` even if an observer or drop unwinds.
struct DetourGuard(bool);

impl DetourGuard {
   fn enter() -> Self {
      let prev = IN_DETOUR.with(|flag| flag.replace(true));
      Self(prev)
   }
}

impl Drop for DetourGuard {
   fn drop(&mut self) {
      IN_DETOUR.with(|flag| flag.set(self.0));
   }
}

/// 8-byte-aligned owned byte buffer for dynamically sized `ManaTheme` and
/// `SemanticColors` copies.
#[derive(Clone)]
struct AlignedBuf {
   words: Vec<u64>,
   len:   usize,
}

impl AlignedBuf {
   fn filled(len: usize, fill: u8) -> Self {
      let word = u64::from_ne_bytes([fill; 8]);
      Self {
         words: vec![word; len.div_ceil(8)],
         len,
      }
   }

   fn from_bytes(bytes: &[u8]) -> Self {
      let mut words = vec![0u64; bytes.len().div_ceil(8)];
      // SAFETY: `words` has at least `bytes.len()` writable bytes.
      unsafe {
         std::ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            words.as_mut_ptr().cast::<u8>(),
            bytes.len(),
         );
      }
      Self {
         words,
         len: bytes.len(),
      }
   }

   const fn len(&self) -> usize {
      self.len
   }

   const fn as_bytes(&self) -> &[u8] {
      // SAFETY: `self.len <= self.words.len() * 8`.
      unsafe { std::slice::from_raw_parts(self.words.as_ptr().cast::<u8>(), self.len) }
   }

   const fn as_bytes_mut(&mut self) -> &mut [u8] {
      // SAFETY: `self.len <= self.words.len() * 8`.
      unsafe { std::slice::from_raw_parts_mut(self.words.as_mut_ptr().cast::<u8>(), self.len) }
   }

   const fn as_mut_ptr(&mut self) -> *mut u8 {
      self.words.as_mut_ptr().cast::<u8>()
   }
}

/// Pre-resolved dark and light palettes so the UI-thread detours never parse
/// CSS or expand `var()` chains under the state lock.
#[derive(PartialEq)]
struct CachedSpec {
   dark:   ResolvedPalette,
   light:  ResolvedPalette,
   /// Flatten translucent shader surfaces against the native background.
   shader: bool,
   owner:  u64,
   file:   Option<String>,
}

impl CachedSpec {
   const fn for_mode(&self, base_mode: ThemeMode) -> &ResolvedPalette {
      match base_mode {
         ThemeMode::Dark => &self.dark,
         ThemeMode::Light => &self.light,
      }
   }
}

struct BaseSnapshot {
   /// Unmodified `ManaTheme` bytes with `colors_ref` pointed at
   /// `dummy_colors`, `pre_filter` preserved intact (with its `Arc` refcount
   /// balanced), and `gradient_tag` cleared to `gradient_none`.
   raw:                    AlignedBuf,
   /// Unmodified `SemanticColors` table.
   colors:                 AlignedBuf,
   /// Detected dark/light mode of Discord's base theme.
   base_mode:              ThemeMode,
   /// Discord's original `Option<GradientTheme>` discriminant byte so clearing
   /// a Sunbird theme restores Nitro gradients cleanly.
   orig_gradient_tag:      u8,
   /// Discord's original static (`tag == 0`) `SemanticColors` pointer when the
   /// base theme was static, restored on clear so Discord's own pointer is
   /// back.
   orig_static_colors_ptr: Option<usize>,
}

struct ThemeState {
   active_spec:       Option<CachedSpec>,
   base:              Option<BaseSnapshot>,
   patched_installed: bool,
   active_colors:     Option<AlignedBuf>,
   active_mode:       ThemeMode,
   color_ring:        Vec<Box<[u64]>>,
   ring_next:         usize,
}

static STATE: Mutex<ThemeState> = Mutex::new(ThemeState {
   active_spec:       None,
   base:              None,
   patched_installed: false,
   active_colors:     None,
   active_mode:       ThemeMode::Dark,
   color_ring:        Vec::new(),
   ring_next:         0,
});

/// Only the WASM resource that currently owns the palette may restore it.
/// The plugin acquires the replacement before releasing the previous look.
pub fn apply(owner: u64, spec: &ThemeSpec, file: Option<String>) -> Result<(), String> {
   let dark = spec.resolve(ThemeMode::Dark);
   let light = spec.resolve(ThemeMode::Light);
   if dark.tokens.is_empty() && light.tokens.is_empty() {
      return Err("the theme sets no supported color tokens".to_owned());
   }
   let cached = CachedSpec {
      owner,
      file,
      dark,
      light,
      shader: spec.has_shader,
   };
   STATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .active_spec = Some(cached);
   request_apply();
   Ok(())
}

pub fn release(id: u64) {
   let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
   if state
      .active_spec
      .as_ref()
      .is_some_and(|spec| spec.owner == id)
   {
      state.active_spec = None;
      drop(state);
      request_apply();
   }
}
/// Typed JSON payload returned by `/themes/tokens`.
#[derive(Serialize)]
pub struct DebugTokens {
   pub supported: bool,
   pub mode:      &'static str,
   pub active:    Option<String>,
   pub tokens:    BTreeMap<String, String>,
}

/// Bounds- and alignment-checks every pointer returned by Discord's `get_mut`
/// against `table` before any caller may read or write through it.
fn lookup_token_mut(get_mut: GetMutFn, table: &mut AlignedBuf, name: &str) -> Option<*mut u32> {
   let len = table.len();
   let base = table.as_mut_ptr() as usize;
   // SAFETY: `table` is an 8-byte-aligned `SemanticColors` buffer sized from
   // the binary and `get_mut` was self-tested during `install()`.
   let ptr = unsafe { get_mut(table.as_mut_ptr(), name.as_ptr(), name.len()) };
   let addr = ptr as usize;
   let offset = addr.checked_sub(base)?;
   if offset + 4 <= len && offset.is_multiple_of(4) {
      Some(ptr)
   } else {
      None
   }
}

/// Self-tests the located `get_mut` against a sentinel scratch table before
/// installing any hook: a known token must return a 4-aligned pointer inside
/// the decoded `colors_size` table, an unknown token must return null, and a
/// sentinel write must touch only that 4-byte slot.
fn validate_get_mut(get_mut: GetMutFn, colors_size: usize) -> bool {
   const FILL: u8 = 0x5A;
   const SENTINEL: u32 = 0xDEAD_BEEF;
   let mut table = AlignedBuf::filled(colors_size, FILL);
   let Some(slot) = lookup_token_mut(get_mut, &mut table, "background-base-low") else {
      return false;
   };
   let offset = slot as usize - table.as_mut_ptr() as usize;
   if lookup_token_mut(get_mut, &mut table, "__sunbird_nonexistent_token__").is_some() {
      return false;
   }
   // SAFETY: `lookup_token_mut` verified `slot` is 4-aligned and inside
   // `table`.
   unsafe { slot.write(SENTINEL) };
   // SAFETY: same verified slot.
   if unsafe { slot.read() } != SENTINEL {
      return false;
   }
   let bytes = table.as_bytes();
   let before_ok = bytes[..offset].iter().all(|&b| b == FILL);
   let after_ok = bytes[offset + 4..].iter().all(|&b| b == FILL);
   before_ok && after_ok
}

const fn layout_within_bounds(size: usize, colors_size: usize, layout: ManaThemeLayout) -> bool {
   size >= 0x30
      && colors_size >= 0x400
      && colors_size.is_multiple_of(4)
      && layout.theme_ref + 16 <= size
      && layout.colors_ref + 16 <= size
      && layout.pre_filter + 16 <= size
      && layout.base_theme < size
      && layout.gradient_tag < size
}

/// Locates, self-tests, and hooks `App::set_global::<ManaTheme>` during
/// `prepare()`.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>, overrides: bool) {
   let found = match crate::located::MANA_THEME.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("mana theme: {err}, semantic themes disabled");
         return;
      },
   };
   if !layout_within_bounds(found.size, found.colors_size, found.layout) {
      log::warn!(
         "mana theme: decoded layout out of bounds (size {:#x}, colors {:#x}, {:?}), semantic \
          themes disabled",
         found.size,
         found.colors_size,
         found.layout
      );
      return;
   }
   // SAFETY: `mana_theme` verified `sync_pool`, `sync_theme`, `drop_in_place`,
   // and `get_mut` are code entrypoints; `validate_get_mut` verifies
   // `get_mut`'s ABI.
   let (sync_pool, sync_theme, drop_in_place, get_mut): (
      SyncPoolFn,
      SyncThemeFn,
      DropInPlaceFn,
      GetMutFn,
   ) = unsafe {
      (
         std::mem::transmute::<usize, SyncPoolFn>(found.sync_pool),
         std::mem::transmute::<usize, SyncThemeFn>(found.sync_theme),
         std::mem::transmute::<usize, DropInPlaceFn>(found.drop_in_place),
         std::mem::transmute::<usize, GetMutFn>(found.get_mut),
      )
   };
   let self_test_ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      validate_get_mut(get_mut, found.colors_size)
   }))
   .unwrap_or(false);
   if !self_test_ok {
      log::warn!(
         "mana theme: get_mut @ {:#x} failed scratch-table self-test, semantic themes disabled",
         found.get_mut
      );
      return;
   }
   // SAFETY: runs during `prepare` before Discord's threads reach `set_global`,
   // and `set_global_detour` matches `App::set_global::<ManaTheme>`.
   let trampoline = match unsafe {
      image.hook_entry(found.set_global, set_global_detour as *const () as usize)
   } {
      Ok(trampoline) => trampoline,
      Err(err) => {
         log::warn!("mana theme set_global: {err}");
         return;
      },
   };
   ORIG_SET_GLOBAL.store(trampoline, Ordering::Release);
   // SAFETY: `trampoline` runs `set_global`'s displaced instructions.
   let orig_set_global = unsafe { std::mem::transmute::<usize, SetGlobalFn>(trampoline) };
   let dummy_colors = if overrides {
      vec![0u64; found.colors_size.div_ceil(8)].into_boxed_slice()
   } else {
      Box::default()
   };
   let _ = HOOKS.set(Hooks {
      overrides,
      orig_set_global,
      sync_pool,
      sync_theme,
      drop_in_place,
      get_mut,
      size: found.size,
      colors_size: found.colors_size,
      layout: found.layout,
      gradient: found.gradient,
      dummy_colors,
   });
   // Other plugins read the native palette even with Desktop Themes off.
   // Only the optional writer needs per-window hooks and owned snapshots.
   if !overrides {
      return;
   }
   match found.pool_set {
      // SAFETY: runs during `prepare` like the `set_global` hook, and
      // `pool_set_detour` matches `pool_set`'s signature.
      Some(pool_set) => {
         match unsafe { image.hook_entry(pool_set, pool_set_detour as *const () as usize) } {
            Ok(trampoline) => ORIG_POOL_SET.store(trampoline, Ordering::Release),
            Err(err) => log::warn!("mana theme pool_set: {err}"),
         }
      },
      None => {
         log::warn!(
            "mana theme: no window theme pool setter, windows with their own theme keep Discord's \
             colors"
         );
      },
   }
   log::info!(
      "mana theme: hooked set_global @ {:#x} (size {:#x}, colors {:#x}, get_mut {:#x})",
      found.set_global,
      found.size,
      found.colors_size,
      found.get_mut
   );
}

/// Whether the cross-platform `ManaTheme` semantic engine is active and has at
/// least one live UI-thread drain site.
#[must_use]
pub fn is_supported() -> bool {
   HOOKS.get().is_some_and(|hooks| hooks.overrides)
      && (crate::modal::hooked() || crate::settings::hooked())
}
/// Live semantic colors for Sunbird's own GPUI chrome (settings cards,
/// dividers, modals, code blocks, and notification banners).
#[derive(Clone, Copy, Debug)]
pub struct SunbirdPalette {
   pub bg_surface: Color,
   pub bg_code:    Color,
   pub border:     Color,
   pub text:       Color,
   pub text_muted: Color,
   pub accent:     Color,
   pub danger:     Color,
   pub positive:   Color,
   pub warning:    Color,
   /// Discord's own interactive icons, like the chat bar's.
   pub icon:       Color,
}

impl SunbirdPalette {
   const DEFAULT: Self = Self {
      bg_surface: Color::rgb(0x2B, 0x2D, 0x31),
      bg_code:    Color::rgb(0x12, 0x14, 0x1A),
      border:     Color::rgb(0x3F, 0x41, 0x47),
      text:       Color::rgb(0xF2, 0xF3, 0xF5),
      text_muted: Color::rgb(0xB5, 0xBA, 0xC1),
      accent:     Color::rgb(0x58, 0x65, 0xF2),
      danger:     Color::rgb(0xFF, 0x7B, 0x72),
      positive:   Color::rgb(0x7E, 0xE7, 0x87),
      warning:    Color::rgb(0xF0, 0xB2, 0x32),
      icon:       Color::rgb(0xB5, 0xBA, 0xC1),
   };

   const fn to_rgba_words(self) -> [u32; 10] {
      [
         self.bg_surface.to_rgba_u32(),
         self.bg_code.to_rgba_u32(),
         self.border.to_rgba_u32(),
         self.text.to_rgba_u32(),
         self.text_muted.to_rgba_u32(),
         self.accent.to_rgba_u32(),
         self.danger.to_rgba_u32(),
         self.positive.to_rgba_u32(),
         self.warning.to_rgba_u32(),
         self.icon.to_rgba_u32(),
      ]
   }
}

impl Default for SunbirdPalette {
   fn default() -> Self {
      Self::DEFAULT
   }
}

/// Converts a `phoenix_themes::Color` to GPUI's `[h, s, l, a]` tuple, with an
/// optional alpha override.
#[must_use]
pub fn color_to_hsla(color: Color, alpha: Option<f32>) -> [f32; 4] {
   let hsla = color.to_hsla();
   [hsla.h, hsla.s, hsla.l, alpha.unwrap_or(hsla.a)]
}

/// Packs a `phoenix_themes::Color` as `0xAARRGGBB`.
#[must_use]
pub const fn color_to_argb(color: Color) -> u32 {
   ((color.a as u32) << 24) | ((color.r as u32) << 16) | ((color.g as u32) << 8) | (color.b as u32)
}

/// Lock-free read of Sunbird's cached live UI palette (zero mutex or `get_mut`
/// work on the render thread).
#[must_use]
pub fn sunbird_palette() -> SunbirdPalette {
   SunbirdPalette {
      bg_surface: Color::from_rgba_u32(PALETTE_CACHE[0].load(Ordering::Relaxed)),
      bg_code:    Color::from_rgba_u32(PALETTE_CACHE[1].load(Ordering::Relaxed)),
      border:     Color::from_rgba_u32(PALETTE_CACHE[2].load(Ordering::Relaxed)),
      text:       Color::from_rgba_u32(PALETTE_CACHE[3].load(Ordering::Relaxed)),
      text_muted: Color::from_rgba_u32(PALETTE_CACHE[4].load(Ordering::Relaxed)),
      accent:     Color::from_rgba_u32(PALETTE_CACHE[5].load(Ordering::Relaxed)),
      danger:     Color::from_rgba_u32(PALETTE_CACHE[6].load(Ordering::Relaxed)),
      positive:   Color::from_rgba_u32(PALETTE_CACHE[7].load(Ordering::Relaxed)),
      warning:    Color::from_rgba_u32(PALETTE_CACHE[8].load(Ordering::Relaxed)),
      icon:       Color::from_rgba_u32(PALETTE_CACHE[9].load(Ordering::Relaxed)),
   }
}

/// `color` with Discord's gradient mixed in the way its own surfaces show it,
/// or `color` itself while there is no gradient or a Sunbird theme is on.
#[must_use]
pub fn gradient_tinted(color: Color) -> Color {
   let packed = GRADIENT_TINT.load(Ordering::Relaxed);
   if packed == 0 || SUNBIRD_THEMED.load(Ordering::Relaxed) {
      return color;
   }
   #[expect(clippy::cast_possible_truncation, reason = "unpacks two u32 halves")]
   let (tint, share) = (
      Color::from_rgba_u32((packed >> 32) as u32),
      f32::from_bits(packed as u32),
   );
   color.mix(tint, share)
}

/// What the gradient in `theme` (a `ManaTheme` whose gradient tag is `tag`)
/// shows at the window's bottom left, where the user area floats, and the
/// share of it Discord's surfaces let through. Discord lays an overlay of
/// opacity `SURFACE` times the gradient's own factor over it, which for a
/// custom gradient is `0.6 + 0.4 * (0.3 + 0.7 * (1 - mix / 100))` rounded to
/// hundredths and for a preset its strength. `SURFACE` is the sidebar's 0.85
/// on 2.0.101321. The window is taken as 16:10, close enough for where a
/// corner falls.
fn gradient_tint(hooks: &Hooks, theme: &[u8], tag: u8) -> Option<(Color, f32)> {
   const ASPECT: f32 = 1.6;
   const SURFACE: f32 = 0.85;

   let layout = hooks.gradient?;
   if tag == hooks.layout.gradient_none {
      return None;
   }
   let byte = |offset: usize| theme.get(layout.at.checked_add(offset)?).copied();
   let word = |offset: usize| -> Option<u32> {
      let at = layout.at.checked_add(offset)?;
      Some(u32::from_le_bytes(
         theme.get(at..at.checked_add(4)?)?.try_into().ok()?,
      ))
   };
   let float = |offset: usize| word(offset).map(f32::from_bits);
   let count = usize::from(byte(layout.count)?).min(layout.capacity);
   let stops = (0..count)
      .map(|stop| {
         let at = layout.stops + stop * 8;
         Some((Color::from_rgba_u32(word(at)?), float(at + 4)?))
      })
      .collect::<Option<Vec<_>>>()?;
   let angle = float(layout.angle)?.to_radians();
   let factor = if byte(layout.custom)? == 1 {
      let mix = f32::from(byte(layout.mix)?.min(100));
      let base = (0.7f32.mul_add(1.0 - mix / 100.0, 0.3) * 100.0).round() / 100.0;
      0.4f32.mul_add(base, 0.6)
   } else {
      float(layout.strength)?
   };
   if stops.is_empty() || !angle.is_finite() || !factor.is_finite() {
      return None;
   }
   // CSS angles point up at 0 and turn clockwise, so the gradient runs along
   // `(sin, -cos)` with y down, and the bottom left corner sits at
   // `(-ASPECT, 1) / 2` from the middle.
   let (sin, cos) = angle.sin_cos();
   let along = (-ASPECT).mul_add(sin, -cos) / 2.0;
   let length = (ASPECT * sin).abs() + cos.abs();
   let at = (0.5 + along / length) * 100.0;
   let color = match stops.iter().position(|&(_, position)| position >= at) {
      None => stops[stops.len() - 1].0,
      Some(0) => stops[0].0,
      Some(next) => {
         let (from, start) = stops[next - 1];
         let (to, end) = stops[next];
         from.mix(
            to,
            if end > start {
               (at - start) / (end - start)
            } else {
               0.0
            },
         )
      },
   };
   Some((color, SURFACE.mul_add(-factor, 1.0).clamp(0.0, 1.0)))
}

fn store_palette_cache(pal: SunbirdPalette) {
   for (slot, word) in PALETTE_CACHE.iter().zip(pal.to_rgba_words()) {
      slot.store(word, Ordering::Relaxed);
   }
}

fn refresh_palette_cache(hooks: &Hooks, colors: &AlignedBuf) {
   let fallback = SunbirdPalette::default();
   let mut table = colors.clone();
   let mut pick = |names: &[&str], default: Color| -> Color {
      for name in names {
         if let Some(ptr) = lookup_token_mut(hooks.get_mut, &mut table, name) {
            // SAFETY: `lookup_token_mut` verified `ptr` is 4-aligned inside
            // `table`.
            return Color::from_rgba_u32(unsafe { ptr.read() });
         }
      }
      default
   };
   store_palette_cache(SunbirdPalette {
      bg_surface: pick(
         &["background-surface-high", "background-base-lower"],
         fallback.bg_surface,
      ),
      bg_code:    pick(
         &["background-base-lowest", "background-base-lower"],
         fallback.bg_code,
      ),
      border:     pick(&["border-subtle", "border-normal"], fallback.border),
      text:       pick(&["text-default", "text-normal"], fallback.text),
      text_muted: pick(&["text-muted", "text-subtle"], fallback.text_muted),
      accent:     pick(&["background-brand", "brand-500"], fallback.accent),
      danger:     pick(
         &["text-feedback-critical", "status-danger"],
         fallback.danger,
      ),
      positive:   pick(
         &["text-feedback-positive", "status-positive"],
         fallback.positive,
      ),
      warning:    pick(
         &["text-feedback-warning", "status-warning"],
         fallback.warning,
      ),
      icon:       pick(
         &["interactive-icon-default", "interactive-normal"],
         fallback.icon,
      ),
   });
}

/// Reads a single live semantic token color by its Mana name (e.g.
/// `"background-base-low"`).
#[must_use]
pub fn read_token(name: &str) -> Option<Color> {
   let hooks = HOOKS.get()?;
   let mut table = STATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .active_colors
      .clone()?;
   let ptr = lookup_token_mut(hooks.get_mut, &mut table, name)?;
   // SAFETY: `lookup_token_mut` verified `ptr` is 4-aligned and inside `table`.
   Some(Color::from_rgba_u32(unsafe { ptr.read() }))
}

/// Snapshot of live theme status and key resolved tokens for `/themes/tokens`.
#[must_use]
pub fn debug_tokens(requested: Option<&[String]>) -> DebugTokens {
   const DEFAULT_TOKENS: &[&str] = &[
      "background-base-lowest",
      "background-base-lower",
      "background-base-low",
      "background-surface-high",
      "background-surface-higher",
      "background-brand",
      "text-default",
      "text-strong",
      "text-muted",
      "text-brand",
      "border-subtle",
      "border-normal",
      "button-filled-brand-background",
      "button-filled-brand-text",
      "chat-input-container-background",
   ];

   let (mode, active) = {
      let state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
      (
         match state.active_mode {
            ThemeMode::Dark => "dark",
            ThemeMode::Light => "light",
         },
         state
            .active_spec
            .as_ref()
            .and_then(|spec| spec.file.clone()),
      )
   };

   let mut tokens = BTreeMap::new();
   if let Some(names) = requested.filter(|slice| !slice.is_empty()) {
      for name in names {
         if let Some(color) = read_token(name) {
            tokens.insert(name.clone(), color.to_hex());
         }
      }
   } else {
      for &name in DEFAULT_TOKENS {
         if let Some(color) = read_token(name) {
            tokens.insert(name.to_owned(), color.to_hex());
         }
      }
   }

   DebugTokens {
      supported: is_supported(),
      mode,
      active,
      tokens,
   }
}

fn request_apply() {
   if !HOOKS.get().is_some_and(|hooks| hooks.overrides) {
      return;
   }
   PENDING_APPLY.store(true, Ordering::Release);
   // A logged-out window has neither a workspace overlay nor settings to
   // render. Prefer the UI queue, keeping both render drains as fallbacks.
   #[cfg(any(x86_desktop, target_os = "macos"))]
   if crate::redraw::with_app(Box::new(|app| {
      // SAFETY: with_app holds the live GPUI App for this UI-thread update.
      unsafe { flush_pending(app) };
   })) {
      return;
   }
   crate::modal::force_redraw();
}

/// Drains any pending off-thread theme change on the GPUI UI thread with live
/// `&mut App` (`app`) from the update queue or a render callback.
///
/// # Safety
///
/// `app` must be null or a valid live `&mut gpui::App` pointer on the UI
/// thread.
pub unsafe fn flush_pending(app: *mut c_void) {
   if app.is_null() || !PENDING_APPLY.load(Ordering::Acquire) {
      return;
   }
   let Some(hooks) = HOOKS.get() else {
      return;
   };
   if !PENDING_APPLY.swap(false, Ordering::AcqRel) {
      return;
   }

   let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      flush_pending_inner(hooks, app);
   }));
   if result.is_err() {
      log::error!("mana theme: panic inside flush_pending");
   }
}

fn flush_pending_inner(hooks: &Hooks, app: *mut c_void) {
   let built = {
      let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
      let Some(base) = &state.base else {
         return;
      };
      let base_mode = base.base_mode;
      let (colors, mode, hits) =
         build_active_colors(hooks, &base.colors, base_mode, state.active_spec.as_ref());
      if hits == 0 && !state.patched_installed {
         refresh_palette_cache(hooks, &colors);
         state.active_colors = Some(colors);
         state.active_mode = base_mode;
         return;
      }
      let base_raw = base.raw.clone();
      let patched = if hits > 0 {
         make_patched_theme(hooks, &mut state, &base_raw, &colors)
      } else {
         let orig_grad = base.orig_gradient_tag;
         let orig_static = base.orig_static_colors_ptr;
         make_restored_theme(
            hooks,
            &mut state,
            &base_raw,
            &colors,
            orig_grad,
            orig_static,
         )
      };
      refresh_palette_cache(hooks, &colors);
      state.active_colors = Some(colors);
      state.active_mode = mode;
      state.patched_installed = hits > 0;
      SUNBIRD_THEMED.store(state.patched_installed, Ordering::Relaxed);
      drop(state);
      patched
   };
   install_theme(hooks, app, built);
}

/// Installs `theme` as the `ManaTheme` global on the UI thread's `app`.
fn install_theme(hooks: &Hooks, app: *mut c_void, mut theme: AlignedBuf) {
   let _guard = DetourGuard::enter();
   // SAFETY: `app` is a live `&mut gpui::App` on the UI thread, and `theme` is
   // a valid owned `ManaTheme` whose `Arc` refcounts were balanced by
   // `clone_base_raw`.
   unsafe { (hooks.orig_set_global)(app, theme.as_mut_ptr()) };
   // Discord switches themes with `set_global`, `sync_theme`, then
   // `sync_pool`. When `sync_pool` returns false Discord redraws every window,
   // which `force_redraw` does here either way.
   // SAFETY: `app` is a live `&mut gpui::App` on the UI thread.
   unsafe { (hooks.sync_theme)(app) };
   // SAFETY: `app` is a live `&mut gpui::App` on the UI thread; null `arg0`
   // means no per-window override (matching every Discord caller).
   unsafe { (hooks.sync_pool)(std::ptr::null(), app) };
   crate::modal::force_redraw();
}

unsafe extern "C" fn set_global_detour(app: *mut c_void, incoming: *mut u8) {
   let Some(hooks) = HOOKS.get() else {
      // Wait briefly if another thread entered the hook in the tiny window
      // between `hook_entry` writing the jump and storing the trampoline.
      let mut orig = ORIG_SET_GLOBAL.load(Ordering::Acquire);
      while orig == 0 {
         std::thread::yield_now();
         orig = ORIG_SET_GLOBAL.load(Ordering::Acquire);
      }
      // SAFETY: `orig` is the published trampoline for `set_global`.
      let orig_fn: SetGlobalFn = unsafe { std::mem::transmute::<usize, SetGlobalFn>(orig) };
      // SAFETY: the trampoline receives the original arguments unchanged.
      unsafe { orig_fn(app, incoming) };
      return;
   };
   if incoming.is_null() || IN_DETOUR.with(Cell::get) {
      // SAFETY: forwarding untouched arguments to original `set_global`.
      unsafe { (hooks.orig_set_global)(app, incoming) };
      return;
   }

   if !hooks.overrides {
      if std::panic::catch_unwind(|| {
         // SAFETY: the checked setter borrows a live theme until forwarded.
         observe(hooks, unsafe {
            std::slice::from_raw_parts(incoming, hooks.size)
         });
      })
      .is_err()
      {
         log::warn!("native palette observation failed");
      }
      // SAFETY: forward exactly once without taking ownership of the theme.
      unsafe { (hooks.orig_set_global)(app, incoming) };
      return;
   }
   #[cfg(any(x86_desktop, target_os = "macos"))]
   // SAFETY: set_global is a UI-thread method on the live GPUI App.
   // observe_app checks the weak reference before retaining it.
   unsafe { crate::redraw::observe_app(app) };
   let mut consumed = false;
   let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      handle_set_global(hooks, app, incoming, &mut consumed);
   }));
   if result.is_err() {
      log::error!("mana theme: panic inside set_global_detour");
      if !consumed {
         let _guard = DetourGuard::enter();
         // SAFETY: `incoming` was neither dropped nor forwarded yet.
         unsafe { (hooks.orig_set_global)(app, incoming) };
      }
   }
}

/// Discord's theme setters store a window's own `ManaTheme` here instead of
/// installing it with `set_global` while that window draws, and the window
/// then draws with it, so it gets the Sunbird theme too.
unsafe extern "C" fn pool_set_detour(index: usize, theme: *mut u8, app: *mut c_void) {
   let mut orig = ORIG_POOL_SET.load(Ordering::Acquire);
   while orig == 0 {
      std::thread::yield_now();
      orig = ORIG_POOL_SET.load(Ordering::Acquire);
   }
   if let Some(hooks) = HOOKS.get()
      && !theme.is_null()
      && !IN_DETOUR.with(Cell::get)
      && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
         patch_window_theme(hooks, theme);
      }))
      .is_err()
   {
      log::error!("mana theme: panic inside pool_set_detour");
   }
   // SAFETY: `orig` is `pool_set`'s trampoline, given Discord's arguments with
   // `theme` still an owned `ManaTheme`.
   unsafe { std::mem::transmute::<usize, PoolSetFn>(orig)(index, theme, app) };
}

/// Replaces the `ManaTheme` at `theme` with a copy carrying the active Sunbird
/// colors, the way [`handle_set_global`] does for the global.
fn patch_window_theme(hooks: &Hooks, theme: *mut u8) {
   // SAFETY: `pool_set` takes an owned `hooks.size`-byte `ManaTheme` by
   // pointer.
   let incoming = unsafe { std::slice::from_raw_parts(theme, hooks.size) };
   let Some(colors) = valid_theme_ref(hooks, incoming)
      .then(|| read_semantic_colors(hooks, incoming))
      .flatten()
   else {
      return;
   };
   let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
   // A window's theme cloned from one patched here or by `set_global` holds
   // Sunbird's colors, so Discord's own come from the global's snapshot.
   let (base, base_mode) = match &state.base {
      Some(base) if is_own_color_ptr(hooks, &state, incoming) => {
         (base.colors.clone(), base.base_mode)
      },
      _ => {
         let mode = detect_mode(hooks, &colors);
         (colors, mode)
      },
   };
   let (table, _, hits) = build_active_colors(hooks, &base, base_mode, state.active_spec.as_ref());
   if hits == 0 {
      return;
   }
   let mut snapshot = snapshot_base_raw(hooks, incoming);
   let patched = make_patched_theme(hooks, &mut state, &snapshot, &table);
   drop(state);
   // SAFETY: `snapshot` owns the `ThemeRef` and `pre_filter` counts
   // `snapshot_base_raw` added, and `theme` is Discord's owned theme, whose
   // fields `patched` no longer shares once its own counts were taken.
   unsafe {
      (hooks.drop_in_place)(snapshot.as_mut_ptr());
      (hooks.drop_in_place)(theme);
   }
   // SAFETY: `theme` has `hooks.size` writable bytes, now dropped, and
   // `patched` is an owned `ManaTheme` of that size moved into it.
   unsafe { std::ptr::copy_nonoverlapping(patched.as_bytes().as_ptr(), theme, hooks.size) };
}

fn valid_theme_ref(hooks: &Hooks, incoming: &[u8]) -> bool {
   let tag = read_u64(incoming, hooks.layout.theme_ref);
   match tag {
      0 => true,
      1 => read_usize(incoming, hooks.layout.theme_ref + 8) != 0,
      _ => false,
   }
}

/// Returns whether `incoming`'s `colors_ref` points to one of Sunbird's own
/// published `color_ring` slots (or `dummy_colors`), which happens when
/// Discord clones the currently installed `ManaTheme` to update a non-color
/// field and passes it back through `set_global`.
fn is_own_color_ptr(hooks: &Hooks, state: &ThemeState, incoming: &[u8]) -> bool {
   let tag = read_u64(incoming, hooks.layout.colors_ref);
   if tag != 0 {
      return false;
   }
   let ptr = read_usize(incoming, hooks.layout.colors_ref + 8);
   ptr == hooks.dummy_colors_ptr()
      || state
         .color_ring
         .iter()
         .any(|slot| slot.as_ptr().cast::<u8>() as usize == ptr)
}

#[expect(
   clippy::too_many_lines,
   reason = "one set_global, decoded to installed"
)]
fn handle_set_global(hooks: &Hooks, app: *mut c_void, incoming: *mut u8, consumed: &mut bool) {
   // SAFETY: `incoming` points to a live `hooks.size`-byte `ManaTheme`.
   let incoming_slice = unsafe { std::slice::from_raw_parts(incoming, hooks.size) };
   let decoded = valid_theme_ref(hooks, incoming_slice)
      .then(|| read_semantic_colors(hooks, incoming_slice))
      .flatten();

   let Some(incoming_colors) = decoded else {
      let old_base = {
         let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
         state.active_colors = None;
         GRADIENT_TINT.store(0, Ordering::Relaxed);
         state.patched_installed = false;
         SUNBIRD_THEMED.store(state.patched_installed, Ordering::Relaxed);
         store_palette_cache(SunbirdPalette::default());
         state.base.take()
      };
      if let Some(mut old) = old_base {
         // SAFETY: `old.raw` is an owned snapshot with balanced refcounts.
         unsafe { (hooks.drop_in_place)(old.raw.as_mut_ptr()) };
      }
      *consumed = true;
      let _guard = DetourGuard::enter();
      // SAFETY: unknown `ThemeRef` or `SemanticColorsRef` tag; pass through.
      unsafe { (hooks.orig_set_global)(app, incoming) };
      return;
   };

   let snapshot_raw = snapshot_base_raw(hooks, incoming_slice);
   let incoming_mode = detect_mode(hooks, &incoming_colors);
   let incoming_grad = incoming_slice[hooks.layout.gradient_tag];
   let incoming_static_ptr = (read_u64(incoming_slice, hooks.layout.colors_ref) == 0)
      .then(|| read_usize(incoming_slice, hooks.layout.colors_ref + 8))
      .filter(|&ptr| ptr != 0);

   let (old_base, patched, again) = {
      let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
      let own_ptr = is_own_color_ptr(hooks, &state, incoming_slice);
      let running = state.base.is_some();
      let switched = !own_ptr && running;
      let mut snapshot_raw = snapshot_raw;
      let old = if let Some(prev) = state.base.as_mut().filter(|_| own_ptr) {
         // Preserve Discord's unmodified base colors and saved `pre_filter`
         // when Discord re-submits a clone of our already-patched `ManaTheme`,
         // refreshing only the remaining non-color fields in `raw`.
         let pf = hooks.layout.pre_filter;
         if read_u64(snapshot_raw.as_bytes(), pf) == u64::MAX {
            snapshot_raw.as_bytes_mut()[pf..pf + 16]
               .copy_from_slice(&prev.raw.as_bytes()[pf..pf + 16]);
            write_u64(prev.raw.as_bytes_mut(), pf, u64::MAX);
            write_usize(prev.raw.as_bytes_mut(), pf + 8, 0);
         }
         let prev_raw = std::mem::replace(&mut prev.raw, snapshot_raw);
         Some(prev_raw)
      } else {
         state
            .base
            .replace(BaseSnapshot {
               raw:                    snapshot_raw,
               colors:                 incoming_colors,
               base_mode:              incoming_mode,
               orig_gradient_tag:      incoming_grad,
               orig_static_colors_ptr: incoming_static_ptr,
            })
            .map(|b| b.raw)
      };

      let Some(base) = &state.base else {
         // The two branches above either keep or insert the snapshot.
         drop(state);
         *consumed = true;
         // SAFETY: the original argument has not been dropped or forwarded.
         unsafe { (hooks.orig_set_global)(app, incoming) };
         return;
      };
      let base_mode = base.base_mode;
      let base_raw = base.raw.clone();
      let orig_grad = base.orig_gradient_tag;
      let orig_static = base.orig_static_colors_ptr;
      GRADIENT_TINT.store(
         gradient_tint(hooks, base_raw.as_bytes(), orig_grad).map_or(0, |(color, share)| {
            u64::from(color.to_rgba_u32()) << 32 | u64::from(share.to_bits())
         }),
         Ordering::Relaxed,
      );
      let (colors, mode, hits) =
         build_active_colors(hooks, &base.colors, base_mode, state.active_spec.as_ref());
      let patched = if hits > 0 {
         Some(make_patched_theme(hooks, &mut state, &base_raw, &colors))
      } else if own_ptr {
         Some(make_restored_theme(
            hooks,
            &mut state,
            &base_raw,
            &colors,
            orig_grad,
            orig_static,
         ))
      } else {
         None
      };
      refresh_palette_cache(hooks, &colors);
      state.active_colors = Some(colors);
      state.active_mode = if hits > 0 { mode } else { base_mode };
      state.patched_installed = hits > 0;
      SUNBIRD_THEMED.store(state.patched_installed, Ordering::Relaxed);
      PENDING_APPLY.store(false, Ordering::Release);
      // When Discord switches themes while running, as READY's settings sync
      // does on a build's first start, the table installed here leaves
      // Discord's colors on screen until a flush installs it again.
      let again = switched && patched.is_some();
      drop(state);
      (old, patched, again)
   };

   if let Some(mut old_raw) = old_base {
      // SAFETY: `old_raw` is an owned snapshot with balanced refcounts.
      unsafe { (hooks.drop_in_place)(old_raw.as_mut_ptr()) };
   }

   *consumed = true;
   if let Some(mut patched) = patched {
      // Drop Discord's original `incoming` via its own destructor (cleanly
      // freeing its `pre_filter` and `SemanticColorsRef`).
      // SAFETY: `incoming` was owned by this call and is not forwarded.
      unsafe { (hooks.drop_in_place)(incoming) };
      let _guard = DetourGuard::enter();
      // SAFETY: `patched` is a valid owned `ManaTheme`.
      unsafe { (hooks.orig_set_global)(app, patched.as_mut_ptr()) };
   } else {
      let _guard = DetourGuard::enter();
      // SAFETY: forwarding Discord's unmodified `incoming`.
      unsafe { (hooks.orig_set_global)(app, incoming) };
   }
   if again {
      request_apply();
   }
}

/// Copies the `SemanticColors` table out of `incoming`'s `SemanticColorsRef`.
fn read_semantic_colors(hooks: &Hooks, incoming: &[u8]) -> Option<AlignedBuf> {
   let tag = read_u64(incoming, hooks.layout.colors_ref);
   let ptr = read_usize(incoming, hooks.layout.colors_ref + 8);
   if ptr == 0 {
      return None;
   }
   let data_ptr = match tag {
      0 => ptr,
      1 => ptr.checked_add(hooks.layout.arc_theme_colors)?,
      2 => ptr.checked_add(hooks.layout.arc_colors_data)?,
      _ => return None,
   };
   let mut out = AlignedBuf::filled(hooks.colors_size, 0);
   // SAFETY: `data_ptr` points to Discord's live `SemanticColors` table.
   unsafe {
      std::ptr::copy_nonoverlapping(data_ptr as *const u8, out.as_mut_ptr(), hooks.colors_size);
   }
   Some(out)
}

/// Detects whether Discord's base `SemanticColors` table is dark or light by
/// comparing `background-base-low` and `text-default` WCAG luminance.
fn detect_mode(hooks: &Hooks, base_colors: &AlignedBuf) -> ThemeMode {
   let mut scratch = base_colors.clone();
   let read_lum = |table: &mut AlignedBuf, name: &str| -> Option<f32> {
      let ptr = lookup_token_mut(hooks.get_mut, table, name)?;
      // SAFETY: `lookup_token_mut` verified `ptr` is 4-aligned and inside
      // `table`.
      Some(Color::from_rgba_u32(unsafe { ptr.read() }).relative_luminance())
   };
   let Some(bg_lum) = read_lum(&mut scratch, "background-base-low") else {
      return ThemeMode::Dark;
   };
   let is_light =
      read_lum(&mut scratch, "text-default").map_or(bg_lum > 0.35, |text_lum| bg_lum > text_lum);
   if is_light {
      ThemeMode::Light
   } else {
      ThemeMode::Dark
   }
}

/// Builds a self-contained `BaseSnapshot` byte buffer from `incoming`:
/// increments `ThemeRef` and `pre_filter` `Arc` strong counts when present,
/// points `colors_ref` at `dummy_colors`, and clears `gradient_tag` to
/// `gradient_none`. `pre_filter` is kept intact so clearing a theme restores
/// it.
fn snapshot_base_raw(hooks: &Hooks, incoming: &[u8]) -> AlignedBuf {
   let mut raw = AlignedBuf::from_bytes(incoming);
   bump_theme_ref_arc(hooks, raw.as_bytes());
   bump_pre_filter_arc(hooks, raw.as_bytes());

   let dummy_ptr = hooks.dummy_colors_ptr();
   let bytes = raw.as_bytes_mut();
   write_u64(bytes, hooks.layout.colors_ref, 0);
   write_usize(bytes, hooks.layout.colors_ref + 8, dummy_ptr);
   bytes[hooks.layout.gradient_tag] = hooks.layout.gradient_none;
   raw
}

/// Clones a `BaseSnapshot`'s raw `ManaTheme` bytes, incrementing its `ThemeRef`
/// `Arc` strong count if tag 1 so the clone is independently droppable.
fn clone_base_raw(hooks: &Hooks, base: &AlignedBuf) -> AlignedBuf {
   bump_theme_ref_arc(hooks, base.as_bytes());
   base.clone()
}

fn bump_theme_ref_arc(hooks: &Hooks, raw: &[u8]) {
   let tag = read_u64(raw, hooks.layout.theme_ref);
   if tag == 1 {
      let ptr = read_usize(raw, hooks.layout.theme_ref + 8);
      if ptr != 0 {
         // SAFETY: tag 1 `ThemeRef` holds a live `ArcInner` whose first word is
         // the `AtomicUsize` strong count.
         let strong = unsafe { &*(ptr as *const AtomicUsize) };
         strong.fetch_add(1, Ordering::Relaxed);
      }
   }
}

fn bump_pre_filter_arc(hooks: &Hooks, raw: &[u8]) {
   let tag = read_u64(raw, hooks.layout.pre_filter);
   if tag == 1 || tag == 2 {
      let ptr = read_usize(raw, hooks.layout.pre_filter + 8);
      if ptr != 0 {
         // SAFETY: tag 1/2 `SemanticColorsRef` holds a live `ArcInner` whose
         // first word is the `AtomicUsize` strong count.
         let strong = unsafe { &*(ptr as *const AtomicUsize) };
         strong.fetch_add(1, Ordering::Relaxed);
      }
   }
}

/// Clones `base_raw` with balanced `ThemeRef` refcounts, clears `pre_filter`
/// to `None` (without bumping it), and installs `colors` into the next
/// `color_ring` slot as tag 0.
fn make_patched_theme(
   hooks: &Hooks,
   state: &mut ThemeState,
   base_raw: &AlignedBuf,
   colors: &AlignedBuf,
) -> AlignedBuf {
   let mut patched = clone_base_raw(hooks, base_raw);
   let published = publish_color_table(state, colors);
   let bytes = patched.as_bytes_mut();
   write_u64(bytes, hooks.layout.colors_ref, 0);
   write_usize(bytes, hooks.layout.colors_ref + 8, published as usize);
   write_u64(bytes, hooks.layout.pre_filter, u64::MAX);
   write_usize(bytes, hooks.layout.pre_filter + 8, 0);
   patched
}

/// Clones `base_raw` and restores Discord's original `pre_filter`, Nitro
/// gradient tag, and static `SemanticColors` pointer (when static).
fn make_restored_theme(
   hooks: &Hooks,
   state: &mut ThemeState,
   base_raw: &AlignedBuf,
   colors: &AlignedBuf,
   orig_gradient_tag: u8,
   orig_static_colors_ptr: Option<usize>,
) -> AlignedBuf {
   let mut restored = clone_base_raw(hooks, base_raw);
   bump_pre_filter_arc(hooks, restored.as_bytes());
   let colors_ptr =
      orig_static_colors_ptr.unwrap_or_else(|| publish_color_table(state, colors) as usize);
   let bytes = restored.as_bytes_mut();
   write_u64(bytes, hooks.layout.colors_ref, 0);
   write_usize(bytes, hooks.layout.colors_ref + 8, colors_ptr);
   bytes[hooks.layout.gradient_tag] = orig_gradient_tag;
   restored
}

/// Copies `table` into the next slot of `state.color_ring`, allocating up to
/// [`COLOR_RING_SLOTS`] stable 8-byte-aligned heap buffers once and reusing
/// them round-robin so every `set_global` receives a distinct pointer with
/// zero unbounded heap leak.
fn publish_color_table(state: &mut ThemeState, table: &AlignedBuf) -> *const u8 {
   let words_len = table.words.len();
   let slot_idx = state.ring_next;
   state.ring_next = (slot_idx + 1) % COLOR_RING_SLOTS;
   if slot_idx >= state.color_ring.len() {
      state
         .color_ring
         .push(vec![0u64; words_len].into_boxed_slice());
   }
   let slot = &mut state.color_ring[slot_idx];
   slot[..words_len].copy_from_slice(&table.words);
   slot.as_ptr().cast::<u8>()
}

/// Applies pre-resolved `spec` (if present) onto `base` colors in `base_mode`
/// via Discord's `get_mut`, returning the mutated table, effective mode, count
/// of matched Mana tokens, and resolved `--radius-scale`.
fn build_active_colors(
   hooks: &Hooks,
   base: &AlignedBuf,
   base_mode: ThemeMode,
   spec: Option<&CachedSpec>,
) -> (AlignedBuf, ThemeMode, usize) {
   let mut table = base.clone();
   let Some(spec) = spec else {
      return (table, base_mode, 0);
   };
   let mut resolved = spec.for_mode(base_mode);
   // Its surfaces are translucent for the shader under them, and with none
   // drawing the window behind Discord would show through instead.
   let opaque;
   if spec.shader {
      let lowest = lookup_token_mut(hooks.get_mut, &mut table, LOWEST_BACKGROUND)
         // SAFETY: `lookup_token_mut` verified `ptr` is 4-aligned and inside `table`.
         .map_or(Color::rgb(0, 0, 0), |ptr| {
            Color::from_rgba_u32(unsafe { ptr.read() })
         });
      opaque = resolved.opaque(lowest);
      resolved = &opaque;
   }
   let mut hits = 0usize;
   for (name, color) in &resolved.tokens {
      if let Some(ptr) = lookup_token_mut(hooks.get_mut, &mut table, name) {
         // SAFETY: `lookup_token_mut` verified `ptr` is 4-aligned and inside
         // `table`.
         unsafe { ptr.write(color.to_rgba_u32()) };
         hits += 1;
      }
   }
   (table, resolved.mode, hits)
}

fn read_u64(buf: &[u8], at: usize) -> u64 {
   u64::from_le_bytes(buf[at..at + 8].try_into().unwrap_or_default())
}

fn write_u64(buf: &mut [u8], at: usize, value: u64) {
   buf[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn read_usize(buf: &[u8], at: usize) -> usize {
   usize::from_le_bytes(
      buf[at..at + std::mem::size_of::<usize>()]
         .try_into()
         .unwrap_or_default(),
   )
}

fn write_usize(buf: &mut [u8], at: usize, value: usize) {
   buf[at..at + std::mem::size_of::<usize>()].copy_from_slice(&value.to_le_bytes());
}

fn observe(hooks: &Hooks, bytes: &[u8]) {
   let colors = valid_theme_ref(hooks, bytes)
      .then(|| read_semantic_colors(hooks, bytes))
      .flatten();
   let tint = colors.as_ref().map_or_else(
      || {
         store_palette_cache(SunbirdPalette::default());
         0
      },
      |table| {
         refresh_palette_cache(hooks, table);
         gradient_tint(hooks, bytes, bytes[hooks.layout.gradient_tag])
            .map_or(0, |(color, share)| {
               u64::from(color.to_rgba_u32()) << 32 | u64::from(share.to_bits())
            })
      },
   );
   GRADIENT_TINT.store(tint, Ordering::Relaxed);
   let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
   state.active_mode = colors
      .as_ref()
      .map_or(ThemeMode::Dark, |table| detect_mode(hooks, table));
   state.active_colors = colors;
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn native_color_table_is_copied_and_unknown_references_are_ignored() {
      unsafe extern "C" fn set_global(_: *mut c_void, _: *mut u8) {}
      unsafe extern "C" fn get_mut(table: *mut u8, name: *const u8, len: usize) -> *mut u32 {
         // SAFETY: lookup_token_mut passes the bytes and length of a live token
         // name.
         match unsafe { std::slice::from_raw_parts(name, len) } {
            b"background-base-low" => table.cast(),
            b"text-default" => table.wrapping_add(4).cast(),
            _ => std::ptr::null_mut(),
         }
      }

      unsafe extern "C" fn sync_pool(_: *const c_void, _: *mut c_void) -> bool {
         false
      }
      unsafe extern "C" fn sync_theme(_: *mut c_void) {}
      unsafe extern "C" fn drop_in_place(_: *mut u8) {}
      let hooks = Hooks {
         overrides: false,
         sync_pool,
         sync_theme,
         drop_in_place,
         dummy_colors: Box::default(),
         orig_set_global: set_global,
         get_mut,
         size: 56,
         colors_size: 0x404,
         layout: ManaThemeLayout {
            theme_ref:        0,
            colors_ref:       16,
            pre_filter:       32,
            arc_theme_colors: 0,
            arc_colors_data:  0,
            base_theme:       48,
            gradient_tag:     49,
            gradient_none:    0,
         },
         gradient: None,
      };
      assert!(layout_within_bounds(
         hooks.size,
         hooks.colors_size,
         hooks.layout
      ));
      assert!(validate_get_mut(get_mut, hooks.colors_size));
      let mut table = AlignedBuf::filled(hooks.colors_size, 0);
      table.words[0] = u64::from(u32::MAX);
      let mut theme = AlignedBuf::filled(hooks.size, 0);
      theme.words[3] = table.as_mut_ptr() as u64;
      let copy = read_semantic_colors(&hooks, theme.as_bytes()).unwrap();
      table.words[0] = 0;
      assert_eq!(detect_mode(&hooks, &copy), ThemeMode::Light);
      assert_eq!(copy.as_bytes().len(), hooks.colors_size);
      theme.words[2] = u64::MAX;
      assert!(read_semantic_colors(&hooks, theme.as_bytes()).is_none());
      theme.words[2] = 0;
      theme.words[3] = 0;
      assert!(read_semantic_colors(&hooks, theme.as_bytes()).is_none());
   }

   #[test]
   fn replacing_a_theme_preserves_the_new_owners_palette() {
      let theme = ThemeSpec::parse_css(":root { --bg-primary: #141825; }");
      apply(1, &theme, None).unwrap();
      apply(2, &theme, Some("night.theme.css".into())).unwrap();
      release(1);
      assert!(apply(3, &ThemeSpec::parse_css("body {}"), None).is_err());
      assert_eq!(
         debug_tokens(None).active.as_deref(),
         Some("night.theme.css")
      );
      release(2);
      assert_eq!(debug_tokens(None).active, None);
   }

   #[test]
   fn wasm_appearance_requires_startup_hooks() {
      use phoenix_runtime::{
         Look,
         LookError,
         Platform as _,
      };
      let desktop = crate::Desktop;
      assert!(matches!(
         desktop.themes(),
         Err(LookError::NotOnThisPlatform)
      ));
      assert!(matches!(
         desktop.font_families(),
         Err(LookError::NotOnThisPlatform)
      ));
      for look in [
         Look::ThemeFile("example.theme.css".into()),
         Look::ThemeCss("body {}".into()),
         Look::Fonts {
            main: "Geneva".into(),
            mono: "Menlo".into(),
         },
      ] {
         assert!(matches!(
            desktop.set_look(1, &look),
            Err(LookError::NotOnThisPlatform)
         ));
      }
   }
}
