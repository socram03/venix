//! `READY`, which Phoenix's session parses itself, past the gateway registry.

use crate::{
   Found,
   index::{
      Func,
      Index,
      Op,
      Reg,
      Value,
      flow,
   },
};

/// How many instructions open a READY caller before what tells it apart.
const HEAD: usize = 48;

/// `serde_json::from_slice::<Ready>`, `fn(out, &mut SliceRead)`, the first
/// call of the `READY` handler `ready`. The session's handler and its text
/// parse call it too.
pub fn ready_parse<'ix>(ix: &'ix Index<'ix>, ready: usize) -> Found<Func<'ix>> {
   let first = *ix
      .func(ready)?
      .calls()
      .first()
      .ok_or_else(|| format!("READY handler at {ready:#x} makes no call"))?;
   let parse = ix.func(first)?;
   let callers = parse.callers().len();
   if callers < 3 {
      return Err(format!(
         "READY's first call at {first:#x} has {callers} callers, too few for its parse"
      ));
   }
   Ok(parse)
}

/// `serde_json::from_slice::<ReadySupplemental>`, `fn(out, ptr, len) -> out`.
///
/// It is the `READY_SUPPLEMENTAL` handler's first call, which stores the text
/// it takes into its reader as it opens. Phoenix's session calls it on the
/// gateway frame too and never passes the event through the registry.
pub fn supplemental_text(ix: &Index<'_>, handler: usize) -> Found<usize> {
   let ptr = ix.isa.slot_arg(0).ok_or("no text argument register")?;
   let len = ix.isa.slot_arg(1).ok_or("no length argument register")?;
   let first = *ix
      .func(handler)?
      .calls()
      .first()
      .ok_or_else(|| format!("READY_SUPPLEMENTAL handler at {handler:#x} makes no call"))?;
   if !stores_text(&ix.func(first)?, ptr, len) {
      return Err(format!(
         "READY_SUPPLEMENTAL handler's first call at {first:#x} takes no text"
      ));
   }
   Ok(first)
}

/// The session's READY parse for text under 2 MB.
///
/// Takes `fn(out, ptr, len) -> out` (or `fn(out, state, ptr, len, ..) -> out`
/// from 2.0.101989): the caller of [`ready_parse`] that stores the text it
/// takes into its reader.
pub fn ready_text(ix: &Index<'_>, parse: &Func<'_>) -> Found<usize> {
   let ptr = ix.isa.slot_arg(0).ok_or("no text argument register")?;
   let len = ix.isa.slot_arg(1).ok_or("no length argument register")?;
   let direct = parse
      .callers()
      .filter(|func| stores_text(func, ptr, len))
      .one("READY text parse")
      .map(|func| func.start);
   if direct.is_ok() {
      return direct;
   }
   // From 2.0.101989, `ready_text` takes `(out, state, ptr, len, ..)` and
   // copies `(ptr, len)` into callee-saved registers before storing them into
   // the `SliceRead` deeper in the body.
   let (Some(ptr2), Some(len2)) = (ix.isa.slot_arg(1), ix.isa.slot_arg(2)) else {
      return direct;
   };
   parse
      .callers()
      .filter(|func| stores_text_tracked(ix, func, ptr2, len2))
      .one("READY text parse")
      .map(|func| func.start)
}

/// The session's READY handler and the gateway frame's text accessor it reads
/// READY's text through.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct ReadySource {
   /// The handler, a future's poll `fn(out, self, cx) -> out` that passes the
   /// text to [`ready_text`].
   pub handler: usize,
   /// `fn(&Frame) -> &str`. Discord reads READY's text through it again
   /// after the parse to hydrate guilds from the spans the parse recorded.
   pub text:    usize,
}

