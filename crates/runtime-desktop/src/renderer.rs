//! Forward native draw notifications and expose the active Windows scene to
//! image zoom.

use std::sync::atomic::{
   AtomicBool,
   Ordering,
};

use phoenix_hook::image::Image;

pub fn draw_hooked() -> bool {
   DRAW_HOOKED.load(Ordering::Acquire)
}

/// Whether the renderer draw is hooked, so native libraries' draw callbacks
/// run.
static DRAW_HOOKED: AtomicBool = AtomicBool::new(false);

/// Tells native libraries a draw of `renderer` starts, and that it ended when
/// dropped.
#[cfg(any(x86_desktop, arm64_desktop))]
struct NativeDraw(usize);

#[cfg(any(x86_desktop, arm64_desktop))]
impl NativeDraw {
   fn enter(renderer: usize) -> Self {
      phoenix_runtime::native::draw(renderer, true);
      Self(renderer)
   }
}

#[cfg(any(x86_desktop, arm64_desktop))]
impl Drop for NativeDraw {
   fn drop(&mut self) {
      phoenix_runtime::native::draw(self.0, false);
   }
}

/// Linux `WgpuRenderer::draw` takes six integer registers (`rdi..r9` or
/// `x0..x5`) and returns a 16-byte `Result` in `(rax, rdx)` or `(x0, x1)`.
#[cfg(all(any(x86_desktop, arm64_desktop), target_os = "linux"))]
mod abi {
   use std::sync::OnceLock;

   #[repr(C)]
   pub struct DrawRet(usize, usize);

   pub type DrawFn = unsafe extern "C" fn(usize, usize, usize, usize, usize, usize) -> DrawRet;

   static ORIG_DRAW: OnceLock<DrawFn> = OnceLock::new();

   pub fn set_orig(trampoline: usize) {
      // SAFETY: `trampoline` runs `WgpuRenderer::draw`'s displaced prologue.
      let orig = unsafe { std::mem::transmute::<usize, DrawFn>(trampoline) };
      let _ = ORIG_DRAW.set(orig);
   }

   pub unsafe extern "C" fn draw_detour(
      a0: usize,
      a1: usize,
      a2: usize,
      a3: usize,
      a4: usize,
      a5: usize,
   ) -> DrawRet {
      let Some(orig) = ORIG_DRAW.get().copied() else {
         return DrawRet(0, 0);
      };
      let _draw = super::NativeDraw::enter(a0);
      // SAFETY: forwarding all six register arguments to `orig`.
      unsafe { orig(a0, a1, a2, a3, a4, a5) }
   }
}

/// Windows `DirectXRenderer::draw` takes `(rcx, rdx, r8d)` or `(x0, x1, w2)`
#[cfg(windows)]
mod abi {
   use std::sync::OnceLock;

   pub type DrawFn = unsafe extern "C" fn(usize, usize, usize, usize) -> usize;

   static ORIG_DRAW: OnceLock<DrawFn> = OnceLock::new();

   pub fn set_orig(at: usize) {
      // SAFETY: `at` runs a hooked draw function's displaced prologue.
      let orig = unsafe { std::mem::transmute::<usize, DrawFn>(at) };
      let _ = ORIG_DRAW.set(orig);
   }

   pub unsafe extern "C" fn draw_detour(a0: usize, a1: usize, a2: usize, a3: usize) -> usize {
      let Some(orig) = ORIG_DRAW.get().copied() else {
         return 0;
      };
      let _draw = super::NativeDraw::enter(a0);
      #[cfg(x86_desktop)]
      let _drawn = crate::elements::sharp::Drawn::enter(a1);
      // SAFETY: forwarding Win64 register arguments to `orig`.
      unsafe { orig(a0, a1, a2, a3) }
   }
}

/// macOS `MetalRenderer::draw(&mut self, scene: &Scene)` takes `(x0, x1)`
/// or `(rdi, rsi)` and returns `()`.
#[cfg(target_os = "macos")]
mod abi {
   use std::sync::OnceLock;

   pub type DrawFn = unsafe extern "C" fn(usize, usize);

   static ORIG_DRAW: OnceLock<DrawFn> = OnceLock::new();

   pub fn set_orig(trampoline: usize) {
      // SAFETY: `trampoline` runs `MetalRenderer::draw`'s displaced prologue.
      let orig = unsafe { std::mem::transmute::<usize, DrawFn>(trampoline) };
      let _ = ORIG_DRAW.set(orig);
   }

   pub unsafe extern "C" fn draw_detour(a0: usize, a1: usize) {
      let Some(orig) = ORIG_DRAW.get().copied() else {
         return;
      };
      let _draw = super::NativeDraw::enter(a0);
      // SAFETY: forwarding `(renderer, scene)` to `orig`.
      unsafe { orig(a0, a1) };
   }
}

#[cfg(any(x86_desktop, arm64_desktop))]
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::SCENE_DRAW.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("renderer draw disabled: {err}");
         return;
      },
   };
   // SAFETY: runs during `prepare` before Discord's render thread exists.
   match unsafe { image.hook_entry(found.draw, abi::draw_detour as *const () as usize) } {
      Ok(trampoline) => {
         abi::set_orig(trampoline);
         DRAW_HOOKED.store(true, Ordering::Release);
      },
      Err(err) => log::warn!("renderer draw: {err}"),
   }
}

#[cfg(not(any(x86_desktop, arm64_desktop)))]
pub fn install(_image: &Image<'static>, _ix: &crate::located::LazyIndex<'_>) {}
