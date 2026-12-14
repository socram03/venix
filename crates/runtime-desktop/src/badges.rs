//! Native custom badge URL unwrapping for Desktop Phoenix.
//!
//! Plugins like `global-badges` inject custom badges into `/users/{id}/profile`
//! (as `icon: "phx_u_<hex>"`, which Desktop Phoenix turns into
//! `{cdn}/badge-icons/phx_u_<hex>.png`) and `/users/{id}/badges` (as
//! `simple_icon_url: "https://cdn.discordapp.com/badge-icons/phx_u_<hex>.png"`).
//!
//! On Desktop Phoenix, image fetches run through `libdiscord_media::fetch`
//! (building its own `reqwest::RequestBuilder`, separate from
//! `ReqwestTransport::send`). Hooking `libdiscord_media::fetch` and unwrapping
//! `/badge-icons/phx_u_<hex>` back to the real `https://` URL makes custom
//! badges render natively in both profile popouts and the Badge Directory.

use std::{
   ffi::c_void,
   panic::{
      self,
      AssertUnwindSafe,
   },
   slice,
   str,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicU8,
         Ordering,
      },
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate;

use crate::gpui;

const MARKER: &str = "/badge-icons/phx_u_";
const MEDIA_PROXY: &str = "https://media.discordapp.net/";
const CDN_ATTACHMENTS: &str = "https://cdn.discordapp.com/attachments/";
const PROXY_ATTACHMENTS: &str = "https://media.discordapp.net/attachments/";

/// Active image-quality rewrite mode for `libdiscord_media::fetch`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MediaQuality {
   Off      = 0,
   Lossless = 1,
   Original = 2,
}

static MEDIA_QUALITY: AtomicU8 = AtomicU8::new(0);
static QUALITY_HOLDERS: Mutex<Vec<(u64, String, MediaQuality)>> = Mutex::new(Vec::new());

fn update_media_quality(mutate: impl FnOnce(&mut Vec<(u64, String, MediaQuality)>)) {
   let mut holders = QUALITY_HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
   mutate(&mut holders);
   let effective = holders
      .iter()
      .map(|&(_, _, mode)| mode as u8)
      .max()
      .unwrap_or(0);
   drop(holders);
   MEDIA_QUALITY.store(effective, Ordering::Release);
}

pub fn hold_media_quality(id: u64, plugin: String, mode: MediaQuality) {
   update_media_quality(|holders| holders.push((id, plugin, mode)));
}

pub fn release_media_quality(id: u64) {
   update_media_quality(|holders| holders.retain(|(held, _, _)| *held != id));
}

pub fn unload_media_quality(plugin: &str) {
   update_media_quality(|holders| holders.retain(|(_, owner, _)| owner != plugin));
}

fn is_still_image_url(url: &str) -> bool {
   let without_query = url.split(['?', '#']).next().unwrap_or(url);
   let Some((_, ext)) = without_query.rsplit_once('.') else {
      return false;
   };
   ext.eq_ignore_ascii_case("png")
      || ext.eq_ignore_ascii_case("jpg")
      || ext.eq_ignore_ascii_case("jpeg")
      || ext.eq_ignore_ascii_case("webp")
      || ext.eq_ignore_ascii_case("avif")
}

