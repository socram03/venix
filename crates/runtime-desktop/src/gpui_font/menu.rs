//! Private `DirectWrite` face for the leading glyph of registered Venix rows.

use std::{
   ffi::c_void,
   sync::{LazyLock, OnceLock},
};
use windows::{
   Win32::{
      Foundation::E_INVALIDARG,
      Graphics::DirectWrite::{
         DWRITE_FACTORY_TYPE_ISOLATED, DWRITE_TEXT_RANGE, DWriteCreateFactory, IDWriteFactory5,
         IDWriteFontCollection1, IDWriteInMemoryFontFileLoader, IDWriteTextLayout,
      },
   },
   core::{Interface, w},
};

struct Registration {
   factory: IDWriteFactory5,
   loader: IDWriteInMemoryFontFileLoader,
}

impl Drop for Registration {
   fn drop(&mut self) {
      // SAFETY: this pair is constructed only after successful registration.
      unsafe {
         let _ = self.factory.UnregisterFontFileLoader(&self.loader);
      }
   }
}

struct Face {
   collection: IDWriteFontCollection1,
   // Drop the collection before unregistering its loader. Successful faces
   // stay cached for the process because layouts can outlive this callback.
   _registration: Registration,
}

fn load() -> windows::core::Result<Face> {
   const FONT: &[u8] = include_bytes!("../venix-menu.ttf");
   // SAFETY: all objects belong to this isolated factory. With no owner,
   // DirectWrite copies the bytes and Registration keeps the loader live.
   unsafe {
      let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?;
      let loader = factory.CreateInMemoryFontFileLoader()?;
      factory.RegisterFontFileLoader(&loader)?;
      let registration = Registration { factory, loader };
      let file = registration.loader.CreateInMemoryFontFileReference(
         &registration.factory,
         FONT.as_ptr().cast(),
         u32::try_from(FONT.len()).map_err(|_| windows::core::Error::from_hresult(E_INVALIDARG))?,
         None,
      )?;
      let builder = registration.factory.CreateFontSetBuilder()?;
      builder.AddFontFile(&file)?;
      let collection = registration
         .factory
         .CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?;
      Ok(Face {
         collection,
         _registration: registration,
      })
   }
}

/// # Safety
/// A successful `CreateTextLayout` returned `layout` for these UTF-16 units.
pub(super) unsafe fn apply(layout: *mut c_void, text: *const u16, len: u32) {
   static ENABLED: LazyLock<bool> =
      LazyLock::new(|| std::env::var_os("SUNBIRD_VENIX_MENU_FONT").is_some_and(|v| v == "1"));
   static FACE: OnceLock<Option<Face>> = OnceLock::new();
   if !*ENABLED
      || layout.is_null()
      || text.is_null()
      || !text.is_aligned()
      || !(4..=1024).contains(&len)
   {
      return;
   }
   // SAFETY: the caller guarantees a readable buffer for the layout's length.
   let units = unsafe { std::slice::from_raw_parts(text, len as usize) };
   if !crate::context_menu::is_venix_label(units) {
      return;
   }
   let Some(face) = FACE.get_or_init(|| load().ok()) else {
      return;
   };
   let range = DWRITE_TEXT_RANGE {
      startPosition: 0,
      length: 2,
   };
   // SAFETY: borrow the caller's live layout without taking its COM reference.
   // The registered prefix starts with a surrogate pair, followed by the gap.
   unsafe {
      let Some(layout) = IDWriteTextLayout::from_raw_borrowed(&layout) else {
         return;
      };
      let mut previous = None;
      if layout.GetFontCollection(0, &raw mut previous, None).is_ok()
         && let Some(original) = previous
         && layout.SetFontCollection(&face.collection, range).is_ok()
         && layout.SetFontFamilyName(w!("Venix Menu"), range).is_err()
      {
         let _ = layout.SetFontCollection(&original, range);
      }
   }
}
