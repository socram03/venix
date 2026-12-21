//! Native GPUI context menus (`phoenix.ui.addMessageAction` and
//! `add-menu-action`) for Desktop Phoenix.
//!
//! Hooks Discord's `MessageContextMenu` item builder (called by both the
//! right-click context menu and the `...` message action popover), reads
//! `message_id` and `channel_id` from the input before Discord consumes it,
//! and integrates each visible plugin `MenuItem::Action` directly into its
//! matching native menu section with a native `Rc<dyn Fn>` click callback.
//!
//! The menus on a person, a channel and a server reuse those item
//! constructors: only their builders differ, and each takes its target's id
//! by value, so there is no input struct to read. Since 101056 the server
//! menu is built from items of another type, whose rows get their click
//! handlers by string id ([`ItemMenu`]).

use std::{
   collections::{
      HashMap,
      VecDeque,
   },
   ffi::c_void,
   ptr,
   sync::{
      LazyLock,
      Mutex,
      OnceLock,
      PoisonError,
      RwLock,
      atomic::{
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   ChoiceSpec,
   IconSpec,
   MenuTarget,
   WasmAction,
   WasmTab,
};
use phoenix_sigs::{
   layout,
   locate::menu::{
      ItemMenu,
      MenuLayout,
      SubmenuLayout,
      icon_names,
   },
};

use crate::{
   double_click,
   gpui::{
      self,
      RcFnVtbl,
      Scratch,
      SharedString,
      VecPusher,
   },
};

/// `Vec<MenuItem>` in Discord's Rust ABI (`[cap, ptr, len]`).
#[repr(C)]
pub struct RawMenuVec {
   cap: usize,
   ptr: *mut c_void,
   len: usize,
}

type RawMenuItem = Scratch<{ layout::SCRATCH_CAP }>;

type BuildMenuFn = unsafe extern "C" fn(
   sret: *mut RawMenuVec,
   input: *const c_void,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut RawMenuVec;

/// The menu builders that take one id: `fn(sret, id, ..) -> Vec<MenuItem>`'s
/// own conversion. Eight arguments covers every one of them (the person menu
/// reads seven), and a detour that forwards fewer than its target reads hands
/// Discord stack garbage. On arm64 the sret thunks forward `x0` to `x6`, and
/// the person menu reads `x0` to `x5` on 100825.
type BuildTargetFn = unsafe extern "C" fn(
   sret: *mut c_void,
   id: u64,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void;

/// The step those builders end on, which reads the items they built.
type MenuRowsFn = unsafe extern "C" fn(
   sret: *mut c_void,
   items: *mut RawMenuVec,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void;

/// [`ItemMenu`]'s string type, `smol_str`'s 24 bytes.
type Text = [u64; 3];
type ItemNewFn =
   unsafe extern "C" fn(*mut RawMenuItem, *const u8, usize, *const Text) -> *mut RawMenuItem;
type TextFn = unsafe extern "C" fn(*mut Text, *const u8, usize) -> *mut Text;
/// `fn(out, handler, id) -> out`, with room for every argument it reads.
type ItemSelectFn = unsafe extern "C" fn(
   out: *mut [usize; 3],
   handler: *const c_void,
   id: *const u8,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut [usize; 3];

type PropsNewFn = unsafe extern "C" fn(*mut u8, *const SharedString, u8, u8) -> *mut u8;
type WithIdFn =
   unsafe extern "C" fn(*mut RawMenuItem, *mut RawMenuItem, *const u8, usize) -> *mut RawMenuItem;
type WithIconFn = unsafe extern "C" fn(*mut RawMenuItem, *mut RawMenuItem, u16) -> *mut RawMenuItem;
type WithColorFn = unsafe extern "C" fn(*mut RawMenuItem, *mut RawMenuItem, u8) -> *mut RawMenuItem;

struct MenuSymbols {
   /// x86's [`BuildMenuFn`]; arm64 keeps its own in `arm64::ORIG`.
   orig_build:        Option<BuildMenuFn>,
   msg_ptr_offset:    usize,
   msg_id_offset:     usize,
   channel_id_offset: usize,
   props_new:         PropsNewFn,
   with_id:           WithIdFn,
   with_icon:         WithIconFn,
   /// `None` on a build where it does not decode, where danger items keep the
   /// default color.
   with_color:        Option<WithColorFn>,
   vec_push:          VecPusher,
   /// `MenuItem::Separator`'s tag, `None` when arm64's push doesn't decode.
   separator_tag:     Option<u64>,
   layout:            MenuLayout,
   /// Where `with_id` keeps a short id inline, its length byte first.
   id_offset:         Option<usize>,
   /// Without it, plugin submenus show their items inline.
   submenu:           Option<SubmenuLayout>,
}

// SAFETY: function pointers and plain struct offsets into `Discord.exe`.
unsafe impl Send for MenuSymbols {}
unsafe impl Sync for MenuSymbols {}

static MENU_SYMS: OnceLock<MenuSymbols> = OnceLock::new();

/// Each detour's own original, stored right after the hook that made it: a
/// detour without one has nowhere to send the call.
static ROWS_ORIG: [OnceLock<MenuRowsFn>; 3] =
   [OnceLock::new(), OnceLock::new(), OnceLock::new()];
static TARGET_ORIG: [OnceLock<BuildTargetFn>; 3] =
   [OnceLock::new(), OnceLock::new(), OnceLock::new()];
static TARGET_ROWS_SLOT: [OnceLock<usize>; 3] =
   [OnceLock::new(), OnceLock::new(), OnceLock::new()];
/// Which argument after the return slot each builder takes its id in.
static TARGET_ID_ARG: [OnceLock<usize>; 3] = [OnceLock::new(), OnceLock::new(), OnceLock::new()];
static TARGET_ID_DEREF: [OnceLock<Option<usize>>; 3] =
   [OnceLock::new(), OnceLock::new(), OnceLock::new()];
/// The item type each rows step walks, when it isn't the message menu's.
static ROWS_ITEMS: [OnceLock<ItemMenu>; 3] = [OnceLock::new(), OnceLock::new(), OnceLock::new()];
static SELECT_ORIG: OnceLock<(ItemSelectFn, u64)> = OnceLock::new();
/// Inline id byte offset inside an [`ItemMenu`] row, probed once from `new`.
static ITEM_MENU_ID_OFFSET: OnceLock<Option<usize>> = OnceLock::new();
/// The id prefix of the rows [`append_item_rows`] adds, short enough that
/// `smol_str` keeps the whole id inline.
const ITEM_ID: &str = "sb-";

thread_local! {
   /// `(rows_slot, target)` of the menu currently being built. Only the
   /// matching rows step consumes it so another menu's step cannot steal it.
   static BUILDING: std::cell::Cell<Option<(usize, Target)>> = const { std::cell::Cell::new(None) };
}

/// Whether this build hooked the menu for `target`.
pub fn supports(target: MenuTarget) -> bool {
   match target {
      MenuTarget::Message => MENU_SYMS.get().is_some(),
      MenuTarget::User => TARGET_ORIG[0].get().is_some(),
      MenuTarget::Channel => TARGET_ORIG[1].get().is_some(),
      MenuTarget::Guild => TARGET_ORIG[2].get().is_some(),
   }
}

/// Whether at least one of the non-message context menus was hooked.
pub fn supports_target_menus() -> bool {
   TARGET_ORIG.iter().any(|slot| slot.get().is_some())
}

/// What a menu is on, which is what its rows act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
   Message { id: u64, channel: u64 },
   User(u64),
   Channel(u64),
   Guild(u64),
}

impl Target {
   const fn kind(self) -> MenuTarget {
      match self {
         Self::Message { .. } => MenuTarget::Message,
         Self::User(_) => MenuTarget::User,
         Self::Channel(_) => MenuTarget::Channel,
         Self::Guild(_) => MenuTarget::Guild,
      }
   }

   const fn id(self) -> u64 {
      match self {
         Self::Message { id, .. } | Self::User(id) | Self::Channel(id) | Self::Guild(id) => id,
      }
   }
}

/// One slot per [`MenuTarget`].
const KINDS: usize = 4;

const fn slot(kind: MenuTarget) -> usize {
   match kind {
      MenuTarget::Message => 0,
      MenuTarget::User => 1,
      MenuTarget::Channel => 2,
      MenuTarget::Guild => 3,
   }
}

/// Snapshot of one registered `phoenix.ui.addMessageAction` item, read on the
/// GPUI thread when a message context menu opens.
#[derive(Clone, Debug)]
pub struct ActionMeta {
   pub id:          u64,
   pub label:       String,
   pub icon:        Option<String>,
   pub danger:      bool,
   pub priority:    i32,
   pub has_visible: bool,
   /// The action whose submenu this one sits in.
   pub parent:      Option<u64>,
   pub owner:       Owner,
   /// Which menu it belongs in.
   pub kind:        MenuTarget,
}

// Mana only takes built-in icon IDs. Keep the mark in the display label so
// placement, callbacks and other users of the same Mana icon stay unchanged.
const VENIX_ICON: &str = "res://ic_venix";
const VENIX_PREFIX: &str = "𝙑\u{2002}";

impl ActionMeta {
   fn venix_mark(&self) -> bool {
      self.parent.is_none() && self.icon.as_deref() == Some(VENIX_ICON)
   }

   fn menu_label(&self) -> std::borrow::Cow<'_, str> {
      if self.venix_mark() {
         format!("{VENIX_PREFIX}{}", self.label).into()
      } else {
         self.label.as_str().into()
      }
   }
}

/// Only select the custom font for a complete, registered Venix menu label.
#[cfg(any(windows, test))]
fn marked_label(text: &[u16], actions: &[ActionMeta]) -> bool {
   actions.iter().any(|action| {
      action.venix_mark()
         && VENIX_PREFIX
            .encode_utf16()
            .chain(action.label.encode_utf16())
            .eq(text.iter().copied())
   })
}

#[cfg(windows)]
pub fn is_venix_label(text: &[u16]) -> bool {
   text.starts_with('𝙑'.encode_utf16(&mut [0; 2]))
      && JS_ACTIONS
         .try_read()
         .is_ok_and(|actions| marked_label(text, &actions))
}

/// Which engine runs an action.
#[derive(Clone, Copy, Debug)]
pub enum Owner {
   Js,
   /// Wasm action `action`, or its submenu row `child`.
   Wasm { action: u64, child: Option<u32> },
   /// Wasm profile tab `tab`, opened for the message's author.
   Tab(u64),
}

static ACTIVE_COUNT: [AtomicUsize; KINDS] = [
   AtomicUsize::new(0),
   AtomicUsize::new(0),
   AtomicUsize::new(0),
   AtomicUsize::new(0),
];

/// How many rows a menu of this kind would draw.
fn active(kind: MenuTarget) -> usize {
   ACTIVE_COUNT[slot(kind)].load(Ordering::Acquire)
}
static ACTIONS: LazyLock<RwLock<Vec<ActionMeta>>> = LazyLock::new(|| RwLock::new(Vec::new()));
static JS_ACTIONS: RwLock<Vec<ActionMeta>> = RwLock::new(Vec::new());
static WASM_ACTIONS: RwLock<Vec<ActionMeta>> = RwLock::new(Vec::new());

/// Maps an opaque click token stored inside `RcInner::action_id` to the
/// `(action_id, message_id, channel_id)` to invoke when the user clicks it.
#[derive(Clone, Copy)]
struct PendingClick {
   action: u64,
   target: Target,
}

const MAX_PENDING_CLICKS: usize = 512;

struct ClickTable<T = PendingClick> {
   order: VecDeque<u64>,
   map:   HashMap<u64, T>,
}

impl<T> ClickTable<T> {
   /// Keeps `value` under a fresh token, forgetting the oldest past
   /// [`MAX_PENDING_CLICKS`].
   fn insert(&mut self, value: T) -> u64 {
      let token = NEXT_CLICK_TOKEN.fetch_add(1, Ordering::Relaxed);
      while self.order.len() >= MAX_PENDING_CLICKS {
         if let Some(old) = self.order.pop_front() {
            self.map.remove(&old);
         }
      }
      self.order.push_back(token);
      self.map.insert(token, value);
      token
   }
}

static NEXT_CLICK_TOKEN: AtomicU64 = AtomicU64::new(1);
static CLICKS: LazyLock<Mutex<ClickTable>> = LazyLock::new(|| {
   Mutex::new(ClickTable {
      order: VecDeque::new(),
      map:   HashMap::new(),
   })
});
static WORKER_TX: OnceLock<mpsc::Sender<PendingClick>> = OnceLock::new();

/// A plugin submenu's children, found again when its builder runs.
#[derive(Clone, Copy)]
struct PendingSubmenu {
   parent: u64,
   target: Target,
}

static SUBMENUS: LazyLock<Mutex<ClickTable<PendingSubmenu>>> = LazyLock::new(|| {
   Mutex::new(ClickTable {
      order: VecDeque::new(),
      map:   HashMap::new(),
   })
});

/// Plugin submenus' builder vtable, entering [`build_submenu`] through an
/// `sret_callee` thunk on arm64.
static SUBMENU_VTBL: OnceLock<RcFnVtbl> = OnceLock::new();

static MENU_ACTION_VTBL: RcFnVtbl = RcFnVtbl {
   drop_in_place: ptr::null(),
   size:          size_of::<u64>(),
   align:         align_of::<u64>(),
   call_once:     menu_action_callback as *const c_void,
   call_mut:      menu_action_callback as *const c_void,
   call:          menu_action_callback as *const c_void,
   extra:         ptr::null(),
};

/// Updates the menu-thread snapshot of registered `addMessageAction` entries.
pub fn sync_actions(items: Vec<ActionMeta>) {
   if let Ok(mut guard) = JS_ACTIONS.write() {
      *guard = items;
   }
   merge();
}

/// Adds wasm action `action`'s row and submenu rows.
pub fn wasm_added(action: &WasmAction) {
   // Clear of JS actions' ids, which count up from 1.
   static NEXT: AtomicU64 = AtomicU64::new(1 << 48);
   let meta = |choice: &ChoiceSpec, parent: Option<u64>, child| {
      ActionMeta {
         id: NEXT.fetch_add(1, Ordering::Relaxed),
         label: choice.label.clone(),
         icon: match &choice.icon {
            Some(IconSpec::Mana(name)) => Some(name.clone()),
            Some(IconSpec::Svg(_) | IconSpec::Url(_)) | None => None,
         },
         danger: choice.danger,
         priority: action.priority,
         has_visible: action.conditional && parent.is_none(),
         parent,
         owner: Owner::Wasm {
            action: action.id,
            child,
         },
         kind: action.target,
      }
   };
   let row = meta(&action.row, None, None);
   let parent = row.id;
   let rows = std::iter::once(row).chain(
      action
         .children
         .iter()
         .zip(0..)
         .map(|(child, index)| meta(child, Some(parent), Some(index))),
   );
   if let Ok(mut guard) = WASM_ACTIONS.write() {
      guard.extend(rows);
   }
   merge();
}

/// Wasm profile tab `tab` as a row that opens it for the message's author.
pub fn tab_added(tab: &WasmTab) {
   static NEXT: AtomicU64 = AtomicU64::new(1 << 56);
   let row = ActionMeta {
      id:          NEXT.fetch_add(1, Ordering::Relaxed),
      label:       tab.title.clone(),
      icon:        None,
      danger:      false,
      priority:    tab.priority,
      has_visible: false,
      parent:      None,
      owner:       Owner::Tab(tab.id),
      kind:        MenuTarget::Message,
   };
   if let Ok(mut guard) = WASM_ACTIONS.write() {
      guard.push(row);
   }
   merge();
}

pub fn tab_removed(tab: u64) {
   if let Ok(mut guard) = WASM_ACTIONS.write() {
      guard.retain(|meta| !matches!(meta.owner, Owner::Tab(id) if id == tab));
   }
   merge();
}

/// The author of the message in `json`, as Phoenix serialized it.
fn author_of(json: &str) -> Option<u64> {
   #[derive(serde::Deserialize)]
   struct Author {
      id: String,
   }

   #[derive(serde::Deserialize)]
   struct Message {
      author: Option<Author>,
   }

   serde_json::from_str::<Message>(json).ok()?.author?.id.parse().ok()
}

pub fn wasm_removed(action: u64) {
   if let Ok(mut guard) = WASM_ACTIONS.write() {
      guard.retain(|meta| !matches!(meta.owner, Owner::Wasm { action: id, .. } if id == action));
   }
   merge();
}

/// Rebuilds the menu's snapshot from both engines' actions.
fn merge() {
   let mut items = [&JS_ACTIONS, &WASM_ACTIONS]
      .iter()
      .filter_map(|list| list.read().ok().map(|list| list.clone()))
      .flatten()
      .collect::<Vec<_>>();
   items.sort_by_key(|item| (item.priority, item.id));
   let mut counts = [0_usize; KINDS];
   for item in &items {
      counts[slot(item.kind)] += 1;
   }
   let len = items.len();
   if let Ok(mut guard) = ACTIONS.write() {
      *guard = items;
   }
   for (count, held) in counts.into_iter().zip(&ACTIVE_COUNT) {
      held.store(count, Ordering::Release);
   }
   // A row that just came or went is answered for again rather than from the
   // list it was registered with.
   ASKED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clear();
   LABELS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .clear();
   if len > 0 {
      ensure_worker();
   }
}

fn ensure_worker() -> &'static mpsc::Sender<PendingClick> {
   WORKER_TX.get_or_init(|| {
      let (tx, rx) = mpsc::channel::<PendingClick>();
      let _ = std::thread::Builder::new()
         .name("sunbird-msg-act".to_owned())
         .spawn(move || {
            while let Ok(click) = rx.recv() {
               let owner = ACTIONS.read().ok().and_then(|actions| {
                  Some(actions.iter().find(|meta| meta.id == click.action)?.owner)
               });
               let message = match click.target {
                  Target::Message { id, channel } => Some((id, channel)),
                  Target::User(_) | Target::Channel(_) | Target::Guild(_) => None,
               };
               match (owner, message) {
                  (Some(Owner::Wasm { action, child }), Some((id, channel))) => {
                     phoenix_runtime::wasm_action_press(
                        action,
                        child,
                        &message_json(id, channel),
                     );
                  },
                  (Some(Owner::Wasm { action, child }), None) => {
                     phoenix_runtime::wasm_menu_press(
                        action,
                        child,
                        click.target.kind(),
                        click.target.id(),
                     );
                  },
                  (Some(Owner::Tab(tab)), Some((id, channel))) => {
                     match author_of(&message_json(id, channel)) {
                        Some(user) => phoenix_runtime::wasm_tab_opened(tab, user),
                        None => phoenix_ui_desktop::toast("This message has no author to show"),
                     }
                  },
                  (Some(Owner::Js), Some((id, channel))) => {
                     if let Some(engine) = phoenix_runtime::engine() {
                        crate::js::ui::invoke_message_action(&engine, click.action, id, channel);
                     }
                  },
                  (Some(Owner::Js), None) => {
                     if let Some(engine) = phoenix_runtime::engine() {
                        crate::js::ui::invoke_menu_action(
                           &engine,
                           click.action,
                           click.target.kind(),
                           click.target.id(),
                        );
                     }
                  },
                  // A profile tab's row is registered for the message menu
                  // alone, so its press arrives with a message or not at all.
                  (Some(Owner::Tab(_)), None) | (None, _) => {},
               }
               // A press can change the state a row's label and visibility read
               // from, so drop cached answers for this target immediately.
               let on = click.target.id();
               LABELS
                  .lock()
                  .unwrap_or_else(PoisonError::into_inner)
                  .invalidate_target(on);
               ASKED
                  .lock()
                  .unwrap_or_else(PoisonError::into_inner)
                  .invalidate_target(on);
            }
         });
      tx
   })
}

fn register_click(click: PendingClick) -> u64 {
   CLICKS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(click)
}

unsafe extern "C" fn menu_action_callback(
   data: *const u64,
   _event: *const c_void,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if data.is_null() {
      return;
   }
   // SAFETY: `data` points to `RcInner::action_id` allocated by `alloc_rc_u64`.
   let token = unsafe { ptr::read_unaligned(data) };
   let click = CLICKS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .map
      .get(&token)
      .copied();
   if let Some(click) = click {
      let _ = ensure_worker().send(click);
   }
}

/// Message `message_id` as the menu or Phoenix's cache has it, or only its
/// ids when neither does.
fn message_json(message_id: u64, channel_id: u64) -> String {
   menu_message(message_id)
      .or_else(|| crate::rows::json(message_id).map(|json| json.to_string()))
      .unwrap_or_else(|| {
         #[derive(serde::Serialize)]
         struct Ids {
            id:         String,
            channel_id: String,
         }
         serde_json::to_string(&Ids {
            id:         message_id.to_string(),
            channel_id: channel_id.to_string(),
         })
         .unwrap_or_default()
      })
}

/// Mana's icon names in id order, from [`icon_names`].
static ICON_NAMES: OnceLock<Vec<String>> = OnceLock::new();

/// `icon`'s name in the running build's Mana set, as [`map_icon`] reads it.
pub fn mana_name(icon: &str) -> Option<&'static str> {
   let id = map_icon(Some(icon))?;
   ICON_NAMES.get()?.get(usize::from(id)).map(String::as_str)
}

/// A plugin's icon as a Mana icon id: `res://ic_mana_angle_brackets` is
/// `AngleBrackets`. Without an icon, the puzzle piece mobile shows too.
pub fn map_icon(icon: Option<&str>) -> Option<u16> {
   let Some(names) = ICON_NAMES.get() else {
      return legacy_icon(icon?);
   };
   let id = |name: &str| {
      names
         .binary_search_by(|probe| probe.as_str().cmp(name))
         .ok()
         .and_then(|at| u16::try_from(at).ok())
   };
   let Some(icon) = icon else {
      return id("PuzzlePiecePlus");
   };
   let snake = icon.rsplit('/').next().unwrap_or(icon);
   let snake = snake.strip_prefix("ic_mana_").unwrap_or(snake);
   let camel: String = snake
      .split('_')
      .map(|word| {
         let mut chars = word.chars();
         chars.next().map_or_else(String::new, |first| {
            first.to_ascii_uppercase().to_string() + chars.as_str()
         })
      })
      .collect();
   id(&camel)
      .or_else(|| id(alias(snake)?))
      .or_else(|| id("PuzzlePiecePlus"))
}

/// The icon Mana names differently from mobile's drawable.
fn alias(icon: &str) -> Option<&'static str> {
   if icon.contains("delete") || icon.contains("trash") {
      Some("Trash")
   } else if icon.contains("copy_id") {
      Some("Id")
   } else if icon.contains("link") {
      Some("Link")
   } else if icon.contains("copy") || icon.contains("code") {
      Some("Copy")
   } else {
      None
   }
}

/// Mana icon ids seen on 2026-11 Windows builds, for a build whose icon table
/// isn't found.
fn legacy_icon(icon: &str) -> Option<u16> {
   if icon.contains("delete") || icon.contains("trash") {
      Some(0x280)
   } else if icon.contains("copy_id") || icon.contains("id") {
      Some(0x15B)
   } else if icon.contains("link") {
      Some(0x177)
   } else if icon.contains("copy") || icon.contains("angle_brackets") || icon.contains("code") {
      Some(0x099)
   } else {
      None
   }
}

/// Locates and hooks `MessageContextMenu` from `DllMain`.
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("menu::icon_names", || icon_names(image)) {
      Ok(names) => {
         let _ = ICON_NAMES.set(names);
      },
      Err(err) => log::warn!("desktop context menu: {err}, menu icons from the built-in list"),
   }
   if !crate::X86_CODE {
      #[cfg(arm64_desktop)]
      arm64::install(image, ix);
      return;
   }
   let menu = match crate::located::MESSAGE_CONTEXT_MENU.get(ix) {
      Ok(menu) => menu,
      Err(err) => {
         log::warn!("desktop context menu: {err}, skipping");
         return;
      },
   };

   // SAFETY: runs from `prepare` before Discord threads execute;
   // `build_context_menu_detour` matches `MessageContextMenu`'s 8-arg sret ABI.
   let Some(orig_build) = (unsafe {
      crate::hook::<BuildMenuFn>(
         image,
         menu.build_fn,
         build_context_menu_detour as *const () as usize,
         "desktop context menu: hook failed",
      )
   }) else {
      return;
   };

   // SAFETY: every address was validated by `menu::message_context_menu`.
   let syms = unsafe {
      MenuSymbols {
         orig_build:        Some(orig_build),
         msg_ptr_offset:    menu.message,
         msg_id_offset:     menu.message_id_offset,
         channel_id_offset: menu.message_channel_offset,
         props_new:         std::mem::transmute::<usize, PropsNewFn>(menu.props_new),
         with_id:           std::mem::transmute::<usize, WithIdFn>(menu.with_id),
         with_icon:         std::mem::transmute::<usize, WithIconFn>(menu.with_icon),
         with_color:        menu
            .with_color
            .map(|func| std::mem::transmute::<usize, WithColorFn>(func)),
         vec_push:          VecPusher::new(menu.vec_push),
         separator_tag:     Some(layout::MENU_ITEM_SEPARATOR_TAG),
         layout:            menu.layout,
         id_offset:         None,
         submenu:           submenu(ix),
      }
   };
   let syms = MenuSymbols {
      id_offset: inline_id_offset(&syms),
      ..syms
   };
   let _ = MENU_SYMS.set(syms);
   log::info!(
      "desktop context menu: hooked MessageContextMenu @ {:#x} (msg +{:#x}, id +{:#x}, ch +{:#x}) \
       {:x?}",
      menu.build_fn,
      menu.message,
      menu.message_id_offset,
      menu.message_channel_offset,
      menu.layout,
   );
   install_target_menus(image, ix);
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn build_context_menu_detour(
   sret: *mut RawMenuVec,
   input: *const c_void,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut RawMenuVec {
   let Some(syms) = MENU_SYMS.get() else {
      return sret;
   };

   // Read `message_id` and `channel_id` BEFORE calling `orig_build`, because
   // `MessageContextMenu` takes `input` by value and drops it before returning.
   let wanted = active(MenuTarget::Message) > 0 || double_click::pending();
   let (message_id, channel_id) = if wanted && !input.is_null() {
      // SAFETY: `input` is a live `MessageContextMenuInput`; offsets were
      // decoded from `MessageContextMenu` and its permission check callee.
      unsafe {
         let bytes = input.cast::<u8>();
         let mid = bytes.add(syms.msg_id_offset).cast::<u64>().read_unaligned();
         let msg_ptr = bytes
            .add(syms.msg_ptr_offset)
            .cast::<*const u8>()
            .read_unaligned();
         let cid = if msg_ptr.is_null() {
            0
         } else {
            remember_message(msg_ptr, mid);
            msg_ptr
               .add(syms.channel_id_offset)
               .cast::<u64>()
               .read_unaligned()
         };
         (mid, cid)
      }
   } else {
      (0, 0)
   };

   let Some(orig_build) = syms.orig_build else {
      return sret;
   };
   // SAFETY: forwards all arguments verbatim to the original menu builder.
   let out = unsafe { orig_build(sret, input, a2, a3, s0, s1, s2, s3) };

   if !sret.is_null()
      && let Some(press) = double_click::take_press(message_id)
      && std::panic::catch_unwind(|| press_item(syms, sret, &press.item, press.window, press.app))
         .unwrap_or(false)
   {
      double_click::pressed(message_id);
      return out;
   }
   if !sret.is_null() && double_click::hidden(message_id) {
      // SAFETY: `sret` is the builder's `Vec<MenuItem>`; see `press_item`.
      unsafe { (*sret).len = 0 };
      return out;
   }

   if message_id == 0 || sret.is_null() || active(MenuTarget::Message) == 0 {
      return out;
   }

   let _ = std::panic::catch_unwind(|| {
      append_plugin_actions(syms, sret, Target::Message {
         id:      message_id,
         channel: channel_id,
      });
   });
   out
}

/// Hooks the menus on a person, a channel and a server, which need the
/// message menu's item constructors, so this runs after them.
fn install_target_menus(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let menus = match crate::located::TARGET_MENUS.get(ix) {
      Ok(menus) => menus,
      Err(err) => {
         log::warn!("desktop context menu: {err}, no rows on people or channels");
         return;
      },
   };
   let menus = [
      ("person", &menus.user),
      ("channel", &menus.channel),
      ("server", &menus.guild),
   ]
   .map(|(what, menu)| {
      menu
         .as_ref()
         .inspect_err(|err| log::warn!("desktop context menu: no rows on the {what} menu: {err}"))
         .ok()
         .map(|menu| (what, *menu))
   });
   // The rows steps come first: without one a builder's detour has nothing to
   // append to. Windows shares one or two steps across the three menus while
   // Linux can compile one per menu, and ShadowHook refuses a second hook on
   // one address, so each distinct step is hooked once.
   let mut unique = menus.iter().flatten().map(|(_, menu)| menu.rows).collect::<Vec<_>>();
   unique.sort_unstable();
   unique.dedup();
   let row_detours = [
      rows_detour::<0> as *const () as usize,
      rows_detour::<1> as *const () as usize,
      rows_detour::<2> as *const () as usize,
   ];
   let mut hooked_rows = Vec::with_capacity(unique.len());
   let items_of = |step: usize| {
      menus
         .iter()
         .flatten()
         .find(|(_, menu)| menu.rows == step)
         .and_then(|(_, menu)| menu.items)
   };
   for (slot, &step) in unique.iter().enumerate() {
      if let Some(items) = items_of(step) {
         let (Ok(new), Ok(text)) = (crate::sret_wrap(items.new), crate::sret_wrap(items.text))
         else {
            continue;
         };
         if !hook_select(image, &items) {
            continue;
         }
         let _ = ROWS_ITEMS[slot].set(ItemMenu { new, text, ..items });
      }
      // SAFETY: runs from `prepare` before Discord threads execute; the detour
      // matches the step's sret ABI and forwards every argument.
      if let Some(rows) = unsafe {
         crate::hook_sret::<MenuRowsFn>(
            image,
            step,
            row_detours[slot],
            "desktop context menu: menu rows hook failed",
         )
      } {
         let _ = ROWS_ORIG[slot].set(rows);
         hooked_rows.push((step, slot));
      }
   }
   let builder_detours = [
      target_detour::<0> as *const () as usize,
      target_detour::<1> as *const () as usize,
      target_detour::<2> as *const () as usize,
   ];
   for (kind_idx, menu) in menus.into_iter().enumerate() {
      let Some((what, menu)) = menu else {
         continue;
      };
      let Some(&(_, rows_slot)) = hooked_rows.iter().find(|&&(addr, _)| addr == menu.rows) else {
         continue;
      };
      // SAFETY: as above; each builder takes its target's id by value in the
      // first argument after the return slot, which `menu::target_menus`
      // checked, and the detour forwards all eight.
      if let Some(build_fn) = unsafe {
         crate::hook_sret::<BuildTargetFn>(
            image,
            menu.build,
            builder_detours[kind_idx],
            &format!("desktop context menu: {what} menu hook failed"),
         )
      } {
         let _ = TARGET_ROWS_SLOT[kind_idx].set(rows_slot);
         let _ = TARGET_ID_ARG[kind_idx].set(menu.id_arg);
         let _ = TARGET_ID_DEREF[kind_idx].set(menu.id_deref);
         let _ = TARGET_ORIG[kind_idx].set(build_fn);
         log::info!("desktop context menu: hooked the {what} menu @ {:#x}", menu.build);
      }
   }
}

/// Hooks the handler [`ItemMenu`] rows get their clicks from, once.
fn hook_select(image: &Image<'static>, items: &ItemMenu) -> bool {
   if SELECT_ORIG.get().is_some() {
      return true;
   }
   // SAFETY: runs from `prepare` before Discord threads execute; the detour
   // forwards every argument the handler reads.
   let Some(select) = (unsafe {
      crate::hook_sret::<ItemSelectFn>(
         image,
         items.select,
         select_detour as *const () as usize,
         "desktop context menu: server menu click hook failed",
      )
   }) else {
      return false;
   };
   SELECT_ORIG.set((select, items.action_tag)).is_ok()
}

unsafe extern "C" fn target_detour<const KIND: usize>(
   sret: *mut c_void,
   a1: u64,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void {
   let (Some(&build), Some(&rows_slot)) = (TARGET_ORIG[KIND].get(), TARGET_ROWS_SLOT[KIND].get())
   else {
      return sret;
   };
   let raw = match TARGET_ID_ARG[KIND].get() {
      Some(1) => a2 as u64,
      Some(2) => a3 as u64,
      Some(3) => s0,
      Some(4) => s1,
      Some(5) => s2,
      Some(6) => s3,
      _ => a1,
   };
   let id = match TARGET_ID_DEREF[KIND].get().copied().flatten() {
      Some(off) => {
         let Some(addr) = usize::try_from(raw).ok().and_then(|base| base.checked_add(off)) else {
            // SAFETY: forwards all arguments verbatim to the original builder.
            return unsafe { build(sret, a1, a2, a3, s0, s1, s2, s3) };
         };
         let Some(bytes) = <crate::os::Os as crate::os::DesktopOs>::read_memory(addr, 8) else {
            // SAFETY: forwards all arguments verbatim to the original builder.
            return unsafe { build(sret, a1, a2, a3, s0, s1, s2, s3) };
         };
         let Ok(arr) = <[u8; 8]>::try_from(bytes.as_slice()) else {
            // SAFETY: forwards all arguments verbatim to the original builder.
            return unsafe { build(sret, a1, a2, a3, s0, s1, s2, s3) };
         };
         u64::from_ne_bytes(arr)
      },
      None => raw,
   };
   let target = match KIND {
      0 => Target::User(id),
      1 => Target::Channel(id),
      _ => Target::Guild(id),
   };
   let held = BUILDING.replace((active(target.kind()) > 0).then_some((rows_slot, target)));
   // SAFETY: forwards all arguments verbatim to the original builder.
   let out = unsafe { build(sret, a1, a2, a3, s0, s1, s2, s3) };
   BUILDING.set(held);
   out
}

/// Appends the plugin rows to the items a builder just finished, which is the
/// last moment they are still a `Vec<MenuItem>`.
unsafe extern "C" fn rows_detour<const SLOT: usize>(
   sret: *mut c_void,
   items: *mut RawMenuVec,
   a2: usize,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut c_void {
   let Some(&rows) = ROWS_ORIG[SLOT].get() else {
      return sret;
   };
   if !items.is_null()
      && let Some((expected, target)) = BUILDING.get()
      && expected == SLOT
   {
      BUILDING.set(None);
      if let Some(layout) = ROWS_ITEMS[SLOT].get() {
         let _ = std::panic::catch_unwind(|| {
            append_item_rows(layout, items, target);
         });
      } else if let Some(menu) = MENU_SYMS.get() {
         let _ = std::panic::catch_unwind(|| {
            append_plugin_actions(menu, items, target);
         });
      }
   }
   // SAFETY: forwards all arguments verbatim to the original rows step.
   unsafe { rows(sret, items, a2, a3, s0, s1, s2, s3) }
}

/// The JSON of the message the last menu opened on, read from Discord's memory
/// while the menu's input still holds it.
static MENU_MESSAGE: Mutex<Option<(u64, std::time::Instant, String)>> = Mutex::new(None);
/// GPUI rebuilds an open menu every frame, so its message is serialized again
/// only past this age, which still catches an edit before the next menu.
const MENU_MESSAGE_FRESH: std::time::Duration = std::time::Duration::from_millis(500);

/// Serializes the message at `message` for the menu built for it.
///
/// # Safety
///
/// `message` points to the live `Message` the menu is built for.
unsafe fn remember_message(message: *const u8, id: u64) {
   if MENU_MESSAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|(held, at, _)| *held == id && at.elapsed() < MENU_MESSAGE_FRESH)
   {
      return;
   }
   // SAFETY: the caller's `message` is live for this call.
   if let Some(json) = unsafe { crate::message::json(message, id) } {
      *MENU_MESSAGE.lock().unwrap_or_else(PoisonError::into_inner) =
         Some((id, std::time::Instant::now(), json));
   }
}

/// The JSON of message `id`, when the last menu was opened on it.
pub fn menu_message(id: u64) -> Option<String> {
   MENU_MESSAGE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .filter(|(held, ..)| *held == id)
      .map(|(.., json)| json.clone())
}

/// GPUI rebuilds an open menu every frame, so cached visibility and submenu
/// labels are reused across frames for this window without re-querying the
/// guest on every frame.
const ASKED_FRESH: std::time::Duration = std::time::Duration::from_millis(500);

/// Hard cap on cached `(action_id, target_id)` entries.
const ASKED_MAX: usize = 256;

/// Short-lived cache keyed by `(action_id, target_id)` with an invalidation
/// epoch so an unlocked guest call that raced with a click or action change
/// cannot write stale state back.
struct MenuCache<V> {
   epoch: u64,
   map:   HashMap<(u64, u64), (V, std::time::Instant)>,
}

impl<V> MenuCache<V> {
   fn new() -> Self {
      Self {
         epoch: 0,
         map:   HashMap::new(),
      }
   }

   fn clear(&mut self) {
      self.epoch = self.epoch.wrapping_add(1);
      self.map.clear();
   }

   fn invalidate_target(&mut self, target_id: u64) {
      self.epoch = self.epoch.wrapping_add(1);
      self.map.retain(|key, _| key.1 != target_id);
   }

   fn fresh(&self, key: &(u64, u64), now: std::time::Instant) -> Option<&V> {
      self
         .map
         .get(key)
         .filter(|(_, at)| now.duration_since(*at) < ASKED_FRESH)
         .map(|(val, _)| val)
   }

   fn insert_if_current(
      &mut self,
      epoch: u64,
      key: (u64, u64),
      value: V,
      now: std::time::Instant,
   ) {
      if self.epoch != epoch {
         return;
      }
      if self.map.len() >= ASKED_MAX {
         self
            .map
            .retain(|_, (_, at)| now.duration_since(*at) < ASKED_FRESH);
         if self.map.len() >= ASKED_MAX
            && let Some(oldest) = self
               .map
               .iter()
               .min_by_key(|(_, (_, at))| *at)
               .map(|(key, _)| *key)
         {
            self.map.remove(&oldest);
         }
      }
      self.map.insert(key, (value, now));
   }
}

/// What a conditional row last answered for the thing a menu is on.
static ASKED: LazyLock<Mutex<MenuCache<bool>>> = LazyLock::new(|| Mutex::new(MenuCache::new()));

/// Whether `action`'s row shows, caching the answer across frame rebuilds.
///
/// If the guest engine is busy or trapped (`None`), an already-cached answer
/// for this target stands so an open menu row does not flicker, while an
/// uncached conditional row stays hidden until its predicate approves it.
fn shown(action: u64, target: Target, ask: impl FnOnce() -> Option<bool>) -> bool {
   let key = (action, target.id());
   let now = std::time::Instant::now();
   let epoch = {
      let held = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(&answer) = held.fresh(&key, now) {
         return answer;
      }
      held.epoch
   };
   // The guest call runs without the lock so another menu or worker click does
   // not wait on it.
   let fresh = ask();
   let mut held = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
   let Some(answer) = fresh else {
      return held.map.get(&key).is_some_and(|(answer, _)| *answer);
   };
   held.insert_if_current(epoch, key, answer, now);
   answer
}

/// The actions registered for `target`'s menu, and the top-level ones it
/// shows.
fn menu_actions(target: Target) -> (Vec<ActionMeta>, Vec<ActionMeta>) {
   let kind = target.kind();
   let actions: Vec<ActionMeta> = ACTIONS.read().map_or_else(
      |_| Vec::new(),
      |guard| {
         guard
            .iter()
            .filter(|action| action.kind == kind)
            .cloned()
            .collect()
      },
   );
   if actions.is_empty() {
      return (actions, Vec::new());
   }

   let visible = actions
      .iter()
      .filter(|action| action.parent.is_none())
      .filter(|action| {
         if !action.has_visible {
            return true;
         }
         match (action.owner, target) {
            (Owner::Wasm { action: id, .. }, Target::Message { id: message, channel }) => {
               shown(action.id, target, || {
                  phoenix_runtime::wasm_action_asked(id, &message_json(message, channel))
               })
            },
            (Owner::Wasm { action: id, .. }, _) => {
               shown(action.id, target, || {
                  phoenix_runtime::wasm_menu_asked(id, kind, target.id())
               })
            },
            (Owner::Tab(_), _) => true,
            (Owner::Js, Target::Message { id, channel }) => shown(action.id, target, || {
               phoenix_runtime::try_engine().map(|engine| {
                  crate::js::ui::check_action_visible(&engine, action.id, id, channel)
               })
            }),
            (Owner::Js, _) => shown(action.id, target, || {
               phoenix_runtime::try_engine().map(|engine| {
                  crate::js::ui::check_menu_visible(&engine, action.id, kind, target.id())
               })
            }),
         }
      })
      .cloned()
      .collect();
   (actions, visible)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MenuSlot {
   is_separator: bool,
   id:           Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActionGroup {
   Media,
   Copy,
   Danger,
   General,
}

fn read_inline_id(item: &[u8], id_at: usize) -> Option<String> {
   let len = usize::from(*item.get(id_at)?);
   if len == 0 || len >= size_of::<Text>() {
      return None;
   }
   let text = std::str::from_utf8(item.get(id_at + 1..id_at + 1 + len)?).ok()?;
   Some(text.to_owned())
}

fn snapshot_menu_slots(syms: &MenuSymbols, vec: *const RawMenuVec) -> Vec<MenuSlot> {
   // SAFETY: `vec` is the live `Vec<MenuItem>` just returned by Discord's builder.
   let (ptr, len) = unsafe { ((*vec).ptr, (*vec).len) };
   let size = syms.layout.size;
   if ptr.is_null() || len == 0 || size == 0 {
      return Vec::new();
   }
   // SAFETY: `ptr` holds `len` contiguous `size`-byte `MenuItem` values.
   let raw = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len * size) };
   raw.chunks_exact(size)
      .map(|item| {
         let tag = item
            .get(0..8)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u64::from_le_bytes);
         let is_separator = syms.separator_tag.is_some() && tag == syms.separator_tag;
         let id = if tag == Some(syms.layout.action_tag) {
            syms.id_offset.and_then(|id_at| read_inline_id(item, id_at))
         } else {
            None
         };
         MenuSlot { is_separator, id }
      })
      .collect()
}

fn snapshot_item_menu_slots(
   layout: &ItemMenu,
   vec: *const RawMenuVec,
   id_offset: Option<usize>,
) -> Vec<MenuSlot> {
   // SAFETY: `vec` is the live `Vec<Item>` handed to Discord's rows step.
   let (ptr, len) = unsafe { ((*vec).ptr, (*vec).len) };
   let size = layout.size;
   if ptr.is_null() || len == 0 || size == 0 {
      return Vec::new();
   }
   // SAFETY: `ptr` holds `len` contiguous `size`-byte `ItemMenu` values.
   let raw = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len * size) };
   raw.chunks_exact(size)
      .map(|item| MenuSlot {
         is_separator: false,
         id:           id_offset.and_then(|id_at| read_inline_id(item, id_at)),
      })
      .collect()
}

