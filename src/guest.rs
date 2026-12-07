//! Tiny hand-assembled AArch64 guest used for the stage-1 smoke test.
//! Platform independent so the encoders can be unit-tested anywhere.

/// `MOVZ Wd, #imm16`
pub fn movz_w(rd: u32, imm16: u32) -> u32 {
    0x5280_0000 | (imm16 << 5) | rd
}

/// `MOVZ Xd, #imm16, LSL #(16*hw)`
pub fn movz_x(rd: u32, imm16: u32, hw: u32) -> u32 {
    0xD280_0000 | (hw << 21) | (imm16 << 5) | rd
}

/// `STRB Wt, [Xn]`
pub fn strb(rt: u32, rn: u32) -> u32 {
    0x3900_0000 | (rn << 5) | rt
}

/// `HVC #imm16`
pub fn hvc(imm16: u32) -> u32 {
    0xD400_0002 | (imm16 << 5)
}

/// Print `msg` byte by byte to the MMIO "UART" at `uart_base`
/// (must be of the form `0xXXXX_0000`), then `HVC #0`.
pub fn hello_program(uart_base: u64, msg: &str) -> Vec<u32> {
    assert_eq!(uart_base & 0xFFFF, 0, "uart_base must be 64KiB aligned");
    assert!(uart_base >> 32 == 0);
    let mut code = vec![movz_x(1, (uart_base >> 16) as u32, 1)];
    for b in msg.bytes() {
        code.push(movz_w(2, b as u32));
        code.push(strb(2, 1));
    }
    code.push(hvc(0));
    code
}

pub fn to_bytes(code: &[u32]) -> Vec<u8> {
    code.iter().flat_map(|w| w.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings_match_reference() {
        assert_eq!(movz_x(1, 0x0900, 1), 0xD2A1_2001); // movz x1, #0x900, lsl #16
        assert_eq!(movz_w(2, 0x48), 0x5280_0902); // movz w2, #0x48
        assert_eq!(strb(2, 1), 0x3900_0022); // strb w2, [x1]
        assert_eq!(hvc(0), 0xD400_0002); // hvc #0
    }

    #[test]
    fn program_shape() {
        let p = hello_program(0x0900_0000, "Hi");
        assert_eq!(p.len(), 1 + 2 * 2 + 1);
        assert_eq!(*p.last().unwrap(), hvc(0));
    }
}
