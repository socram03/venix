//! Phoenix reapplies its unread badge when the app gains focus. Filtering at
//! the Dock tile keeps that write out of `AppKit` even between cache refreshes.

use std::{
   cell::Cell,
   ffi::CStr,
   ptr,
   sync::OnceLock,
};

use super::{
   Id,
   Sel,
   class,
   ns_string,
   on_main,
   sel,
   send,
   send_cstr,
};

type Setter = unsafe extern "C" fn(Id, Sel, Id);

#[link(name = "objc")]
unsafe extern "C" {
   fn class_getInstanceMethod(class: Id, selector: Sel) -> Id;
   fn method_setImplementation(method: Id, implementation: Setter) -> Option<Setter>;
}

static ORIGINAL: OnceLock<Option<Setter>> = OnceLock::new();

thread_local! {
   // Only the application tile on AppKit's main thread is ours. Window tiles
   // and all writes after release pass through to the original implementation.
   static OVERRIDE: Cell<Option<NativeBadge>> = const { Cell::new(None) };
}

struct NativeBadge {
   tile:  Id,
   label: String,
}

impl NativeBadge {
   fn capture(&mut self, tile: Id, label: impl FnOnce() -> String) -> bool {
      if self.tile != tile {
         return false;
      }
      self.label = label();
      true
   }
}

unsafe fn text(label: Id) -> String {
   // SAFETY: both the property getter and setter supply a live NSString or
   // nil. Copy its bytes while the caller still owns the string.
   unsafe {
      let utf8 = send_cstr(label, sel(c"UTF8String"));
      if utf8.is_null() {
         String::new()
      } else {
         CStr::from_ptr(utf8).to_string_lossy().into_owned()
      }
   }
}

unsafe extern "C" fn set_label(tile: Id, selector: Sel, label: Id) {
   let captured = OVERRIDE
      .try_with(|state| {
         let mut active = state.take();
         let captured = active.as_mut().is_some_and(|badge| {
            // SAFETY: AppKit called the NSString setter with a borrowed label.
            badge.capture(tile, || unsafe { text(label) })
         });
         state.set(active);
         captured
      })
      .unwrap_or(false);
   if !captured && let Some(Some(original)) = ORIGINAL.get() {
      // SAFETY: unchanged receiver, selector and arguments of this setter.
      unsafe { original(tile, selector, label) };
   }
}

/// Apply a mention count or release the tile to the latest native badge.
pub fn mention_badge(count: Option<u32>) {
   on_main(move || {
      let selector = sel(c"setBadgeLabel:");
      let Some(original) = ORIGINAL.get_or_init(|| {
         // SAFETY: NSDockTile's public badgeLabel setter has the exact
         // void(id, SEL, NSString *) ABI of Setter. The loader stays resident.
         unsafe {
            let method = class_getInstanceMethod(class(c"NSDockTile"), selector);
            if method.is_null() {
               log::warn!("Dock badge setter unavailable");
               return None;
            }
            method_setImplementation(method, set_label)
         }
      }) else {
         return;
      };

      // SAFETY: on AppKit's main queue the application owns its Dock tile.
      // The original setter copies the autoreleased NSString before returning.
      unsafe {
         let app = send(class(c"NSApplication"), sel(c"sharedApplication"));
         let tile = send(app, sel(c"dockTile"));
         if tile.is_null() {
            return;
         }
         let current = text(send(tile, sel(c"badgeLabel")));
         let previous = OVERRIDE.take().filter(|badge| badge.tile == tile);
         let desired = if let Some(n) = count {
            OVERRIDE.set(Some(previous.unwrap_or_else(|| {
               NativeBadge {
                  tile,
                  label: current.clone(),
               }
            })));
            if n == 0 { String::new() } else { n.to_string() }
         } else {
            let Some(native) = previous else { return };
            native.label
         };
         if current != desired {
            let value = if desired.is_empty() {
               ptr::null_mut()
            } else {
               ns_string(&desired)
            };
            original(tile, selector, value);
         }
      }
   });
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn only_the_application_tile_defers_native_writes() {
      let mut app = 0_u8;
      let tile = std::ptr::from_mut(&mut app).cast();
      let mut badge = NativeBadge {
         tile,
         label: String::new(),
      };
      assert!(badge.capture(tile, || "19".into()));
      assert!(!badge.capture(ptr::null_mut(), || "window".into()));
      assert_eq!(badge.label, "19");
      assert!(badge.capture(tile, || "4".into()));
      assert_eq!(badge.label, "4");
      assert!(badge.capture(tile, String::new));
      assert_eq!(badge.label, "");
   }
}