fn classify_action(action: &ActionMeta) -> ActionGroup {
   const MEDIA_WORDS: &[&str] = &[
      "image", "imagen", "reverse", "avatar", "banner", "gif", "sticker", "emoji", "media",
   ];
   if action.danger {
      return ActionGroup::Danger;
   }
   let lower = action.label.to_ascii_lowercase();
   if lower.starts_with("copy ") || lower.starts_with("copiar ") {
      return ActionGroup::Copy;
   }
   if MEDIA_WORDS.iter().any(|word| lower.contains(word)) {
      return ActionGroup::Media;
   }
   ActionGroup::General
}

fn after_last(slots: &[MenuSlot], ids: &[&str]) -> Option<usize> {
   slots
      .iter()
      .rposition(|slot| slot.id.as_deref().is_some_and(|id| ids.contains(&id)))
      .map(|idx| idx + 1)
}

fn before_first(slots: &[MenuSlot], ids: &[&str]) -> Option<usize> {
   slots
      .iter()
      .position(|slot| slot.id.as_deref().is_some_and(|id| ids.contains(&id)))
}

fn before_id_section(slots: &[MenuSlot], ids: &[&str]) -> Option<usize> {
   let idx = before_first(slots, ids)?;
   if idx > 0 && slots[idx - 1].is_separator {
      Some(idx - 1)
   } else {
      Some(idx)
   }
}

