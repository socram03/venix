//! Synchronize layout and paint hooks for plugin decorations and diagnostics.
//! Hooks are installed and removed only on the UI thread.

/// A [`Hook`] whose detour hands its [`Call`] to `$run`.
#[cfg(not(all(windows, target_arch = "x86_64")))]
macro_rules! hook {
   ($what:literal, $run:expr) => {{
      unsafe extern "C-unwind" fn detour(
         x0: usize,
         x1: usize,
         x2: usize,
         x3: usize,
         x4: usize,
         x5: usize,
         x6: usize,
         x7: usize,
         d0: f64,
         d1: f64,
         d2: f64,
         d3: f64,
         d4: f64,
         d5: f64,
         d6: f64,
         d7: f64,
      ) -> usize {
         let call = $crate::elements::Call {
            x: [x0, x1, x2, x3, x4, x5, x6, x7],
            d: [d0, d1, d2, d3, d4, d5, d6, d7],
         };
         // SAFETY: Discord's own call of the hooked function.
         unsafe { $run(call) }
      }
      $crate::elements::Hook {
         what: $what,
         detour,
         original: std::sync::atomic::AtomicPtr::new(std::ptr::null_mut()),
         inline: std::sync::Mutex::new(None),
      }
   }};
}

/// A [`Hook`] whose detour hands its [`Call`] to `$run`, through
/// [`win64::enter`].
#[cfg(all(windows, target_arch = "x86_64"))]
macro_rules! hook {
   ($what:literal, $run:expr) => {{
      unsafe extern "C-unwind" fn run(call: &$crate::elements::Call) -> usize {
         // SAFETY: Discord's own call of the hooked function.
         unsafe { $run(*call) }
      }
      #[unsafe(naked)]
      unsafe extern "C" fn detour() {
         core::arch::naked_asm!(
            "lea rax, [rip + {run}]",
            "jmp {enter}",
            run = sym run,
            enter = sym $crate::elements::win64::enter,
         );
      }
      $crate::elements::Hook {
         what: $what,
         detour,
         original: std::sync::atomic::AtomicPtr::new(std::ptr::null_mut()),
         inline: std::sync::Mutex::new(None),
      }
   }};
}

#[cfg(x86_desktop)] mod gray;
mod layout;
#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
pub mod lens;
mod paint;
mod path;
#[cfg(all(windows, x86_desktop))] pub mod sharp;
#[cfg(all(windows, target_arch = "x86_64"))] mod win64;

use std::{
   cell::RefCell,
   collections::BTreeMap,
   ffi::c_void,
   panic::{
      self,
      AssertUnwindSafe,
   },
   ptr::NonNull,
   sync::{
      Mutex,
      Once,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicPtr,
         Ordering,
      },
   },
   time::Duration,
};

use phoenix_hook::{
   Hook as _,
   Inline,
   image::Image,
};
use phoenix_sigs::{
   index::Isa,
   locate::{
      elements::{
         ElementLayout,
         ElementStyles,
      },
      elements_target,
      gpui_layout::GpuiLayout,
      paint::Paints,
   },
};

use crate::notices;

/// What the hooks need from the binary, found in `install`.
struct Found {
   layout: ElementLayout,
   styles: ElementStyles,
   gpui:   &'static GpuiLayout,
   paints: Paints,
   names:  path::Names,
}

impl Found {
   /// The ID stack of `window`, unless it is null.
   ///
   /// # Safety
   /// `window` is null or the live `Window` Discord is laying out or painting
   /// in.
   unsafe fn stack(&self, window: usize) -> Option<path::Stack<'_>> {
      // SAFETY: forwarded from the caller.
      (window != 0).then(|| unsafe {
         path::Stack::of(window as *const u8, &self.layout.id_stack, &self.names)
      })?
   }
}

