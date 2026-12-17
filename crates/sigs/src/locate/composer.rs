//! The chat bar's button row, where `phoenix.ui.addComposerButton` draws.

#[cfg(desktop_locators)]
use iced_x86::{
   Decoder,
   DecoderOptions,
   FlowControl,
   OpKind,
};

use crate::{
   Found,
   index::{
      Func,
      Index,
      Isa,
      LITERAL_REACH,
      Op,
      Step,
      Value,
      flow::{
         Regs,
         Val,
         walk,
      },
   },
   locate::{
      CodePatch,
      clears,
   },
   one,
};

/// The chat bar's button row render, the one function loading the gift
/// button wrapper's `gift-button.wrap` element id.
///
/// It takes five arguments and returns its `AnyElement` through the return
/// slot on every desktop.
pub fn composer_buttons(ix: &Index<'_>) -> Found<usize> {
   ix.literal(b"gift-button.wrap")
      .one("composer buttons")
      .map(|func| func.start)
}

/// The emoji button's render when it is its own component, as from build
/// 101321, with the bar's signature. `None` while `bar` names the emoji
/// button's wrapper itself.
pub fn composer_emoji(ix: &Index<'_>, bar: usize) -> Found<Option<usize>> {
   let wrappers = ix.literal(b"emoji-tooltip");
   if wrappers.iter().any(|func| func.start == bar) {
      return Ok(None);
   }
   // Its tooltip key is pooled behind other text on macOS, so any load
   // reaching the key counts, not only the closest literal start.
   let labels = ix.funcs(
      ix.text(b"CHAT_INPUT_BUTTON_INSERT_EMOJI")
         .into_iter()
         .flat_map(|hit| ix.loads_of(hit.saturating_sub(LITERAL_REACH)..hit + 1))
         .map(|(site, _)| site),
   );
   wrappers
      .and(&labels)
      .one("composer emoji button")
      .map(|func| Some(func.start))
}

/// The branch that leaves the composer's Nitro gift button out, and the
/// patch jumping there unconditionally.
///
/// After the `gift-button.wrap` id, the button's block stores `Some` (`1`) in
/// an `Option` and jumps past the `None` store, a zero stored to the stack
/// (build 2383 reloads a register between the store and the jump). The first
/// branch to just before that store skips the button. On x86 it is a `jne
/// rel32`, patched to `nop; jmp` with the same displacement, its two opcode
/// bytes in one word so the rewrite is one atomic store.
pub fn composer_gift(ix: &Index<'_>) -> Found<CodePatch> {
   /// How many steps after the id the `Some` store comes.
   const BLOCK: usize = 128;
   /// How far before the `None` store the skipped button may end.
   const SKIP: usize = 0x20;
   /// How many steps after the `Some` store its jump may come, past the
   /// register loads 101557 makes on Windows between them.
   const GAP: usize = 6;
   // Windows build gb71ec80 pools the id without a NUL, so `literal` misses it.
   let ids = ix
      .text(b"gift-button.wrap")
      .into_iter()
      .flat_map(|text| ix.loads_of(text..text + 1))
      .map(|(site, _)| site)
      .collect::<Vec<_>>();
   let id = one("gift button id", &ids)?;
   let func = ix
      .function(id)
      .ok_or("gift button has no function bounds")?;
   let steps = func.steps();
   let mut regs = Vec::<Regs>::with_capacity(steps.len());
   walk(ix.isa, &steps, |_, _, before| regs.push(*before));
   let at = steps
      .iter()
      .position(|step| step.at == id)
      .ok_or("gift button id not decoded")?;
   let stores_one = |index: usize| {
      match steps[index].op {
         Op::Store {
            value: Value::Imm(1),
            size: 8,
            ..
         } => true,
         Op::Store {
            value: Value::Reg(reg),
            size: 8,
            ..
         } => regs[index][usize::from(reg)] == Val::Imm(1),
         _ => false,
      }
   };
   let after = (at..steps.len().min(at + BLOCK).saturating_sub(1))
      .find_map(|index| {
         let next = steps[index + 1..]
            .iter()
            .take(GAP)
            .find(|step| matches!(step.op, Op::Jump(_) | Op::Call(_) | Op::Branch(_)))?;
         match next.op {
            Op::Jump(after) if stores_one(index) => Some(after),
            _ => None,
         }
      })
      .ok_or("gift button stores no Some")?;
   let none = none_store(ix, &steps, &regs, after)?;
   let skips = |target: usize| (none.saturating_sub(SKIP)..=none).contains(&target);
   let first = steps
      .iter()
      .take_while(|step| step.at < none)
      .position(|step| matches!(step.op, Op::Branch(target) if skips(target)))
      .ok_or_else(|| format!("no branch skips the gift button before {none:#x}"))?;
   let Op::Branch(target) = steps[first].op else {
      return Err("the gift button skip is no branch".to_owned());
   };
   let site = steps[first].at;
   if let Isa::X86_64 { .. } = ix.isa {
      // From 101557 Linux tests three flags in a row, each skipping the button
      // with its own `jne`, and any of them taken always skips it.
      let patchable = |at: usize| ix.image.read(at, 2) == Some(&[0x0F, 0x85][..]) && at % 8 != 7;
      let jne = steps[first..]
         .iter()
         .take_while(|step| {
            !matches!(step.op, Op::Branch(to) | Op::Jump(to) if to != target)
               && !matches!(step.op, Op::Call(_) | Op::Ret)
         })
         .filter(|step| step.op == Op::Branch(target))
         .map(|step| step.at)
         .find(|&at| patchable(at))
         .ok_or_else(|| format!("the gift button branch at {site:#x} is no patchable jne"))?;
      return CodePatch::at(ix, jne, &[0x90, 0xE9]);
   }
   let delta = target.cast_signed() - site.cast_signed();
   if delta % 4 != 0 || !(-(1 << 27)..(1 << 27)).contains(&delta) {
      return Err(format!("gift button branch at {site:#x} out of B range"));
   }
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "checked 26-bit signed word offset"
   )]
   let jump = 0x1400_0000 | (((delta >> 2) as u32) & 0x03FF_FFFF);
   CodePatch::at(ix, site, &jump.to_le_bytes())
}

