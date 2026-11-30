//! # bn-wii-gpu
//!
//! GX ("Flipper/Hollywood GPU") command processing, independent of any host
//! graphics API. The Metal renderer (M9) consumes the abstract
//! [`GxCommand`] stream produced here.
//!
//! ## Implemented
//! * Command-stream decoding with streaming input (commands split across
//!   FIFO writes are reassembled): `NOP`, `LOAD_CP_REG`, `LOAD_XF_REG`,
//!   `LOAD_INDX_A..D`, `CALL_DL`, `INVALIDATE_VTX_CACHE`, `LOAD_BP_REG`, and
//!   all `DRAW_*` primitives.
//! * CP state needed for decoding: VCD (vertex descriptor) and VAT (vertex
//!   attribute tables), array bases/strides; exact per-vertex size
//!   computation for direct and indexed attributes.
//! * XF and BP register files (stored), draw-done and token BP writes
//!   surfaced as events.
//!
//! ## Not implemented
//! Transform/lighting, TEV, rasterization, EFB/XFB copies, textures, PE/CP
//! MMIO registers and their interrupts, FIFO watermarks. Unknown opcodes
//! are errors, never skipped.

use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GxError {
    UnknownOpcode { opcode: u8, offset: usize },
    InvalidVertexFormat(String),
}

impl fmt::Display for GxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GxError::UnknownOpcode { opcode, offset } => {
                write!(
                    f,
                    "GX: unknown command opcode 0x{opcode:02X} at stream offset {offset}"
                )
            }
            GxError::InvalidVertexFormat(m) => write!(f, "GX: invalid vertex format: {m}"),
        }
    }
}

impl std::error::Error for GxError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Primitive {
    Quads,
    Quads2,
    Triangles,
    TriangleStrip,
    TriangleFan,
    Lines,
    LineStrip,
    Points,
}

impl Primitive {
    fn from_opcode(op: u8) -> Self {
        match (op >> 3) & 7 {
            0 => Primitive::Quads,
            1 => Primitive::Quads2,
            2 => Primitive::Triangles,
            3 => Primitive::TriangleStrip,
            4 => Primitive::TriangleFan,
            5 => Primitive::Lines,
            6 => Primitive::LineStrip,
            _ => Primitive::Points,
        }
    }
}

/// Decoded GX commands (abstract; no host API involved).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GxCommand {
    LoadCp {
        reg: u8,
        value: u32,
    },
    LoadXf {
        addr: u16,
        values: Vec<u32>,
    },
    /// `LOAD_INDX_A..D` (array 12..15): load XF memory from an array entry.
    LoadIndexed {
        array: u8,
        index: u16,
        xf_addr: u16,
        count: u8,
    },
    LoadBp {
        reg: u8,
        value: u32,
    },
    /// Call a display list in main memory (the consumer fetches and decodes it).
    CallDisplayList {
        addr: u32,
        size: u32,
    },
    InvalidateVertexCache,
    Draw {
        primitive: Primitive,
        vat: u8,
        count: u16,
        vertex_size: usize,
        data: Vec<u8>,
    },
    /// BP 0x45: draw-done signal (PE finish).
    DrawDone,
    /// BP 0x47/0x48: token (interrupting for 0x48).
    Token {
        value: u16,
        interrupt: bool,
    },
}

/// Attribute input modes from the VCD.
const NONE: u32 = 0;
const DIRECT: u32 = 1;
const INDEX8: u32 = 2;

fn comp_size(fmt: u32) -> Result<usize, GxError> {
    match fmt {
        0 | 1 => Ok(1),
        2 | 3 => Ok(2),
        4 => Ok(4),
        f => Err(GxError::InvalidVertexFormat(format!(
            "component format {f}"
        ))),
    }
}

fn color_size(fmt: u32) -> Result<usize, GxError> {
    match fmt {
        0 | 3 => Ok(2),
        1 | 4 => Ok(3),
        2 | 5 => Ok(4),
        f => Err(GxError::InvalidVertexFormat(format!("color format {f}"))),
    }
}