static FOUND: OnceLock<Found> = OnceLock::new();
/// Why element hooks are off for this run.
static OFF: Mutex<Option<String>> = Mutex::new(None);
/// Whether the debug shell is recording the IDs of the containers Discord
/// lays out.
static RECORDING: AtomicBool = AtomicBool::new(false);
/// The ID paths recorded, root first, with how many times each was laid out.
static SEEN: Mutex<BTreeMap<Vec<String>, u64>> = Mutex::new(BTreeMap::new());
/// How many paths a recording keeps: some IDs carry a number, such as a
/// message's.
const MOST_SEEN: usize = 4096;
/// The ID path the debug shell paints over, while one is set.
static LIT: Mutex<Option<Vec<String>>> = Mutex::new(None);
/// Whether `LIT` holds a path, so a layout checks it without the lock.
static LIGHTING: AtomicBool = AtomicBool::new(false);
/// A highlight changed since the last flush, which then redraws.
static LIT_CHANGED: AtomicBool = AtomicBool::new(false);
/// Whether the row's layout and paint hooks are installed.
static PADS: AtomicBool = AtomicBool::new(false);
thread_local! {
   static FLUSHED: RefCell<Flushed> = RefCell::default();
}

/// What a recording has seen, for the debug shell's `/themes/elements`.
#[derive(serde::Serialize)]
pub struct Recorded {
   /// Whether this build's containers can be hooked, as element hooks need.
   pub supported: bool,
   pub recording: bool,
   /// The ID path painted over, if any.
   pub lit:       Option<Vec<String>>,
   /// The ID of each container laid out with one, most often first.
   pub elements:  Vec<SeenId>,
}

#[derive(serde::Serialize)]
pub struct SeenId {
   pub id:    String,
   /// The IDs from the window's root down to it, its own last.
   pub path:  Vec<String>,
   /// How many times it was laid out while recording.
   pub count: u64,
}

/// Starts or stops recording the IDs of the containers Discord lays out,
/// forgetting what was recorded on `reset`. The hook goes in or out at the
/// next flush.
pub fn record(on: bool, reset: bool) -> Recorded {
   if reset {
      SEEN.lock().unwrap_or_else(PoisonError::into_inner).clear();
   }
   RECORDING.store(on, Ordering::Release);
   request_apply();
   recorded()
}

/// Paints over each container laid out at the ID path `lit`, root first, or
/// stops with none.
pub fn light(lit: Option<Vec<String>>) -> Recorded {
   let lit = lit.filter(|path| !path.is_empty());
   LIGHTING.store(lit.is_some(), Ordering::Release);
   *LIT.lock().unwrap_or_else(PoisonError::into_inner) = lit;
   LIT_CHANGED.store(true, Ordering::Release);
   request_apply();
   recorded()
}

/// What the recording has seen so far.
pub fn recorded() -> Recorded {
   let mut elements = SEEN
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter()
      .map(|(path, &count)| {
         SeenId {
            id: path.last().cloned().unwrap_or_default(),
            path: path.clone(),
            count,
         }
      })
      .collect::<Vec<_>>();
   elements.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.path.cmp(&b.path)));
   Recorded {
      supported: supported(),
      recording: RECORDING.load(Ordering::Acquire),
      lit: LIT.lock().unwrap_or_else(PoisonError::into_inner).clone(),
      elements,
   }
}

#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
fn lensing() -> bool {
   lens::wanted() && supported()
}

#[cfg(not(all(x86_desktop, any(windows, target_os = "linux"))))]
const fn lensing() -> bool {
   false
}

/// Whether the debug shell records or paints containers, which needs the
/// layout hook.
fn inspecting() -> bool {
   (RECORDING.load(Ordering::Acquire) || LIGHTING.load(Ordering::Acquire))
      && OFF.lock().unwrap_or_else(PoisonError::into_inner).is_none()
}

/// Whether this build's containers can be hooked.
pub fn supported() -> bool {
   FOUND.get().is_some() && OFF.lock().unwrap_or_else(PoisonError::into_inner).is_none()
}

/// Whether this build's pictures can be gray.
#[cfg_attr(
   not(x86_desktop),
   expect(clippy::missing_const_for_fn, reason = "x86 reads what it hooked")
)]
pub fn grays() -> bool {
   #[cfg(x86_desktop)]
   return supported() && gray::supported();
   #[cfg(not(x86_desktop))]
   false
}

#[cfg_attr(
   not(x86_desktop),
   expect(clippy::missing_const_for_fn, reason = "x86 reads what it hooked")
)]
fn graying() -> bool {
   #[cfg(x86_desktop)]
   return grays() && gray::wanted();
   #[cfg(not(x86_desktop))]
   false
}

pub fn pads_body() -> bool {
   PADS.load(Ordering::Acquire)
}

/// Whether the body's padding wants the layout hook.
fn padding() -> bool {
   crate::rail_row::held() && supported()
}

