//! `leyline::tooltip_view::Tooltip::render`, which paints every native Mana
//! tooltip bubble (including `Clickable` hover tooltips) with Discord's own
//! surface, border, caret, shadow, and fade animation.
//!
//! Locating the render entry plus the `text` (`SharedString`) and
//! `custom_content` (`Option<Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>>`)
//! offsets lets Sunbird render rich GPUI tooltips (headings, icons, circular
//! user avatars) inside Discord's native tooltip bubble without replacing the
//! tooltip layer or breaking hover timing.

use std::collections::BTreeSet;

use crate::{
   Found,
   index::{
      Index,
      Op,
      Reg,
      Step,
      flow,
   },
   locate::{
      abi::{
         Abi,
         Arg,
      },
      entry_hookable,
   },
   one,
};

const SHAKE_ANCHOR: &[u8] = b"mana-tooltip-shake";
const CTA_ANCHOR: &[u8] = b"mana-cta-tooltip-bubble";

/// Located `leyline::tooltip_view::Tooltip::render` entry and struct offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TooltipRender {
   /// `fn(out, args)` (`args_arg = 1`) or `fn(out, flag, args)` (`args_arg = 2`),
   /// where `args` holds `{ tooltip: &Tooltip, cx: &&mut App, window: &mut Window }`.
   pub render:         usize,
   /// 0-based argument index carrying `*const RenderArgs` (`1` or `2`).
   pub args_arg:       usize,
   /// Byte offset of `text: SharedString` inside `Tooltip`.
   pub text:           usize,
   /// Byte offset of `custom_content: Option<Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>>`
   /// inside `Tooltip` (16-byte fat pointer: `data` at `+0`, `vtable` at `+8`).
   pub custom_content: usize,
}

/// Locates `leyline::tooltip_view::Tooltip::render` and its `text` and
/// `custom_content` fields.
pub fn tooltip_render(ix: &Index<'_>) -> Found<TooltipRender> {
   let render_addr = find_render(ix)?;
   let render = ix.func(render_addr)?;
   entry_hookable(ix, render.start)?;
   let steps = render.steps();
   // Check which argument index actually carries `*const RenderArgs` before
   // verifying ABI: `Abi::plain(&[Ptr, Ptr])` also accepts a 3-arg function
   // whose second arg is an unused scalar (`fn(out, flag, args)` in 2.0.101989).
   let (args_arg, this_at, this_reg) = [1_usize, 2_usize]
      .into_iter()
      .find_map(|idx| {
         let reg = ix.isa.arg(idx)?;
         let (at, this_reg) = find_tooltip_load(ix, &steps, reg)?;
         Some((idx, at, this_reg))
      })
      .ok_or_else(|| {
         format!(
            "Tooltip::render {:#x} does not load &Tooltip from [args+0]",
            render.start
         )
      })?;
   match args_arg {
      1 => Abi::plain(&[Arg::Ptr, Arg::Ptr]).check(ix, "Tooltip::render", render.start)?,
      2 => {
         Abi::plain(&[Arg::Ptr, Arg::Scalar, Arg::Ptr]).check(
            ix,
            "Tooltip::render",
            render.start,
         )?;
      },
      _ => unreachable!(),
   }

   let candidates = prologue_rc_fields(&steps[this_at..], this_reg);
   if candidates.is_empty() {
      return Err(format!(
         "Tooltip::render {:#x} checks no Option<Rc<dyn Fn>> fields in prologue",
         render.start
      ));
   }

   let custom_content = find_custom_content(&steps, &candidates).ok_or_else(|| {
      format!(
         "Tooltip::render {:#x} has no 2-arg custom_content callback among {candidates:#x?}",
         render.start
      )
   })?;

   let text = find_text_field(ix, &steps, this_reg, &steps[this_at..]).ok_or_else(|| {
      format!(
         "Tooltip::render {:#x} has no SharedString text field",
         render.start
      )
   })?;

   Ok(TooltipRender {
      render: render.start,
      args_arg,
      text,
      custom_content,
   })
}

