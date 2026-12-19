//! The chat codeblock syntax highlighter in `discord-desktop-chat-model`.

use std::collections::BTreeSet;

use crate::{
   Found,
   index::{
      Index,
      Op,
   },
   one,
};

/// The source suffix for Discord's chat codeblock highlighter.
const HIGHLIGHT_RS: &str = "chat-model/src/highlight.rs";

/// Maximum codeblock byte/char length guards in `highlight_codeblock` (`10_000` / `10_001`).
const MAX_CODE_GUARDS: [u64; 2] = [10_000, 10_001];

/// Locates `highlight_codeblock(lang, code, ...) -> Option<HighlightedCode>`.
///
/// Inside `chat-model/src/highlight.rs`, it is the unique function that calls
/// the ANSI parser sibling in the same file and guards non-ANSI inputs against
/// the `10_000`-character limit.
pub fn highlight_codeblock(ix: &Index<'_>) -> Found<usize> {
   let funcs = ix.source(HIGHLIGHT_RS);
   let starts: BTreeSet<usize> = funcs.iter().map(|func| func.start).collect();
   // Newer builds drop panic references from `highlight_codeblock` itself while
   // keeping them in the ANSI wrapper it calls, so check both source functions
   // and their direct callers.
   let mut pool = BTreeSet::new();
   for func in funcs.iter() {
      pool.insert(func.start);
      for caller in func.callers() {
         pool.insert(caller.start);
      }
   }
   let candidates: Vec<usize> = pool
      .into_iter()
      .filter_map(|start| ix.func(start).ok())
      .filter(|func| {
         let calls_sibling = func
            .calls()
            .into_iter()
            .any(|target| target != func.start && starts.contains(&target));
         if !calls_sibling {
            return false;
         }
         func.steps().iter().any(|step| {
            match step.op {
               Op::Imm { value, .. } | Op::Cmp { value, .. } | Op::CmpMem { value, .. } => {
                  MAX_CODE_GUARDS.contains(&value)
               },
               _ => false,
            }
         })
      })
      .map(|func| func.start)
      .collect();
   let target = one("code highlight", &candidates)?;
   let func = ix.func(target)?;
   if crate::locate::stack_arity(ix, &func).is_some_and(|arity| arity > 6) {
      return Err(format!("code highlight at {target:#x} takes more than 6 arguments"));
   }
   Ok(target)
}
