//! Voice channel join requests for `ui.hook-voice-join-requests`.
//!
//! Hooks the functions a sidebar voice channel click reaches before Discord
//! connects. They return `()` and own nothing, so skipping one cancels the
//! join, and they carry the channel id at `arg1` from 2.0 and at `arg4` before.

use std::{
   cell::Cell,
   sync::{
      Mutex,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicUsize,
         Ordering,
      },
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_sigs::locate::voice_join;

/// Detour slots; builds have one join function from 2.0 and two before.
const MAX_SLOTS: usize = 4;
/// Argument words each detour forwards.
const ARGS: usize = 6;

/// A join function, five or six arguments with the channel id at
/// [`CHANNEL_ARG`]. Forwarding six words to a five-argument join is safe.
type JoinFn = unsafe extern "C" fn(usize, usize, usize, usize, usize, usize);

static WASM_ACTIVE: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);
static SCOPED: AtomicBool = AtomicBool::new(false);
static CHANNEL_ARG: AtomicUsize = AtomicUsize::new(1);
static ORIG_JOINS: [OnceLock<JoinFn>; MAX_SLOTS] = [const { OnceLock::new() }; MAX_SLOTS];
static ORIG_SIDEBAR: OnceLock<JoinFn> = OnceLock::new();
/// Double-click arming window for interactive voice indicators when
/// `double-click-voice-channel` is active.
const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(500);
/// Short bypass window after a confirmed double-click on a voice indicator so
/// `double-click-voice-channel` does not reject the resulting navigation join.
const ALLOW_ONCE_WINDOW: Duration = Duration::from_secs(2);
static LAST_INDICATOR_CLICK: Mutex<Option<(u64, Instant)>> = Mutex::new(None);
static ALLOW_ONCE: Mutex<Option<(u64, Instant)>> = Mutex::new(None);

thread_local! {
   /// Nesting depth inside the sidebar voice-channel selection handler on the
   /// current thread. When [`SCOPED`] is true, only joins reached from inside
   /// that handler ask plugins, keeping Active Now, context menus, and DM
   /// "Join Call" single-click.
   static SIDEBAR_DEPTH: Cell<usize> = const { Cell::new(0) };
}

struct SidebarGuard;

impl SidebarGuard {
   fn enter() -> Self {
      SIDEBAR_DEPTH.with(|depth| depth.set(depth.get() + 1));
      Self
   }
}

impl Drop for SidebarGuard {
   fn drop(&mut self) {
      SIDEBAR_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
   }
}

/// Hooks the join functions from [`crate::prepare`], before Discord's threads
/// run.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::get("voice_join::voice_join", || voice_join::voice_join(ix)) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("voice join: {err}");
         return;
      },
   };
   if found.channel_arg >= ARGS || found.joins.len() > MAX_SLOTS {
      log::warn!(
         "voice join: {} joins with the channel at argument {} do not fit the detours",
         found.joins.len(),
         found.channel_arg
      );
      return;
   }
   CHANNEL_ARG.store(found.channel_arg, Ordering::Relaxed);

   let mut hooked = 0;
   for (slot, &addr) in found.joins.iter().enumerate() {
      // SAFETY: runs before Discord's threads, and each detour forwards six
      // argument words, at least as many as the join reads.
      if let Some(orig) =
         unsafe { crate::hook::<JoinFn>(image, addr, DETOURS[slot] as usize, "voice join") }
      {
         let _ = ORIG_JOINS[slot].set(orig);
         hooked += 1;
      }
   }
   if hooked != found.joins.len() {
      log::warn!(
         "voice join: hooked {hooked}/{} joins, leaving it off",
         found.joins.len()
      );
      return;
   }
   if let Some(addr) = found.sidebar {
      // SAFETY: runs before Discord's threads, and `sidebar_detour` forwards
      // six argument words to a void-returning entry verified by `check_arity`.
      if let Some(orig) = unsafe {
         crate::hook::<JoinFn>(
            image,
            addr,
            sidebar_detour as *const () as usize,
            "voice join sidebar",
         )
      } {
         let _ = ORIG_SIDEBAR.set(orig);
         SCOPED.store(true, Ordering::Release);
      } else {
         log::warn!("voice join: could not hook sidebar voice entry, scoping disabled");
      }
   }
   READY.store(true, Ordering::Release);
   if SCOPED.load(Ordering::Acquire) {
      log::info!("voice join: hooked {hooked} joins (sidebar-scoped)");
   } else {
      log::info!("voice join: hooked {hooked} joins");
   }
}

pub fn ready() -> bool {
   READY.load(Ordering::Acquire)
}

pub fn set_wasm_active(active: bool) {
   WASM_ACTIVE.store(active, Ordering::Release);
}

/// Whether a voice-join confirmation plugin (e.g. `double-click-voice-channel`)
/// is currently active.
pub fn wasm_active() -> bool {
   WASM_ACTIVE.load(Ordering::Acquire)
}

fn should_join_indicator(
   channel_id: u64,
   now: Instant,
   require_double_click: bool,
   last: &mut Option<(u64, Instant)>,
) -> bool {
   if !require_double_click {
      *last = None;
      return true;
   }
   if let Some((prev_channel, at)) = *last
      && prev_channel == channel_id
      && now.saturating_duration_since(at) <= DOUBLE_CLICK_WINDOW
   {
      *last = None;
      return true;
   }
   *last = Some((channel_id, now));
   false
}