fn funcs_loading(ix: &Index<'_>, needle: &[u8]) -> BTreeSet<usize> {
   ix.text(needle)
      .into_iter()
      .flat_map(|at| ix.loads_of(at..at + 1))
      .filter_map(|(site, _)| ix.function(site).map(|f| f.start))
      .collect()
}

fn find_render(ix: &Index<'_>) -> Found<usize> {
   let shake = funcs_loading(ix, SHAKE_ANCHOR);
   let cta = funcs_loading(ix, CTA_ANCHOR);
   let direct: Vec<usize> = shake.intersection(&cta).copied().collect();
   if !direct.is_empty() {
      return one("Tooltip::render (mana-tooltip-shake & mana-cta-tooltip-bubble)", &direct);
   }
   // Builds since 2.0.101989 outline the CTA bubble helper while keeping
   // `mana-tooltip-shake` in `Tooltip::render` itself.
   let via_helper: Vec<usize> = shake
      .iter()
      .copied()
      .filter(|&addr| {
         ix.func(addr)
            .is_ok_and(|func| func.calls().iter().any(|callee| cta.contains(callee)))
      })
      .collect();
   one(
      "Tooltip::render (mana-tooltip-shake & mana-cta-tooltip-bubble)",
      &via_helper,
   )
}

/// Finds the prologue load `this_reg = [args + 0]` where `args` starts in `args_reg`.
fn find_tooltip_load(ix: &Index<'_>, steps: &[Step], args_reg: Reg) -> Option<(usize, Reg)> {
   let mut found = None;
   let mut idx = 0usize;
   let limit = steps.len().min(60);
   flow::follow(ix.isa, &steps[..limit], args_reg, |step, holds| {
      if found.is_none()
         && let Op::Load {
            reg,
            base,
            offset: 0,
            size: 8,
         } = step.op
         && holds(base)
      {
         found = Some((idx + 1, reg));
      }
      idx += 1;
   });
   found
}

/// Collects the `Option<Rc<dyn Fn>>` qword offsets on `this_reg` checked against
/// null in the prologue's fast-path guard (typically `+0x68`, `+0x78`, `+0x88`).
fn prologue_rc_fields(steps: &[Step], this_reg: Reg) -> Vec<usize> {
   let mut fields = BTreeSet::new();
   for step in steps.iter().take(48) {
      match step.op {
         Op::Load {
            base,
            offset,
            size: 8,
            ..
         }
         | Op::CmpMem {
            base,
            offset,
            size: 8,
            value: 0,
         } if base == this_reg && (0x40..=0x140).contains(&offset) && offset % 8 == 0 => {
            if let Ok(off) = usize::try_from(offset) {
               fields.insert(off);
            }
         },
         Op::Call(_) => break,
         _ => {},
      }
   }
   // Keep only offsets that belong to a triple spaced by 0x10 (3 fat pointers),
   // falling back to all discovered aligned qword offsets if the layout changes.
   let triple: Vec<usize> = fields
      .iter()
      .copied()
      .filter(|&off| {
         (fields.contains(&(off + 0x10)) && fields.contains(&(off + 0x20)))
            || (off >= 0x10 && fields.contains(&(off - 0x10)) && fields.contains(&(off + 0x10)))
            || (off >= 0x20 && fields.contains(&(off - 0x20)) && fields.contains(&(off - 0x10)))
      })
      .collect();
   if triple.is_empty() {
      fields.into_iter().collect()
   } else {
      triple
   }
}

