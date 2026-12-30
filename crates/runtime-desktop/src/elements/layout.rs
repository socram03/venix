//! Observe native div layout for message edits, image zoom, the server row and
//! diagnostics.

use std::{
   ptr,
   sync::Once,
};

use crate::{
   elements::{
      Call,
      FOUND,
      Found,
      Hook,
      guard,
      inspecting,
      path::{
         DEEPEST,
         Stack,
      },
      seen,
   },
   gpui::{
      self,
      Style,
   },
   mana_theme::color_to_hsla,
};

pub static DIV: Hook = hook!("div layout", lay_out_div);

/// The ID of the workspace's body, under its title bar.
const BODY: &[u8] = b"app-body";
/// `Option<ElementId>`'s `None`.
const NO_ID: u8 = 0xFF;

/// # Safety
/// `call` is Discord's, of a `Div`'s layout.
unsafe fn lay_out_div(call: Call) -> usize {
   // SAFETY: the call holds the live window and layout closure for this Div.
   guard("laying out a container", || unsafe { enter(&call) });
   // SAFETY: the caller's call, with its registers unchanged.
   unsafe { DIV.pass(&call) }
}

/// # Safety
/// The argument registers belong to the live Div layout call.
unsafe fn enter(call: &Call) {
   let inspecting = inspecting();
   let lensing = super::lensing();
   let room = crate::rail_row::placement();
   let marking = crate::edits::clicking();
   if !(inspecting || marking || lensing || room.is_some()) {
      return;
   }
   let [window, _, env, ..] = call.x;
   // SAFETY: the closure whose first word is the `Div` being laid out.
   let div = if env == 0 {
      ptr::null_mut()
   } else {
      unsafe { *(env as *const *mut u8) }
   };
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   if lensing
      // SAFETY: as above.
      && let Some((interactivity, name, _)) = unsafe { own_name(window, div) }
   {
      // SAFETY: as above, with what the `Div` boxes.
      unsafe { super::lens::lay_out(window, div, interactivity, name) };
   }
   if marking {
      // SAFETY: the window and Div belong to this layout call.
      unsafe { mark_edited(window, div) };
   }
   // SAFETY: Discord's live window and the `Div` it is laying out.
   let lit = inspecting && unsafe { inspect(window, div) };
   if let Some((edge, px)) = room
      && !div.is_null()
   {
      // SAFETY: the live Div, before child layout.
      unsafe { lay_out_row(window, div, edge, px) };
   }
   if lit {
      // SAFETY: the live `Div` being laid out.
      unsafe { paint_over(div) };
   }
}

/// # Safety
/// `window` is laying out the live `div`, before visiting its children.
unsafe fn lay_out_row(window: usize, div: *mut u8, edge: usize, px: f32) {
   // SAFETY: the Div and its boxed Interactivity live through layout.
   if let Some(id) = unsafe { crate::views::interactivity(div) } {
      // SAFETY: the caller's Div has not laid out its children yet.
      unsafe { crate::rail_row::lay_out_area(div, id) };
   }
   // SAFETY: the caller's live window and Div.
   let Some((interactivity, BODY, _)) = (unsafe { own_name(window, div) }) else {
      return;
   };
   // SAFETY: own_name returned this Div's live Interactivity.
   let Some(style) = (unsafe { base_style(interactivity) }) else {
      return;
   };
   let field = style.at.padding[edge];
   let Some([unit, bits]) = style.read::<[u32; 2]>(field) else {
      return;
   };
   let value = f32::from_bits(bits);
   let own = match unit {
      0 => value,
      1 => value * 16.0,
      2 => {
         let Some((width, _)) = crate::floating_panels::window_size() else {
            // Until Linux observes a width, keep the percentage and reserve
            // the space on the margin when it is unset.
            let margin = style.at.margin[edge];
            if let Some(unset) = gpui::unset_refinement().and_then(|s| s.get(margin..margin + 4))
               && style
                  .read::<[u8; 4]>(margin)
                  .is_some_and(|tag| tag == unset)
            {
               style.length(margin, gpui::gpui_px(px));
            }
            return;
         };
         width * value
      },
      _ => 0.0,
   };
   style.length(field, gpui::gpui_px(own.max(0.0) + px));
}

/// The `Interactivity` of `div` and the name of its own ID, if it has both.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn own_name<'a>(window: usize, div: *mut u8) -> Option<(*mut u8, &'a [u8], Stack<'a>)> {
   let found = FOUND.get().filter(|_| !div.is_null())?;
   // SAFETY: the verified interactivity field of the Div being laid out.
   let interactivity = unsafe {
      div.add(found.gpui.div.interactivity)
         .cast::<*mut u8>()
         .read_unaligned()
   };
   // SAFETY: the live Interactivity the Div boxes.
   if interactivity.is_null() || unsafe { *interactivity.add(found.layout.element_id) } == NO_ID {
      return None;
   }
   // SAFETY: the caller's live window, whose ID stack ends in the Div's.
   let stack = unsafe { found.stack(window) }?;
   Some((
      interactivity,
      stack.name(stack.len().checked_sub(1)?)?,
      stack,
   ))
}

