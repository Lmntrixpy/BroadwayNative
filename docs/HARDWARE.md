# Wii Hardware Emulation

Status of milestone M6. "Implemented" means implemented **and tested**;
everything not listed as implemented produces an explicit error when the
guest touches it (`BusErrorKind::Unimplemented` with the address), never a
silent zero.

## Physical memory (`bn-wii-memory`): implemented

| Range | Contents |
|-------|----------|
| `0x0000_0000`–`0x017F_FFFF` | MEM1 (24 MiB) |
| `0x0C00_0000`–`0x0DFF_FFFF` | registers → `Mmio` (Hollywood) |
| `0x1000_0000`–`0x13FF_FFFF` | MEM2 (64 MiB) |

Accesses that straddle the end of RAM fail instead of wrapping. `dma_copy`
is the checked RAM-to-RAM transfer used by device DMA engines.

## Timing (`bn-scheduler`): implemented
Deterministic event queue in Broadway cycles; time base and decrementer at
bus/4 (60.75 MHz) with the 750's decrementer interrupt on the MSB 0→1
transition. **Approximation:** a fixed number of cycles per executed
instruction (default 1); event order is exact, absolute timing is not.

## Hollywood (`bn-hollywood`)

| Block | Status |
|-------|--------|
| PI interrupt cause/mask → Broadway external interrupt | implemented |
| PI FIFO base/end/write pointer registers | stored (ring buffer not modelled) |
| Hollywood IRQ flag/mask (Broadway and Starlet) | implemented |
| IPC (PPCMSG/ARMMSG, X1/X2/Y1/Y2 handshake, interrupt enables) | implemented* |
| Hollywood timer and alarm (243 MHz/128) | implemented* |
| GX write-gather pipe `0x0C008000` → command processor | implemented (feeds the decoder directly) |
| DSP interface `0x0C005000` | implemented (mailboxes, control/status) |
| CP and PE registers, VI, MI, DI, SI, EXI, AI, GPIO, OTP, AES/SHA engines, AHB, clocks, SD | **not implemented** |

\* Bit assignments follow public documentation (wiibrew) and are not yet
verified against hardware.

## Machine (`bn-machine`): implemented (Broadway side)
CPU + dispatcher + bus + scheduler + time base, executed in event-bounded
slices with interrupt-line updates. Integration tests run guest decrementer
and IPC interrupt handlers. **Starlet is not wired into the machine yet**
(needs its own bus view and IOS, M7).

## Starlet (`bn-starlet`): interpreter implemented
ARMv5TE ARM + Thumb, banked modes, exceptions, IRQ/FIQ, CP15 basics (see
the crate docs for the instruction coverage). **Not implemented:** the
Starlet MMU (enabling it is an error), TCM, BKPT, Jazelle, other
coprocessors.

## GX (`bn-wii-gpu`): command decoding implemented
Streaming decoder for all command opcodes with CP vertex descriptor /
attribute table state and exact vertex sizes; XF/BP register files;
draw-done and token events. Output is an abstract command list for the
future Metal renderer. **Not implemented:** transform/lighting, TEV,
rasterization, textures, EFB/XFB copies, PE/CP interrupts and registers.

## DSP (`bn-wii-dsp`): interface only
Mailboxes and control register are implemented. **The DSP core (its own
instruction set) is not implemented**, so software that waits for a DSP
reply waits forever. ARAM / AR DMA registers are errors.

## Next steps
VI (video timing and interrupts), PE/CP registers, MI, EXI/SI (needed by
the boot path), the DSP core, Starlet bus + MMU, and wiring Starlet into
the machine for LLE IOS (M7).