/// The chat pane's `+` attach button click handler:
/// `fn(pane, click_count, window, cx)`.
///
/// Clicking once opens the attach menu; double-clicking (`click_count == 2`)
/// opens the native file picker directly. Located from the `+` button's
/// `ta-attach` id in [`composer_buttons`] through its `on_click` closure
/// vtables, and verified against the popover tag offset read by the attach
/// menu switcher (`CHAT_ATTACH_UPLOAD_A_FILE` -> sole caller).
pub fn attach_click(ix: &Index<'_>) -> Found<usize> {
   const WINDOW: usize = 260;
   const SMALL: usize = 0x300;
   const DEPTH: usize = 6;
   const VTABLE_CALL_ONCE: usize = 0x18;
   const VTABLE_CALL_MUT: usize = 0x20;

   let popover_tag = attach_popover_tag(ix)?;
   let (bar, ta_loads) = attach_render(ix)?;
   let bar_steps = bar.flat_steps();
   // Win64 wraps on_click with a FnOnce adapter before the FnMut closure.
   let call_slots: &[_] = if matches!(ix.isa, Isa::X86_64 { win64: true }) {
      &[VTABLE_CALL_ONCE, VTABLE_CALL_MUT]
   } else {
      &[VTABLE_CALL_MUT]
   };

   let mut queue = std::collections::VecDeque::new();
   let mut seen = std::collections::BTreeSet::new();
   for load_site in ta_loads {
      let Some(start_idx) = bar_steps.iter().position(|step| step.at == load_site) else {
         continue;
      };
      for step in bar_steps.iter().skip(start_idx).take(WINDOW) {
         if let Op::Call(callee) = step.op
            && seen.insert(callee)
         {
            queue.push_back((callee, 0usize));
         }
      }
   }
   if queue.is_empty() {
      return Err("ta-attach load not decoded in composer buttons".into());
   }

   let mut matches = Vec::new();
   while let Some((addr, depth)) = queue.pop_front() {
      let Ok(func) = ix.func(addr) else {
         continue;
      };
      let steps = func.flat_steps();
      let checks_popover = steps.iter().any(|step| {
         matches!(
            step.op,
            Op::Load {
               offset,
               size: 8,
               ..
            } | Op::CmpMem {
               offset,
               size: 4 | 8,
               value: 2,
               ..
            } if offset == popover_tag
         )
      });
      let cmp_twos = steps
         .iter()
         .filter(|step| matches!(step.op, Op::Cmp { value: 2, .. } | Op::CmpMem { value: 2, .. }))
         .count();
      if checks_popover && cmp_twos >= 2 {
         matches.push(func.start);
         continue;
      }
      if depth >= DEPTH || func.size() > SMALL {
         continue;
      }
      for step in &steps {
         match step.op {
            Op::Call(target) => {
               if seen.insert(target) {
                  queue.push_back((target, depth + 1));
               }
            },
            Op::Jump(target) if !(func.start..func.end).contains(&target) => {
               if seen.insert(target) {
                  queue.push_back((target, depth + 1));
               }
            },
            Op::Addr { target, .. } => {
               for &offset in call_slots {
                  if let Some(slot) = target.checked_add(offset)
                     && let Some(callee) = ix.image.read_usize(slot)
                     && let Some(resolved) = resolve_vtable_callee(ix, callee)
                     && seen.insert(resolved)
                  {
                     queue.push_back((resolved, depth + 1));
                  }
               }
            },
            _ => {},
         }
      }
   }

   one("composer attach click handler", &matches)
}