/// Counts one layout of a container at `path`, its own ID last, while
/// recording. Whether `path` is the one painted over.
fn seen(path: &[&[u8]]) -> bool {
   let lit = LIGHTING.load(Ordering::Acquire)
      && LIT
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .as_ref()
         .is_some_and(|lit| {
            lit.len() == path.len()
               && lit
                  .iter()
                  .zip(path)
                  .all(|(lit, name)| lit.as_bytes() == *name)
         });
   if RECORDING.load(Ordering::Acquire) {
      let path = path
         .iter()
         .map(|name| String::from_utf8_lossy(name).into_owned())
         .collect::<Vec<_>>();
      let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(count) = seen.get_mut(&path) {
         *count += 1;
      } else if seen.len() < MOST_SEEN {
         seen.insert(path, 1);
      }
   }
   lit
}

/// Locate the layout and paint functions needed for desktop decorations.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) -> Result<(), String> {
   if !elements_target(Isa::HOST, image.format) {
      *OFF.lock().unwrap_or_else(PoisonError::into_inner) =
         Some("element hooks need macOS on Apple silicon or x86-64 Linux or Windows".to_owned());
      return Ok(());
   }
   let found = (|| {
      let layout = crate::located::ELEMENT_LAYOUT.get(ix)?;
      Ok::<_, String>(Found {
         layout,
         styles: crate::located::ELEMENT_STYLES.get(ix)?,
         gpui: crate::gpui::layout().ok_or("GPUI layouts did not decode")?,
         paints: crate::located::ELEMENT_PAINTS.get(ix)?,
         names: path::Names::new(layout.names, image),
      })
   })();
   let found = found.and_then(|found| {
      let outside = found
         .targets()
         .into_iter()
         .find(|&target| !image.is_code(target));
      outside.map_or(Ok(found), |target| {
         Err(format!("{target:#x} is not in Discord's code"))
      })
   });
   let found = found.inspect_err(|err| off(err.clone()))?;
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   {
      crate::health::feature("gray_pictures", || gray::install(ix));
      crate::health::feature("image_lens", || lens::install(image, ix));
      #[cfg(windows)]
      crate::health::feature("sharp_pictures", || sharp::install(image, ix));
   }
   if found.paints.clips.is_none() {
      log::warn!("server row: no window content masks, its markers stay upright");
   }
   let _ = FOUND.set(found);
   Ok(())
}

impl Found {
   const fn targets(&self) -> [usize; 3] {
      [self.layout.div_layout, self.paints.image, self.paints.quad]
   }
}

/// Keep the order of `Found::targets`. On failure remove all three hooks.
fn sync() {
   let lens = lensing();
   let row = padding();
   let hooks = [
      (
         &layout::DIV,
         supported() && (inspecting() || crate::edits::clicking() || lens || row),
      ),
      (&paint::IMAGE_HOOK, graying() || lens),
      (&paint::QUAD_HOOK, lens || row),
   ];
   let Some(found) = FOUND.get() else {
      return;
   };
   let mut changed = Vec::new();
   for ((hook, wanted), target) in hooks.into_iter().zip(found.targets()) {
      match hook.set(target, wanted) {
         Ok(false) => {},
         Ok(true) => {
            let way = if wanted { "in" } else { "out" };
            changed.push(format!("{} {target:#x} {way}", hook.what));
         },
         Err(err) if wanted => {
            off(format!("{} did not hook: {err}", hook.what));
            return sync();
         },
         Err(err) => log::warn!("element hooks: {} did not come out: {err}", hook.what),
      }
   }
   PADS.store(padding(), Ordering::Release);
   if !changed.is_empty() {
      log::info!("element hooks: {}", changed.join(", "));
   }
}

/// Switches element hooks off for the rest of the run, at once on the UI
/// thread and everywhere at the next flush.
fn off(why: String) {
   let mut off = OFF.lock().unwrap_or_else(PoisonError::into_inner);
   if off.is_some() {
      return;
   }
   log::warn!("element hooks: off for this run: {why}");
   *off = Some(why);
   drop(off);
   PADS.store(false, Ordering::Release);
   request_apply();
}

fn tell(title: &'static str, body: String) {
   let _ = std::thread::Builder::new().spawn(move || {
      let notice = notices::Notice::plain("Sunbird", title, Some(&body));
      notices::show_when_ready(notice, Duration::from_secs(30));
   });
}