fn first_separator(slots: &[MenuSlot]) -> Option<usize> {
   slots.iter().position(|slot| slot.is_separator)
}

fn last_separator(slots: &[MenuSlot]) -> Option<usize> {
   slots.iter().rposition(|slot| slot.is_separator)
}

fn placement_index(kind: MenuTarget, group: ActionGroup, slots: &[MenuSlot]) -> usize {
   if slots.is_empty() {
      return 0;
   }
   match kind {
      MenuTarget::Message => message_placement(group, slots),
      MenuTarget::User => user_placement(group, slots),
      MenuTarget::Channel => channel_placement(group, slots),
      MenuTarget::Guild => guild_placement(group, slots),
   }
}

fn message_placement(group: ActionGroup, slots: &[MenuSlot]) -> usize {
   const MEDIA_IDS: &[&str] = &[
      "copy-image",
      "save-image",
      "share-image",
      "open-image-link",
      "save-voice-message-audio",
      "video-stats-for-nerds",
      "copy-native-link",
      "open-native-link",
   ];
   const COPY_PRIMARY_IDS: &[&str] = &["copy-link", "share-link", "copy-text"];
   const COPY_MEDIA_IDS: &[&str] = &["copy-native-link", "copy-image"];
   const PRIMARY_IDS: &[&str] = &[
      "copy-link",
      "share-link",
      "mark-unread",
      "bookmark",
      "pin",
      "copy-text",
      "thread",
      "forward",
      "reply",
      "edit",
   ];
   const DELETE_IDS: &[&str] = &["delete", "delete-message"];
   const REPORT_IDS: &[&str] = &["report", "report-to-mod"];
   const DEV_IDS: &[&str] = &["copy-message-id", "copy-id", "copy-item-id"];

   let fallback_primary = || {
      after_last(slots, PRIMARY_IDS)
         .or_else(|| before_id_section(slots, DEV_IDS))
         .or_else(|| first_separator(slots))
         .unwrap_or(slots.len())
   };
   match group {
      ActionGroup::Media => after_last(slots, MEDIA_IDS).unwrap_or_else(fallback_primary),
      ActionGroup::Copy => after_last(slots, COPY_PRIMARY_IDS)
         .or_else(|| after_last(slots, COPY_MEDIA_IDS))
         .unwrap_or_else(fallback_primary),
      ActionGroup::Danger => after_last(slots, DELETE_IDS)
         .or_else(|| before_first(slots, REPORT_IDS))
         .or_else(|| before_id_section(slots, DEV_IDS))
         .or_else(|| last_separator(slots))
         .unwrap_or_else(fallback_primary),
      ActionGroup::General => fallback_primary(),
   }
}

