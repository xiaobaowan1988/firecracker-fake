//! Stage 1: minimal HVF run loop on Apple Silicon.
//! The guest prints a string through an unmapped MMIO "UART" (data aborts
//! are decoded and forwarded to stdout) and then exits with `HVC #0`.

mod guest;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod hvf;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn run() -> Result<(), String> {
    use std::io::Write;

    const RAM_BASE: u64 = 0x4000_0000;
    const RAM_SIZE: usize = 16 * 1024; // one 16 KiB host page
    const UART_BASE: u64 = 0x0900_0000;
    const EC_HVC64: u64 = 0x16;
    const EC_DABT_LOWER: u64 = 0x24;

    let vm = hvf::Vm::new()?;
    let mut mem = vm.map_ram(RAM_BASE, RAM_SIZE)?;
    let code = guest::hello_program(UART_BASE, "Hello from arm64 guest!\n");
    mem.write(0, &guest::to_bytes(&code))?;

    let vcpu = hvf::Vcpu::new()?;
    vcpu.set_reg(hvf::HV_REG_PC, RAM_BASE)?;
    vcpu.set_reg(hvf::HV_REG_CPSR, 0x3c5)?; // EL1h, DAIF masked

    let mut out = std::io::stdout();
    loop {
        let exit = vcpu.run()?;
        match exit.reason {
            hvf::EXIT_EXCEPTION => {
                let syn = exit.exception.syndrome;
                let ec = (syn >> 26) & 0x3f;
                match ec {
                    EC_DABT_LOWER => {
                        let isv = (syn >> 24) & 1 == 1;
                        let write = (syn >> 6) & 1 == 1;
                        let srt = ((syn >> 16) & 0x1f) as u32;
                        let gpa = exit.exception.physical_address;
                        if !isv {
                            return Err(format!("unsyndromed data abort at gpa {gpa:#x}"));
                        }
                        if gpa != UART_BASE {
                            return Err(format!("unhandled MMIO at gpa {gpa:#x}"));
                        }
                        if write {
                            // x31 in the SRT field is XZR (reads as zero).
                            let v = if srt == 31 { 0 } else { vcpu.get_reg(srt)? };
                            out.write_all(&[v as u8]).map_err(|e| e.to_string())?;
                            out.flush().map_err(|e| e.to_string())?;
                        } else if srt != 31 {
                            vcpu.set_reg(srt, 0)?;
                        }
                        let pc = vcpu.get_reg(hvf::HV_REG_PC)?;
                        vcpu.set_reg(hvf::HV_REG_PC, pc + 4)?;
                    }
                    EC_HVC64 => {
                        eprintln!("[vmm] guest exited via HVC #{}", syn & 0xffff);
                        return Ok(());
                    }
                    _ => {
                        return Err(format!(
                            "unexpected exception: EC={ec:#x} syndrome={syn:#x} pc={:#x}",
                            vcpu.get_reg(hvf::HV_REG_PC)?
                        ))
                    }
                }
            }
            hvf::EXIT_CANCELED | hvf::EXIT_VTIMER => {
                return Err(format!("unexpected exit reason {}", exit.reason))
            }
            r => return Err(format!("unknown exit reason {r}")),
        }
    }
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn run() -> Result<(), String> {
    let _ = guest::hello_program(0x0900_0000, "");
    Err("this stage targets macOS on Apple Silicon (Hypervisor.framework)".into())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("[vmm] error: {e}");
        std::process::exit(1);
    }
}
