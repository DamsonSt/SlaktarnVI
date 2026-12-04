//! `VICTORY_FSR4_MODEL=lite`: FSR 4's smaller "Lite" model on a card AMD's
//! upscaler does not offer it to. The DLL has the model, but its provider
//! takes only the Steam Deck's chip and some APUs; desktop RDNA 2 cards are
//! given the larger RDNA 2 model. Each provider says for itself whether it
//! serves a device: here, in the loaded copy only (the file and its signature
//! stay as they are), Lite's says yes and the RDNA 2 model's says no.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::Diagnostics::Debug::{FlushInstructionCache, ReadProcessMemory};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// One provider's support check in the known build of the upscaler
/// (FidelityFX SDK 2.4, FSR 4.1.2): where it is, how it begins, and what it
/// is made to do instead.
struct Check {
    at: usize,
    begins: &'static [u8],
    instead: [u8; 3],
}

const CHECKS: [Check; 2] = [
    // Lite: `mov al, 1; ret`.
    Check {
        at: 0x7cd0,
        begins: &[
            0x48, 0x83, 0xec, 0x48, 0x48, 0x8b, 0xc2, 0x48, 0x85, 0xd2, 0x74, 0x5d, 0x48, 0x8d,
            0x54, 0x24, 0x20, 0x48, 0x8b, 0xc8, 0xe8, 0x97, 0x3f, 0x00, 0x00,
        ],
        instead: [0xb0, 0x01, 0xc3],
    },
    // The RDNA 2 model: `xor al, al; ret`.
    Check {
        at: 0xa3c0,
        begins: &[
            0x48, 0x83, 0xec, 0x48, 0x48, 0x8b, 0xc2, 0x48, 0x85, 0xd2, 0x74, 0x38, 0x48, 0x8d,
            0x54, 0x24, 0x20, 0x48, 0x8b, 0xc8, 0xe8, 0xa7, 0x18, 0x00, 0x00,
        ],
        instead: [0x30, 0xc0, 0xc3],
    },
];

/// Whether the user asks for the Lite model.
pub(super) fn wanted() -> bool {
    std::env::var("VICTORY_FSR4_MODEL").is_ok_and(|v| v.trim().eq_ignore_ascii_case("lite"))
}

/// Makes the upscaler loaded at `module` offer Lite. Nothing is changed
/// unless both checks are the known ones.
pub(super) fn offer(module: HMODULE) -> Result<(), String> {
    // SAFETY: the pseudo handle of this process.
    let process = unsafe { GetCurrentProcess() };
    let at = |check: &Check| module.cast::<u8>().wrapping_add(check.at);
    for check in &CHECKS {
        let mut found = vec![0u8; check.begins.len()];
        let mut read = 0;
        // SAFETY: a read of this process into a buffer of the size asked
        // for; an address that is not there is an error, not a fault.
        let ok = unsafe {
            ReadProcessMemory(
                process,
                at(check).cast::<c_void>(),
                found.as_mut_ptr().cast(),
                found.len(),
                &mut read,
            )
        };
        if ok == 0 || read != found.len() || found != check.begins {
            return Err(
                "this is another build of the upscaler than the one Lite is known in".into(),
            );
        }
    }
    for check in &CHECKS {
        let code = at(check);
        let mut old = 0;
        // SAFETY: the pages of the checked function in the loaded module.
        if unsafe { VirtualProtect(code.cast(), 3, PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
            return Err(format!(
                "its code could not be opened ({})",
                std::io::Error::last_os_error()
            ));
        }
        // SAFETY: three writable bytes within the function read above; the
        // module was just loaded and nothing has called into it.
        unsafe {
            std::ptr::copy_nonoverlapping(check.instead.as_ptr(), code, check.instead.len());
            VirtualProtect(code.cast(), 3, old, &mut old);
            FlushInstructionCache(process, code.cast(), 3);
        }
    }
    Ok(())
}
