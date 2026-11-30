//! Thumb-state instruction execution (ARMv5T).

use crate::arm::{alu, shift};
use crate::{psr, Exception, Result, Starlet};
use bn_memory::Bus;

pub(crate) fn execute(s: &mut Starlet, bus: &mut dyn Bus, h: u32) -> Result<Option<Exception>> {
    let r = |n: u32| (n & 7) as usize;
    match h >> 11 {
        // Shift by immediate: LSL, LSR, ASR
        0b00000..=0b00010 => {
            let (v, c) = shift(h >> 11, s.r[r(h >> 3)], (h >> 6) & 31, s.flag(psr::C), true);
            s.r[r(h)] = v;
            s.set_nz(v);
            s.set_flag(psr::C, c);
        }
        // ADD/SUB register or 3-bit immediate
        0b00011 => {
            let a = s.r[r(h >> 3)];
            let b = if h & (1 << 10) != 0 {
                (h >> 6) & 7
            } else {
                s.r[r(h >> 6)]
            };
            let op = if h & (1 << 9) != 0 { 0x2 } else { 0x4 };
            let v = alu(s, op, a, b, false, true).unwrap();
            s.r[r(h)] = v;
        }
        // MOV/CMP/ADD/SUB 8-bit immediate
        0b00100..=0b00111 => {
            let d = r(h >> 8);
            let imm = h & 0xFF;
            match (h >> 11) & 3 {
                0 => {
                    s.r[d] = imm;
                    s.set_nz(imm);
                }
                1 => {
                    alu(s, 0xA, s.r[d], imm, false, true);
                }
                2 => s.r[d] = alu(s, 0x4, s.r[d], imm, false, true).unwrap(),
                _ => s.r[d] = alu(s, 0x2, s.r[d], imm, false, true).unwrap(),
            }
        }
        0b01000 => {
            if h & (1 << 10) == 0 {
                // ALU operations
                let (d, m) = (r(h), r(h >> 3));
                let (a, b) = (s.r[d], s.r[m]);
                let c = s.flag(psr::C);
                let res = match (h >> 6) & 15 {
                    0x0 => alu(s, 0x0, a, b, c, true),
                    0x1 => alu(s, 0x1, a, b, c, true),
                    op @ (0x2 | 0x3 | 0x4 | 0x7) => {
                        let kind = match op {
                            0x2 => 0,
                            0x3 => 1,
                            0x4 => 2,
                            _ => 3,
                        };
                        let (v, co) = shift(kind, a, b & 0xFF, c, false);
                        s.set_nz(v);
                        s.set_flag(psr::C, co);
                        Some(v)
                    }
                    0x5 => alu(s, 0x5, a, b, c, true),
                    0x6 => alu(s, 0x6, a, b, c, true),
                    0x8 => alu(s, 0x8, a, b, c, true),
                    0x9 => alu(s, 0x3, b, 0, c, true), // NEG = RSB #0
                    0xA => alu(s, 0xA, a, b, c, true),
                    0xB => alu(s, 0xB, a, b, c, true),
                    0xC => alu(s, 0xC, a, b, c, true),
                    0xD => {
                        let v = a.wrapping_mul(b);
                        s.set_nz(v);
                        Some(v)
                    }
                    0xE => alu(s, 0xE, a, b, c, true),
                    _ => alu(s, 0xF, a, b, c, true),
                };
                if let Some(v) = res {
                    s.r[d] = v;
                }
            } else {
                // Hi register operations / BX / BLX
                let d = ((h & 7) | ((h >> 4) & 8)) as usize;
                let m = ((h >> 3) & 15) as usize;
                match (h >> 8) & 3 {
                    0 => {
                        let v = s.reg(d).wrapping_add(s.reg(m));
                        s.set_reg(d, v);
                    }
                    1 => {
                        alu(s, 0xA, s.reg(d), s.reg(m), false, true);
                    }
                    2 => {
                        let v = s.reg(m);
                        s.set_reg(d, v);
                    }
                    _ => {
                        let t = s.reg(m);
                        if h & (1 << 7) != 0 {
                            s.r[14] = s.pc.wrapping_add(2) | 1;
                        }
                        s.branch_exchange(t);
                    }
                }
            }
        }
        // LDR PC-relative
        0b01001 => {
            let addr = (s.reg(15) & !3).wrapping_add((h & 0xFF) * 4);
            s.r[r(h >> 8)] = s.rd32_aligned(bus, addr)?;
        }
        // Load/store with register offset / sign-extended
        0b01010 | 0b01011 => {
            let addr = s.r[r(h >> 3)].wrapping_add(s.r[r(h >> 6)]);
            let d = r(h);
            match (h >> 9) & 7 {
                0 => s.wr32(bus, addr, s.r[d])?,
                1 => s.wr16(bus, addr, s.r[d])?,
                2 => s.wr8(bus, addr, s.r[d])?,
                3 => s.r[d] = s.rd8(bus, addr)? as u8 as i8 as i32 as u32,
                4 => s.r[d] = s.rd32_rotated(bus, addr)?,
                5 => s.r[d] = s.rd16(bus, addr)?,
                6 => s.r[d] = s.rd8(bus, addr)?,
                _ => s.r[d] = s.rd16(bus, addr)? as u16 as i16 as i32 as u32,
            }
        }
        // Load/store word/byte with immediate offset
        0b01100..=0b01111 => {
            let byte = h & (1 << 12) != 0;
            let off = (h >> 6) & 31;
            let addr = s.r[r(h >> 3)].wrapping_add(if byte { off } else { off * 4 });
            let d = r(h);
            match (h & (1 << 11) != 0, byte) {
                (false, false) => s.wr32(bus, addr, s.r[d])?,
                (true, false) => s.r[d] = s.rd32_rotated(bus, addr)?,
                (false, true) => s.wr8(bus, addr, s.r[d])?,
                (true, true) => s.r[d] = s.rd8(bus, addr)?,
            }
        }
        // Load/store halfword
        0b10000 | 0b10001 => {
            let addr = s.r[r(h >> 3)].wrapping_add(((h >> 6) & 31) * 2);
            if h & (1 << 11) != 0 {
                s.r[r(h)] = s.rd16(bus, addr)?;
            } else {
                s.wr16(bus, addr, s.r[r(h)])?;
            }
        }
        // SP-relative load/store
        0b10010 | 0b10011 => {
            let addr = s.r[13].wrapping_add((h & 0xFF) * 4);
            let d = r(h >> 8);
            if h & (1 << 11) != 0 {
                s.r[d] = s.rd32_rotated(bus, addr)?;
            } else {
                s.wr32(bus, addr, s.r[d])?;
            }
        }
        // Load address (ADD Rd, PC/SP, #imm)
        0b10100 | 0b10101 => {
            let base = if h & (1 << 11) != 0 {
                s.r[13]
            } else {
                s.reg(15) & !3
            };
            s.r[r(h >> 8)] = base.wrapping_add((h & 0xFF) * 4);
        }
        0b10110 | 0b10111 => {
            match (h >> 8) & 15 {
                0b0000 => {
                    // ADD/SUB SP, #imm
                    let imm = (h & 0x7F) * 4;
                    s.r[13] = if h & (1 << 7) != 0 {
                        s.r[13].wrapping_sub(imm)
                    } else {
                        s.r[13].wrapping_add(imm)
                    };
                }
                0b0100 | 0b0101 => {
                    // PUSH {list[, LR]}
                    let list = h & 0xFF;
                    let lr = h & (1 << 8) != 0;
                    let n = list.count_ones() + lr as u32;
                    let mut addr = s.r[13].wrapping_sub(4 * n);
                    s.r[13] = addr;
                    for i in 0..8 {
                        if list & (1 << i) != 0 {
                            s.wr32(bus, addr, s.r[i])?;
                            addr = addr.wrapping_add(4);
                        }
                    }
                    if lr {
                        s.wr32(bus, addr, s.r[14])?;
                    }
                }
                0b1100 | 0b1101 => {
                    // POP {list[, PC]}
                    let list = h & 0xFF;
                    let pc = h & (1 << 8) != 0;
                    let mut addr = s.r[13];
                    for i in 0..8 {
                        if list & (1 << i) != 0 {
                            s.r[i] = s.rd32_aligned(bus, addr)?;
                            addr = addr.wrapping_add(4);
                        }
                    }
                    let target = if pc {
                        let t = s.rd32_aligned(bus, addr)?;
                        addr = addr.wrapping_add(4);
                        Some(t)
                    } else {
                        None
                    };
                    s.r[13] = addr;
                    if let Some(t) = target {
                        s.branch_exchange(t); // ARMv5: POP {pc} interworks
                    }
                }
                0b1110 => return s.unimpl("BKPT (debug)"),
                _ => return undefined(s),
            }
        }
        // LDMIA / STMIA
        0b11000 | 0b11001 => {
            let b = r(h >> 8);
            let list = h & 0xFF;
            if list == 0 {
                return s.unimpl("Thumb LDMIA/STMIA with empty list (unpredictable)");
            }
            let mut addr = s.r[b];
            let load = h & (1 << 11) != 0;
            for i in 0..8 {
                if list & (1 << i) != 0 {
                    if load {
                        s.r[i] = s.rd32_aligned(bus, addr)?;
                    } else {
                        s.wr32(bus, addr, s.r[i])?;
                    }
                    addr = addr.wrapping_add(4);
                }
            }
            if !(load && list & (1 << b) != 0) {
                s.r[b] = addr;
            }
        }
        // Conditional branch / SWI
        0b11010 | 0b11011 => {
            let cond = (h >> 8) & 15;
            match cond {
                0xF => {
                    let ret = s.pc.wrapping_add(2);
                    s.raise(Exception::Swi, ret);
                    return Ok(Some(Exception::Swi));
                }
                0xE => return undefined(s),
                _ => {
                    if s.cond(cond) {
                        let off = ((h & 0xFF) as u8 as i8 as i32) * 2;
                        let t = s.reg(15).wrapping_add(off as u32);
                        s.branch(t);
                    }
                }
            }
        }
        // Unconditional branch
        0b11100 => {
            let off = (((h & 0x7FF) << 21) as i32) >> 20;
            let t = s.reg(15).wrapping_add(off as u32);
            s.branch(t);
        }
        // BL/BLX prefix: LR = PC + (offset << 12)
        0b11110 => {
            let off = (((h & 0x7FF) << 21) as i32) >> 9;
            s.r[14] = s.reg(15).wrapping_add(off as u32);
        }
        // BL suffix (H=11) and BLX suffix (H=01)
        0b11111 | 0b11101 => {
            let target = s.r[14].wrapping_add((h & 0x7FF) << 1);
            s.r[14] = s.pc.wrapping_add(2) | 1;
            if h >> 11 == 0b11101 {
                if h & 1 != 0 {
                    return undefined(s);
                }
                s.branch_exchange(target & !3); // to ARM state
            } else {
                s.branch(target);
            }
        }
        _ => return undefined(s),
    }
    Ok(None)
}

fn undefined(s: &mut Starlet) -> Result<Option<Exception>> {
    let ret = s.pc.wrapping_add(2);
    s.raise(Exception::Undefined, ret);
    Ok(Some(Exception::Undefined))
}
