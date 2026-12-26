//! A 16px taskbar overlay. The notification-area tray icon is separate.

use std::{
   ffi::c_void,
   sync::{
      OnceLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
   },
};

use windows::{
   Win32::{
      Foundation::{
         E_UNEXPECTED,
         HWND,
         LPARAM,
         S_OK,
      },
      System::Com::{
         CLSCTX_INPROC_SERVER,
         COINIT_APARTMENTTHREADED,
         CoCreateInstance,
         CoInitializeEx,
         CoUninitialize,
      },
      UI::{
         Shell::{
            ITaskbarList3,
            ITaskbarList3_Vtbl,
            TaskbarList,
         },
         WindowsAndMessaging::{
            CreateIcon,
            DestroyIcon,
            EnumWindows,
            GetClassNameW,
            GetWindowThreadProcessId,
            HICON,
            IsWindowVisible,
         },
      },
   },
   core::{
      BOOL,
      HRESULT,
      Interface,
      PCWSTR,
      w,
   },
};

// Windows shares this COM method between the app's taskbar clients. Save
// the original before installing the filter so the worker can call it
// directly and other windows still use the native implementation.
type SetOverlay = unsafe extern "system" fn(*mut c_void, HWND, HICON, PCWSTR) -> HRESULT;

static ORIGINAL: OnceLock<SetOverlay> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);

fn is_discord_window(hwnd: HWND) -> bool {
   let mut pid = 0;
   let mut class = [0; 32];
   // SAFETY: the Win32 queries validate the window and fill local buffers.
   unsafe {
      GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
      if pid != std::process::id() {
         return false;
      }
      let len = GetClassNameW(hwnd, &mut class).cast_unsigned() as usize;
      class
         .get(..len)
         .is_some_and(|name| name.iter().copied().eq("Zed::Window".encode_utf16()))
   }
}

unsafe extern "system" fn native_overlay(
   this: *mut c_void,
   hwnd: HWND,
   icon: HICON,
   description: PCWSTR,
) -> HRESULT {
   if ACTIVE.load(Ordering::Acquire) && is_discord_window(hwnd) {
      return S_OK;
   }
   let Some(original) = ORIGINAL.get() else {
      return E_UNEXPECTED;
   };
   // SAFETY: forward the COM receiver and borrowed arguments unchanged.
   unsafe { original(this, hwnd, icon, description) }
}

/// Called only by the serial badge worker. Leave a pass-through in place
/// between activations so a call already in flight can always finish.
fn overlay_writer(taskbar: &ITaskbarList3) -> SetOverlay {
   let current = taskbar.vtable().SetOverlayIcon;
   let filter = native_overlay as SetOverlay;
   if std::ptr::fn_addr_eq(current, filter) {
      return ORIGINAL.get().copied().unwrap_or(current);
   }
   let original = *ORIGINAL.get_or_init(|| current);
   if !std::ptr::fn_addr_eq(current, original) {
      // A different COM implementation must use its own writer.
      return current;
   }
   // SAFETY: this live ITaskbarList3 has the SDK's pointer-aligned method
   // slot. Both targets implement its exact ABI and live in this process.
   let result = unsafe {
      let table = *taskbar.as_raw().cast::<*const ITaskbarList3_Vtbl>();
      let slot = &raw const (*table).SetOverlayIcon;
      phoenix_hook::image::swap_words(&[(slot as usize, filter as usize)])
   };
   if let Err(error) = result {
      log::warn!("taskbar badge filter unavailable, using periodic refresh: {error}");
   }
   original
}

pub fn display(count: Option<u32>) {
   // Even if COM fails on release, native writes must resume immediately.
   ACTIVE.store(count.is_some(), Ordering::Release);
   // SAFETY: this is the badge worker thread. Each successful COM
   // initialization is balanced after the taskbar interface and the local icon
   // have been freed.
   unsafe {
      if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
         return;
      }
      if let Err(error) = update(count.unwrap_or_default()) {
         log::debug!("taskbar badge unavailable: {error}");
      }
      CoUninitialize();
   }
}

