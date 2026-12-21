//! The composer's autocomplete state and the layout of its mention suggestion.

use std::collections::{
   BTreeSet,
   HashMap,
};

use iced_x86::{
   Decoder,
   DecoderOptions,
   Mnemonic,
   OpKind,
   Register,
};

use phoenix_hook::arm64::Insn;

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      Native,
      Op,
      Reg,
      Step,
      Value,
      flow::{
         self,
         Val,
      },
   },
   locate::{
      arg_offset,
      copies,
      regs_of,
      seeded_steps,
   },
   one,
   only,
};

const STRING: usize = 3 * size_of::<u64>();

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct EmojiFields {
   pub disc:   u64,
   pub first:  usize,
   pub second: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Autocomplete {
   pub build:      usize,
   /// Total integer argument slots including return slot (12 or 14 on x64, 11 on arm64).
   pub args:       usize,
   pub state_size: usize,
   pub none:       u32,
   pub trigger:    usize,
   pub query:      usize,
   pub items:      usize,
   pub item_size:  usize,
   pub label:      usize,
   pub insert:     usize,
   /// First words set to the absent niche, including a nested server avatar
   /// when present.
   pub absent:     Vec<usize>,
   /// Emoji item discriminant and its two `String` field offsets (`name`/`insert`),
   /// used to match and prioritize `:` emoji suggestions.
   pub emoji:      Option<EmojiFields>,
}

fn ranges(size: usize, fields: &mut [(usize, usize)]) -> Found<()> {
   fields.sort_unstable();
   let mut end = 0;
   for &(at, len) in fields.iter() {
      if at < end || at.checked_add(len).is_none_or(|next| next > size) {
         return Err(format!(
            "autocomplete: invalid {len}-byte field at {at} in {size} bytes"
         ));
      }
      end = at + len;
   }
   Ok(())
}

/// Whether the copy at `at` fills the slot the builder returns: from 2.0.101557
/// on Linux the slot stays in a callee-saved register across paths, so only the
/// `mov rdi, reg; memcpy; mov rax, reg; ret` around the copy names it.
fn copies_returned(ix: &Index<'_>, steps: &[Step], at: usize) -> bool {
   let Some(dest) = ix.isa.arg(0) else {
      return false;
   };
   let ret = ix.isa.ret();
   let Some(slot) = steps[..at].iter().rev().take(4).find_map(|step| {
      match step.op {
         Op::Move { dst, src } if dst == dest => Some(src),
         _ => None,
      }
   }) else {
      return false;
   };
   let tail = &steps[at + 1..];
   let Some(end) = tail.iter().position(|step| step.op == Op::Ret) else {
      return false;
   };
   tail[..end]
      .iter()
      .all(|step| !matches!(step.op, Op::Call(_) | Op::Jump(_) | Op::Branch(_)))
      && tail[..end]
         .iter()
         .any(|step| step.op == Op::Move { dst: ret, src: slot })
}

/// arm64 also inlines the final copy, keeping the return slot in a saved
/// register. Every adjacent load/store must copy the same bytes from one
/// stack object into the return slot, though the pairs can come out of order.
fn inline_return(steps: &[Step], regs: &[flow::Regs]) -> Option<(usize, isize)> {
   let mut parts = Vec::new();
   for (i, pair) in steps.windows(2).enumerate() {
      let (base, offset, size) = match pair[1].op {
         Op::VecStorePair {
            base, offset, size, ..
         } => (base, offset, 2 * isize::from(size)),
         Op::VecStore {
            base, offset, size, ..
         }
         | Op::Store {
            base, offset, size, ..
         } => (base, offset, isize::from(size)),
         _ => continue,
      };
      if arg_offset(regs[i + 1][usize::from(base)]) != Some(0) {
         continue;
      }
      let (from, at) = match (pair[0].op, pair[1].op) {
         (
            Op::VecLoadPair {
               regs,
               base,
               offset,
               size: a,
            },
            Op::VecStorePair {
               values, size: b, ..
            },
         ) if regs == values && a == b => (base, offset),
         (
            Op::VecLoad {
               reg,
               base,
               offset,
               size: a,
            },
            Op::VecStore { value, size: b, .. },
         )
         | (
            Op::Load {
               reg,
               base,
               offset,
               size: a,
            },
            Op::Store {
               value: Value::Reg(value),
               size: b,
               ..
            },
         ) if reg == value && a == b => (base, offset),
         _ => return None,
      };
      let Val::Stack(stack) = regs[i][usize::from(from)] else {
         return None;
      };
      parts.push((offset, stack.checked_add(at)?, size));
   }
   contiguous_return(&mut parts)
}

fn contiguous_return(parts: &mut [(isize, isize, isize)]) -> Option<(usize, isize)> {
   parts.sort_unstable();
   let &(_, start, _) = parts.first()?;
   let mut len = 0;
   for &(dest, src, size) in parts.iter() {
      if dest != len || src != start.checked_add(len)? || size <= 0 {
         return None;
      }
      len = len.checked_add(size)?;
   }
   (start.checked_add(len)? <= 0).then_some((usize::try_from(len).ok()?, start))
}

/// Locates the composer's autocomplete builder and item layout.
///
/// The x64 builders take twelve integer-class words including the return slot;
/// arm64 takes eleven integer words plus the return slot in `x8`. The original
/// slot is saved in the prologue and receives the final state copy.
pub fn autocomplete(ix: &Index<'_>) -> Found<Autocomplete> {
   let func = builder(ix)?;
   let build = func.start;
   let args = match (ix.isa, crate::locate::stack_arity(ix, &func)) {
      (Isa::Aarch64, Some(11)) => 11,
      (Isa::X86_64 { .. }, Some(12)) => 12,
      (Isa::X86_64 { .. }, Some(13 | 14)) => 14,
      (Isa::Thumb2, _) => return Err("autocomplete: unsupported ISA".into()),
      _ => return Err("autocomplete builder argument count changed".into()),
   };
   let out_reg = match ix.isa {
      Isa::Aarch64 => 8,
      Isa::X86_64 { .. } => ix.isa.arg(0).ok_or("no return slot")?,
      Isa::Thumb2 => return Err("autocomplete: unsupported ISA".into()),
   };
   let steps = seeded_steps(ix, func.flat_steps(), &[(out_reg, 0)]);
   let regs = regs_of(ix, &steps);
   let saved_out = steps
      .iter()
      .zip(&regs)
      .filter_map(|(step, regs)| {
         let Op::Store {
            value: Value::Reg(src),
            base,
            offset,
            size: 8,
         } = step.op
         else {
            return None;
         };
         let Val::Stack(base) = regs[usize::from(base)] else {
            return None;
         };
         (arg_offset(regs[usize::from(src)]) == Some(0)).then_some(base + offset)
      })
      .collect::<BTreeSet<_>>();
   let mut returns = copies(ix, &steps, &regs)
      .into_iter()
      .filter_map(|copy| {
         let into_out = match copy.dest {
            Val::Spilled { slot, bias: 0 } => saved_out.contains(&slot),
            _ => copies_returned(ix, &steps, copy.step),
         };
         let Val::Stack(src) = copy.src else {
            return None;
         };
         into_out.then_some((copy.len, src))
      })
      .collect::<Vec<_>>();
   if returns.is_empty() && ix.isa == Isa::Aarch64 {
      returns.extend(inline_return(&steps, &regs));
   }
   let (state_size, src) = only(returns, "autocomplete return copy")?;
   let none = empty_discriminant(ix, &steps, &regs, src)?;
   let callees = func.calls().into_iter().collect::<BTreeSet<_>>();
   let (trigger, query, items, item_size) = only(
      callees
         .into_iter()
         .filter_map(|at| selection(ix, &ix.func(at).ok()?))
         .collect(),
      "autocomplete selection",
   )?;
   ranges(state_size, &mut [
      (0, 4),
      (trigger, 4),
      (query, STRING),
      (items, STRING),
   ])?;
   let (label, insert, absent) = labelled_drop(ix, &steps, build, item_size)?;
   let emoji = emoji_fields(ix, &steps, item_size);
   Ok(Autocomplete {
      build,
      args,
      state_size,
      none: u32::try_from(none).map_err(|e| e.to_string())?,
      trigger,
      query,
      items,
      item_size,
      label,
      insert,
      absent,
      emoji,
   })
}

fn empty_discriminant(
   ix: &Index<'_>,
   steps: &[Step],
   regs: &[flow::Regs],
   src: isize,
) -> Found<u64> {
   let values = match ix.isa {
      Isa::X86_64 { .. } => {
         steps
            .iter()
            .zip(regs)
            .filter_map(|(step, regs)| {
               let Op::CmpMem {
                  base,
                  offset,
                  size: 4,
                  value,
               } = step.op
               else {
                  return None;
               };
               (regs[usize::from(base)] == Val::Stack(src.checked_sub(offset)?)).then_some(value)
            })
            .collect()
      },
      Isa::Aarch64 => {
         steps
            .iter()
            .enumerate()
            .filter_map(|(i, step)| {
               let Op::Load {
                  reg,
                  base,
                  offset,
                  size: 4 | 8,
               } = step.op
               else {
                  return None;
               };
               if regs[i][usize::from(base)] != Val::Stack(src.checked_sub(offset)?) {
                  return None;
               }
               for next in steps.iter().skip(i + 1).take(6) {
                  if let Op::Cmp { reg: cmp, value } = next.op
                     && cmp == reg
                  {
                     return Some(value);
                  }
                  if next.writes & (1 << reg) != 0 || flow::calls(next) {
                     return None;
                  }
               }
               None
            })
            .collect()
      },
      Isa::Thumb2 => Vec::new(),
   };
   only(values, "autocomplete empty discriminant")
}

fn builder<'a>(ix: &'a Index<'a>) -> Found<Func<'a>> {
   let candidates = ix
      .source("autocomplete_query.rs")
      .iter()
      .filter_map(|func| {
         let triggers: BTreeSet<_> = func
            .steps()
            .iter()
            .filter_map(|step| {
               match step.op {
                  Op::Cmp { value, .. } | Op::CmpMem { value, .. } => Some(value),
                  _ => None,
               }
            })
            .collect();
         b"#:@"
            .iter()
            .all(|&c| triggers.contains(&u64::from(c)))
            .then_some(func.start)
      })
      .collect::<Vec<_>>();
   ix.func(one("autocomplete builder", &candidates)?)
}

/// selected(previous, trigger, query, items) compares the previous trigger and
/// query, then scales the previous items' length by the item stride. Reading
/// the callee works both when the new items slice is in registers and when
/// Win64 puts it on the stack.
fn selection(ix: &Index<'_>, func: &Func<'_>) -> Option<(usize, usize, usize, usize)> {
   if ix.isa == Isa::Aarch64 {
      return selection_arm64(ix, func);
   }
   let (prev, trigger) = (ix.isa.arg(0)?, ix.isa.arg(1)?);
   let steps = seeded_steps(ix, func.head(48), &[(prev, 0)]);
   let regs = regs_of(ix, &steps);
   let field = |i: usize, base: Reg, offset: isize| {
      usize::try_from(arg_offset(regs[i][usize::from(base)])?.checked_add(offset)?).ok()
   };
   let mut trigger_field = None;
   let mut query = None;
   for (i, step) in steps.iter().enumerate().skip(1) {
      if trigger_field.is_some() && query.is_none() && flow::calls(step) {
         query = field(i, prev, 0);
         query?;
      } else if matches!(step.native, Native::X86(Mnemonic::Cmp | Mnemonic::Imul)) {
         let code = ix.image.read(step.at, usize::from(step.len))?;
         let ins = Decoder::new(64, code, DecoderOptions::NONE).decode();
         if ins.mnemonic() == Mnemonic::Cmp
            && ins.op0_kind() == OpKind::Memory
            && ins.memory_index() == Register::None
            && ins.op1_kind() == OpKind::Register
            && ins.op1_register().is_gpr32()
            && ins.op1_register().number() == usize::from(trigger)
            && query.is_none()
         {
            trigger_field = field(
               i,
               Reg::try_from(ins.memory_base().number()).ok()?,
               isize::try_from(ins.memory_displacement64().cast_signed()).ok()?,
            );
         } else if ins.mnemonic() == Mnemonic::Cmp
            && trigger_field.is_some()
            && query.is_none()
            && ins.op0_kind() == OpKind::Memory
            && ins.memory_index() == Register::None
            && ins.op1_kind() == OpKind::Register
            && ins.op1_register().is_gpr64()
         {
            // From 2.0.101557 the query's equality is inlined, comparing its
            // length first.
            let len = field(
               i,
               Reg::try_from(ins.memory_base().number()).ok()?,
               isize::try_from(ins.memory_displacement64().cast_signed()).ok()?,
            )?;
            query = Some(len.checked_sub(16)?);
         } else if ins.mnemonic() == Mnemonic::Imul
            && query.is_some()
            && ins.op_count() == 3
            && ins.op1_kind() == OpKind::Register
            && ins.op1_register().is_gpr64()
         {
            let Val::Spilled { slot, bias: 0 } = regs[i][ins.op1_register().number()] else {
               return None;
            };
            let len = usize::try_from(arg_offset(Val::Stack(slot))?).ok()?;
            let ptr = len.checked_sub(8)?;
            if !steps[..i].iter().enumerate().any(|(j, step)| {
               matches!(step.op,
               Op::Load {base, offset, size: 8, ..} if field(j, base, offset) == Some(ptr))
            }) {
               return None;
            }
            return Some((
               trigger_field?,
               query?,
               ptr.checked_sub(8)?,
               usize::try_from(ins.immediate(2)).ok()?,
            ));
         }
      }
   }
   None
}

fn compared_field(loaded: &[Option<usize>; 32], rn: Reg, rm: Reg, arg: Reg) -> Option<usize> {
   if rn == arg {
      loaded[usize::from(rm)]
   } else if rm == arg {
      loaded[usize::from(rn)]
   } else {
      None
   }
}

fn selection_arm64(ix: &Index<'_>, func: &Func<'_>) -> Option<(usize, usize, usize, usize)> {
   let (prev, trigger) = (ix.isa.arg(0)?, ix.isa.arg(1)?);
   let steps = seeded_steps(ix, func.flat_steps(), &[(prev, 0)]);
   let head = steps.len().min(64);
   let steps = &steps[..head];
   let regs = regs_of(ix, steps);
   let field = |i: usize, base: Reg, offset: isize| {
      usize::try_from(arg_offset(regs[i][usize::from(base)])?.checked_add(offset)?).ok()
   };
   let mut trigger_field = None;
   let mut query = None;
   let mut compared_len = None;
   let mut loaded_from: [Option<usize>; 32] = [None; 32];
   for (i, step) in steps.iter().enumerate().skip(1) {
      match step.op {
         Op::Load {
            reg,
            base,
            offset,
            size: 4 | 8,
         } => {
            loaded_from[usize::from(reg)] = field(i, base, offset);
         },
         Op::LoadPair {
            regs: [first, second],
            base,
            offset,
            size: 8,
         } => {
            let base_off = field(i, base, offset);
            loaded_from[usize::from(first)] = base_off;
            loaded_from[usize::from(second)] = base_off.and_then(|at| at.checked_add(8));
         },
         _ => {
            for r in 0..32u8 {
               if step.writes & (1 << r) != 0 {
                  loaded_from[usize::from(r)] = None;
               }
            }
         },
      }
      if trigger_field.is_none()
         && let Native::Arm64(Insn::CmpReg {
            rn,
            rm,
            wide: false,
         }) = step.native
      {
         trigger_field = compared_field(&loaded_from, rn, rm, trigger);
      } else if trigger_field.is_some() && query.is_none() {
         // 101652 inlines String equality: compare the length with the
         // incoming query length, then pass the adjacent pointer to memcmp.
         if let Native::Arm64(Insn::CmpReg { rn, rm, wide: true }) = step.native {
            compared_len = compared_field(&loaded_from, rn, rm, ix.isa.arg(3)?);
         } else if flow::calls(step) {
            query = field(i, prev, 0).filter(|&at| at != 0).or_else(|| {
               let ptr = loaded_from[usize::from(prev)]?;
               (ptr.checked_add(8)? == compared_len?).then(|| ptr.checked_sub(8))?
            });
            compared_len = None;
         }
      } else if query.is_some()
         && let Native::Arm64(Insn::Other(word)) = step.native
         && (word & 0x7FE0_FC00) == 0x1B00_7C00
      {
         // `mul xd, xn, xm` (`madd xd, xn, xm, xzr`).
         let rn = ((word >> 5) & 0x1F) as usize;
         let rm = ((word >> 16) & 0x1F) as usize;
         let (len, stride) = match (loaded_from[rn], regs[i][rm], loaded_from[rm], regs[i][rn]) {
            (Some(len), Val::Imm(stride), _, _) | (_, _, Some(len), Val::Imm(stride)) => {
               (len, usize::try_from(stride).ok()?)
            },
            _ => continue,
         };
         let ptr = len.checked_sub(8)?;
         let has_ptr = loaded_from.contains(&Some(ptr))
            || steps[..i].iter().enumerate().any(|(j, prev_step)| {
               match prev_step.op {
                  Op::Load {
                     base,
                     offset,
                     size: 8,
                     ..
                  }
                  | Op::LoadPair {
                     base,
                     offset,
                     size: 8,
                     ..
                  } => field(j, base, offset) == Some(ptr),
                  _ => false,
               }
            });
         if !has_ptr {
            continue;
         }
         return Some((trigger_field?, query?, ptr.checked_sub(8)?, stride));
      }
   }
   None
}

/// The label, insert and absent fields of the item drop whose insert String
/// a mention rewrites, which tells it from other drops of the same size.
fn labelled_drop(
   ix: &Index<'_>,
   steps: &[crate::index::Step],
   build: usize,
   size: usize,
) -> Found<(usize, usize, Vec<usize>)> {
   let rewrites = |at| rewrites_mention(ix, steps, at);
   let mut drops = item_drops(ix, build, size);
   let picks = drops
      .iter()
      .enumerate()
      .filter_map(|(at, drop)| {
         let [first, second] = drop.strings;
         match (rewrites(first), rewrites(second)) {
            (false, true) => Some((at, first, second)),
            (true, false) => Some((at, second, first)),
            _ => None,
         }
      })
      .collect::<Vec<_>>();
   let [(at, label, insert)] = picks[..] else {
      return Err(format!("autocomplete item drops: {drops:x?}"));
   };
   Ok((label, insert, drops.swap_remove(at).absent))
}

/// How deep [`item_drops`] looks below the builder for the item's drop glue.
const DROP_DEPTH: usize = 5;

/// The item's owned fields, read off `drop_in_place::<AutocompleteItem>`,
/// which the builder reaches when it replaces the previous items. Its body
/// is one call per field with the field's address:
///
/// ```text
/// drop(item): string(item + 0x10); option(item + 0x40); ..; string(item + 0x28);
///             ..; jmp avatar(item + 0x100)
/// option(s):  cmp qword [s], -1; jne string
/// avatar(a):  cmp qword [a + 8], -1; je ret; a += 8; jmp string
/// ```
///
/// From 2.0.101557 the option drops are inlined as `cmp qword [item + at],
/// -1; je next; string(item + at)`.
#[derive(Debug, PartialEq, Eq)]
struct ItemDrop {
   /// The two plain `String`s, label and insert in some order.
   strings: [usize; 2],
   /// Words set to `u64::MAX` for an absent field.
   absent:  Vec<usize>,
}

fn item_drops(ix: &Index<'_>, build: usize, size: usize) -> Vec<ItemDrop> {
   let mut seen = BTreeSet::new();
   let mut frontier = vec![build];
   let mut found = Vec::new();
   for _ in 0..DROP_DEPTH {
      let mut next = Vec::new();
      for func in frontier.into_iter().filter_map(|at| ix.func(at).ok()) {
         for callee in func.calls() {
            if seen.insert(callee) {
               next.push(callee);
               found.extend(drop_glue(ix, callee, size));
            }
         }
      }
      frontier = next;
   }
   found.dedup();
   found
}

/// An inlined Option drop on arm64 skips the call (or tail jump) when
/// the field's first word is the absent niche. Match the exact skip target.
fn arm_drop_guard(steps: &[Step], regs: &[flow::Regs], call: usize) -> Option<usize> {
   let after = steps.get(call + 1)?.at;
   let start = call.saturating_sub(6);
   steps[start..call].windows(3).enumerate().find_map(|(i, group)| {
      let Op::Load { reg, base, offset, size: 8 } = group[0].op else {
         return None;
      };
      if group[1].op != (Op::Cmp { reg, value: u64::MAX })
         || !matches!(group[2].native, Native::Arm64(Insn::BCond { cond: 0, target }) if target == after)
      {
         return None;
      }
      let base = arg_offset(regs[start + i][usize::from(base)])?;
      usize::try_from(base.checked_add(offset)?).ok()
   })
}

/// `func` as an item drop, when every call it makes drops one field.
fn drop_glue(ix: &Index<'_>, func: usize, size: usize) -> Option<ItemDrop> {
   let func = ix.func(func).ok()?;
   let item = ix.isa.arg(0)?;
   let steps = seeded_steps(ix, func.flat_steps(), &[(item, 0)]);
   let regs = regs_of(ix, &steps);
   // Win64 spills the item to its frame and reloads it before each call.
   let mut spills = HashMap::new();
   let mut fields = Vec::new();
   let mut guard = None;
   for (i, (step, state)) in steps.iter().zip(&regs).enumerate() {
      let field = |value: Val| {
         match value {
            Val::Spilled { slot, bias } => spills.get(&slot).map(|&at: &isize| at + bias),
            _ => arg_offset(value),
         }
      };
      if let Op::Store {
         value: Value::Reg(src),
         base,
         offset,
         size: 8,
      } = step.op
         && let Val::Stack(frame) = state[usize::from(base)]
         && arg_offset(state[usize::from(base)]).is_none()
         && let Some(at) = arg_offset(state[usize::from(src)])
      {
         spills.insert(frame + offset, at);
         continue;
      }
      let (callee, tail) = match step.op {
         Op::Call(target) => (target, false),
         Op::Jump(target) if !(func.start..func.end).contains(&target) => (target, true),
         Op::CmpMem {
            base,
            offset,
            size: 8,
            value: u64::MAX,
         } => {
            guard = field(state[usize::from(base)]).and_then(|at| at.checked_add(offset));
            continue;
         },
         Op::Ret => break,
         _ => continue,
      };
      let field = usize::try_from(field(state[usize::from(item)])?).ok()?;
      let guard = if ix.isa == Isa::Aarch64 {
         arm_drop_guard(&steps, &regs, i)
      } else {
         guard.take().and_then(|at| usize::try_from(at).ok())
      };
      fields.push((field, func.through_outlined(callee)?, guard));
      if tail {
         break;
      }
   }
   let callees = fields
      .iter()
      .map(|&(_, callee, _)| callee)
      .collect::<BTreeSet<_>>();
   let string = only(
      callees
         .iter()
         .copied()
         .filter(|&callee| niche_at(ix, callee).is_none())
         .collect(),
      "",
   )
   .ok()?;
   let mut strings = Vec::new();
   let mut absent = Vec::new();
   for (field, callee, guard) in fields {
      if callee == string {
         match guard {
            Some(at) if at == field => absent.push(at),
            Some(_) => return None,
            None => strings.push(field),
         }
         continue;
      }
      let niche = niche_at(ix, callee)?;
      if !reaches(ix, callee, string) {
         return None;
      }
      absent.push(field.checked_add(niche)?);
   }
   let strings: [usize; 2] = strings.try_into().ok()?;
   let mut spans = strings
      .iter()
      .chain(&absent)
      .map(|&at| (at, 8))
      .collect::<Vec<_>>();
   if absent.len() < 2 || ranges(size, &mut spans).is_err() {
      return None;
   }
   absent.sort_unstable();
   Some(ItemDrop { strings, absent })
}

/// Whether `func` calls, jumps or branches to `target`.
fn reaches(ix: &Index<'_>, func: usize, target: usize) -> bool {
   ix.func(func).is_ok_and(|func| {
      func.steps().iter().any(
         |step| matches!(step.op, Op::Call(at) | Op::Jump(at) | Op::Branch(at) if at == target),
      )
   })
}

/// Where a field drop tests its absent niche, as an offset from the address it
/// takes: `cmp qword [field + niche], -1` before anything else it calls.
fn niche_at(ix: &Index<'_>, func: usize) -> Option<usize> {
   const HEAD: usize = 6;
   let field = ix.isa.arg(0)?;
   let steps = seeded_steps(ix, ix.func(func).ok()?.head(HEAD), &[(field, 0)]);
   let regs = regs_of(ix, &steps);
   if ix.isa == Isa::Aarch64 {
      let mut loaded: [Option<usize>; 32] = [None; 32];
      for (i, step) in steps.iter().enumerate() {
         match step.op {
            Op::Load {
               reg,
               base,
               offset,
               size: 8,
            } => {
               loaded[usize::from(reg)] = arg_offset(regs[i][usize::from(base)])
                  .and_then(|at| usize::try_from(at.checked_add(offset)?).ok());
               continue;
            },
            Op::Cmp {
               reg,
               value: u64::MAX,
            } => {
               if let Some(at) = loaded[usize::from(reg)] {
                  return Some(at);
               }
            },
            _ => {},
         }
         match step.native {
            Native::Arm64(Insn::Writeback {
               rt,
               rn,
               imm,
               load: true,
            }) => {
               let pre_index = ix
                  .image
                  .read(step.at, 4)
                  .and_then(|b| <[u8; 4]>::try_from(b).ok())
                  .is_some_and(|b| (u32::from_le_bytes(b) & (1 << 11)) != 0);
               let delta = if pre_index { imm } else { 0 };
               loaded[usize::from(rt)] = arg_offset(regs[i][usize::from(rn)])
                  .and_then(|at| usize::try_from(at.checked_add(delta)?).ok());
            },
            Native::Arm64(Insn::CmnImm {
               rn,
               imm: 1,
               wide: true,
            }) => {
               if let Some(at) = loaded[usize::from(rn)] {
                  return Some(at);
               }
            },
            _ => {},
         }
      }
      return None;
   }
   steps.iter().zip(&regs).find_map(|(step, regs)| {
      match step.op {
         Op::CmpMem {
            base,
            offset,
            size: 8,
            value: u64::MAX,
         } => usize::try_from(arg_offset(regs[usize::from(base)])?.checked_add(offset)?).ok(),
         _ => None,
      }
   })
}

/// The builder refreshes a mention's insert String. Its loop maps both
/// Option<id> tags (0 and 1) to the same arm, then drops the old String at the
/// serialized insert offset.
fn rewrites_mention(ix: &Index<'_>, steps: &[crate::index::Step], insert: usize) -> bool {
   let Some(first) = ix.isa.arg(0) else {
      return false;
   };
   (0..steps.len()).any(|je| {
      let Some(target) = tag_arm(ix, steps, je) else {
         return false;
      };
      let Some(start) = steps.iter().position(|step| step.at == target) else {
         return false;
      };
      steps[start..].iter().take(36).enumerate().any(|(n, _)| {
         let Some(reg) = insert_address(ix, steps, start + n, insert) else {
            return false;
         };
         let mut arg = reg == first;
         for next in steps.iter().skip(start + n + 1).take(5) {
            if flow::calls(next) {
               return arg;
            }
            if next.writes & (1 << first) != 0 {
               arg = matches!(next.op, Op::Move {dst, src} if dst == first && src == reg);
            }
         }
         false
      })
   })
}

/// Where the `je`/`cbz` at `steps[je]` goes when the tag loaded just before it
/// is 0 or 1. Build 2498 folds the tags with `cmp tag, 1; adc tag, -1`; build
/// 100825 with `sub tag, 1` and a `cmov`/`csel` of zero on borrow, then `test`
/// or `cbz`, which 2.0.101557 loads as `mov tag, [items + index]`.
fn tag_arm(ix: &Index<'_>, steps: &[crate::index::Step], je: usize) -> Option<usize> {
   let Op::Branch(target) = steps[je].op else {
      return None;
   };
   if ix.isa == Isa::Aarch64 {
      let Native::Arm64(Insn::Cbz {
         rt: folded,
         nonzero: false,
         ..
      }) = steps[je].native
      else {
         return None;
      };
      let mut window = je.saturating_sub(4)..je;
      let has_subs = window.any(|at| {
         let Native::Arm64(Insn::Other(word)) = steps[at].native else {
            return false;
         };
         // `subs xd, xn, #1` (`0xF100_0400` masked on opcode + imm12 + shift)
         (word & 0xFFC0_0000) == 0xF100_0000
            && ((word >> 10) & 0xFFF) == 1
            && (word & 0x1F) as u8 == folded
            && at > 0
            && matches!(
               steps[at - 1].native,
               Native::Arm64(Insn::LoadReg { rt, size: 8, .. } | Insn::Load { rt, offset: 0, size: 8, .. })
               if rt == ((word >> 5) & 0x1F) as u8
            )
      });
      return has_subs.then_some(target);
   }
   if !matches!(steps[je].native, Native::X86(Mnemonic::Je)) {
      return None;
   }
   let decode = |step: &crate::index::Step| {
      let code = ix.image.read(step.at, usize::from(step.len))?;
      Some(Decoder::new(64, code, DecoderOptions::NONE).decode())
   };
   let loads = |at: usize, tag: Reg| {
      matches!(steps[at].op,
         Op::Load { reg, offset: 0, size: 8, .. }
         | Op::LoadIndexed { reg, offset: 0, size: 8, .. } if reg == tag)
   };
   let reg = |r: Register| Reg::try_from(r.number()).ok();
   let prev = je.checked_sub(1)?;
   let last = decode(&steps[prev])?;
   if last.mnemonic() == Mnemonic::Adc {
      let tag = reg(last.op0_register())?;
      let cmp = prev.checked_sub(1)?;
      let load = cmp.checked_sub(1)?;
      return (last.op1_kind() == OpKind::Immediate8to64
         && last.immediate(1) == u64::MAX
         && matches!(steps[cmp].op, Op::Cmp { reg, value: 1 } if reg == tag)
         && loads(load, tag))
      .then_some(target);
   }
   if last.mnemonic() != Mnemonic::Test
      || last.op0_kind() != OpKind::Register
      || last.op0_register() != last.op1_register()
   {
      return None;
   }
   let folded = reg(last.op0_register())?;
   let window = prev.saturating_sub(4)..prev;
   let cmov = window.clone().rev().find(|&at| {
      decode(&steps[at]).is_some_and(|ins| {
         matches!(ins.mnemonic(), Mnemonic::Cmovae | Mnemonic::Cmovb)
            && reg(ins.op0_register()) == Some(folded)
      })
   })?;
   (window.start..cmov)
      .any(|at| {
         decode(&steps[at]).is_some_and(|ins| {
            let Some(tag) = reg(ins.op0_register()) else {
               return false;
            };
            ins.mnemonic() == Mnemonic::Sub
               && ins.op1_kind() == OpKind::Immediate8to64
               && ins.immediate(1) == 1
               && at > 0
               && loads(at - 1, tag)
         })
      })
      .then_some(target)
}

/// The register `steps[at]` points at an item's insert String: `add reg, base, insert`
/// after the item's address (`items + index`), or the `lea reg, [items + index + insert]`
/// macOS x64 folds that into.
fn insert_address(
   ix: &Index<'_>,
   steps: &[crate::index::Step],
   at: usize,
   insert: usize,
) -> Option<Reg> {
   let step = &steps[at];
   if let Op::Offset { reg, base, offset } = step.op {
      match ix.isa {
         Isa::Aarch64 => {
            if usize::try_from(offset) != Ok(insert) {
               return None;
            }
            // Require `base` to be an item address (`add base, items, index`)
            // rather than a field offset on an unrelated stack-loaded struct.
            let is_item_ptr = steps[at.saturating_sub(4)..at].iter().any(|prev| {
               matches!(
                  prev.native,
                  Native::Arm64(Insn::Other(word))
                     if (word & 0xFFE0_FC00) == 0x8B00_0000 && (word & 0x1F) as Reg == base
               )
            });
            return is_item_ptr.then_some(reg);
         },
         Isa::X86_64 { .. } | Isa::Thumb2 => {
            return (reg == base && usize::try_from(offset) == Ok(insert)).then_some(reg);
         },
      }
   }
   if !matches!(step.native, Native::X86(Mnemonic::Lea)) {
      return None;
   }
   let bytes = ix.image.read(step.at, usize::from(step.len))?;
   let lea = Decoder::new(64, bytes, DecoderOptions::NONE).decode();
   if lea.memory_index() == Register::None
      || lea.memory_displacement64() != u64::try_from(insert).ok()?
   {
      return None;
   }
   Reg::try_from(lea.op0_register().full_register().number()).ok()
}

/// Locates the Emoji item discriminant and its two `String` field offsets
/// (`name`/`insert`) from the builder's item loop, where an Emoji item under
/// trigger `:` clones one `String` into the other (`clone_from(item + a, item + b)`).
fn emoji_fields(ix: &Index<'_>, steps: &[Step], item_size: usize) -> Option<EmojiFields> {
   let (arg0, arg1) = (ix.isa.arg(0)?, ix.isa.arg(1)?);
   for je in 0..steps.len() {
      if tag_arm(ix, steps, je).is_none() {
         continue;
      }
      // Look right after the mention branch for `cmp folded, #k; b.eq/je target`.
      for cmp_idx in (je + 1)..steps.len().min(je + 6) {
         let Op::Cmp { value: folded, .. } = steps[cmp_idx].op else {
            continue;
         };
         let Some(branch) = steps.get(cmp_idx + 1) else {
            continue;
         };
         let Op::Branch(target) = branch.op else {
            continue;
         };
         let Some(start) = steps.iter().position(|step| step.at == target) else {
            continue;
         };
         // The target checks trigger == ':' (0x3a), then passes `(item + first, item + second)`.
         let has_colon = steps[start..]
            .iter()
            .take(4)
            .any(|step| matches!(step.op, Op::Cmp { value: 0x3a, .. } | Op::CmpMem { value: 0x3a, .. }));
         if !has_colon {
            continue;
         }
         let mut fields = [None; 32];
         for step in steps[start..].iter().take(12) {
            if flow::calls(step) {
               if let (Some((b0, o0)), Some((b1, o1))) =
                  (fields[usize::from(arg0)], fields[usize::from(arg1)])
                  && b0 == b1
                  && o0 != o1
                  && o0 + STRING <= item_size
                  && o1 + STRING <= item_size
               {
                  return Some(EmojiFields {
                     disc:   folded + 1,
                     first:  o0,
                     second: o1,
                  });
               }
               break;
            }
            let field = match step.op {
               Op::Offset { reg, base, offset } => usize::try_from(offset)
                  .ok()
                  .filter(|&off| off > 0 && off + STRING <= item_size)
                  .map(|off| (reg, (base, off))),
               Op::Move { dst, src } => fields[usize::from(src)].map(|field| (dst, field)),
               _ => None,
            };
            for (reg, known) in fields.iter_mut().enumerate() {
               if step.writes & (1 << reg) != 0 {
                  *known = None;
               }
            }
            if let Some((reg, field)) = field {
               fields[usize::from(reg)] = Some(field);
            }
         }
      }
   }
   None
}

#[cfg(test)]
mod tests {
   use super::{
      contiguous_return,
      ranges,
   };
   #[test]
   fn inline_return_needs_the_whole_stack_object_in_order_at_the_destination() {
      assert_eq!(
         contiguous_return(&mut [(16, -24, 8), (0, -40, 16)]),
         Some((24, -40))
      );
      assert_eq!(contiguous_return(&mut [(0, -40, 16), (24, -24, 8)]), None);
      assert_eq!(contiguous_return(&mut [(0, -40, 16), (16, -32, 8)]), None);
      assert_eq!(contiguous_return(&mut [(0, -40, 16), (0, -40, 16)]), None);
      assert_eq!(contiguous_return(&mut [(0, -8, 16)]), None);
   }

   #[test]
   fn complete_fields_fit_without_aliasing() {
      assert!(ranges(32, &mut [(8, 24), (0, 4)]).is_ok());
      assert!(ranges(3, &mut [(0, 4)]).is_err());
      assert!(ranges(32, &mut [(9, 24)]).is_err());
      assert!(ranges(64, &mut [(8, 24), (16, 24)]).is_err());
      assert!(ranges(usize::MAX, &mut [(usize::MAX - 1, 24)]).is_err());
   }
}