/// Identifies the 2-arg `Fn(&mut Window, &mut App) -> AnyElement` slot (`+0x88`)
/// among `candidates`: its invocation window loads `vtable + 0x28` (`Fn::call`)
/// AND loads `Window` from `[args + 0x10]`.
fn find_custom_content(steps: &[Step], candidates: &[usize]) -> Option<usize> {
   let mut matched = BTreeSet::new();
   for (at, step) in steps.iter().enumerate() {
      let off = match step.op {
         Op::Load {
            offset, size: 8, ..
         } => usize::try_from(offset).ok(),
         _ => None,
      };
      let Some(off) = off.filter(|o| candidates.contains(o)) else {
         continue;
      };
      let window = &steps[at..steps.len().min(at + 36)];
      let loads_vtable_call = window.iter().any(|s| {
         matches!(
            s.op,
            Op::Load {
               offset: 0x28,
               size: 8,
               ..
            }
         )
      });
      let loads_vtable_align = window.iter().any(|s| {
         matches!(
            s.op,
            Op::Load {
               offset: 0x10,
               size: 8,
               ..
            }
         )
      });
      // `Window` sits at `[args + 0x10]` and `App` is loaded via `[cx_ptr + 0]`,
      // so the 2-arg `Fn(&mut Window, &mut App)` site has BOTH a `+0x10` load
      // for Window AND a `+0x10` load for `vtable.align` (at least two `+0x10`
      // qword loads before the indirect call, whereas the 1-arg `Fn(&App)` site
      // at `+0x78` has only one `+0x10` load for `vtable.align`).
      let load_0x10_count = window
         .iter()
         .filter(|s| {
            matches!(
               s.op,
               Op::Load {
                  offset: 0x10,
                  size: 8,
                  ..
               }
            )
         })
         .count();
      let loads_rc_vtable = window.iter().any(|s| {
         matches!(
            s.op,
            Op::Load {
               offset,
               size: 8,
               ..
            } if usize::try_from(offset).ok() == Some(off + 8)
         ) || matches!(
            s.op,
            Op::LoadPair {
               offset,
               size: 8,
               ..
            } if usize::try_from(offset).ok() == Some(off)
         )
      });
      if loads_vtable_call && loads_vtable_align && loads_rc_vtable && load_0x10_count >= 2 {
         matched.insert(off);
      }
   }
   (matched.len() == 1).then(|| *matched.iter().next().unwrap())
}

/// Finds `text: SharedString` (`+0x08`): sits 24 (`0x18`) bytes before the first
/// `Option<SharedString>` (`0xff`-checked byte in the prologue), and is compared
/// against `0x19` (`SharedString::ARC`) in `render`.
fn find_text_field(
   ix: &Index<'_>,
   all_steps: &[Step],
   this_reg: Reg,
   prologue: &[Step],
) -> Option<usize> {
   let limit = prologue.len().min(40);
   let mut opt_strings = BTreeSet::new();
   let mut idx = 0usize;
   flow::follow(ix.isa, &prologue[..limit], this_reg, |step, holds| {
      let at = idx;
      idx += 1;
      match step.op {
         Op::Load {
            reg,
            base,
            offset,
            size: 1,
         } if holds(base) && (0x18..=0x60).contains(&offset) && offset % 8 == 0 => {
            let checked_none = prologue[at + 1..limit.min(at + 20)]
               .iter()
               .any(|s| matches!(s.op, Op::Cmp { reg: r, value } if r == reg && (value & 0xff) == 0xff));
            if checked_none && let Ok(off) = usize::try_from(offset) {
               opt_strings.insert(off);
            }
         },
         Op::CmpMem {
            base,
            offset,
            size: 1,
            value,
         } if holds(base)
            && (0x18..=0x60).contains(&offset)
            && offset % 8 == 0
            && (value & 0xff) == 0xff =>
         {
            if let Ok(off) = usize::try_from(offset) {
               opt_strings.insert(off);
            }
         },
         _ => {},
      }
   });
   let first_opt = opt_strings.into_iter().next()?;
   let candidate = first_opt.checked_sub(0x18)?;
   // Confirm `render` actually inspects `SharedString::ARC` (0x19) on a field at `candidate`.
   let verified = all_steps.iter().enumerate().any(|(at, step)| {
      match step.op {
         Op::CmpMem {
            offset,
            size: 1,
            value,
            ..
         } if usize::try_from(offset).ok() == Some(candidate) && (value & 0xff) == 0x19 => true,
         Op::Load {
            offset,
            size: 1 | 8,
            ..
         } if usize::try_from(offset).ok() == Some(candidate) => {
            all_steps[at + 1..all_steps.len().min(at + 6)]
               .iter()
               .any(|s| matches!(s.op, Op::Cmp { value, .. } if (value & 0xff) == 0x19))
         },
         _ => false,
      }
   });
   verified.then_some(candidate)
}
