//! Plugin rows in the message box's `:` autocomplete, after Discord's own
//! emoji matches.
//!
//! Each row is one of Discord's mention items without a user id, which draws
//! its label beside an avatar showing the label's first letter. Discord's
//! accept inserts its text and a space, as for any item. Rows match when the
//! state builder returns, against names lowercased once when a plugin adds
//! them.

use std::{
   collections::HashSet,
   sync::{
      OnceLock,
      PoisonError,
      RwLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   UiRefusal,
   WasmCompletions,
};
use phoenix_sigs::locate::autocomplete::Autocomplete;

use crate::discord::{
   HostAllocFn,
   HostDeallocFn,
};

/// Some arguments are narrow integers with unspecified high bits. Forward their
/// object representation in the platform's integer registers and stack slots.
#[cfg(x86_desktop)]
type Word = std::mem::MaybeUninit<usize>;
#[cfg(x86_desktop)]
type BuildFn = unsafe extern "C" fn(
   *mut u8,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
) -> *mut u8;
#[cfg(x86_desktop)]
type Build14Fn = unsafe extern "C" fn(
   *mut u8,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
   Word,
) -> *mut u8;

/// Discord's emoji search keeps its first 20 matches (gbd95647), and plugin
/// rows stop at as many.
const MAX_ROWS: usize = 20;
/// The longest query read off the state.
const MAX_QUERY: usize = 256;
/// The most items a state is believed to hold.
const MAX_ITEMS: usize = 4096;
/// Items hold `u64`s and `String`s.
const ITEM_ALIGN: usize = 8;

/// A plugin's row, with its name lowercased for matching.
#[derive(Clone)]
struct Row {
   key:    String,
   name:   String,
   insert: String,
}

/// A `String` or `Vec` as its three words: capacity, pointer, length.
#[repr(C)]
#[derive(Clone, Copy)]
struct Raw {
   cap: usize,
   ptr: *mut u8,
   len: usize,
}

struct Registration {
   id:     u64,
   plugin: String,
   rows:   Vec<Row>,
   bytes:  usize,
}

struct FavoriteSet {
   id:     u64,
   plugin: String,
   keys:   HashSet<String>,
}

static FOUND: OnceLock<Autocomplete> = OnceLock::new();
#[cfg(x86_desktop)]
static BUILD: OnceLock<BuildFn> = OnceLock::new();
#[cfg(x86_desktop)]
static BUILD_14: OnceLock<Build14Fn> = OnceLock::new();
static HOOKED: AtomicBool = AtomicBool::new(false);
static ROWS: RwLock<Vec<Registration>> = RwLock::new(Vec::new());
static ACTIVE: AtomicBool = AtomicBool::new(false);
static FAVORITES: RwLock<Vec<FavoriteSet>> = RwLock::new(Vec::new());
static HAS_FAVORITES: AtomicBool = AtomicBool::new(false);

/// Locates and hooks the autocomplete state builder.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   #[cfg(not(any(x86_desktop, arm64_desktop)))]
   {
      let _ = (image, ix);
      return;
   }
   #[cfg(any(x86_desktop, arm64_desktop))]
   {
      let found = match crate::located::AUTOCOMPLETE.get(ix) {
         Ok(found) => found,
         Err(err) => {
            log::warn!("autocomplete: {err}");
            return;
         },
      };
      let target = found.build;
      #[cfg(x86_desktop)]
      let args = found.args;
      let _ = FOUND.set(found);
      #[cfg(x86_desktop)]
      {
         match args {
            12 => {
               // SAFETY: the x64 locator verifies the first argument is the return slot and
               // twelve integer words include it.
               let Some(orig) = (unsafe {
                  crate::hook::<BuildFn>(
                     image,
                     target,
                     build as *const () as usize,
                     "autocomplete: hook failed",
                  )
               }) else {
                  return;
               };
               let _ = BUILD.set(orig);
            },
            14 => {
               // SAFETY: the x64 locator verifies the first argument is the return slot and
               // up to fourteen integer words include it (2.0.101989+).
               let Some(orig) = (unsafe {
                  crate::hook::<Build14Fn>(
                     image,
                     target,
                     build_14 as *const () as usize,
                     "autocomplete: hook failed",
                  )
               }) else {
                  return;
               };
               let _ = BUILD_14.set(orig);
            },
            _ => {
               log::warn!("autocomplete: unsupported argument count {args}");
               return;
            },
         }
      }
      #[cfg(arm64_desktop)]
      {
         // SAFETY: the arm64 locator verifies the builder returns through `x8`
         // and reads eleven integer/stack words (three on the stack, within the
         // four-word forwarding window of `hook_sret_post_entry`).
         if let Err(err) =
            unsafe { image.hook_sret_post_entry(target, post_build as *const () as usize) }
         {
            log::warn!("autocomplete: hook failed: {err}");
            return;
         }
      }
      HOOKED.store(true, Ordering::Release);
      log::info!("autocomplete: hooked {target:#x}");
   }
}