fn user_placement(group: ActionGroup, slots: &[MenuSlot]) -> usize {
   const PROFILE_IDS: &[&str] = &[
      "copy-link",
      "copy-username",
      "note",
      "message-user",
      "user-profile",
      "user-profile-overlay",
   ];
   const DANGER_IDS: &[&str] = &["ignore", "block", "close-dm", "mute"];
   const DEV_IDS: &[&str] = &["copy-user-id", "copy-id"];

   match group {
      ActionGroup::Copy | ActionGroup::Media | ActionGroup::General => after_last(slots, PROFILE_IDS)
         .or_else(|| first_separator(slots))
         .or_else(|| before_id_section(slots, DEV_IDS))
         .unwrap_or(slots.len()),
      ActionGroup::Danger => after_last(slots, DANGER_IDS)
         .or_else(|| before_id_section(slots, DEV_IDS))
         .or_else(|| last_separator(slots))
         .unwrap_or(slots.len()),
   }
}

fn channel_placement(group: ActionGroup, slots: &[MenuSlot]) -> usize {
   const COPY_IDS: &[&str] = &["copy-link", "copy-channel-link"];
   const TOP_IDS: &[&str] = &["mark-channel-read", "mute-channel"];
   const MANAGE_IDS: &[&str] = &["delete-channel", "edit-channel"];
   const DEV_IDS: &[&str] = &["copy-channel-id", "copy-id"];

   match group {
      ActionGroup::Copy => after_last(slots, COPY_IDS)
         .or_else(|| first_separator(slots))
         .or_else(|| before_id_section(slots, DEV_IDS))
         .unwrap_or(slots.len()),
      ActionGroup::Danger => after_last(slots, MANAGE_IDS)
         .or_else(|| before_id_section(slots, DEV_IDS))
         .or_else(|| last_separator(slots))
         .unwrap_or(slots.len()),
      ActionGroup::Media | ActionGroup::General => after_last(slots, TOP_IDS)
         .or_else(|| first_separator(slots))
         .or_else(|| before_id_section(slots, DEV_IDS))
         .unwrap_or(slots.len()),
   }
}