/// Runs a hook's own work, and switches element hooks off if it panics.
fn guard(what: &str, work: impl FnOnce()) {
   if panic::catch_unwind(AssertUnwindSafe(work)).is_err() {
      off(format!("a panic while {what}"));
   }
}

static PENDING: AtomicBool = AtomicBool::new(false);

pub fn request_apply() {
   PENDING.store(true, Ordering::Release);
   crate::modal::force_redraw();
}

/// Synchronize plugin layout hooks only on GPUI's render thread.
pub fn flush_pending() {
   if PENDING.swap(false, Ordering::AcqRel) {
      let result = panic::catch_unwind(|| FLUSHED.with_borrow_mut(Flushed::flush));
      match result {
         Ok(true) => crate::modal::force_redraw(),
         Ok(false) => {},
         Err(_) => off("panic during flush".to_owned()),
      }
   }
}

/// What the flush keeps from one to the next.
#[derive(Default)]
struct Flushed {
   /// Whether the hooks went in for the debug shell.
   recording: bool,
   /// Whether the image hook is needed for grayscale or the lens.
   images:    (bool, bool),
   /// Whether they went in for the body's padding.
   padding:   bool,
}

impl Flushed {
   fn flush(&mut self) -> bool {
      let why = OFF.lock().unwrap_or_else(PoisonError::into_inner).clone();
      if let Some(why) = &why
         && crate::rail_row::held()
      {
         static TOLD: Once = Once::new();
         TOLD.call_once(|| {
            tell(
               "Server row is off",
               format!("{why}. The servers stay at the side."),
            );
         });
      }
      let recording = inspecting() || crate::edits::clicking();
      let images = (graying(), lensing());
      let images_changed = std::mem::replace(&mut self.images, images) != images;
      let padding = padding();
      let padded = std::mem::replace(&mut self.padding, padding) != padding;
      let lit = LIT_CHANGED.swap(false, Ordering::AcqRel) || padded;
      if recording != self.recording || images_changed || padded {
         self.recording = recording;
         sync();
      }
      lit || images_changed
   }
}

/// Every register an argument can be in: the integer ones, then the float
/// ones whole.
#[cfg(not(all(windows, target_arch = "x86_64")))]
type PassFn = unsafe extern "C-unwind" fn(
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   usize,
   f64,
   f64,
   f64,
   f64,
   f64,
   f64,
   f64,
   f64,
) -> usize;
/// Called through [`win64::forward`], which fills every place.
#[cfg(all(windows, target_arch = "x86_64"))]
type PassFn = unsafe extern "C" fn();

const PLACES: usize = phoenix_sigs::locate::element_slots(Isa::HOST);

/// Win64 has four float registers, each standing for an argument's place.
const FLOATS: usize = if cfg!(all(windows, target_arch = "x86_64")) {
   4
} else {
   8
};

/// The registers of one call, so that a hook passes on whatever the function
/// takes, and not only what the hook reads: the first eight integer
/// arguments, or on Win64 the first nine places ([`win64`]), and the float
/// registers.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
struct Call {
   x: [usize; PLACES],
   d: [f64; FLOATS],
}

impl Call {
   /// Calls `target` with these registers.
   ///
   /// # Safety
   /// `target` takes the arguments this call holds.
   unsafe fn invoke(&self, target: PassFn) -> usize {
      #[cfg(all(windows, target_arch = "x86_64"))]
      // SAFETY: forwarded from the caller.
      return unsafe { win64::forward(target, self) };
      #[cfg(not(all(windows, target_arch = "x86_64")))]
      {
         let Self {
            x: [x0, x1, x2, x3, x4, x5, x6, x7],
            d: [d0, d1, d2, d3, d4, d5, d6, d7],
         } = *self;
         // SAFETY: forwarded from the caller.
         unsafe {
            target(
               x0, x1, x2, x3, x4, x5, x6, x7, d0, d1, d2, d3, d4, d5, d6, d7,
            )
         }
      }
   }
}

/// A layout or paint function hooked while its decoration is active.
struct Hook {
   what:     &'static str,
   detour:   PassFn,
   /// The entry that runs the original, which sunhook writes before the jump
   /// to the detour, and which stays for a detour still running after the
   /// hook comes out.
   original: AtomicPtr<c_void>,
   /// The hook while it is in.
   inline:   Mutex<Option<Inline>>,
}