pub fn added(completions: WasmCompletions) -> Result<(), UiRefusal> {
   let (alloc, dealloc) = crate::discord::host_allocator();
   if !HOOKED.load(Ordering::Acquire) || alloc.is_none() || dealloc.is_none() {
      return Err(UiRefusal::NotFoundInThisBuild);
   }
   let rows: Vec<_> = completions
      .rows
      .into_iter()
      .map(|row| {
         Row {
            key:    row.name.to_lowercase(),
            name:   row.name,
            insert: row.insert,
         }
      })
      .collect();
   let bytes = rows
      .iter()
      .map(|row| row.key.len() + row.name.len() + row.insert.len())
      .sum::<usize>();
   let mut all = ROWS.write().unwrap_or_else(PoisonError::into_inner);
   let own = all
      .iter()
      .filter(|set| set.plugin == completions.plugin)
      .map(|set| set.rows.len())
      .sum::<usize>();
   if own + rows.len() > 1024
      || all.iter().map(|set| set.rows.len()).sum::<usize>() + rows.len() > 4096
      || all.iter().map(|set| set.bytes).sum::<usize>() + bytes > 1024 * 1024
   {
      return Err(UiRefusal::Failed);
   }
   ACTIVE.store(true, Ordering::Release);
   all.push(Registration {
      id: completions.id,
      plugin: completions.plugin,
      rows,
      bytes,
   });
   drop(all);
   Ok(())
}

pub fn removed(id: u64) {
   let mut all = ROWS.write().unwrap_or_else(PoisonError::into_inner);
   all.retain(|set| set.id != id);
   ACTIVE.store(!all.is_empty(), Ordering::Release);
}

/// Normalizes an emoji name, `:name:`, or `<a:name:id>` markup into a
/// lowercased lookup key.
fn normalize_emoji_key(raw: &str) -> Option<String> {
   let trimmed = raw.trim();
   if trimmed.is_empty() {
      return None;
   }
   if let Some(inner) = trimmed
      .strip_prefix('<')
      .and_then(|s| s.strip_suffix('>'))
   {
      let mut parts = inner.split(':');
      let _prefix = parts.next();
      if let Some(name) = parts.next()
         && !name.is_empty()
      {
         return Some(name.to_lowercase());
      }
   }
   let stripped = trimmed.trim_matches(':');
   if stripped.is_empty() {
      return Some(trimmed.to_lowercase());
   }
   Some(stripped.to_lowercase())
}

/// Registers emoji names or insert strings to sort first in `:` autocomplete.
pub fn add_favorites(id: u64, plugin: String, names: Vec<String>) -> Result<(), UiRefusal> {
   if !HOOKED.load(Ordering::Acquire) {
      return Err(UiRefusal::NotFoundInThisBuild);
   }
   let mut keys = HashSet::new();
   for raw in names.into_iter().take(2048) {
      let lower = raw.trim().to_lowercase();
      if !lower.is_empty() {
         keys.insert(lower);
      }
      if let Some(norm) = normalize_emoji_key(&raw) {
         keys.insert(norm);
      }
   }
   let mut all = FAVORITES.write().unwrap_or_else(PoisonError::into_inner);
   all.push(FavoriteSet { id, plugin, keys });
   HAS_FAVORITES.store(all.iter().any(|set| !set.keys.is_empty()), Ordering::Release);
   drop(all);
   Ok(())
}

