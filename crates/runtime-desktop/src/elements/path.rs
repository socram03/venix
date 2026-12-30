//! Resolve names from the live window's ID stack.
use std::slice;

use phoenix_hook::image::Image;
use phoenix_sigs::locate::elements::IdStack;

use crate::gpui::SharedString;

/// The longest name read.
const LONGEST: usize = 512;

/// Where an `ElementId` holds a name, and where a static name can be.
#[derive(Clone, Copy)]
pub struct Names {
   /// The variants that start with a name: `ElementLayout::names`.
   variants: [(u8, usize); 2],
   /// The start and end of each segment of Discord's image, where a
   /// `&'static str` lies.
   segments: &'static [(usize, usize)],
}

impl Names {
   pub fn new(variants: [(u8, usize); 2], image: &Image<'_>) -> Self {
      let segments = image
         .segments
         .iter()
         .map(|segment| (segment.addr, segment.addr + segment.bytes.len()));
      Self {
         variants,
         // Once per run, for the run.
         segments: segments.collect::<Vec<_>>().leak(),
      }
   }

   /// Whether `len` bytes at `ptr` lie inside one segment of the image.
   fn in_image(&self, ptr: *const u8, len: usize) -> bool {
      let (start, end) = (ptr.addr(), ptr.addr().saturating_add(len));
      self
         .segments
         .iter()
         .any(|&(from, to)| from <= start && end <= to)
   }
}

/// The window's ID stack, its entries' bytes.
#[derive(Clone, Copy)]
pub struct Stack<'a> {
   bytes: &'a [u8],
   entry: usize,
   names: &'a Names,
}

impl<'a> Stack<'a> {
   /// The ID stack of `window`, laid out as `at` says.
   ///
   /// # Safety
   /// `window` is the live `Window` Discord is laying out or painting in.
   pub unsafe fn of(window: *const u8, at: &IdStack, names: &'a Names) -> Option<Self> {
      // SAFETY: the caller's live window, `at` decoded from the code that
      // pushes and pops this stack.
      unsafe {
         let capacity = window.add(at.capacity).cast::<usize>().read_unaligned();
         let (data, len) = if capacity > at.inline {
            let heap = window.add(at.data).cast::<[usize; 2]>().read_unaligned();
            (heap[0] as *const u8, heap[1])
         } else {
            (window.add(at.data), capacity)
         };
         (!data.is_null() && len <= 256).then(|| {
            Self {
               bytes: slice::from_raw_parts(data, len * at.entry),
               entry: at.entry,
               names,
            }
         })
      }
   }

   pub const fn len(&self) -> usize {
      self.bytes.len() / self.entry
   }

   /// The name of entry `index`, if it has one: a `SharedString` whose tag,
   /// length and place make sense, else none.
   pub fn name(&self, index: usize) -> Option<&'a [u8]> {
      let entry = self
         .bytes
         .get(index * self.entry..(index + 1) * self.entry)?;
      let (_, at) = self
         .names
         .variants
         .into_iter()
         .find(|&(tag, at)| entry[0] == tag && at + size_of::<SharedString>() <= entry.len())?;
      // SAFETY: 24 bytes of the entry, checked above.
      let (ptr, len) = unsafe { SharedString::text_at(entry[at..].as_ptr()) }?;
      let fits = match entry[at] {
         SharedString::STATIC => self.names.in_image(ptr, len) || crate::gpui::interned(ptr, len),
         _ => true,
      };
      // SAFETY: the `SharedString`'s own bytes while its entry is on the
      // stack, the window's ID stack holding the ID that owns them: a static
      // name's inside Discord's image, checked above, an `Arc`'s after the
      // counts its non-null, aligned pointer leads to, an inline one's in the
      // entry. A pointer a build moved is the risk `ElementLayout::names`
      // guards against.
      (fits && (1..=LONGEST).contains(&len)).then(|| unsafe { slice::from_raw_parts(ptr, len) })
   }

   /// Every aligned word of the entries, for a number an ID carries.
   #[cfg(x86_desktop)]
   pub fn words(&self) -> impl Iterator<Item = u64> + 'a {
      self
         .bytes
         .as_chunks()
         .0
         .iter()
         .map(|&word| u64::from_ne_bytes(word))
   }

   pub fn names(&self, from: usize) -> impl Iterator<Item = &'a [u8]> + '_ {
      (from..self.len()).filter_map(|index| self.name(index))
   }
}

/// The deepest path read.
pub const DEEPEST: usize = 128;