fn rewrite_media_quality(url: &str, mode: MediaQuality) -> Option<String> {
   if mode == MediaQuality::Off || !url.starts_with(MEDIA_PROXY) || !is_still_image_url(url) {
      return None;
   }
   let (base, fragment) = url.split_once('#').map_or((url, ""), |(b, f)| (b, f));
   let (path, query) = base.split_once('?').map_or((base, ""), |(p, q)| (p, q));

   if mode == MediaQuality::Original && path.starts_with(PROXY_ATTACHMENTS) {
      let rest = &path[PROXY_ATTACHMENTS.len()..];
      // Keep Discord's signed attachment tokens (`ex`, `is`, `hm`) intact while
      // dropping proxy resize/transcode parameters.
      let kept: Vec<&str> = query
         .split('&')
         .filter(|pair| {
            let key = pair.split('=').next().unwrap_or("");
            !pair.is_empty() && !matches!(key, "width" | "height" | "format" | "quality")
         })
         .collect();
      let mut out = format!("{CDN_ATTACHMENTS}{rest}");
      if !kept.is_empty() {
         out.push('?');
         out.push_str(&kept.join("&"));
      }
      if !fragment.is_empty() {
         out.push('#');
         out.push_str(fragment);
      }
      return Some(out);
   }

   let mut pairs: Vec<String> = query
      .split('&')
      .filter(|pair| !pair.is_empty())
      .map(ToOwned::to_owned)
      .collect();
   let mut found = false;
   for pair in &mut pairs {
      if pair.split('=').next() == Some("quality") {
         if pair == "quality=lossless" {
            return None;
         }
         "quality=lossless".clone_into(pair);
         found = true;
      }
   }
   if !found {
      pairs.push("quality=lossless".to_owned());
   }
   let mut out = format!("{path}?{}", pairs.join("&"));
   if !fragment.is_empty() {
      out.push('#');
      out.push_str(fragment);
   }
   Some(out)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct RawPinnedFuture {
   data:   *mut c_void,
   vtable: *const c_void,
}

/// Rust-ABI signature of `libdiscord_media::fetch`:
/// `fn(this, url_ptr, url_len, max_bytes) -> Pin<Box<dyn Future>>` in
/// `RAX:RDX`. The Linux build takes two more words in `R8`/`R9` (8 and 0 at
/// its one call site) and returns the box in `RAX` alone, and from 2.0.101557
/// a seventh on the stack that the future keeps, so the detour forwards seven
/// words. Where the original takes fewer, the rest are caller stack slots it
/// ignores.
type MediaFetchFn =
   unsafe fn(*const c_void, *const u8, usize, usize, usize, usize, usize) -> RawPinnedFuture;

static ORIG_MEDIA_FETCH: OnceLock<MediaFetchFn> = OnceLock::new();

/// Locates and inline-hooks `libdiscord_media::fetch` during
/// [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let func = match crate::located::get("locate::media_fetch", || {
      locate::media_fetch(ix).map(|func| func.start)
   }) {
      Ok(func) => func,
      Err(err) => {
         log::warn!("desktop badges: {err}, custom badge icons disabled");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord threads execute;
   // `media_fetch_detour` matches `libdiscord_media::fetch`'s exact Rust ABI
   // (`this, url.ptr, url.len, max_bytes -> Pin<Box<dyn Future>>`).
   let trampoline =
      match unsafe { image.hook_entry(func, media_fetch_detour as *const () as usize) } {
         Ok(trampoline) => trampoline,
         Err(err) => {
            log::warn!("desktop badges: media_fetch hook failed: {err}");
            return;
         },
      };
   // SAFETY: `trampoline` replays the 15-byte prologue and jumps to `func +
   // 15`.
   let orig = unsafe { std::mem::transmute::<usize, MediaFetchFn>(trampoline) };
   let _ = ORIG_MEDIA_FETCH.set(orig);
   log::info!("desktop badges: hooked libdiscord_media::fetch @ {func:#x}");
}

fn decode_hex_url(hex: &str) -> Option<String> {
   if hex.is_empty() || !hex.len().is_multiple_of(2) {
      return None;
   }
   let mut bytes = Vec::with_capacity(hex.len() / 2);
   for pair in hex.as_bytes().as_chunks::<2>().0 {
      let hi = (pair[0] as char).to_digit(16)?;
      let lo = (pair[1] as char).to_digit(16)?;
      bytes.push(u8::try_from((hi << 4) | lo).ok()?);
   }
   let url = String::from_utf8(bytes).ok()?;
   url.starts_with("https://").then_some(url)
}

fn unwrap_badge_url(url: &str) -> Option<String> {
   let pos = url.find(MARKER)?;
   let rest = &url[pos + MARKER.len()..];
   let hex = rest.split(['.', '?', '#']).next().unwrap_or(rest);
   decode_hex_url(hex)
}

unsafe fn media_fetch_detour(
   this: *const c_void,
   url_ptr: *const u8,
   url_len: usize,
   max_bytes: usize,
   extra0: usize,
   extra1: usize,
   extra2: usize,
) -> RawPinnedFuture {
   let orig = ORIG_MEDIA_FETCH
      .get()
      .copied()
      .expect("media_fetch_detour only runs after install");

   let quality_mode = match MEDIA_QUALITY.load(Ordering::Acquire) {
      1 => MediaQuality::Lossless,
      2 => MediaQuality::Original,
      _ => MediaQuality::Off,
   };
   let rewritten = if !url_ptr.is_null() && url_len <= 8192 && url_len > 0 {
      panic::catch_unwind(AssertUnwindSafe(|| {
         // SAFETY: `url_ptr..url_ptr + url_len` is a valid `&str` passed by
         // `libdiscord_media`.
         let bytes = unsafe { slice::from_raw_parts(url_ptr, url_len) };
         let url = str::from_utf8(bytes).ok()?;
         let next = unwrap_badge_url(url).or_else(|| rewrite_media_quality(url, quality_mode))?;
         // The returned future borrows `&str` across `.await` points, so intern
         // it to `'static` lifetime (bounded by distinct URLs seen).
         Some(gpui::intern_str(&next))
      }))
      .ok()
      .flatten()
   } else {
      None
   };

   if let Some(real_url) = rewritten {
      // SAFETY: `real_url` is a `'static` UTF-8 string slice.
      return unsafe {
         orig(
            this,
            real_url.as_ptr(),
            real_url.len(),
            max_bytes,
            extra0,
            extra1,
            extra2,
         )
      };
   }
   // SAFETY: forward untouched arguments to original `libdiscord_media::fetch`.
   unsafe { orig(this, url_ptr, url_len, max_bytes, extra0, extra1, extra2) }
}

#[cfg(test)]
mod tests {
   use std::fmt::Write;

   use super::*;

   #[test]
   fn unwraps_valid_https_badge_urls() {
      let real = "https://badges.equicord.org/icon.png";
      let hex = real.bytes().fold(String::new(), |mut hex, b| {
         let _ = write!(hex, "{b:02x}");
         hex
      });
      let wrapped = format!("https://cdn.discordapp.com/badge-icons/phx_u_{hex}.png?size=64");
      assert_eq!(unwrap_badge_url(&wrapped).as_deref(), Some(real));
   }

   #[test]
   fn rejects_non_https_or_malformed_badge_urls() {
      let http = "http://example.com/a.png";
      let hex = http.bytes().fold(String::new(), |mut hex, b| {
         let _ = write!(hex, "{b:02x}");
         hex
      });
      let wrapped = format!("https://cdn.discordapp.com/badge-icons/phx_u_{hex}.png");
      assert_eq!(unwrap_badge_url(&wrapped), None);
      assert_eq!(
         unwrap_badge_url("https://cdn.discordapp.com/badge-icons/phx_u_zz.png"),
         None
      );
      assert_eq!(
         unwrap_badge_url("https://cdn.discordapp.com/badge-icons/normal.png"),
         None
      );
   }

   #[test]
   fn rewrites_media_proxy_for_lossless_and_original_modes() {
      let url = "https://media.discordapp.net/attachments/1/2/photo.png?ex=abc&is=def&hm=ghi&format=webp&width=600";
      assert_eq!(
         rewrite_media_quality(url, MediaQuality::Lossless).as_deref(),
         Some(
            "https://media.discordapp.net/attachments/1/2/photo.png?ex=abc&is=def&hm=ghi&format=webp&width=600&quality=lossless"
         )
      );
      assert_eq!(
         rewrite_media_quality(url, MediaQuality::Original).as_deref(),
         Some("https://cdn.discordapp.com/attachments/1/2/photo.png?ex=abc&is=def&hm=ghi")
      );
      assert_eq!(
         rewrite_media_quality(
            "https://media.discordapp.net/attachments/1/2/anim.gif?ex=1",
            MediaQuality::Lossless
         ),
         None
      );
   }
}