fn guild_placement(group: ActionGroup, slots: &[MenuSlot]) -> usize {
   const TOP_IDS: &[&str] = &["mark-guild-read", "invite-to-server", "privacy"];
   const COPY_IDS: &[&str] = &["copy-link", "invite-to-server"];
   const DANGER_IDS: &[&str] = &["leave-guild", "leave-server", "report-server"];
   const DEV_IDS: &[&str] = &["copy-server-id", "copy-id"];

   match group {
      ActionGroup::Copy => after_last(slots, COPY_IDS)
         .or_else(|| first_separator(slots))
         .or_else(|| before_id_section(slots, DEV_IDS))
         .unwrap_or_else(|| 1.min(slots.len())),
      ActionGroup::Danger => before_first(slots, DANGER_IDS)
         .or_else(|| before_id_section(slots, DEV_IDS))
         .or_else(|| last_separator(slots))
         .unwrap_or(slots.len()),
      ActionGroup::Media | ActionGroup::General => after_last(slots, TOP_IDS)
         .or_else(|| first_separator(slots))
         .or_else(|| before_id_section(slots, DEV_IDS))
         .unwrap_or_else(|| 1.min(slots.len())),
   }
}

fn effective_index(anchor: usize, inserted: &[usize]) -> usize {
   anchor + inserted.iter().filter(|&&prev| prev <= anchor).count()
}

/// Pushes one `item_size`-byte element into `vec` via `push` and moves it to
/// `index` by rotating the tail slice `[index..new_len]`.
///
/// # Safety
///
/// `vec` must point to a live Discord `Vec<T>` whose elements are `item_size`
/// bytes wide and trivially relocatable (standard Rust `Vec` move semantics).
unsafe fn insert_menu_item(
   vec: *mut RawMenuVec,
   item_size: usize,
   index: usize,
   push: impl FnOnce(),
) {
   // SAFETY: caller guarantees `vec` is live.
   let old_len = unsafe { (*vec).len };
   push();
   // SAFETY: `push` updated `vec` in place via Discord's own `Vec::push`.
   let (ptr, new_len) = unsafe { ((*vec).ptr, (*vec).len) };
   if new_len != old_len + 1 || ptr.is_null() || item_size == 0 || index >= old_len {
      return;
   }
   let tail_bytes = (new_len - index) * item_size;
   // SAFETY: `ptr` holds `new_len` contiguous `item_size`-byte elements.
   let tail = unsafe {
      std::slice::from_raw_parts_mut(ptr.cast::<u8>().add(index * item_size), tail_bytes)
   };
   tail.rotate_right(item_size);
}