/// Resolves a vtable slot target to an indexed function entry, following short
/// unindexed Win64 leaf adapters that tail-jump straight into the real handler.
fn resolve_vtable_callee(ix: &Index<'_>, callee: usize) -> Option<usize> {
   if ix.function(callee).is_some_and(|f| f.start == callee) {
      return Some(callee);
   }
   #[cfg(desktop_locators)]
   if matches!(ix.isa, Isa::X86_64 { win64: true }) {
      let bytes = ix.image.read(callee, 64)?;
      let mut decoder = Decoder::with_ip(64, bytes, callee as u64, DecoderOptions::NONE);
      for _ in 0..8 {
         if !decoder.can_decode() {
            break;
         }
         let insn = decoder.decode();
         match insn.flow_control() {
            FlowControl::UnconditionalBranch if insn.op0_kind() == OpKind::NearBranch64 => {
               let target = usize::try_from(insn.near_branch64()).ok()?;
               return ix.function(target).is_some_and(|f| f.start == target).then_some(target);
            },
            FlowControl::Next | FlowControl::ConditionalBranch => {},
            _ => break,
         }
      }
   }
   None
}

fn attach_render<'a>(ix: &'a Index<'a>) -> Found<(Func<'a>, Vec<usize>)> {
   let ta_attach: Vec<_> = ix
      .text(b"ta-attach")
      .into_iter()
      .flat_map(|hit| ix.loads_of(hit..hit + 1))
      .map(|(site, _)| site)
      .collect();
   let bar = ix.func(composer_buttons(ix)?)?;
   let bar = if matches!(ix.isa, Isa::X86_64 { win64: true })
      && !ta_attach.iter().any(|site| (bar.start..bar.end).contains(site))
   {
      // Win64 renders the attach component outside the gift-button wrapper.
      ix.funcs(ta_attach.iter().copied()).one("composer attach component")?
   } else {
      bar
   };
   let mut loads: Vec<_> = ta_attach
      .into_iter()
      .filter(|site| (bar.start..bar.end).contains(site))
      .collect();
   loads.sort_unstable();
   loads.dedup();
   if loads.is_empty() {
      return Err("ta-attach load not found in composer buttons".into());
   }
   Ok((bar, loads))
}