pub fn remove_favorites(id: u64) {
   let mut all = FAVORITES.write().unwrap_or_else(PoisonError::into_inner);
   all.retain(|set| set.id != id);
   HAS_FAVORITES.store(all.iter().any(|set| !set.keys.is_empty()), Ordering::Release);
}

pub fn unload_favorites(plugin: &str) {
   let mut all = FAVORITES.write().unwrap_or_else(PoisonError::into_inner);
   all.retain(|set| set.plugin != plugin);
   HAS_FAVORITES.store(all.iter().any(|set| !set.keys.is_empty()), Ordering::Release);
}

fn is_favorite_emoji(label: Option<&str>, insert: Option<&str>) -> bool {
   let all = FAVORITES.read().unwrap_or_else(PoisonError::into_inner);
   let matches_raw = |text: &str| {
      let lower = text.trim().to_lowercase();
      let norm = normalize_emoji_key(text);
      all.iter().any(|set| {
         set.keys.contains(&lower)
            || norm.as_ref().is_some_and(|key| set.keys.contains(key))
      })
   };
   label.is_some_and(matches_raw) || insert.is_some_and(matches_raw)
}

/// Post-call handler shared by the x64 detour and the arm64 `sret_post_stub`.
unsafe extern "C" fn post_build(out: *mut u8) {
   if !out.is_null()
      && let Some(found) = FOUND.get()
   {
      if HAS_FAVORITES.load(Ordering::Acquire) {
         // SAFETY: the builder just built its state in `out`, which its caller
         // owns on this thread.
         let _ = std::panic::catch_unwind(|| unsafe { prioritize(found, out) });
      }
      if ACTIVE.load(Ordering::Acquire) {
         // SAFETY: the builder just built its state in `out`, which its caller
         // owns on this thread.
         let _ = std::panic::catch_unwind(|| unsafe { append(found, out) });
      }
   }
}

#[cfg(x86_desktop)]
unsafe extern "C" fn build(
   out: *mut u8,
   a1: Word,
   a2: Word,
   a3: Word,
   a4: Word,
   a5: Word,
   a6: Word,
   a7: Word,
   a8: Word,
   a9: Word,
   a10: Word,
   a11: Word,
) -> *mut u8 {
   // The jump is written just before `BUILD` is set, all before Discord runs.
   let original = *BUILD.wait();
   // SAFETY: forwards Discord's arguments to the original builder.
   let ret = unsafe { original(out, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11) };
   // SAFETY: `out` is the state just populated by `original`.
   unsafe { post_build(out) };
   ret
}

#[cfg(x86_desktop)]
unsafe extern "C" fn build_14(
   out: *mut u8,
   a1: Word,
   a2: Word,
   a3: Word,
   a4: Word,
   a5: Word,
   a6: Word,
   a7: Word,
   a8: Word,
   a9: Word,
   a10: Word,
   a11: Word,
   a12: Word,
   a13: Word,
) -> *mut u8 {
   let original = *BUILD_14.wait();
   // SAFETY: forwards all 14 integer-slot arguments to the original builder.
   let ret = unsafe { original(out, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13) };
   // SAFETY: `out` is the state just populated by `original`.
   unsafe { post_build(out) };
   ret
}

/// Appends the rows matching an open `:` query to the state at `state`.
///
/// # Safety
///
/// `state` is a live autocomplete state laid out as `found` says, which no
/// other thread touches.
unsafe fn append(found: &Autocomplete, state: *mut u8) {
   // SAFETY: an empty state initializes only the discriminant.
   if unsafe { state.cast::<u32>().read_unaligned() } == found.none {
      return;
   }
   // SAFETY: the returned state is open and the locator bounds its trigger field.
   if unsafe { state.add(found.trigger).cast::<u32>().read_unaligned() } != u32::from(':') {
      return;
   }
   // SAFETY: the query is a `String` inside the state.
   let Some(query) = (unsafe { query_at(state.add(found.query)) }) else {
      return;
   };
   let rows = matching(&query);
   if rows.is_empty() {
      return;
   }
   let (Some(alloc), Some(dealloc)) = crate::discord::host_allocator() else {
      return;
   };
   // SAFETY: the items are a `Vec` inside the state, from Discord's allocator.
   unsafe { push(found, state.add(found.items), &rows, alloc, dealloc) };
}

