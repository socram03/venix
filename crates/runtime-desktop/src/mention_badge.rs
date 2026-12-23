//! Keep Discord's internal counters intact. The system icon is also rewritten
//! by Phoenix on new activity, even when the mention total hasn't changed.
#[cfg(windows)] mod taskbar;

use std::{
   sync::{
      Condvar,
      Mutex,
      PoisonError,
   },
   time::Duration,
};

use phoenix_runtime::store;
#[cfg(target_os = "macos")]
use phoenix_ui_desktop::mention_badge as display;
#[cfg(windows)] use taskbar::display;

pub fn enable(enabled: bool) {
   static STATE: Mutex<Worker> = Mutex::new(Worker {
      enabled: false,
      running: false,
   });
   static WAKE: Condvar = Condvar::new();

   fn run() {
      let mut shown = None;
      loop {
         let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
         if !state.enabled {
            if shown.is_some() {
               drop(state);
               display(None);
               shown = None;
               continue;
            }
            state.running = false;
            break;
         }
         drop(state);
         let count = phoenix_runtime::state()
            .and_then(|state| store::database(&state.files_dir()).ok())
            .and_then(|database| store::unread_mentions(&database).ok());
         // Keep filtering native Dock writes during cache reads and account
         // switches. Only releasing the last plugin should restore Discord.
         #[cfg(target_os = "macos")]
         let count = Some(count.unwrap_or_default());
         if count != shown || (cfg!(windows) && count.is_some()) {
            display(count);
            shown = count;
         }
         let state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
         drop(WAKE.wait_timeout_while(state, Duration::from_secs(2), |s| s.enabled));
      }
   }

   let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
   if enabled == state.enabled {
      return;
   }
   state.enabled = enabled;
   if state.running {
      WAKE.notify_one();
   } else if enabled {
      match std::thread::Builder::new()
         .name("mention-badge".into())
         .spawn(run)
      {
         Ok(_) => state.running = true,
         Err(error) => {
            state.enabled = false;
            drop(state);
            log::warn!("could not start mention badge: {error}");
         },
      }
   }
}

struct Worker {
   enabled: bool,
   running: bool,
}