/// GX register state relevant to command processing.
#[derive(Debug, Clone, Default)]
pub struct GxState {
    pub vcd_lo: u32,
    pub vcd_hi: u32,
    pub vat_a: [u32; 8],
    pub vat_b: [u32; 8],
    pub vat_c: [u32; 8],
    pub array_base: [u32; 16],
    pub array_stride: [u32; 16],
    /// Other CP registers (stored by address).
    pub cp_other: BTreeMap<u8, u32>,
    pub xf: BTreeMap<u16, u32>,
    pub bp: BTreeMap<u8, u32>,
}

impl GxState {
    fn load_cp(&mut self, reg: u8, v: u32) {
        let n = (reg & 7) as usize;
        match reg & 0xF0 {
            0x50 => self.vcd_lo = v,
            0x60 => self.vcd_hi = v,
            0x70 => self.vat_a[n] = v,
            0x80 => self.vat_b[n] = v,
            0x90 => self.vat_c[n] = v,
            0xA0 => self.array_base[(reg & 15) as usize] = v,
            0xB0 => self.array_stride[(reg & 15) as usize] = v,
            _ => {
                self.cp_other.insert(reg, v);
            }
        }
    }

    /// Bytes per vertex for vertex attribute table `vat`.
    pub fn vertex_size(&self, vat: usize) -> Result<usize, GxError> {
        let (lo, hi, a, b, c) = (
            self.vcd_lo,
            self.vcd_hi,
            self.vat_a[vat],
            self.vat_b[vat],
            self.vat_c[vat],
        );
        // Matrix indices: PNMTXIDX + TEX0..7MTXIDX, one byte each.
        let mut size = (lo & 0x1FF).count_ones() as usize;
        let idx = |mode: u32| if mode == INDEX8 { 1 } else { 2 };
        // Position
        let pos = (lo >> 9) & 3;
        if pos == NONE {
            return Err(GxError::InvalidVertexFormat(
                "position attribute is disabled".into(),
            ));
        }
        size += if pos == DIRECT {
            (2 + (a & 1) as usize) * comp_size((a >> 1) & 7)?
        } else {
            idx(pos)
        };
        // Normal (N or N/B/T)
        let nrm = (lo >> 11) & 3;
        if nrm != NONE {
            let nbt = (a >> 9) & 1 != 0;
            let index3 = (a >> 31) & 1 != 0;
            size += if nrm == DIRECT {
                (if nbt { 9 } else { 3 }) * comp_size((a >> 10) & 7)?
            } else if nbt && index3 {
                3 * idx(nrm)
            } else {
                idx(nrm)
            };
        }
        // Colors
        for (shift, fmt_shift) in [(13, 14), (15, 18)] {
            let m = (lo >> shift) & 3;
            if m != NONE {
                size += if m == DIRECT {
                    color_size((a >> fmt_shift) & 7)?
                } else {
                    idx(m)
                };
            }
        }
        // Texture coordinates 0..7: (elements bit, format) per VAT layout.
        let tex: [(u32, u32); 8] = [
            ((a >> 21) & 1, (a >> 22) & 7),
            (b & 1, (b >> 1) & 7),
            ((b >> 9) & 1, (b >> 10) & 7),
            ((b >> 18) & 1, (b >> 19) & 7),
            ((b >> 27) & 1, (b >> 28) & 7),
            ((c >> 5) & 1, (c >> 6) & 7),
            ((c >> 14) & 1, (c >> 15) & 7),
            ((c >> 23) & 1, (c >> 24) & 7),
        ];
        for (i, (elems, fmt)) in tex.iter().enumerate() {
            let m = (hi >> (2 * i)) & 3;
            if m != NONE {
                size += if m == DIRECT {
                    (1 + *elems as usize) * comp_size(*fmt)?
                } else {
                    idx(m)
                };
            }
        }
        Ok(size)
    }
}

/// Streaming GX command processor.
#[derive(Debug, Clone, Default)]
pub struct CommandProcessor {
    pub state: GxState,
    pending: Vec<u8>,
    consumed: usize,
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

impl CommandProcessor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Bytes buffered for an incomplete command.
    pub fn pending_bytes(&self) -> usize {
        self.pending.len()
    }