fn consume_allow_once(channel_id: u64, now: Instant) -> bool {
   let mut guard = ALLOW_ONCE.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some((allowed_channel, until)) = *guard {
      if now <= until && allowed_channel == channel_id {
         *guard = None;
         return true;
      }
      if now > until {
         *guard = None;
      }
   }
   false
}

/// Handles a left-click on a voice-indicator icon: joins immediately on single
/// click, or requires a double-click within 500ms when
/// `double-click-voice-channel` is enabled.
pub fn join_from_indicator(guild_id: Option<u64>, channel_id: u64) {
   let now = Instant::now();
   let require_double = wasm_active();
   let confirmed = {
      let mut last = LAST_INDICATOR_CLICK
         .lock()
         .unwrap_or_else(PoisonError::into_inner);
      should_join_indicator(channel_id, now, require_double, &mut last)
   };
   if !confirmed {
      return;
   }
   if require_double {
      *ALLOW_ONCE.lock().unwrap_or_else(PoisonError::into_inner) =
         Some((channel_id, now + ALLOW_ONCE_WINDOW));
   }
   let url = guild_id.map_or_else(
      || format!("discord://-/channels/@me/{channel_id}"),
      |guild| format!("discord://-/channels/{guild}/{channel_id}"),
   );
   std::thread::spawn(move || {
      if let Err(err) = phoenix_ui_desktop::open_url(&url) {
         log::warn!("voice join: failed to open {url}: {err}");
      }
   });
}

const fn should_ask(wasm_active: bool, scoped: bool, sidebar_depth: usize) -> bool {
   wasm_active && (!scoped || sidebar_depth > 0)
}

fn allow(channel_id: u64) -> bool {
   if consume_allow_once(channel_id, Instant::now()) {
      return true;
   }
   if !should_ask(
      WASM_ACTIVE.load(Ordering::Acquire),
      SCOPED.load(Ordering::Acquire),
      SIDEBAR_DEPTH.with(Cell::get),
   ) {
      return true;
   }
   std::panic::catch_unwind(|| phoenix_runtime::wasm_voice_join(channel_id)).unwrap_or(true)
}

extern "C" fn sidebar_detour(a0: usize, a1: usize, a2: usize, a3: usize, a4: usize, a5: usize) {
   let original = *ORIG_SIDEBAR.wait();
   let _guard = SidebarGuard::enter();
   // SAFETY: the trampoline runs the sidebar voice selection handler with
   // Phoenix's arguments.
   unsafe { original(a0, a1, a2, a3, a4, a5) }
}

fn run_join(slot: usize, args: [usize; ARGS]) {
   let original = *ORIG_JOINS[slot].wait();
   let channel_id = args[CHANNEL_ARG.load(Ordering::Relaxed)] as u64;
   if !allow(channel_id) {
      return;
   }
   let [a0, a1, a2, a3, a4, a5] = args;
   // SAFETY: the trampoline runs the join with Phoenix's arguments.
   unsafe { original(a0, a1, a2, a3, a4, a5) }
}

macro_rules! detours {
   ($($join:ident => $slot:expr),+ $(,)?) => {
      $(
         extern "C" fn $join(a0: usize, a1: usize, a2: usize, a3: usize, a4: usize, a5: usize) {
            run_join($slot, [a0, a1, a2, a3, a4, a5]);
         }
      )+

      const DETOURS: [*const (); MAX_SLOTS] = [$($join as *const (),)+];
   };
}

detours! {
   join_0 => 0,
   join_1 => 1,
   join_2 => 2,
   join_3 => 3,
}

#[cfg(test)]
mod tests {
   use super::*;

   #[test]
   fn scoped_joins_only_ask_plugins_inside_sidebar_selection() {
      assert!(!should_ask(false, false, 0));
      assert!(!should_ask(false, true, 1));
      assert!(should_ask(true, false, 0));
      assert!(!should_ask(true, true, 0));
      assert!(should_ask(true, true, 1));
   }

   #[test]
   fn sidebar_guard_tracks_nesting_and_resets_on_unwind() {
      assert_eq!(SIDEBAR_DEPTH.with(Cell::get), 0);
      {
         let _outer = SidebarGuard::enter();
         assert_eq!(SIDEBAR_DEPTH.with(Cell::get), 1);
         let panicked = std::panic::catch_unwind(|| {
            let _inner = SidebarGuard::enter();
            assert_eq!(SIDEBAR_DEPTH.with(Cell::get), 2);
            panic!("boom");
         });
         assert!(panicked.is_err());
         assert_eq!(SIDEBAR_DEPTH.with(Cell::get), 1);
      }
      assert_eq!(SIDEBAR_DEPTH.with(Cell::get), 0);
   }

   #[test]
   fn indicator_respects_double_click_requirement() {
      let base = Instant::now();
      let mut last = None;
      assert!(should_join_indicator(100, base, false, &mut last));

      assert!(!should_join_indicator(100, base, true, &mut last));
      assert!(!should_join_indicator(
         200,
         base + Duration::from_millis(100),
         true,
         &mut last
      ));
      assert!(should_join_indicator(
         200,
         base + Duration::from_millis(300),
         true,
         &mut last
      ));
      assert!(!should_join_indicator(
         200,
         base + Duration::from_millis(350),
         true,
         &mut last
      ));
      assert!(!should_join_indicator(
         200,
         base + Duration::from_millis(950),
         true,
         &mut last
      ));
   }
}