fn append_plugin_actions(syms: &MenuSymbols, vec: *mut RawMenuVec, target: Target) {
   let (actions, visible) = menu_actions(target);
   if visible.is_empty() {
      return;
   }

   let slots = snapshot_menu_slots(syms, vec);
   let mut inserted = Vec::with_capacity(visible.len());
   let kind = target.kind();

   for action in &visible {
      let anchor = placement_index(kind, classify_action(action), &slots);
      let mut children = actions
         .iter()
         .filter(|child| child.parent == Some(action.id))
         .peekable();
      if children.peek().is_none() {
         if let Some(mut item) = action_item(syms, action, target) {
            let at = effective_index(anchor, &inserted);
            // SAFETY: `vec` is the live `Vec<MenuItem>` of `syms.layout.size`-byte items.
            unsafe {
               insert_menu_item(vec, syms.layout.size, at, || {
                  syms.vec_push.push(vec.cast(), item.as_mut_ptr());
               });
            }
            inserted.push(anchor);
         }
      } else if let Some(mut item) = syms
         .submenu
         .and_then(|submenu| submenu_item(syms, &submenu, action, target))
      {
         let at = effective_index(anchor, &inserted);
         // SAFETY: `vec` is the live `Vec<MenuItem>` of `syms.layout.size`-byte items.
         unsafe {
            insert_menu_item(vec, syms.layout.size, at, || {
               syms.vec_push.push(vec.cast(), item.as_mut_ptr());
            });
         }
         inserted.push(anchor);
      } else {
         // Without one of Discord's submenus to copy, the children go flat.
         let mut inline: Vec<ActionMeta> = children.cloned().collect();
         relabel(&mut inline, PendingSubmenu {
            parent: action.id,
            target,
         });
         for child in &inline {
            if let Some(mut item) = action_item(syms, child, target) {
               let at = effective_index(anchor, &inserted);
               // SAFETY: `vec` is the live `Vec<MenuItem>` of `syms.layout.size`-byte items.
               unsafe {
                  insert_menu_item(vec, syms.layout.size, at, || {
                     syms.vec_push.push(vec.cast(), item.as_mut_ptr());
                  });
               }
               inserted.push(anchor);
            }
         }
      }
   }
}

fn probe_item_menu_id_offset(layout: &ItemMenu, new: ItemNewFn, text: TextFn) -> Option<usize> {
   const PROBE: &[u8] = b"zq";
   let mut label: Text = [0; 3];
   let mut item = RawMenuItem::zeroed();
   // SAFETY: both `""` and `"zq"` stay inline in `smol_str`, so `item` owns no heap data.
   unsafe {
      text(&raw mut label, b"".as_ptr(), 0);
      new(&raw mut item, PROBE.as_ptr(), PROBE.len(), &raw const label);
   }
   // SAFETY: `item` is `SCRATCH_CAP` bytes, which `layout.size` fits.
   let bytes = unsafe { std::slice::from_raw_parts(item.as_mut_ptr(), layout.size) };
   bytes
      .windows(PROBE.len() + 1)
      .position(|window| window[0] as usize == PROBE.len() && &window[1..] == PROBE)
}

/// Inserts `target`'s plugin rows as [`ItemMenu`] items into their matching
/// section. Their ids carry a click token, which [`select_detour`] turns into
/// the row's handler. These items have no submenus to copy, so children go flat.
fn append_item_rows(layout: &ItemMenu, vec: *mut RawMenuVec, target: Target) {
   let (actions, visible) = menu_actions(target);
   if visible.is_empty() {
      return;
   }
   // SAFETY: `sigs` found each as the function of this shape.
   let (push, new, text) = unsafe {
      (
         VecPusher::new(layout.push),
         std::mem::transmute::<usize, ItemNewFn>(layout.new),
         std::mem::transmute::<usize, TextFn>(layout.text),
      )
   };
   let id_offset = *ITEM_MENU_ID_OFFSET.get_or_init(|| probe_item_menu_id_offset(layout, new, text));
   let slots = snapshot_item_menu_slots(layout, vec, id_offset);
   let mut inserted = Vec::new();
   let kind = target.kind();

   let mut rows = Vec::new();
   for action in &visible {
      let mut children = actions
         .iter()
         .filter(|child| child.parent == Some(action.id))
         .cloned()
         .collect::<Vec<_>>();
      if children.is_empty() {
         rows.push(action.clone());
      } else {
         relabel(&mut children, PendingSubmenu {
            parent: action.id,
            target,
         });
         rows.extend(children);
      }
   }
   for action in rows {
      let anchor = placement_index(kind, classify_action(&action), &slots);
      let at = effective_index(anchor, &inserted);
      let token = register_click(PendingClick {
         action: action.id,
         target,
      });
      let id = format!("{ITEM_ID}{token}");
      let display = action.menu_label();
      let mut label: Text = [0; 3];
      let mut item = RawMenuItem::zeroed();
      // SAFETY: `text` fills the 24-byte `label` from the string; `new` builds
      // a `layout.size`-byte item in `item`, which `SCRATCH_CAP` fits, taking
      // the label; `insert_menu_item` pushes via Discord's `Vec::push` and
      // rotates the new element into `at`.
      unsafe {
         text(&raw mut label, display.as_ptr(), display.len());
         new(&raw mut item, id.as_ptr(), id.len(), &raw const label);
         insert_menu_item(vec, layout.size, at, || {
            push.push(vec.cast(), item.as_mut_ptr());
         });
      }
      inserted.push(anchor);
   }
}

/// Answers a row [`append_item_rows`] added with its own click handler, and
/// every other row with Discord's.
unsafe extern "C" fn select_detour(
   out: *mut [usize; 3],
   handler: *const c_void,
   id: *const u8,
   a3: usize,
   s0: u64,
   s1: u64,
   s2: u64,
   s3: u64,
) -> *mut [usize; 3] {
   let Some(&(select, tag)) = SELECT_ORIG.get() else {
      return out;
   };
   // SAFETY: `id` points to the row's 24-byte id, whose first byte is its
   // length when `smol_str` keeps it inline, as every id `append_item_rows`
   // makes is.
   let token = unsafe {
      let len = usize::from(*id);
      (len < size_of::<Text>())
         .then(|| std::slice::from_raw_parts(id.add(1), len))
         .and_then(|bytes| std::str::from_utf8(bytes).ok())
         .and_then(|id| id.strip_prefix(ITEM_ID))
         .and_then(|token| token.parse::<u64>().ok())
   };
   let ours = token.filter(|token| {
      CLICKS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .map
         .contains_key(token)
   });
   if let Some(token) = ours
      && let Some(rc) = gpui::alloc_rc_u64(token)
   {
      // SAFETY: `out` is the handler's return slot, which holds the tag and an
      // `Rc<dyn Fn>`.
      unsafe {
         out.write([
            usize::try_from(tag).unwrap_or_default(),
            rc as usize,
            (&raw const MENU_ACTION_VTBL) as usize,
         ]);
      }
      return out;
   }
   // SAFETY: forwards all arguments verbatim to Discord's handler.
   unsafe { select(out, handler, id, a3, s0, s1, s2, s3) }
}

/// Fills in the props, id, icon and danger color of `item`, whose variant
/// fields are set.
fn finish_item(
   syms: &MenuSymbols,
   mut item: RawMenuItem,
   props: usize,
   action: &ActionMeta,
) -> RawMenuItem {
   let label_ss = SharedString::from_str(&action.menu_label());
   let id_str = gpui::intern_str(&format!("sunbird-msg-action-{}", action.id));
   // SAFETY: `props_new` fills `props_size` bytes at `props`, inside the item;
   // the builders take the item by value and return it through buffers that
   // fit it.
   unsafe {
      (syms.props_new)(item.as_mut_ptr().add(props), &raw const label_ss, 0, 0);

      let mut next = RawMenuItem::zeroed();
      (syms.with_id)(&raw mut next, &raw mut item, id_str.as_ptr(), id_str.len());
      let mut item = next;

      // Discord's own submenu rows carry no icon, so a child without one gets
      // none rather than the puzzle piece top-level rows fall back to.
      let icon = match (&action.icon, action.parent) {
         _ if action.venix_mark() => None,
         (None, Some(_)) => None,
         (icon, _) => map_icon(icon.as_deref()),
      };
      if let Some(icon_id) = icon {
         let mut next = RawMenuItem::zeroed();
         (syms.with_icon)(&raw mut next, &raw mut item, icon_id);
         item = next;
      }

      if action.danger
         && let Some(with_color) = syms.with_color
      {
         let mut next = RawMenuItem::zeroed();
         with_color(&raw mut next, &raw mut item, 2);
         item = next;
      }
      item
   }
}

/// A native `MenuItem::Action` with our `Rc<dyn Fn>` click handler, at the
/// offsets `sigs` decoded.
fn action_item(syms: &MenuSymbols, action: &ActionMeta, target: Target) -> Option<RawMenuItem> {
   let token = register_click(PendingClick {
      action: action.id,
      target,
   });
   let rc_ptr = gpui::alloc_rc_u64(token)
      .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(token)))?;
   let at = &syms.layout;
   let mut item = RawMenuItem::zeroed();
   item.put(0, at.action_tag);
   item.put(at.on_click_tag, 0u64);
   item.put(at.on_click, rc_ptr);
   item.put(at.on_click + 8, &raw const MENU_ACTION_VTBL);
   Some(finish_item(syms, item, at.props, action))
}

/// The layout plugin submenus copy, with [`SUBMENU_VTBL`] set up for it.
fn submenu(ix: &crate::located::LazyIndex<'_>) -> Option<SubmenuLayout> {
   let layout = crate::located::SUBMENU
      .get(ix)
      .inspect_err(|err| log::warn!("desktop context menu: {err}, submenus show inline"))
      .ok()?;
   let build = build_submenu as *const () as usize;
   let Some(call) = (if crate::X86_CODE {
      Some(build)
   } else {
      phoenix_hook::image::sret_callee(build)
   }) else {
      log::warn!("desktop context menu: no memory for the submenu thunk, submenus show inline");
      return None;
   };
   let call = ptr::with_exposed_provenance::<c_void>(call);
   SUBMENU_VTBL.get_or_init(|| {
      RcFnVtbl {
         drop_in_place: ptr::null(),
         size: size_of::<u64>(),
         align: align_of::<u64>(),
         call_once: call,
         call_mut: call,
         call,
         extra: ptr::null(),
      }
   });
   Some(layout)
}

