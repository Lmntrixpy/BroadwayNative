# Broadway (PowerPC 750CL) Emulation

Crates: `bn-ppc-registers`, `bn-ppc-decoder`, `bn-ppc-asm`, `bn-ppc-interpreter`.

## Register model (`bn-ppc-registers`)

`CpuState` is `#[repr(C)]` and part of the AOT ABI (generated code accesses
fields at fixed offsets; a unit test pins them). It holds GPR0-31, FPR0-31 as
`[ps0, ps1]` pairs of `f64`, CR, LR, CTR, XER, MSR, FPSCR, GQR0-7, SRR0/1,
DAR, DSISR, SPRG0-3, DEC, TBL/TBU, EAR, SDR1, PVR, HID0/1/2/4, L2CR, WPAR,
DMA_U/L, ICTC, THRM1-3, MMCR0/1, IABR, DABR, IBAT/DBAT 0-7, SR0-15, plus
emulator-internal fields: `downcount` (AOT budget), the `lwarx` reservation
and pending asynchronous interrupts.

## Decoder (`bn-ppc-decoder`)

* Covers the complete 750CL instruction set: integer, branch, load/store
  (incl. string/multiple, byte-reversed, reservations), FP (single/double),
  paired singles, quantized load/store (`psq_*`), CR, system, cache
  (`dcbz_l` included).
* Invalid words, 64-bit-only instructions and optional instructions the 750CL
  lacks (e.g. `fsqrt`) are **errors**.
* A test walks every primary/extended opcode combination and checks that
  every `Opcode` variant is reachable; another round-trips every encoder
  method through the decoder.
* Reserved bits inside valid encodings are not validated yet.

## Interpreter (`bn-ppc-interpreter`)

### Implemented
* All integer arithmetic incl. carry/overflow (`o`) and record (`.`) forms,
  logical, rotate/mask, shifts, compares, CR logic, `mtcrf`/`mfcr`/`mcrxr`.
* Branches: `b`, `bc` (all BO forms incl. CTR decrement), `bclr`, `bcctr`,
  link and absolute forms.
* Loads/stores of all widths with update/indexed forms, byte-reversed,
  `lmw`/`stmw`, `lswi`/`lswx`/`stswi`/`stswx`, `lwarx`/`stwcx.`.
* FP loads/stores with bit-exact single↔double conversion (SNaN preserved,
  `stfs` truncation/denormalization), `stfiwx`.
* FP arithmetic (round-to-nearest): add/sub/mul/div, fused multiply-add
  family, `fsel`, `frsp`, `fctiw[z]` (all rounding modes), moves, compares,
  FPSCR moves (`mffs`, `mtfsf`, `mtfsfi`, `mtfsb0/1`, `mcrfs`), FPRF and CR1.
  PowerPC NaN propagation order and default QNaN are explicit; the 750's
  25-bit `frC` rounding for single-precision multiplies is modelled.
* Paired singles: all arithmetic, `ps_sum*`, `ps_muls*`, `ps_madds*`,
  `ps_sel`, moves, merges, compares; `psq_l/st[u][x]` with GQR types
  float/u8/u16/s8/s16 and scaling (clamping + truncation on store).
* SPRs listed above, privilege checks, `mtmsr`/`mfmsr`, `mfsr`/`mtsr[in]`,
  `mftb`, `sc`, `rfi`, `tw`/`twi`.
* MMU: real mode and BAT translation (IBAT/DBAT 0-7 with HID4[SBE]),
  protection (PP bits) → DSI/ISI.
* Exceptions: DSI, ISI, alignment (`lmw`/`stmw`/`lwarx`/`stwcx.`), program
  (illegal, privileged, trap), system call, FP unavailable, external and
  decrementer interrupts (MSR[EE]-gated), with SRR0/SRR1/MSR semantics and
  MSR[IP] vector base.
* HID2[PSE]/HID2[LSQE] gate paired singles and quantized load/store.

### Instructions with no observable effect (executed as such)
`sync`, `isync`, `eieio` (strictly sequential memory model), `dcbt`,
`dcbtst`, `dcbf`, `dcbst` (no data cache modelled, memory is coherent),
`tlbie`, `tlbsync` (translations are never cached), `dcbi` (**approximation**:
discarding dirty cache lines cannot happen without a cache model).

### Not implemented (returns `ExecError::Unimplemented`)
* Hashed page-table translation (accesses that miss all BATs).
* Little-endian mode (MSR[LE]); power management (MSR[POW]).
* FP rounding modes other than round-to-nearest for arithmetic.
* FP-enabled exception traps; FPSCR exception status bits (FX, VX*, OX, UX,
  ZX, XX, FR, FI) are **not computed** yet, only FPRF/FPCC.
* Hardware estimate tables: `fres`, `frsqrte`, `ps_res`, `ps_rsqrte`.
* Locked L1 cache: `dcbz_l`, DMA_L trigger.
* Performance monitor counters (PMC/SIA reads), IABR/DABR breakpoints,
  `eciwx`/`ecowx`, reserved GQR types.
* Unmapped physical accesses are reported as `ExecError::Bus` (the real
  hardware response is not modelled).

### Unverified behaviour (needs hardware tests)
* `divw`/`divwu` results for division by zero and `0x80000000 / -1`
  (defined as `a < 0 ? 0xFFFFFFFF : 0`, resp. `0`).
* Floating-point corner cases of single-precision ops in paired-single mode,
  `ps_sum0/1` rounding of the copied half, `fctiw` upper word
  (`0xFFF80000`), alignment behaviour of FP and misaligned integer accesses
  (all accepted without exception), `dcbz` with the data cache disabled.