/// The lowercased text after `:`, when there is any.
///
/// # Safety
///
/// `field` is a live `String`.
unsafe fn query_at(field: *const u8) -> Option<String> {
   // SAFETY: the caller's `String`, three words.
   let raw = unsafe { read_raw(field) };
   if raw.ptr.is_null() || raw.len > raw.cap || raw.len > MAX_QUERY {
      return None;
   }
   // SAFETY: a `String`'s first `len` bytes are initialized and live with it.
   let bytes = unsafe { std::slice::from_raw_parts(raw.ptr, raw.len) };
   let text = std::str::from_utf8(bytes).ok()?;
   let text = text.strip_prefix(':').unwrap_or(text);
   (!text.is_empty()).then(|| text.to_lowercase())
}

/// The rows whose name starts with `query`, at most [`MAX_ROWS`].
fn matching(query: &str) -> Vec<Row> {
   ROWS
      .read()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .flat_map(|set| &set.rows)
      .filter(|row| row.key.starts_with(query))
      .take(MAX_ROWS)
      .cloned()
      .collect()
}

/// Pushes a mention item per row onto the items `Vec` at `vec`, growing it
/// through Discord's allocator.
///
/// # Safety
///
/// `vec` is a live `Vec` of `found.item_size`-byte items Discord allocated,
/// which no other thread touches.
unsafe fn push(
   found: &Autocomplete,
   vec: *mut u8,
   rows: &[Row],
   alloc: HostAllocFn,
   dealloc: HostDeallocFn,
) {
   let size = found.item_size;
   // SAFETY: the caller's `Vec`, three words.
   let raw = unsafe { read_raw(vec) };
   let (cap, data, len) = (raw.cap, raw.ptr, raw.len);
   if len > cap
      || cap > MAX_ITEMS
      || (cap > 0 && (data.is_null() || !data.addr().is_multiple_of(ITEM_ALIGN)))
   {
      return;
   }
   let total = len + rows.len();
   if total > MAX_ITEMS {
      return;
   }
   let data = if cap >= total {
      data
   } else {
      // SAFETY: the original allocation and its initialized prefix belong to this
      // Vec.
      let Some(grown) = (unsafe { grow(data, cap, len, total, size, alloc, dealloc) }) else {
         return;
      };
      // SAFETY: the header is exclusively borrowed. The new buffer owns its old
      // prefix.
      unsafe {
         vec.cast::<Raw>().write_unaligned(Raw {
            cap: total,
            ptr: grown,
            len,
         });
      }
      grown
   };
   for (index, row) in rows.iter().enumerate() {
      let Some(label) = host_string(&row.name, alloc) else {
         break;
      };
      let Some(insert) = host_string(&row.insert, alloc) else {
         // SAFETY: label has not moved into an item yet.
         unsafe { free_string(label, dealloc) };
         break;
      };
      // SAFETY: the locator reads every owned field off the item's drop glue,
      // and the stride off the builder. Zero leaves the id, color, flags and
      // kind as plain values the drop never frees. Each nullable String and the
      // optional server avatar have a verified absent niche. Publish length
      // only after both owned Strings and every niche are initialized.
      unsafe {
         let next = data.add((len + index) * size);
         next.write_bytes(0, size);
         for &offset in &found.absent {
            next.add(offset).cast::<u64>().write_unaligned(u64::MAX);
         }
         next.add(found.label).cast::<Raw>().write_unaligned(label);
         next.add(found.insert).cast::<Raw>().write_unaligned(insert);
         vec.add(16).cast::<usize>().write_unaligned(len + index + 1);
      }
   }
}

