//! A 16px taskbar overlay. The notification-area tray icon is separate.

use windows::{
   Win32::{
      Foundation::{
         HWND,
         LPARAM,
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
      w,
   },
};

pub fn display(count: Option<u32>) {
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
      let overlay = Overlay { taskbar, icon };
      let result = EnumWindows(Some(apply), LPARAM(std::ptr::from_ref(&overlay) as isize));
      if !icon.is_invalid() {
         let _ = DestroyIcon(icon);
      }
      result
   }
}

struct Overlay {
   taskbar: ITaskbarList3,
   icon:    HICON,
}

unsafe extern "system" fn apply(hwnd: HWND, data: LPARAM) -> BOOL {
   let mut pid = 0;
   let mut class = [0; 32];
   // SAFETY: EnumWindows supplies a top-level window and update's borrowed
   // Overlay for this callback. Only update this process's visible GPUI
   // windows.
   unsafe {
      GetWindowThreadProcessId(hwnd, Some(&raw mut pid));
      if pid == std::process::id() && IsWindowVisible(hwnd).as_bool() {
         let len = GetClassNameW(hwnd, &mut class).cast_unsigned() as usize;
         if class
            .get(..len)
            .is_some_and(|name| name.iter().copied().eq("Zed::Window".encode_utf16()))
         {
            let overlay = &*(data.0 as *const Overlay);
            let _ = overlay
               .taskbar
               .SetOverlayIcon(hwnd, overlay.icon, w!("Unread mentions"));
         }
      }
   }
   BOOL(1)
}

/// Bottom-up BGRA and a 1-bit transparency mask, with 9+ for larger counts.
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
      let (x, y) = (i % 16, 15 - i / 16);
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