    /// Feeds FIFO bytes; returns all commands completed by them.
    pub fn push(&mut self, bytes: &[u8]) -> Result<Vec<GxCommand>, GxError> {
        self.pending.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut pos = 0;
        loop {
            let buf = &self.pending[pos..];
            let Some(&op) = buf.first() else { break };
            let need = |n: usize| {
                if buf.len() >= n {
                    Some(&buf[..n])
                } else {
                    None
                }
            };
            let (len, cmd) = match op {
                0x00 => (1, None),
                0x08 => match need(6) {
                    Some(b) => {
                        self.state.load_cp(b[1], be32(&b[2..]));
                        (
                            6,
                            Some(GxCommand::LoadCp {
                                reg: b[1],
                                value: be32(&b[2..]),
                            }),
                        )
                    }
                    None => break,
                },
                0x10 => {
                    let Some(h) = need(5) else { break };
                    let count = be16(&h[1..]) as usize + 1;
                    let addr = be16(&h[3..]);
                    let Some(b) = need(5 + 4 * count) else { break };
                    let values: Vec<u32> = (0..count).map(|k| be32(&b[5 + 4 * k..])).collect();
                    for (k, v) in values.iter().enumerate() {
                        self.state.xf.insert(addr.wrapping_add(k as u16), *v);
                    }
                    (5 + 4 * count, Some(GxCommand::LoadXf { addr, values }))
                }
                0x20 | 0x28 | 0x30 | 0x38 => match need(5) {
                    Some(b) => {
                        let index = be16(&b[1..]);
                        let w = be16(&b[3..]);
                        let array = 12 + ((op - 0x20) >> 3);
                        (
                            5,
                            Some(GxCommand::LoadIndexed {
                                array,
                                index,
                                xf_addr: w & 0xFFF,
                                count: ((w >> 12) + 1) as u8,
                            }),
                        )
                    }
                    None => break,
                },
                0x40 => match need(9) {
                    Some(b) => (
                        9,
                        Some(GxCommand::CallDisplayList {
                            addr: be32(&b[1..]),
                            size: be32(&b[5..]),
                        }),
                    ),
                    None => break,
                },
                0x48 => (1, Some(GxCommand::InvalidateVertexCache)),
                0x61 => match need(5) {
                    Some(b) => {
                        let reg = b[1];
                        let value = be32(&b[1..]) & 0x00FF_FFFF;
                        self.state.bp.insert(reg, value);
                        let cmd = match reg {
                            0x45 => GxCommand::DrawDone,
                            0x47 | 0x48 => GxCommand::Token {
                                value: value as u16,
                                interrupt: reg == 0x48,
                            },
                            _ => GxCommand::LoadBp { reg, value },
                        };
                        (5, Some(cmd))
                    }
                    None => break,
                },
                0x80..=0xBF => {
                    let Some(h) = need(3) else { break };
                    let vat = op & 7;
                    let count = be16(&h[1..]);
                    let vs = self.state.vertex_size(vat as usize)?;
                    let total = 3 + vs * count as usize;
                    let Some(b) = need(total) else { break };
                    let data = b[3..].to_vec();
                    (
                        total,
                        Some(GxCommand::Draw {
                            primitive: Primitive::from_opcode(op),
                            vat,
                            count,
                            vertex_size: vs,
                            data,
                        }),
                    )
                }
                _ => {
                    return Err(GxError::UnknownOpcode {
                        opcode: op,
                        offset: self.consumed + pos,
                    })
                }
            };
            pos += len;
            if let Some(c) = cmd {
                out.push(c);
            }
        }
        self.pending.drain(..pos);
        self.consumed += pos;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp(reg: u8, v: u32) -> Vec<u8> {
        let mut b = vec![0x08, reg];
        b.extend_from_slice(&v.to_be_bytes());
        b
    }

    #[test]
    fn vertex_sizes() {
        // Position direct, f32 XYZ; color0 direct RGBA8888.
        let mut s = GxState {
            vcd_lo: DIRECT << 9 | DIRECT << 13,
            ..Default::default()
        };
        s.vat_a[0] = 1 | 4 << 1 | 5 << 14;
        assert_eq!(s.vertex_size(0).unwrap(), 12 + 4);
        // + position matrix index, tex0 direct ST s16, normal index8.
        s.vcd_lo |= 1 | INDEX8 << 11;
        s.vcd_hi = DIRECT;
        s.vat_a[0] |= 1 << 21 | 3 << 22;
        assert_eq!(s.vertex_size(0).unwrap(), 1 + 12 + 1 + 4 + 4);
        // Position index16, tex7 direct S u8 (VAT C).
        s.vcd_lo = 3 << 9;
        s.vcd_hi = DIRECT << 14;
        s.vat_c[0] = 0;
        assert_eq!(s.vertex_size(0).unwrap(), 2 + 1);
        // NBT with index3, index8.
        s.vcd_lo = INDEX8 << 9 | INDEX8 << 11;
        s.vcd_hi = 0;
        s.vat_a[0] = 1 << 9 | 1 << 31;
        assert_eq!(s.vertex_size(0).unwrap(), 1 + 3);
        s.vcd_lo = 0;
        assert!(s.vertex_size(0).is_err(), "position is mandatory");
    }

    #[test]
    fn stream_decoding_across_chunks() {
        let mut stream = Vec::new();
        stream.extend(cp(0x50, DIRECT << 9)); // VCD: position direct
        stream.extend(cp(0x70, 4 << 1)); // VAT0: XY f32 -> 8 bytes
        stream.push(0x00); // NOP
        stream.extend([0x10, 0x00, 0x01, 0x10, 0x00, 0, 0, 0, 1, 0, 0, 0, 2]); // XF 0x1000 <- 1, 2
        stream.extend([0x61, 0x45, 0, 0, 2]); // draw done
        stream.extend([0x61, 0x48, 0, 0x12, 0x34]); // token interrupt
        stream.extend([0x40, 0x80, 0, 0x10, 0, 0, 0, 0, 0x20]); // CALL_DL
        stream.extend([0x90, 0x00, 0x03]); // triangles, VAT0, 3 vertices
        stream.extend((0..24).map(|i| i as u8));
        stream.extend([0x20, 0x00, 0x05, 0x30, 0x10]); // LOAD_INDX_A idx 5, 4 words at 0x010
        let mut cp_ = CommandProcessor::new();
        let mut all = Vec::new();
        for chunk in stream.chunks(7) {
            all.extend(cp_.push(chunk).unwrap());
        }
        assert_eq!(cp_.pending_bytes(), 0);
        assert_eq!(all.len(), 8);
        assert_eq!(
            all[2],
            GxCommand::LoadXf {
                addr: 0x1000,
                values: vec![1, 2]
            }
        );
        assert_eq!(all[3], GxCommand::DrawDone);
        assert_eq!(
            all[4],
            GxCommand::Token {
                value: 0x1234,
                interrupt: true
            }
        );
        assert_eq!(
            all[5],
            GxCommand::CallDisplayList {
                addr: 0x8000_1000,
                size: 0x20
            }
        );
        match &all[6] {
            GxCommand::Draw {
                primitive,
                count,
                vertex_size,
                data,
                ..
            } => {
                assert_eq!(
                    (*primitive, *count, *vertex_size, data.len()),
                    (Primitive::Triangles, 3, 8, 24)
                );
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            all[7],
            GxCommand::LoadIndexed {
                array: 12,
                index: 5,
                xf_addr: 0x010,
                count: 4
            }
        );
        assert_eq!(cp_.state.xf[&0x1001], 2);
    }

    #[test]
    fn partial_command_waits_and_unknown_opcode_fails() {
        let mut c = CommandProcessor::new();
        assert!(c.push(&[0x08, 0x50, 0x00]).unwrap().is_empty());
        assert_eq!(c.pending_bytes(), 3);
        assert_eq!(c.push(&[0x00, 0x02, 0x00]).unwrap().len(), 1);
        assert_eq!(c.state.vcd_lo, 0x200);
        let e = c.push(&[0x00, 0x77]).unwrap_err();
        assert_eq!(
            e,
            GxError::UnknownOpcode {
                opcode: 0x77,
                offset: 7
            }
        );
    }
}