/// A native submenu whose builder lists `action`'s children when it opens.
fn submenu_item(
   syms: &MenuSymbols,
   submenu: &SubmenuLayout,
   action: &ActionMeta,
   target: Target,
) -> Option<RawMenuItem> {
   let vtbl = SUBMENU_VTBL.get()?;
   if submenu.props_size != syms.layout.props_size {
      return None;
   }
   let token = SUBMENUS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert(PendingSubmenu {
         parent: action.id,
         target,
      });
   let rc_ptr = gpui::alloc_rc_u64(token)
      .or_else(|| (!crate::X86_CODE).then(|| gpui::pinned_rc_u64(token)))?;
   let mut item = RawMenuItem::zeroed();
   item.put(0, submenu.tag);
   item.put(submenu.builder, rc_ptr);
   item.put(submenu.builder + 8, ptr::from_ref(vtbl));
   item.put(submenu.kind, submenu.kind_value);
   Some(finish_item(syms, item, submenu.props, action))
}

/// A submenu's rows as the plugin labels them now, by parent row and the id
/// of the thing the menu is on.
static LABELS: LazyLock<Mutex<MenuCache<Vec<ChoiceSpec>>>> =
   LazyLock::new(|| Mutex::new(MenuCache::new()));

/// Gives `children` the labels the plugin would write for the thing this menu
/// is on, so a row can read "Unfavorite" rather than "Favorite".
///
/// Discord rebuilds an open submenu as often as an open menu, so the answer
/// is kept briefly the way [`shown`] keeps its own, and the rows the plugin
/// registered stand whenever it answers nothing, answers an empty list, or
/// answers a list of another length.
fn relabel(children: &mut [ActionMeta], pending: PendingSubmenu) {
   let (target, key) = (pending.target, (pending.parent, pending.target.id()));
   if matches!(target, Target::Message { .. }) {
      return;
   }
   let Some(owner) = children.first().map(|child| child.owner) else {
      return;
   };
   let now = std::time::Instant::now();
   let epoch = {
      let held = LABELS.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(rows) = held.fresh(&key, now) {
         apply_relabel(children, rows);
         return;
      }
      held.epoch
   };
   // The guest call runs without the lock so another menu or worker click does
   // not wait on it.
   let fresh = ask_children(owner, pending.parent, target);
   let rows = {
      let mut held = LABELS.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(rows) = fresh {
         held.insert_if_current(epoch, key, rows.clone(), now);
         rows
      } else if let Some((cached, _)) = held.map.get(&key) {
         cached.clone()
      } else {
         return;
      }
   };
   apply_relabel(children, &rows);
}

fn apply_relabel(children: &mut [ActionMeta], rows: &[ChoiceSpec]) {
   if rows.len() != children.len() {
      return;
   }
   for (child, row) in children.iter_mut().zip(rows) {
      child.label.clone_from(&row.label);
      child.icon = match &row.icon {
         Some(IconSpec::Mana(name)) => Some(name.clone()),
         Some(IconSpec::Svg(_) | IconSpec::Url(_)) | None => None,
      };
      child.danger = row.danger;
   }
}

/// Asks whichever engine registered a submenu's rows what they should say.
/// `parent` is the row the submenu hangs off, which is how the JS registry
/// knows it, while a wasm row carries its own plugin side id.
fn ask_children(owner: Owner, parent: u64, target: Target) -> Option<Vec<ChoiceSpec>> {
   match owner {
      Owner::Wasm { action, .. } => {
         phoenix_runtime::wasm_menu_children(action, target.kind(), target.id())
      },
      Owner::Js => {
         let engine = phoenix_runtime::try_engine()?;
         crate::js::ui::menu_children(&engine, parent, target.kind(), target.id())
      },
      Owner::Tab(_) => None,
   }
}

/// A plugin submenu's builder, `fn(&self) -> Vec<MenuItem>`, which Discord
/// runs when the submenu opens.
unsafe extern "C" fn build_submenu(out: *mut RawMenuVec, data: *const u64) -> *mut RawMenuVec {
   if out.is_null() {
      return out;
   }
   // SAFETY: Discord passes the return slot, written before anything else.
   unsafe {
      out.write(RawMenuVec {
         cap: 0,
         ptr: ptr::without_provenance_mut(align_of::<u64>()),
         len: 0,
      });
   }
   let _ = std::panic::catch_unwind(|| {
      let (Some(syms), false) = (MENU_SYMS.get(), data.is_null()) else {
         return;
      };
      // SAFETY: `data` points to the token `alloc_rc_u64` stored.
      let token = unsafe { ptr::read_unaligned(data) };
      let Some(pending) = SUBMENUS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .map
         .get(&token)
         .copied()
      else {
         return;
      };
      let mut children: Vec<ActionMeta> = ACTIONS.read().map_or_else(
         |_| Vec::new(),
         |guard| {
            guard
               .iter()
               .filter(|child| child.parent == Some(pending.parent))
               .cloned()
               .collect()
         },
      );
      relabel(&mut children, pending);
      for child in &children {
         if let Some(mut item) = action_item(syms, child, pending.target) {
            // SAFETY: `out` is the empty `Vec<MenuItem>` written above, grown
            // by Discord's own push.
            unsafe { syms.vec_push.push(out.cast(), item.as_mut_ptr()) };
         }
      }
   });
   out
}

/// `MessageContextMenu` on macOS, arm64
/// ([`phoenix_sigs::locate::menu::message_context_menu`]).
///
/// The builder takes `x0` input, `x1` the context the item constructors take,
/// `x2`..`x5` and `d0`, and returns `Vec<MenuItem>` through `x8`, which a
/// Rust `extern "C"` function returning a 24-byte struct does too, so the
/// detour is native. The item constructors take their result slot in `x8`
/// and are called through `image::sret_caller` thunks, so
/// [`append_plugin_actions`] calls them the x86 way.
#[cfg(arm64_desktop)]
mod arm64 {
   use std::{
      ffi::c_void,
      sync::OnceLock,
   };

   use phoenix_hook::image::{
      Image,
      sret_caller,
   };
   use phoenix_runtime::MenuTarget;

   use super::{
      MENU_SYMS,
      MenuSymbols,
      RawMenuVec,
      Target,
      VecPusher,
      active,
      append_plugin_actions,
   };

   type BuildFn = unsafe extern "C" fn(
      input: *const c_void,
      a1: usize,
      a2: usize,
      a3: usize,
      a4: usize,
      a5: usize,
      a6: usize,
      a7: usize,
      f0: f64,
      f1: f64,
      f2: f64,
      f3: f64,
   ) -> RawMenuVec;

   static ORIG: OnceLock<BuildFn> = OnceLock::new();
   static IDS: OnceLock<(usize, usize, usize)> = OnceLock::new();

   /// Discord ids are snowflakes: a millisecond timestamp past 2015 in the top
   /// 42 bits, so anything far smaller or in the future isn't one.
   fn snowflake(value: u64) -> bool {
      (1 << 32..1 << 63).contains(&value)
   }

   pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
      let menu = match crate::located::MESSAGE_CONTEXT_MENU.get(ix) {
         Ok(menu) => menu,
         Err(err) => {
            log::warn!("desktop context menu: {err}, skipping");
            return;
         },
      };
      let thunks = (
         sret_caller(menu.props_new),
         sret_caller(menu.with_id),
         sret_caller(menu.with_icon),
      );
      let (Some(props_new), Some(with_id), Some(with_icon)) = thunks else {
         log::warn!("desktop context menu: no memory for the constructor thunks");
         return;
      };
      // SAFETY: runs from `prepare` before Discord's threads; `detour` has the
      // builder's arm64 signature.
      let Some(orig) = (unsafe {
         crate::hook::<BuildFn>(
            image,
            menu.build_fn,
            detour as *const () as usize,
            "desktop context menu: hook failed",
         )
      }) else {
         return;
      };
      let _ = ORIG.set(orig);
      // SAFETY: the thunks take the constructors' arguments the x86 way, result
      // slot first, and `vec_push` is plain.
      let mut syms = unsafe {
         MenuSymbols {
            orig_build:        None,
            msg_ptr_offset:    0,
            msg_id_offset:     menu.message_id_offset,
            channel_id_offset: menu.channel_id_offset,
            props_new:         std::mem::transmute::<usize, super::PropsNewFn>(props_new),
            with_id:           std::mem::transmute::<usize, super::WithIdFn>(with_id),
            with_icon:         std::mem::transmute::<usize, super::WithIconFn>(with_icon),
            with_color:        menu
               .with_color
               .and_then(sret_caller)
               .map(|func| std::mem::transmute::<usize, super::WithColorFn>(func)),
            vec_push:          VecPusher::new(menu.vec_push),
            separator_tag:     menu.separator_tag,
            layout:            menu.layout,
            id_offset:         None,
            submenu:           super::submenu(ix),
         }
      };
      syms.id_offset = super::inline_id_offset(&syms);
      let _ = MENU_SYMS.set(syms);
      let _ = IDS.set((menu.message_id_offset, menu.channel_id_offset, menu.message));
      log::info!("desktop context menu: hooked MessageContextMenu {menu:x?}");
      super::install_target_menus(image, ix);
   }

   unsafe extern "C" fn detour(
      input: *const c_void,
      a1: usize,
      a2: usize,
      a3: usize,
      a4: usize,
      a5: usize,
      a6: usize,
      a7: usize,
      f0: f64,
      f1: f64,
      f2: f64,
      f3: f64,
   ) -> RawMenuVec {
      let orig = *ORIG.get().expect("the detour only runs once ORIG is set");
      let active = active(MenuTarget::Message) > 0;
      let wanted = active || crate::double_click::pending();
      // The input is consumed by the builder, so its ids are read first.
      let ids = match (IDS.get(), input.is_null(), wanted) {
         (Some(&(id_at, channel_at, message_at)), false, true) => {
            // SAFETY: `input` is the live `MessageContextMenu` input, whose
            // ids and `&Message` the builder loads from these offsets.
            let (id, channel, message) = unsafe {
               (
                  input.byte_add(id_at).cast::<u64>().read_unaligned(),
                  input.byte_add(channel_at).cast::<u64>().read_unaligned(),
                  input
                     .byte_add(message_at)
                     .cast::<*const u8>()
                     .read_unaligned(),
               )
            };
            if active && snowflake(id) && !message.is_null() {
               // SAFETY: the input holds the live `&Message` the menu is for.
               unsafe { super::remember_message(message, id) };
            }
            (snowflake(id) && snowflake(channel)).then_some((id, channel))
         },
         _ => None,
      };
      // SAFETY: forwards every register to the original builder.
      let mut out = unsafe { orig(input, a1, a2, a3, a4, a5, a6, a7, f0, f1, f2, f3) };
      if let (Some((message, channel)), Some(syms)) = (ids, MENU_SYMS.get()) {
         if let Some(press) = crate::double_click::take_press(message)
            && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
               super::press_item(syms, &raw mut out, &press.item, press.window, press.app)
            }))
            .unwrap_or(false)
         {
            crate::double_click::pressed(message);
            return out;
         }
         if crate::double_click::hidden(message) {
            out.len = 0;
            return out;
         }
         if active {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
               append_plugin_actions(syms, &raw mut out, Target::Message {
                  id:      message,
                  channel,
               });
            }));
         }
      }
      out
   }
}

