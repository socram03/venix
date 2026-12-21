//! A hook's way in and out on Win64, which gives each argument the next place,
//! whatever its kind: the first four in `rcx`, `rdx`, `r8` and `r9` or in
//! `xmm0` to `xmm3`, the rest on the stack above 32 bytes of home space. A
//! detour that is one Rust function cannot take both kinds in a place, so
//! [`enter`] reads every place into a [`Call`] and [`forward`] puts them back,
//! each with unwind info, since Discord's Rust unwinds through them.
//!
//! [`Call::x`] holds the nine places, the first four from the integer
//! registers, and [`Call::d`] the four float registers.

use super::Call;

unsafe extern "C-unwind" {
   /// Entered by a hook's detour with its `fn(&Call) -> usize` in `rax`.
   #[link_name = "sunbird_elements_enter"]
   pub fn enter();
   #[link_name = "sunbird_elements_forward"]
   fn sunbird_elements_forward(target: unsafe extern "C" fn(), call: &Call) -> usize;
}

/// Calls `target` with the places of `call`.
///
/// # Safety
/// `target` takes what `call` holds, in at most nine places.
pub unsafe fn forward(target: unsafe extern "C" fn(), call: &Call) -> usize {
   // SAFETY: forwarded from the caller.
   unsafe { sunbird_elements_forward(target, call) }
}

// `Call` is `#[repr(C)]`: `x` at 0, `d` at 0x48. A caller's place `n` is at
// `rsp + 8 + 8 * n` on entry, under the return address.
const _: () = {
   assert!(std::mem::offset_of!(Call, d) == 0x48);
   assert!(size_of::<Call>() == 0x68);
};

std::arch::global_asm!(
   ".text",
   ".globl sunbird_elements_enter",
   ".def sunbird_elements_enter; .scl 2; .type 32; .endef",
   ".p2align 4",
   ".seh_proc sunbird_elements_enter",
   "sunbird_elements_enter:",
   // Home space, then the `Call`, keeping `rsp` 16-byte aligned for the call.
   "sub rsp, 0x88",
   ".seh_stackalloc 0x88",
   ".seh_endprologue",
   "mov [rsp + 0x20], rcx",
   "mov [rsp + 0x28], rdx",
   "mov [rsp + 0x30], r8",
   "mov [rsp + 0x38], r9",
   "mov rcx, [rsp + 0xB0]",
   "mov [rsp + 0x40], rcx",
   "mov rcx, [rsp + 0xB8]",
   "mov [rsp + 0x48], rcx",
   "mov rcx, [rsp + 0xC0]",
   "mov [rsp + 0x50], rcx",
   "mov rcx, [rsp + 0xC8]",
   "mov [rsp + 0x58], rcx",
   "mov rcx, [rsp + 0xD0]",
   "mov [rsp + 0x60], rcx",
   "movsd qword ptr [rsp + 0x68], xmm0",
   "movsd qword ptr [rsp + 0x70], xmm1",
   "movsd qword ptr [rsp + 0x78], xmm2",
   "movsd qword ptr [rsp + 0x80], xmm3",
   "lea rcx, [rsp + 0x20]",
   "call rax",
   "add rsp, 0x88",
   "ret",
   ".seh_endproc",
   "",
   ".globl sunbird_elements_forward",
   ".def sunbird_elements_forward; .scl 2; .type 32; .endef",
   ".p2align 4",
   ".seh_proc sunbird_elements_forward",
   "sunbird_elements_forward:",
   // Home space and places four to eight, aligned for the call.
   "sub rsp, 0x48",
   ".seh_stackalloc 0x48",
   ".seh_endprologue",
   "mov rax, rcx",
   "mov rcx, [rdx + 0x20]",
   "mov [rsp + 0x20], rcx",
   "mov rcx, [rdx + 0x28]",
   "mov [rsp + 0x28], rcx",
   "mov rcx, [rdx + 0x30]",
   "mov [rsp + 0x30], rcx",
   "mov rcx, [rdx + 0x38]",
   "mov [rsp + 0x38], rcx",
   "mov rcx, [rdx + 0x40]",
   "mov [rsp + 0x40], rcx",
   "movsd xmm0, qword ptr [rdx + 0x48]",
   "movsd xmm1, qword ptr [rdx + 0x50]",
   "movsd xmm2, qword ptr [rdx + 0x58]",
   "movsd xmm3, qword ptr [rdx + 0x60]",
   "mov rcx, [rdx]",
   "mov r8, [rdx + 0x10]",
   "mov r9, [rdx + 0x18]",
   "mov rdx, [rdx + 0x08]",
   "call rax",
   "add rsp, 0x48",
   "ret",
   ".seh_endproc",
);

#[cfg(test)]
mod tests {
   use super::Call;
   use crate::elements::{Hook, PassFn};

   #[test]
   fn detour_preserves_float_registers_color_and_ninth_place() {
      type Paint = unsafe extern "C" fn(
         usize, f32, f32, usize, usize, f32, usize, *const [f32; 4], usize,
      ) -> usize;
      static COLOR: [f32; 4] = [0.25, 0.5, 0.75, 1.0];
      static HOOK: Hook = hook!("nine places", pass);

      unsafe fn pass(call: Call) -> usize {
         // SAFETY: this test sets the original to the matching Paint before calling the detour.
         unsafe { HOOK.pass(&call) }
      }

      extern "C" fn original(
         window: usize,
         x: f32,
         y: f32,
         id: usize,
         flags: usize,
         scale: f32,
         layer: usize,
         color: *const [f32; 4],
         ninth: usize,
      ) -> usize {
         if (window, id, flags, layer) == (11, 33, 44, 66)
            && [x, y, scale].map(f32::to_bits) == [1.25, -2.5, 3.75].map(f32::to_bits)
            && std::ptr::eq(color, &raw const COLOR)
         {
            ninth
         } else {
            0
         }
      }

      let target: Paint = original;
      HOOK.original.store(target as *mut _, std::sync::atomic::Ordering::Release);
      // SAFETY: the naked Win64 detour captures all nine places and forwards them to target.
      let paint = unsafe { std::mem::transmute::<PassFn, Paint>(HOOK.detour) };
      let sentinel = 0x1234_5678_9abc_def0;
      // SAFETY: the detour and original share the Paint signature and COLOR is static.
      let result = unsafe { paint(11, 1.25, -2.5, 33, 44, 3.75, 66, &raw const COLOR, sentinel) };
      assert_eq!(result, sentinel);
   }
}
