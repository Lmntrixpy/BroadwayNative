# Wii Hardware Emulation

**Status: not implemented (milestone M6).** This document records the planned
structure. The only hardware-related code that exists today is the generic
physical `Bus` trait (`bn-memory`) and the Broadway CPU itself.

## Planned components

| Component | Crate | Notes |
|-----------|-------|-------|
| MEM1 (24 MiB 1T-SRAM), MEM2 (64 MiB GDDR3) | `bn-wii-memory` | physical map, mirrors, access widths |
| Hollywood registers (0x0C00_0000, 0x0D00_0000 ranges) | `bn-hollywood` | PI/interrupt controller, MI, VI, AI, DI, EXI, SI, IPC |
| GX / command processor / pixel engine | `bn-wii-gpu` | FIFO parsing to an abstract command stream; Metal execution in the app |
| DSP (custom 16-bit DSP) | `bn-wii-dsp` | own interpreter, ARAM/accelerator |
| Starlet (ARM926EJ-S) | `bn-starlet` | ARM/Thumb interpreter, CP15, privilege modes |
| Timing | `bn-scheduler` | event queue in Broadway cycles, timebase/decrementer |

## Rules

* Unknown MMIO reads/writes must return an error (with address, width and
  PC), never a silent zero.
* Every device gets isolated tests (`tests/hardware`).
* GX command decoding is kept independent from Metal.
