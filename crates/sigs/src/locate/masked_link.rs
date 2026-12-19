//! Discord's external/masked link trust checks (`ops-chat/src/masked_links.rs`).
//!
//! Hooked by `always-trust` to skip the "Leaving Discord / Trust this domain"
//! confirmation modal while preserving Discord-internal links and malformed-URL checks.

use std::collections::{
   BTreeSet,
   HashMap,
};

use crate::{
   Found,
   index::Index,
   locate::abi::{
      Abi,
      Arg::{
         Ptr,
         Scalar,
      },
   },
   one,
};

const EVALUATOR_ANCHOR: &[u8] = b"https://account.riotgames.com/#connect";
const LITERAL_REACH: usize = 0x100;
const MAX_CHECK_SIZE: usize = 0x400;
const MIN_STATE_SIZE: usize = 32;
const MAX_STATE_SIZE: usize = 0x400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MaskedLinks {
   pub is_domain_trusted:   usize,
   pub is_protocol_trusted: usize,
}

fn find_evaluator<'ix>(ix: &'ix Index<'ix>) -> Found<crate::index::Func<'ix>> {
   let exact = ix.funcs(
      ix.text(EVALUATOR_ANCHOR)
         .into_iter()
         .flat_map(|hit| ix.loads_of(hit..hit + 1))
         .map(|(site, _)| site),
   );
   if exact.len() == 1 {
      return exact.one("masked link evaluator");
   }
   let near = || {
      ix.funcs(
         ix.text(EVALUATOR_ANCHOR)
            .into_iter()
            .flat_map(|hit| ix.loads_of(hit.saturating_sub(LITERAL_REACH)..hit + 1))
            .map(|(site, _)| site),
      )
   };
   let scoped = near().and(&ix.source("masked_links.rs"));
   if scoped.len() == 1 {
      return scoped.one("masked link evaluator");
   }
   let large_scoped = scoped.filter(|func| func.size() >= 0x200);
   if large_scoped.len() == 1 {
      large_scoped.one("masked link evaluator")
   } else {
      near().one("masked link evaluator")
   }
}

/// Locates `is_domain_trusted(client, ptr, len) -> bool` and
/// `is_protocol_trusted(client, ptr, len) -> bool` from the unique masked-link
/// evaluator in `ops-chat/src/masked_links.rs`.
pub fn masked_links(ix: &Index<'_>) -> Found<MaskedLinks> {
   let eval = find_evaluator(ix)?;

   let mut seen = BTreeSet::new();
   let mut candidates = Vec::new();
   for (_, callee) in eval.calls_at() {
      if !seen.insert(callee) {
         continue;
      }
      let Ok(func) = ix.func(callee) else {
         continue;
      };
      if func.size() > MAX_CHECK_SIZE {
         continue;
      }
      if Abi::plain(&[Ptr, Ptr, Scalar])
         .check(ix, "masked link trust check", callee)
         .is_ok()
         || Abi::plain(&[Ptr, Ptr, Scalar, Ptr])
            .check(ix, "masked link trust check", callee)
            .is_ok()
      {
         candidates.push(callee);
      }
   }

   // Both `is_domain_trusted` and `is_protocol_trusted` call the shared
   // trusted-links state loader (`callers().len() == 2` on pinned builds).
   let mut by_sub = HashMap::<usize, Vec<usize>>::new();
   for &cand in &candidates {
      let Ok(func) = ix.func(cand) else {
         continue;
      };
      let mut sub_seen = BTreeSet::new();
      for (_, sub) in func.calls_at() {
         if !sub_seen.insert(sub) {
            continue;
         }
         if ix
            .func(sub)
            .is_ok_and(|f| (MIN_STATE_SIZE..=MAX_STATE_SIZE).contains(&f.size()))
         {
            by_sub.entry(sub).or_default().push(cand);
         }
      }
   }

   let strict: Vec<(usize, usize)> = by_sub
      .iter()
      .filter(|&(&sub, callers)| {
         callers.len() == 2
            && ix
               .func(sub)
               .is_ok_and(|f| f.callers().len() == 2)
      })
      .map(|(_, callers)| (callers[0], callers[1]))
      .collect();

   let mut pairs = if strict.is_empty() {
      let mut shared_counts = HashMap::<(usize, usize), usize>::new();
      for callers in by_sub.values() {
         if callers.len() == 2 {
            *shared_counts.entry((callers[0], callers[1])).or_default() += 1;
         }
      }
      shared_counts
         .into_iter()
         .filter(|&(_, count)| count >= 2)
         .map(|(pair, _)| pair)
         .collect()
   } else {
      strict
   };
   pairs.sort_unstable();
   pairs.dedup();
   if pairs.len() > 1 {
      let exported: Vec<(usize, usize)> = pairs
         .iter()
         .copied()
         .filter(|&(a, b)| {
            ix.func(a).is_ok_and(|f| f.callers().len() >= 2)
               && ix.func(b).is_ok_and(|f| f.callers().len() >= 2)
         })
         .collect();
      if !exported.is_empty() {
         pairs = exported;
      }
   }

   let (is_domain_trusted, is_protocol_trusted) = one("masked link trust checks", &pairs)?;
   Ok(MaskedLinks {
      is_domain_trusted,
      is_protocol_trusted,
   })
}
