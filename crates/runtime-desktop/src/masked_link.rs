//! External/masked link trust hooks (`phoenix.ui.setAlwaysTrust`), skipping
//! Discord's "Leaving Discord / Trust this domain" confirmation modal while
//! plugins hold it enabled.

use std::sync::{
   Mutex,
   OnceLock,
   PoisonError,
   atomic::{
      AtomicBool,
      Ordering,
   },
};

use phoenix_hook::image::Image;

type TrustCheckFn = unsafe extern "C" fn(usize, usize, usize, usize) -> u8;

struct Holder {
   id:       u64,
   plugin:   String,
   domain:   bool,
   protocol: bool,
}

static ORIG_DOMAIN: OnceLock<TrustCheckFn> = OnceLock::new();
static ORIG_PROTOCOL: OnceLock<TrustCheckFn> = OnceLock::new();
static TRUST_DOMAIN: AtomicBool = AtomicBool::new(false);
static TRUST_PROTOCOL: AtomicBool = AtomicBool::new(false);
static HOLDERS: Mutex<Vec<Holder>> = Mutex::new(Vec::new());

/// Hooks Discord's domain and protocol trust checks from [`crate::prepare`].
pub fn install(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match crate::located::MASKED_LINKS.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("masked links: {err}, always-trust unavailable");
         return;
      },
   };
   // SAFETY: runs from `prepare` before Discord threads execute; both targets
   // were verified as `Abi::plain(&[Ptr, Ptr, Scalar]) -> bool`.
   unsafe {
      if let Some(orig) = crate::hook::<TrustCheckFn>(
         image,
         found.is_domain_trusted,
         domain_detour as *const () as usize,
         "masked links domain trust",
      ) {
         let _ = ORIG_DOMAIN.set(orig);
      }
      if let Some(orig) = crate::hook::<TrustCheckFn>(
         image,
         found.is_protocol_trusted,
         protocol_detour as *const () as usize,
         "masked links protocol trust",
      ) {
         let _ = ORIG_PROTOCOL.set(orig);
      }
   }
   log::info!(
      "masked links: hooked domain @ {:#x}, protocol @ {:#x}",
      found.is_domain_trusted,
      found.is_protocol_trusted
   );
}

fn update_holders(mutate: impl FnOnce(&mut Vec<Holder>)) {
   let (domain, protocol) = {
      let mut holders = HOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
      mutate(&mut holders);
      (
         holders.iter().any(|h| h.domain),
         holders.iter().any(|h| h.protocol),
      )
   };
   TRUST_DOMAIN.store(domain, Ordering::Release);
   TRUST_PROTOCOL.store(protocol, Ordering::Release);
}

pub fn hold(id: u64, plugin: String, domain: bool, protocol: bool) {
   update_holders(|holders| {
      holders.retain(|entry| entry.id != id);
      holders.push(Holder {
         id,
         plugin,
         domain,
         protocol,
      });
   });
}

pub fn release(id: u64) {
   update_holders(|holders| holders.retain(|entry| entry.id != id));
}

pub fn unload(plugin: &str) {
   update_holders(|holders| holders.retain(|entry| entry.plugin != plugin));
}

unsafe extern "C" fn domain_detour(
   client: usize,
   ptr: usize,
   len: usize,
   extra: usize,
) -> u8 {
   if TRUST_DOMAIN.load(Ordering::Acquire) {
      return 1;
   }
   let orig = *ORIG_DOMAIN.get().expect("detour only runs once ORIG_DOMAIN is set");
   // SAFETY: forwards Discord's own register arguments verbatim.
   unsafe { orig(client, ptr, len, extra) }
}

unsafe extern "C" fn protocol_detour(
   client: usize,
   ptr: usize,
   len: usize,
   extra: usize,
) -> u8 {
   if TRUST_PROTOCOL.load(Ordering::Acquire) {
      return 1;
   }
   let orig = *ORIG_PROTOCOL
      .get()
      .expect("detour only runs once ORIG_PROTOCOL is set");
   // SAFETY: forwards Discord's own register arguments verbatim.
   unsafe { orig(client, ptr, len, extra) }
}