/// The base style of the `Div` whose `Interactivity` is `interactivity`.
///
/// # Safety
/// `interactivity` is a live `Div`'s.
pub(super) unsafe fn base_style(interactivity: *mut u8) -> Option<Style> {
   let found = FOUND.get()?;
   // SAFETY: the verified base style field of the live Interactivity.
   unsafe {
      let base = interactivity
         .add(found.styles.style)
         .cast::<*mut u8>()
         .read_unaligned();
      is_style_box(base, found).then(|| Style::at(base, &found.gpui.style))
   }
}

/// Points over Discord's "(edited)" mark and hands its presses to
/// [`crate::edits::PRESS`]. The `Div` is built again each frame, so the
/// listener is added once per build of it.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn mark_edited(window: usize, div: *mut u8) {
   // SAFETY: forwarded from the caller.
   let Some((interactivity, message)) = (unsafe { own_name(window, div) })
      .and_then(|(interactivity, name, _)| Some((interactivity, crate::edits::marked(name)?)))
   else {
      return;
   };
   // SAFETY: the live `Div`'s.
   if let Some(style) = unsafe { base_style(interactivity) } {
      style.set(style.at.mouse_cursor, gpui::CURSOR_POINTING_HAND);
   }
   // SAFETY: the live Div owns this interactivity, and PRESS only uses the id.
   unsafe {
      crate::modal::listen_mouse_down_at(interactivity, message as *mut u8, &crate::edits::PRESS)
   };
}

/// Counts the ID path of `div`, if it has an ID, for the debug shell, and
/// whether it is the path painted over.
///
/// # Safety
/// `window` is the live window laying out `div`, which is null or live.
unsafe fn inspect(window: usize, div: *mut u8) -> bool {
   // SAFETY: the caller's live window and nullable Div.
   let Some((_, _, stack)) = (unsafe { own_name(window, div) }) else {
      return false;
   };
   let mut path = [&[][..]; DEEPEST];
   let mut len = 0;
   for name in stack.names(0) {
      let Some(slot) = path.get_mut(len) else {
         return false;
      };
      *slot = name;
      len += 1;
   }
   seen(&path[..len])
}

/// Paints the debug shell's highlight into `div`'s base style.
///
/// # Safety
/// `div` is the live `Div` being laid out.
unsafe fn paint_over(div: *mut u8) {
   // SAFETY: the caller's live Div and its own boxed style.
   if let Some(style) =
      unsafe { crate::views::interactivity(div).and_then(|id| base_style(id as *mut u8)) }
   {
      let red = phoenix_themes::Color {
         r: 0xFF,
         g: 0x40,
         b: 0x40,
         a: 0xFF,
      };
      style.solid_background(color_to_hsla(red, Some(0.25)));
      style.hsla(style.at.border_color, color_to_hsla(red, None));
      style.lengths(&style.at.border_widths, gpui::gpui_px(2.0));
   }
}

/// Whether `ptr` looks like a boxed `StyleRefinement`: the system allocator
/// says it is a block of that size. That stops most writes through a box read
/// from a field a build moved, not all: a freed block passes, and so can a
/// stray pointer. Under a preloaded allocator no box does on Linux, so hooks
/// that write a style do nothing there.
fn is_style_box(ptr: *const u8, found: &Found) -> bool {
   let boxed =
      !ptr.is_null() && ptr.addr().is_multiple_of(16) && is_block_of(ptr, found.gpui.style.bytes);
   if !boxed && !ptr.is_null() {
      static TOLD: Once = Once::new();
      TOLD.call_once(|| {
         log::warn!(
            "element hooks: the system allocator knows no style box at {ptr:p}, so hooks that \
             write to one like it do nothing (under a preloaded allocator, all of them)"
         );
      });
   }
   boxed
}

/// `malloc_size` answers with the size class the request was rounded up to.
#[cfg(target_os = "macos")]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
   // SAFETY: `malloc_size` answers 0 for a pointer no zone owns, and
   // `malloc_good_size` only rounds.
   unsafe { libc::malloc_size(ptr.cast()) == libc::malloc_good_size(bytes) }
}

/// Discord's Rust heap on Linux is glibc's, which keeps a block's size, three
/// flag bits low, in the word before it: the request plus that word, rounded
/// to 16, or up to one minimum block more when glibc kept a remainder too
/// small to split. `ptr` may be no box at all, so the word is read without
/// faulting.
#[cfg(target_os = "linux")]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
   use crate::os::DesktopOs;
   const FLAGS: usize = 0b111;
   const MMAPPED: usize = 0b010;
   const MIN: usize = 32;
   let word = size_of::<usize>();
   let header = crate::os::Os::read_memory(ptr.addr().wrapping_sub(word), word)
      .and_then(|bytes| Some(usize::from_ne_bytes(bytes.try_into().ok()?)));
   let fits = (bytes + word).next_multiple_of(16).max(MIN);
   header.is_some_and(|header| {
      header & MMAPPED == 0 && (fits..fits + MIN).contains(&(header & !FLAGS))
   })
}