impl Hook {
   /// Runs the original function.
   ///
   /// # Safety
   /// `call` is Discord's own call of it, or has the arguments it takes, and
   /// the hook went in.
   unsafe fn pass(&self, call: &Call) -> usize {
      let original = self.original.load(Ordering::Acquire);
      // SAFETY: an entry of the hooked function, which went in before its
      // detour could run.
      let original = unsafe { std::mem::transmute::<*mut c_void, PassFn>(original) };
      // SAFETY: forwarded from the caller.
      unsafe { call.invoke(original) }
   }

   /// Puts the hook on `target` in or takes it out: whether that changed it.
   fn set(&'static self, target: usize, wanted: bool) -> Result<bool, String> {
      let mut inline = self.inline.lock().unwrap_or_else(PoisonError::into_inner);
      let was = inline.is_some();
      match (inline.take(), wanted) {
         (Some(hook), true) => *inline = Some(hook),
         (None, false) => {},
         (None, true) => {
            let target = NonNull::new(target as *mut c_void).ok_or("no function")?;
            let detour = NonNull::new(self.detour as *mut c_void).ok_or("no detour")?;
            // SAFETY: `target` starts a function in Discord's code (`install`
            // checked) whose arguments the detour passes on, as `passes_on`
            // checked. Only Discord's UI thread runs the hooked functions,
            // and the flush that runs this is on it, so no thread is in the
            // first instructions sunhook rewrites. The UI thread can be
            // further inside one: a flush runs from a view's render, inside
            // the layout of the `Div`s around that view, which returns into
            // code left as it was.
            let hook = unsafe { Inline::attach_into(target, detour, &self.original) };
            *inline = Some(hook.map_err(|err| err.to_string())?);
         },
         (Some(hook), false) => {
            // SAFETY: as above, the UI thread is the only one in the hooked
            // function, and runs this. A detour it is still inside returns
            // through the trampoline it called, which sunhook frees 15 seconds
            // after the hook comes out, and `original` stays for it.
            unsafe { hook.detach() }.map_err(|err| err.to_string())?;
         },
      }
      drop(inline);
      Ok(was != wanted)
   }
}

#[cfg(test)]
static TEST_LOCK: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
   use std::sync::PoisonError;

   use super::{
      Call,
      TEST_LOCK,
   };

   #[test]
   fn a_recording_counts_each_path_most_often_first_up_to_its_limit_and_lights_one() {
      let _guard = TEST_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
      let clear = || {
         super::SEEN
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
      };
      clear();
      super::RECORDING.store(true, std::sync::atomic::Ordering::Release);
      let [chat, rail]: [&[&[u8]]; 2] = [&[b"app", b"chat"], &[b"app", b"rail"]];
      for path in [chat, rail, chat] {
         assert!(!super::seen(path));
      }
      let seen = super::recorded().elements;
      let ids = seen
         .iter()
         .map(|seen| (seen.id.as_str(), seen.path.join(" "), seen.count))
         .collect::<Vec<_>>();
      assert_eq!(ids, [
         ("chat", "app chat".to_owned(), 2),
         ("rail", "app rail".to_owned(), 1)
      ]);
      super::light(Some(vec!["app".to_owned(), "rail".to_owned()]));
      assert!(super::seen(rail) && !super::seen(chat) && !super::seen(&[b"rail"]));
      super::light(None);
      assert!(!super::seen(rail));
      for at in 0..super::MOST_SEEN {
         super::seen(&[format!("message-{at}").as_bytes()]);
      }
      assert_eq!(super::recorded().elements.len(), super::MOST_SEEN);
      super::RECORDING.store(false, std::sync::atomic::Ordering::Release);
      clear();
   }

   /// A panic in a hooked function unwinds through the hook to its caller,
   /// as Discord's Rust expects of a call.
   #[test]
   fn a_panic_unwinds_through_a_hook() {
      unsafe fn panics(_: Call) -> usize {
         panic!("in the hooked function");
      }
      let hook = hook!("panics", panics);
      let call = Call {
         x: [0; super::PLACES],
         d: [0.0; super::FLOATS],
      };
      // SAFETY: the detour reads nothing.
      let unwound = std::panic::catch_unwind(|| unsafe { call.invoke(hook.detour) });
      assert!(unwound.is_err());
   }
}