/// Finds where `with_id` stores a short id by giving one to a blank action
/// item. The id moves with the item's variant.
fn inline_id_offset(syms: &MenuSymbols) -> Option<usize> {
   const PROBE: &[u8] = b"zq";
   let mut blank = RawMenuItem::zeroed();
   blank.put(0, syms.layout.action_tag);
   let mut named = RawMenuItem::zeroed();
   // SAFETY: `with_id` reads one item and writes one into buffers that fit
   // it. A two-byte id stays inline, so `named` owns nothing to free.
   unsafe { (syms.with_id)(&raw mut named, &raw mut blank, PROBE.as_ptr(), PROBE.len()) };
   // SAFETY: `named` is `SCRATCH_CAP` bytes, which `layout.size` fits.
   let bytes = unsafe { std::slice::from_raw_parts(named.as_mut_ptr(), syms.layout.size) };
   bytes
      .windows(PROBE.len() + 1)
      .position(|window| window[0] as usize == PROBE.len() && &window[1..] == PROBE)
}

/// Runs the click handler of the item with id `id` in the menu `vec`, with
/// the click's window and app, and empties the menu so it never shows.
/// Whether it pressed.
fn press_item(
   syms: &MenuSymbols,
   vec: *mut RawMenuVec,
   id: &str,
   window: *mut c_void,
   app: *mut c_void,
) -> bool {
   type CallFn = unsafe extern "C" fn(*const u8, *const u8, *mut c_void, *mut c_void);

   let (Some(id_at), Ok(len)) = (syms.id_offset, u8::try_from(id.len())) else {
      return false;
   };
   let at = &syms.layout;
   // SAFETY: `vec` is the `Vec<MenuItem>` the builder just returned, items
   // `at.size` bytes apart.
   let items = unsafe { std::slice::from_raw_parts((*vec).ptr.cast::<u8>(), (*vec).len * at.size) };
   let Some(item) = items.chunks_exact(at.size).find(|item| {
      item.get(id_at) == Some(&len)
         && item.get(id_at + 1..id_at + 1 + id.len()) == Some(id.as_bytes())
   }) else {
      log::warn!("double click: the menu has no {id:?}");
      return false;
   };
   let word = |offset: usize| {
      item.get(offset..offset + 8).map_or(0, |bytes| {
         usize::from_le_bytes(bytes.try_into().unwrap_or_default())
      })
   };
   let (rc, vtbl) = (word(at.on_click), word(at.on_click + 8) as *const RcFnVtbl);
   if word(0) as u64 != at.action_tag || word(at.on_click_tag) != 0 || rc == 0 || vtbl.is_null() {
      return false;
   }
   // The handler takes the app behind one more pointer than the builder gets
   // it, and no event. Passing the builder's app directly segfaults.
   let mut app = app;
   // SAFETY: an `Rc<dyn Fn>` Discord built, whose value follows the two counts
   // at the vtable's alignment.
   unsafe {
      let align = (*vtbl).align.max(1);
      let value = (rc + 16usize.div_ceil(align) * align) as *const u8;
      let call = std::mem::transmute::<*const c_void, CallFn>((*vtbl).call);
      call(value, ptr::null(), window, (&raw mut app).cast());
   }
   // Discord already draws the menu it is building, so a press alone left it
   // open for a moment. An empty menu draws nothing.
   // ponytail: leaks the items (their handlers and labels), a few hundred
   // bytes per double click; drop them through Discord's `Vec<MenuItem>` drop
   // if that ever matters.
   // SAFETY: `vec` is the builder's `Vec<MenuItem>`, whose items stay allocated.
   unsafe { (*vec).len = 0 };
   true
}

#[cfg(test)]
mod tests {
   use super::*;

   fn sep() -> MenuSlot {
      MenuSlot {
         is_separator: true,
         id:           None,
      }
   }

   fn row(id: &str) -> MenuSlot {
      MenuSlot {
         is_separator: false,
         id:           Some(id.to_owned()),
      }
   }

   fn anon() -> MenuSlot {
      MenuSlot {
         is_separator: false,
         id:           None,
      }
   }

   fn meta(label: &str, danger: bool) -> ActionMeta {
      ActionMeta {
         id:          1,
         label:       label.to_owned(),
         icon:        None,
         danger,
         priority:    0,
         has_visible: false,
         kind:        MenuTarget::Message,
         parent:      None,
         owner:       Owner::Js,
      }
   }

   #[test]
   fn venix_mark_is_scoped_to_the_registered_top_level_row() {
      let mut row = meta("Copy User URL", false);
      let marked = "𝙑\u{2002}Copy User URL";
      let wide = |text: &str| text.encode_utf16().collect::<Vec<_>>();
      assert_eq!(row.menu_label(), "Copy User URL");
      row.icon = Some(VENIX_ICON.to_owned());
      assert_eq!(row.menu_label(), marked);
      assert_eq!(row.label, "Copy User URL");
      assert!(marked_label(&wide(marked), std::slice::from_ref(&row)));
      assert!(!marked_label(
         &wide("𝙑\u{2002}Other"),
         std::slice::from_ref(&row)
      ));
      row.parent = Some(7);
      assert_eq!(row.menu_label(), "Copy User URL");
      row.parent = None;
      row.icon = Some("res://ic_mana_link".to_owned());
      assert_eq!(row.menu_label(), "Copy User URL");
      assert!(!marked_label(&wide(marked), &[row]));
   }

   #[test]
   fn message_menu_places_actions_in_natural_groups() {
      let slots = vec![
         row("add-reaction"),
         row("edit"),
         row("reply"),
         row("copy-text"),
         row("copy-link"),
         sep(),
         row("copy-image"),
         row("save-image"),
         sep(),
         row("delete"),
         row("report"),
         sep(),
         row("copy-message-id"),
      ];

      assert_eq!(
         placement_index(MenuTarget::Message, classify_action(&meta("Reverse image search", false)), &slots),
         8,
         "media action lands right after save-image"
      );
      assert_eq!(
         placement_index(MenuTarget::Message, classify_action(&meta("Copy Message JSON", false)), &slots),
         5,
         "copy action lands right after copy-link"
      );
      assert_eq!(
         placement_index(MenuTarget::Message, classify_action(&meta("View Edit History", false)), &slots),
         5,
         "general action lands at end of main action block"
      );
      assert_eq!(
         placement_index(MenuTarget::Message, classify_action(&meta("Clear Message History", true)), &slots),
         10,
         "danger action lands right after delete"
      );
   }

   #[test]
   fn message_menu_media_falls_back_to_primary_when_no_media_rows() {
      let slots = vec![
         row("reply"),
         row("copy-text"),
         row("copy-link"),
         sep(),
         row("report"),
         sep(),
         row("copy-message-id"),
      ];
      assert_eq!(
         placement_index(MenuTarget::Message, classify_action(&meta("Reverse image search", false)), &slots),
         3
      );
      assert_eq!(
         placement_index(MenuTarget::Message, classify_action(&meta("Clear Message History", true)), &slots),
         4,
         "danger action lands right before report when delete is absent"
      );
   }

   #[test]
   fn user_and_channel_menus_keep_actions_above_copy_id() {
      let user = vec![
         row("user-profile"),
         row("message-user"),
         row("note"),
         sep(),
         row("ignore"),
         row("block"),
         sep(),
         row("copy-id"),
      ];
      assert_eq!(
         placement_index(MenuTarget::User, classify_action(&meta("Copy User URL", false)), &user),
         3
      );
      assert_eq!(
         placement_index(MenuTarget::User, classify_action(&meta("Ignore Calls", true)), &user),
         6
      );

      let channel = vec![
         row("mark-channel-read"),
         sep(),
         row("mute-channel"),
         row("edit-channel"),
         sep(),
         row("copy-id"),
      ];
      assert_eq!(
         placement_index(MenuTarget::Channel, classify_action(&meta("Clear Message Log", true)), &channel),
         4
      );
   }

   #[test]
   fn separator_fallback_works_without_readable_ids() {
      let slots = vec![anon(), anon(), sep(), anon(), sep(), anon()];
      assert_eq!(placement_index(MenuTarget::Message, ActionGroup::General, &slots), 2);
      assert_eq!(placement_index(MenuTarget::Message, ActionGroup::Danger, &slots), 4);
   }

   #[test]
   fn insert_menu_item_rotates_multiple_anchors_in_stable_order() {
      let mut backing: Vec<u64> = vec![10, 20, 30];
      backing.reserve(8);
      let mut raw = RawMenuVec {
         cap: backing.capacity(),
         ptr: backing.as_mut_ptr().cast(),
         len: backing.len(),
      };
      let mut inserted = Vec::new();
      let plan = [(2usize, 200u64), (1, 100), (2, 201), (1, 101)];
      for (anchor, value) in plan {
         let at = effective_index(anchor, &inserted);
         // SAFETY: `backing` has spare capacity for all pushes and `u64` items are 8 bytes.
         unsafe {
            insert_menu_item(&raw mut raw, size_of::<u64>(), at, || {
               backing.push(value);
               raw.cap = backing.capacity();
               raw.ptr = backing.as_mut_ptr().cast();
               raw.len = backing.len();
            });
         }
         inserted.push(anchor);
      }
      assert_eq!(backing, vec![10, 100, 101, 20, 200, 201, 30]);
   }
}