/// A buffer of `total` items holding the first `len` of `data`, which it
/// frees.
///
/// # Safety
///
/// `data` holds `cap` items of `size` bytes from Discord's allocator, `len`
/// of them initialized.
unsafe fn grow(
   data: *mut u8,
   cap: usize,
   len: usize,
   total: usize,
   size: usize,
   alloc: HostAllocFn,
   dealloc: HostDeallocFn,
) -> Option<*mut u8> {
   let bytes = total.checked_mul(size)?;
   // SAFETY: Discord's `__rust_alloc`, which returns null when it fails.
   let grown = unsafe { alloc(bytes, ITEM_ALIGN) };
   if grown.is_null() {
      return None;
   }
   if cap > 0 {
      // SAFETY: the old buffer's `len` items move to the new one, which no
      // longer overlaps it, and the old one goes back with its own layout.
      unsafe {
         std::ptr::copy_nonoverlapping(data, grown, len * size);
         dealloc(data, cap * size, ITEM_ALIGN);
      }
   }
   Some(grown)
}

/// `text` copied to Discord's heap.
fn host_string(text: &str, alloc: HostAllocFn) -> Option<Raw> {
   if text.is_empty() {
      return Some(Raw {
         cap: 0,
         ptr: std::ptr::NonNull::<u8>::dangling().as_ptr(),
         len: 0,
      });
   }
   // SAFETY: Discord's `__rust_alloc`, which returns null when it fails.
   let ptr = unsafe { alloc(text.len(), 1) };
   if ptr.is_null() {
      return None;
   }
   // SAFETY: `ptr` holds `text.len()` fresh bytes.
   unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), ptr, text.len()) };
   Some(Raw {
      cap: text.len(),
      ptr,
      len: text.len(),
   })
}

/// # Safety
///
/// `raw` came from [`host_string`] and nothing else holds it.
unsafe fn free_string(raw: Raw, dealloc: HostDeallocFn) {
   if raw.cap > 0 {
      // SAFETY: allocated by Discord's allocator with this size and align.
      unsafe { dealloc(raw.ptr, raw.cap, 1) };
   }
}

/// Reads a host `String` at `field` as UTF-8 when valid and bounded.
///
/// # Safety
///
/// `field` points at a live host `String` (three words).
unsafe fn read_host_str<'a>(field: *const u8) -> Option<&'a str> {
   // SAFETY: the caller's `String`, three words.
   let raw = unsafe { read_raw(field) };
   if raw.len == 0 {
      return Some("");
   }
   if raw.ptr.is_null() || raw.len > raw.cap || raw.len > MAX_QUERY {
      return None;
   }
   // SAFETY: a `String`'s first `len` bytes are initialized and live with it.
   let bytes = unsafe { std::slice::from_raw_parts(raw.ptr, raw.len) };
   std::str::from_utf8(bytes).ok()
}

/// Stable-partitions `items` in place so matching indices come first while
/// preserving relative order within both partitions.
fn stable_partition_bytes(buf: &mut [u8], item_size: usize, is_fav: &[bool]) {
   let len = is_fav.len();
   if len <= 1 || item_size == 0 || buf.len() != len * item_size {
      return;
   }
   let first_non_fav = is_fav.iter().position(|&fav| !fav);
   let last_fav = is_fav.iter().rposition(|&fav| fav);
   let (Some(first_non_fav), Some(last_fav)) = (first_non_fav, last_fav) else {
      return;
   };
   if first_non_fav > last_fav {
      return;
   }
   let mut reordered = Vec::with_capacity(buf.len());
   for (idx, &fav) in is_fav.iter().enumerate() {
      if fav {
         reordered.extend_from_slice(&buf[idx * item_size..(idx + 1) * item_size]);
      }
   }
   for (idx, &fav) in is_fav.iter().enumerate() {
      if !fav {
         reordered.extend_from_slice(&buf[idx * item_size..(idx + 1) * item_size]);
      }
   }
   buf.copy_from_slice(&reordered);
}