/// Reads the `ChatPaneView` popover-open tag offset (`== 2` when closed) from
/// the attach menu's sole caller (`pane_menu.rs`).
fn attach_popover_tag(ix: &Index<'_>) -> Found<isize> {
   let upload_menu = ix
      .funcs(
         ix.text(b"CHAT_ATTACH_UPLOAD_A_FILE")
            .into_iter()
            .flat_map(|hit| ix.loads_of(hit..hit + 1))
            .map(|(site, _)| site),
      )
      .and(&ix.funcs(
         ix.text(b"upload-file")
            .into_iter()
            .flat_map(|hit| ix.loads_of(hit..hit + 1))
            .map(|(site, _)| site),
      ))
      .one("attach upload menu")?;
   let switcher = upload_menu
      .callers()
      .one("attach popover switcher")?;
   let arg0 = ix.isa.arg(0).ok_or("no first argument register")?;
   let steps = switcher.flat_steps();
   let head_len = steps.len().min(48);
   let head = &steps[..head_len];
   if matches!(ix.isa, Isa::X86_64 { win64: true }) {
      // Win64 puts the return slot in rcx and compares the pane's dword tag in place.
      let pane = ix.isa.arg(1).ok_or("no pane argument register")?;
      let offsets: Vec<_> = head
         .iter()
         .filter_map(|step| match step.op {
            Op::CmpMem {
               base,
               offset,
               size: 4,
               value: 2,
            } if base == pane && offset > 0 => Some(offset),
            _ => None,
         })
         .collect();
      if !offsets.is_empty() {
         return crate::only(offsets, "attach popover tag offset");
      }
   }
   for (i, step) in head.iter().enumerate() {
      let Op::Load {
         reg: dst,
         base,
         offset,
         size: 8,
      } = step.op
      else {
         continue;
      };
      if base != arg0 || offset <= 0 {
         continue;
      }
      let compared_two = head[i + 1..]
         .iter()
         .take(3)
         .any(|next| matches!(next.op, Op::Cmp { reg, value: 2 } if reg == dst));
      if compared_two {
         return Ok(offset);
      }
   }
   Err("attach popover tag offset not found".to_owned())
}

/// The `None` store, a zero stored to the stack, that ends just before the
/// `Some` branch's jump target `after`.
fn none_store(ix: &Index<'_>, steps: &[Step], regs: &[Regs], after: usize) -> Found<usize> {
   /// How many register loads may sit between the store and the jump's
   /// target, where Windows 2.0.100825 reloads a register, 2.0.101321
   /// zeroes one and 2.0.101557's macOS x64 also spills one.
   const RELOADS: usize = 3;
   let end = steps
      .iter()
      .position(|step| step.at + usize::from(step.len) == after)
      .ok_or_else(|| format!("gift button jumps to {after:#x}, between steps"))?;
   (end.saturating_sub(RELOADS)..=end)
      .rev()
      .take_while(|&index| {
         index == end
            || (index + 1..=end).all(|later| {
               match steps[later].op {
                  Op::Load { .. } | Op::Imm { .. } => true,
                  Op::Store {
                     value: Value::Reg(_),
                     base,
                     ..
                  } => matches!(regs[later][usize::from(base)], Val::Stack(_)),
                  _ => false,
               }
            })
      })
      .find(|&index| {
         let (base, size) = match steps[index].op {
            Op::Store {
               value, base, size, ..
            } if value == Value::Imm(0) || Some(value) == ix.isa.zero().map(Value::Reg) => {
               (base, size)
            },
            _ => {
               let Some((base, _, size)) = clears(ix, &steps[index]) else {
                  return false;
               };
               (base, size)
            },
         };
         size == 8 && matches!(regs[index][usize::from(base)], Val::Stack(_))
      })
      .map(|index| steps[index].at)
      .ok_or_else(|| format!("gift button jumps to {after:#x}, after no None store"))
}

/// Locates the `Vec<AnyElement>` button collector called by `MiniPopover::render`
/// (`mini_popover.rs`) right before building the pill `Div`.
///
/// Both macOS arm64 and Windows x86-64 emit a non-inlined single-caller
/// collector (`(out: *mut Vec<AnyElement>, iter: *mut _) -> out`) directly
/// preceding the `div_new` call inside `MiniPopover::render`.
pub fn mini_popover_collect(
   ix: &Index<'_>,
   gpui: &crate::locate::gpui::Gpui,
) -> Found<usize> {
   const MIN_COLLECT_SIZE: usize = 128;
   let render = ix
      .source("mini_popover.rs")
      .filter(|func| {
         func.calls_at()
            .into_iter()
            .any(|(_, callee)| callee == gpui.div_flex)
      })
      .one("MiniPopover::render")?;

   let mut collector = None;
   for (_, callee) in render.calls_at() {
      if callee == gpui.div_new {
         break;
      }
      if let Ok(func) = ix.func(callee)
         && func.size() >= MIN_COLLECT_SIZE
         && func.callers().len() == 1
      {
         collector = Some(callee);
      }
   }
   let found = collector.ok_or_else(|| {
      format!(
         "MiniPopover::render @ {:#x} has no button collector before div_new",
         render.start
      )
   })?;
   crate::locate::hookable(ix, found)?;
   Ok(found)
}