/// Discord's Rust heap on Windows is the process heap, whose blocks from
/// std's allocator are the request's size, as `HeapSize` answers. `ptr` may be
/// no box at all, over which `HeapSize` ends the process as heap corruption,
/// so `HeapValidate`, which only answers, vouches for it first: about 15 ns
/// for a block among 200,000 on Windows 11.
#[cfg(windows)]
fn is_block_of(ptr: *const u8, bytes: usize) -> bool {
   use std::ffi::c_void;
   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn GetProcessHeap() -> *mut c_void;
      fn HeapValidate(heap: *mut c_void, flags: u32, block: *const c_void) -> i32;
      fn HeapSize(heap: *mut c_void, flags: u32, block: *const c_void) -> usize;
   }
   // SAFETY: `HeapValidate` reads only the heap's own records, and `HeapSize`
   // runs on a block it vouched for.
   unsafe {
      let heap = GetProcessHeap();
      HeapValidate(heap, 0, ptr.cast()) != 0 && HeapSize(heap, 0, ptr.cast()) == bytes
   }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
const fn is_block_of(_: *const u8, _: usize) -> bool {
   false
}

#[cfg(test)]
mod tests {
   use std::cell::Cell;

   use super::*;
   use crate::elements::paint::{
      IMAGE_HOOK,
      QUAD_HOOK,
   };
   /// A block is as large as the allocator rounds its size to.
   #[cfg(target_os = "macos")]
   #[test]
   fn a_style_box_is_known_by_the_size_it_was_asked_for() {
      for bytes in [0x280, 0x288, 0x3F0, 0x4D0] {
         // SAFETY: a plain allocation, released below.
         unsafe {
            let block = libc::malloc(bytes).cast::<u8>();
            assert!(is_block_of(block, bytes), "{bytes:#x}");
            assert!(!is_block_of(block, bytes / 2), "{bytes:#x}");
            assert!(!is_block_of(block.add(16), bytes), "{bytes:#x}");
            libc::free(block.cast());
         }
      }
   }

   /// A block glibc handed out of a refinement's size is one; a small number
   /// and a pointer whose word before it is on a page not mapped are not, and
   /// reading them does not fault.
   #[cfg(target_os = "linux")]
   #[test]
   fn only_a_heap_block_of_the_size_is_a_style_box() {
      const BYTES: usize = 0x280;
      // SAFETY: plain allocation and mapping calls; each is released below.
      unsafe {
         let block = libc::malloc(BYTES).cast::<u8>();
         assert!(is_block_of(block, BYTES));
         assert!(!is_block_of(block, BYTES / 2));
         libc::free(block.cast());
         assert!(!is_block_of(0x10 as *const u8, BYTES));
         let page = 4096;
         let pages = libc::mmap(
            std::ptr::null_mut(),
            2 * page,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
         );
         assert_ne!(pages, libc::MAP_FAILED);
         libc::munmap(pages, page);
         assert!(!is_block_of(pages.cast::<u8>().add(page), BYTES));
         libc::munmap(pages.cast::<u8>().add(page).cast(), page);
      }
   }

   /// A block of the process heap of a refinement's size is one; a smaller
   /// size, a pointer into it and one into no heap are not, and asking does
   /// not end the process.
   #[cfg(windows)]
   #[test]
   fn only_a_process_heap_block_of_the_size_is_a_style_box() {
      const BYTES: usize = 0x280;
      let layout = std::alloc::Layout::from_size_align(BYTES, 8).expect("a layout");
      // SAFETY: a plain allocation, released below.
      unsafe {
         let block = std::alloc::alloc(layout);
         assert!(is_block_of(block, BYTES));
         assert!(!is_block_of(block, BYTES / 2));
         assert!(!is_block_of(block.add(16), BYTES));
         std::alloc::dealloc(block, layout);
      }
      assert!(!is_block_of(0x10 as *const u8, BYTES));
   }

   /// With nothing in effect, a hook calls its original once with every
   /// register the caller filled, and returns its answer.
   #[test]
   fn an_idle_hook_forwards_every_register() {
      thread_local! {
         static CALLS: Cell<Vec<Call>> = const { Cell::new(Vec::new()) };
      }
      unsafe fn note(call: Call) -> usize {
         let mut calls = CALLS.take();
         calls.push(call);
         CALLS.set(calls);
         7
      }
      // Recording turns the hooks on for every thread, which would read the
      // fake registers as pointers.
      let _guard = super::super::TEST_LOCK
         .lock()
         .unwrap_or_else(std::sync::PoisonError::into_inner);
      let original = hook!("original", note).detour as *mut std::ffi::c_void;
      let passed = Call {
         x: std::array::from_fn(|at| at + 1),
         d: std::array::from_fn(|at| f64::from(9 + u8::try_from(at).unwrap_or(0))),
      };
      for hook in [&DIV, &IMAGE_HOOK, &QUAD_HOOK] {
         hook
            .original
            .store(original, std::sync::atomic::Ordering::Release);
         // SAFETY: the test's own original, which reads nothing.
         let answer = unsafe { passed.invoke(hook.detour) };
         assert_eq!((answer, CALLS.take()), (7, vec![passed]), "{}", hook.what);
      }
   }
}