/// Moves matching favorite emojis to the front of an open `:` autocomplete list.
///
/// # Safety
///
/// `state` is a live autocomplete state laid out as `found` says, which no
/// other thread touches.
unsafe fn prioritize(found: &Autocomplete, state: *mut u8) {
   // SAFETY: an empty state initializes only the discriminant.
   if unsafe { state.cast::<u32>().read_unaligned() } == found.none {
      return;
   }
   // SAFETY: the returned state is open and the locator bounds its trigger field.
   if unsafe { state.add(found.trigger).cast::<u32>().read_unaligned() } != u32::from(':') {
      return;
   }
   let size = found.item_size;
   if size == 0 {
      return;
   }
   // SAFETY: the items are a `Vec` inside the state.
   let raw = unsafe { read_raw(state.add(found.items)) };
   let (cap, data, len) = (raw.cap, raw.ptr, raw.len);
   if len <= 1
      || len > cap
      || cap > MAX_ITEMS
      || data.is_null()
      || !data.addr().is_multiple_of(ITEM_ALIGN)
   {
      return;
   }
   let Some(total_bytes) = len.checked_mul(size) else {
      return;
   };
   let mut is_fav = Vec::with_capacity(len);
   for idx in 0..len {
      // SAFETY: `idx < len`; each item starts with its 8-byte enum discriminant.
      let item = unsafe { data.add(idx * size) };
      let disc = unsafe { item.cast::<u64>().read_unaligned() };
      let (first_off, second_off) = if let Some(emoji) = found.emoji
         && disc == emoji.disc
      {
         (emoji.first, emoji.second)
      } else if disc <= 1 {
         (found.label, found.insert)
      } else {
         is_fav.push(false);
         continue;
      };
      // SAFETY: the locator verified both `String` field offsets fit inside `size`.
      let first = unsafe { read_host_str(item.add(first_off)) };
      let second = unsafe { read_host_str(item.add(second_off)) };
      is_fav.push(is_favorite_emoji(first, second));
   }
   // SAFETY: `data` owns `len` contiguous initialized items of `size` bytes,
   // which are Rust values trivially relocatable by bitwise move.
   let slice = unsafe { std::slice::from_raw_parts_mut(data, total_bytes) };
   stable_partition_bytes(slice, size, &is_fav);
}

/// # Safety
///
/// `field` points at three readable words.
const unsafe fn read_raw(field: *const u8) -> Raw {
   // SAFETY: the live String or Vec has the three-word host layout.
   unsafe { field.cast::<Raw>().read_unaligned() }
}

#[cfg(test)]
mod tests {
   use super::{
      normalize_emoji_key,
      stable_partition_bytes,
   };

   #[test]
   fn normalize_handles_plain_colons_and_custom_markup() {
      assert_eq!(normalize_emoji_key("Smile").as_deref(), Some("smile"));
      assert_eq!(normalize_emoji_key(":pepeHands:").as_deref(), Some("pepehands"));
      assert_eq!(
         normalize_emoji_key("<:Clippy:1234567890>").as_deref(),
         Some("clippy")
      );
      assert_eq!(
         normalize_emoji_key("<a:PartyParrot:9876543210>").as_deref(),
         Some("partyparrot")
      );
      assert_eq!(normalize_emoji_key("   "), None);
   }

   #[test]
   fn stable_partition_moves_favorites_first_preserving_relative_order() {
      let mut items: Vec<u8> = vec![
         1, 10, // non-fav A
         2, 20, // fav B
         3, 30, // non-fav C
         4, 40, // fav D
         5, 50, // non-fav E
      ];
      let flags = [false, true, false, true, false];
      stable_partition_bytes(&mut items, 2, &flags);
      assert_eq!(items, vec![2, 20, 4, 40, 1, 10, 3, 30, 5, 50]);
   }

   #[test]
   fn stable_partition_is_noop_when_already_partitioned() {
      let mut items = vec![1, 2, 3, 4];
      stable_partition_bytes(&mut items, 1, &[true, true, false, false]);
      assert_eq!(items, vec![1, 2, 3, 4]);
   }
}
