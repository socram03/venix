//! Function hooks and signature scanning for phoenix.
//!
//! - [`Hook`] is the inline-hook interface. [`Inline`] uses `ShadowHook`.
//! - [`Image`](image::Image) views a loaded ELF module, scans it for
//!   [`Pattern`](pattern::Pattern)s, and swaps pointers in its read-only data.

use std::{
   ffi::c_void,
   ptr::NonNull,
};

pub mod arm64;
pub mod image;
pub mod pattern;
pub mod sorted;
#[cfg(inline_hooks)]
pub mod shadowhook;
#[cfg(desktop_locators)]
pub mod x86;

#[cfg(inline_hooks)]
pub type Inline = shadowhook::ShadowHook;

/// A function `observe` redirects through its stub, on x86-64 or arm64.
#[cfg(any(
   x86_desktop,
   all(any(target_os = "macos", windows), target_arch = "aarch64")
))]
pub struct Observed {
   addr: usize,
   hook: Inline,
}

#[cfg(any(
   x86_desktop,
   all(any(target_os = "macos", windows), target_arch = "aarch64")
))]
impl Observed {
   #[must_use]
   pub const fn addr(&self) -> usize {
      self.addr
   }

   /// Puts the function's first bytes back. The stub stays allocated, since a
   /// thread may still run it.
   ///
   /// # Safety
   ///
   /// As for [`Hook::detach`].
   pub unsafe fn remove(self) -> Result<(), Error> {
      // SAFETY: forwarded from the caller.
      unsafe { self.hook.detach() }
   }
}

#[derive(Debug, flub::Error)]
pub enum Error {
   #[error("{backend} failed to initialize: {message}")]
   Init {
      backend: &'static str,
      message: String,
   },
   #[error("{backend} could not hook {target:#x}: {message}")]
   Attach {
      backend: &'static str,
      target:  usize,
      message: String,
   },
   #[error("{backend} could not unhook {target:#x}: {message}")]
   Detach {
      backend: &'static str,
      target:  usize,
      message: String,
   },
   #[error("{addr:#x} is not in any mapping")]
   Unmapped { addr: usize },
   #[error("mprotect {addr:#x}")]
   Protect {
      addr:   usize,
      #[source]
      source: std::io::Error,
   },
}

/// An installed inline hook. Dropping it leaves the hook in place, use
/// [`Hook::detach`] to restore the original code.
pub trait Hook: Sized + Send + Sync {
   /// Redirects calls to `target` into `detour`.
   ///
   /// # Safety
   ///
   /// `target` is the first instruction of a function, and `detour` has the
   /// same ABI.
   unsafe fn attach(target: NonNull<c_void>, detour: NonNull<c_void>) -> Result<Self, Error>;

   /// Entry point that runs the original function body.
   fn original(&self) -> NonNull<c_void>;

   /// # Safety
   ///
   /// No thread is inside the detour or holds the [`Hook::original`]
   /// trampoline.
   unsafe fn detach(self) -> Result<(), Error>;
}
