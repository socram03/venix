//! Image zoom, grayscale media and server row markers. Preserve GPUI's paint
//! arguments.

use std::cell::Cell;

use phoenix_sigs::{
   layout,
   locate::paint::QuadShape,
};

use super::{
   Call,
   FOUND,
   Hook,
   guard,
   path::DEEPEST,
};

/// Indices in `Paints::subject`, independent of which hooks are installed.
pub const IMAGE: usize = 1;
pub const QUAD: usize = 3;
pub static IMAGE_HOOK: Hook = hook!("paint image", painted::<IMAGE>);
pub static QUAD_HOOK: Hook = hook!("paint quad", painted::<QUAD>);

type Floats = [f32; 4];

thread_local! {
   /// What a hooked call reads in place of Discord's own argument.
   static QUAD_COPY: Cell<[u8; layout::PAINT_QUAD_CAP]> =
      const { Cell::new([0; layout::PAINT_QUAD_CAP]) };
}

/// # Safety
/// `call` is Discord's, of the paint function `KIND`.
unsafe fn painted<const KIND: usize>(mut call: Call) -> usize {
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   {
      let mut done = false;
      // SAFETY: the caller's call, of `KIND`.
      guard("painting a lens", || {
         done = unsafe { super::lens::paint(KIND, &call) }
      });
      if done {
         return 0;
      }
   }
   let mut clip = None;
   guard("painting", || {
      if KIND == QUAD {
         // SAFETY: `paint_quad`'s own arguments, decoded by `paints`.
         clip = unsafe { turn_marker(&mut call.x) };
      }
      #[cfg(x86_desktop)]
      if KIND == IMAGE && super::gray::wanted()
         // SAFETY: the live window for the image being painted.
         && let Some(stack) = FOUND.get().and_then(|found| unsafe { found.stack(call.x[0]) })
      {
         // SAFETY: the original arguments of paint_image.
         unsafe { super::gray::paint(stack, &mut call.x) };
      }
   });
   let hook = if KIND == IMAGE {
      &IMAGE_HOOK
   } else {
      &QUAD_HOOK
   };
   // SAFETY: the caller's call, its subject at most swapped for a copy.
   let out = unsafe { hook.pass(&call) };
   if let Some((at, clip)) = clip {
      // SAFETY: the window's own clip, which painting a quad neither moves nor
      // drops.
      unsafe { at.write_unaligned(clip) };
   }
   out
}

/// Points the call's quad at a turned copy when it is the marker of an entry
/// in the server row, and lets it out of its box, which clips it. What it
/// returns puts the clip back.
///
/// # Safety
/// `x` are the arguments of `paint_quad`.
#[expect(
   clippy::cast_ptr_alignment,
   reason = "vec_of requires eight-byte alignment"
)]
unsafe fn turn_marker(x: &mut [usize; super::PLACES]) -> Option<(*mut Floats, Floats)> {
   let found = FOUND.get().filter(|_| crate::rail_row::active())?;
   let subject = found.paints.subject[QUAD];
   let stack = found.paints.clips?;
   if x[0] == 0 || x[subject] == 0 {
      return None;
   }
   // SAFETY: the decoded field is the pointer in the live window's clip Vec.
   let (clips, len) =
      unsafe { crate::folder_column::vec_of(x[0] as *const u8, isize::try_from(stack).ok()?) }?;
   if !(2..=DEEPEST).contains(&len) {
      return None;
   }
   let clips = clips.cast_mut().cast::<Floats>();
   // SAFETY: the last two of the stack's entries, of 16 bytes each.
   let (at, clip, outer) = unsafe {
      let at = clips.add(len - 1);
      (at, at.read_unaligned(), at.sub(1).read_unaligned())
   };
   // SAFETY: `paint_quad`'s `&PaintQuad`, of the shape `paints` read.
   let mut quad = unsafe { Quad::read(x[subject] as *const u8, &found.paints.shape) };
   let shape = quad.shape;
   let bounds = crate::rail_row::turned(quad.get(shape.bounds), clip)?;
   // SAFETY: the window being painted.
   let in_row = unsafe { found.stack(x[0]) }?
      .names(0)
      .any(|name| name == crate::rail_row::ID.as_bytes());
   if !in_row || !quad.filled() || quad.bordered() {
      return None;
   }
   // A quarter turn to the left: the top right corner is the top left one.
   let mut radii = quad.get(shape.corner_radii);
   radii.rotate_left(1);
   quad.set(shape.bounds, bounds);
   quad.set(shape.corner_radii, radii);
   x[subject] = QUAD_COPY.with(|cell| {
      cell.set(quad.bytes);
      cell.as_ptr() as usize
   });
   // SAFETY: the stack's last entry, as above.
   unsafe { at.write_unaligned(outer) };
   Some((at, clip))
}

/// A copy of a `PaintQuad`, its parts where `shape` has them.
#[derive(Clone, Copy)]
struct Quad {
   bytes: [u8; layout::PAINT_QUAD_CAP],
   shape: &'static QuadShape,
}

impl Quad {
   const fn empty(shape: &'static QuadShape) -> Self {
      Self {
         bytes: [0; layout::PAINT_QUAD_CAP],
         shape,
      }
   }

   /// # Safety
   /// `at` points to a `PaintQuad` of `shape`.
   const unsafe fn read(at: *const u8, shape: &'static QuadShape) -> Self {
      let mut quad = Self::empty(shape);
      // SAFETY: the caller's quad, `shape.bytes` long, which the locator
      // checked fits the copy.
      unsafe { std::ptr::copy_nonoverlapping(at, quad.bytes.as_mut_ptr(), shape.bytes) };
      quad
   }

   fn get(&self, at: usize) -> Floats {
      std::array::from_fn(|index| {
         let word = self.bytes[at + index * 4..at + index * 4 + 4]
            .try_into()
            .unwrap_or_default();
         f32::from_ne_bytes(word)
      })
   }

   fn set(&mut self, at: usize, value: Floats) {
      for (index, float) in value.iter().enumerate() {
         self.bytes[at + index * 4..at + index * 4 + 4].copy_from_slice(&float.to_ne_bytes());
      }
   }

   fn filled(&self) -> bool {
      let background = self.shape.background;
      self.bytes[background..background + 4] != [0; 4] || self.get(self.shape.solid())[3] > 0.0
   }

   fn bordered(&self) -> bool {
      self
         .get(self.shape.border_widths)
         .iter()
         .any(|&width| width > 0.0)
   }
}