/// The caller of [`ready_text`] at `text` and the call whose result it passes
/// as the text.
pub fn ready_source(ix: &Index<'_>, text: usize) -> Found<ReadySource> {
   let ptr0 = ix.isa.slot_arg(0).ok_or("no text argument register")?;
   let ptr1 = ix.isa.slot_arg(1);
   let ret = ix.isa.ret();
   let find = |ptr: Reg| {
      let mut found = Vec::new();
      for site in ix.call_sites(text) {
         let Some(caller) = ix.function(site) else {
            continue;
         };
         let steps = caller.steps();
         let Some(at) = steps.iter().position(|step| step.at == site) else {
            continue;
         };
         let Some(call) = steps[..at].iter().rposition(flow::calls) else {
            continue;
         };
         let Op::Call(source) = steps[call].op else {
            continue;
         };
         let mut fed = false;
         flow::follow(ix.isa, &steps[call + 1..=at], ret, |step, holds| {
            if step.at == site {
               fed = holds(ptr);
            }
         });
         if fed {
            found.push((caller.start, source));
         }
      }
      found
   };
   let mut found = find(ptr0);
   if found.is_empty()
      && let Some(ptr1) = ptr1
   {
      found = find(ptr1);
   }
   let (handler, text) = crate::only(found, "READY text source")?;
   if crate::locate::stack_arity(ix, &ix.func(handler)?).is_some_and(|args| args > 8) {
      return Err(format!("READY handler {handler:#x} takes more than 8 arguments"));
   }
   Ok(ReadySource { handler, text })
}

/// Whether `func` stores `ptr` and `len` (tracked through CFG branches and
/// callee-saved register copies across its body) to adjacent words.
fn stores_text_tracked(ix: &Index<'_>, func: &Func<'_>, ptr: Reg, len: Reg) -> bool {
   const PTR_SEED: isize = 1 << 40;
   const LEN_SEED: isize = 2 << 40;
   let mut steps = func.steps();
   let Some(&first) = steps.first() else {
      return false;
   };
   let sp = ix.isa.sp();
   steps.splice(
      0..0,
      [(ptr, PTR_SEED), (len, LEN_SEED)].into_iter().map(|(reg, offset)| {
         crate::index::Step {
            at: first.at.wrapping_sub(1),
            len: 0,
            op: Op::Offset {
               reg,
               base: sp,
               offset,
            },
            writeback: None,
            writes: 0,
            ..first
         }
      }),
   );
   let mut ptr_stores = Vec::<(Reg, isize)>::new();
   let mut len_stores = Vec::<(Reg, isize)>::new();
   flow::walk(ix.isa, &steps, |_, step, regs| {
      let is_ptr = |reg: Reg| regs[usize::from(reg)] == flow::Val::Stack(PTR_SEED);
      let is_len = |reg: Reg| regs[usize::from(reg)] == flow::Val::Stack(LEN_SEED);
      match step.op {
         Op::Store {
            value: Value::Reg(value),
            base,
            offset,
            size: 8,
         } => {
            if is_ptr(value) {
               ptr_stores.push((base, offset));
            }
            if is_len(value) {
               len_stores.push((base, offset));
            }
         },
         Op::StorePair {
            values: [first, second],
            base,
            offset,
            size: 8,
         } => {
            if is_ptr(first) {
               ptr_stores.push((base, offset));
            }
            if is_len(second) {
               len_stores.push((base, offset + 8));
            }
         },
         _ => {},
      }
   });
   ptr_stores
      .iter()
      .any(|&(base, offset)| len_stores.contains(&(base, offset + 8)))
}

/// Whether `func` stores `ptr` and `len` as it got them to adjacent words.
fn stores_text(func: &Func<'_>, ptr: Reg, len: Reg) -> bool {
   let mut live = 1_u32 << ptr | 1 << len;
   let mut stored = Vec::<(Reg, Reg, isize)>::new();
   for step in func.head(HEAD) {
      let mut store = |value: Reg, base: Reg, offset: isize| {
         if live & 1 << value != 0 {
            stored.push((value, base, offset));
         }
      };
      match step.op {
         Op::Store {
            value: Value::Reg(value),
            base,
            offset,
            size: 8,
         } => store(value, base, offset),
         Op::StorePair {
            values: [first, second],
            base,
            offset,
            size: 8,
         } => {
            store(first, base, offset);
            store(second, base, offset + 8);
         },
         _ => {},
      }
      live &= !step.writes;
   }
   stored
      .iter()
      .any(|&(value, base, offset)| value == ptr && stored.contains(&(len, base, offset + 8)))
}