fn update(count: u32) -> windows::core::Result<()> {
   // SAFETY: COM is initialized on this thread. EnumWindows is synchronous,
   // and SetOverlayIcon copies the icon before we destroy the caller's handle.
   unsafe {
      let taskbar: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
      taskbar.HrInit()?;
      let icon = if count == 0 {
         HICON::default()
      } else {
         let (mask, pixels) = raster(count);
         CreateIcon(None, 16, 16, 1, 32, mask.as_ptr(), pixels.as_ptr().cast())?
      };
      let overlay = Overlay {
         write: overlay_writer(&taskbar),
         taskbar,
         icon,
      };
      let result = EnumWindows(Some(apply), LPARAM(std::ptr::from_ref(&overlay) as isize));
      if !icon.is_invalid() {
         let _ = DestroyIcon(icon);
      }
      result
   }
}

struct Overlay {
   write:   SetOverlay,
   taskbar: ITaskbarList3,
   icon:    HICON,
}

unsafe extern "system" fn apply(hwnd: HWND, data: LPARAM) -> BOOL {
   // SAFETY: EnumWindows supplies a top-level window and update's borrowed
   // Overlay. The writer belongs to this taskbar and copies the live icon.
   unsafe {
      if IsWindowVisible(hwnd).as_bool() && is_discord_window(hwnd) {
         let overlay = &*(data.0 as *const Overlay);
         let _ = (overlay.write)(
            overlay.taskbar.as_raw(),
            hwnd,
            overlay.icon,
            w!("Unread mentions"),
         );
      }
   }
   BOOL(1)
}

/// Top-down BGRA pixels and matching 1-bit mask for `CreateIcon`.
fn raster(count: u32) -> ([u8; 32], [u32; 256]) {
   const DIGITS: [[u8; 5]; 10] = [
      [0, 0, 0, 0, 0],
      [2, 6, 2, 2, 7],
      [7, 1, 7, 4, 7],
      [7, 1, 7, 1, 7],
      [5, 5, 7, 1, 1],
      [7, 4, 7, 1, 7],
      [7, 4, 7, 5, 7],
      [7, 1, 2, 2, 2],
      [7, 5, 7, 5, 7],
      [7, 5, 7, 1, 7],
   ];
   let digit = DIGITS[count.min(9) as usize];
   let left = if count > 9 { 3 } else { 5 };
   let mut mask = [0xFF; 32];
   let mut pixels = [0; 256];
   for (i, pixel) in pixels.iter_mut().enumerate() {
      let (x, y) = (i % 16, i / 16);
      if x.abs_diff(7) * x.abs_diff(8) + y.abs_diff(7) * y.abs_diff(8) > 56 {
         continue;
      }
      mask[i / 8] &= !(0x80 >> (i % 8));
      let number = (left..left + 6).contains(&x)
         && (3..13).contains(&y)
         && digit[(y - 3) / 2] & (4 >> ((x - left) / 2)) != 0;
      let plus =
         count > 9 && ((x == 11 && (6..=10).contains(&y)) || (y == 8 && (9..=13).contains(&x)));
      *pixel = if number || plus {
         0xFFFF_FFFF
      } else {
         0xFFDA_373C
      };
   }
   (mask, pixels)
}

#[cfg(test)]
mod tests {
   use super::raster;

   #[test]
   fn one_has_its_wide_base_at_the_bottom_of_the_taskbar_icon() {
      let (mask, pixels) = raster(1);
      let white = |row: usize| {
         pixels[row * 16..row * 16 + 16]
            .iter()
            .filter(|&&p| p == u32::MAX)
            .count()
      };
      assert_eq!([3, 5, 7, 9, 11].map(white), [2, 4, 2, 2, 6]);
      for (i, pixel) in pixels.iter().enumerate() {
         assert_eq!(mask[i / 8] & (0x80 >> (i % 8)) != 0, *pixel == 0);
      }
   }
}
