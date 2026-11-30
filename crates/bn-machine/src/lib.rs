//! # bn-machine
//!
//! Composes the emulated Wii (Broadway side): CPU state, the hybrid
//! AOT/interpreter dispatcher, the physical bus with Hollywood, the event
//! scheduler and the time base.
//!
//! Execution proceeds in *slices*: each slice runs the CPU until the next
//! timed event (decrementer, Hollywood alarm, scheduled event) or a maximum
//! slice length; afterwards time advances and interrupt lines are updated.
//!
//! **Timing approximation:** every dispatch step (one interpreted
//! instruction, or one native region call) is charged
//! `cycles_per_instruction` cycles. Event *order* is deterministic; absolute
//! timing is approximate. Starlet is not wired in yet (M7).

use bn_aot_dispatcher::{Backend, DispatchError, Dispatcher};
use bn_hollywood::Hollywood;
use bn_ppc_interpreter::Interpreter;
use bn_ppc_registers::{pending, CpuState};
use bn_scheduler::{Scheduler, TimeBase};
use bn_wii_memory::WiiBus;

/// Timed events owned by the machine.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Event {
    /// Host-requested stop (e.g. end of a frame's worth of time).
    Stop,
}

/// The Broadway-side machine.
#[derive(Debug)]
pub struct Machine<B: Backend> {
    pub cpu: CpuState,
    pub bus: WiiBus<Hollywood>,
    pub dispatcher: Dispatcher<B>,
    pub scheduler: Scheduler<Event>,
    pub timebase: TimeBase,
    pub cycles_per_instruction: u64,
    /// Upper bound for one slice, so MMIO-triggered interrupts are noticed
    /// promptly.
    pub max_slice: u64,
}

/// PC that is never executed (unaligned), used as "no stop address".
const NO_STOP: u32 = 0xFFFF_FFFF;

impl<B: Backend> Machine<B> {
    pub fn new(backend: B) -> Self {
        Self {
            cpu: CpuState::new(),
            bus: WiiBus::new(Hollywood::new()),
            dispatcher: Dispatcher::new(backend, Interpreter::default()),
            scheduler: Scheduler::new(),
            timebase: TimeBase::default(),
            cycles_per_instruction: 1,
            max_slice: 2000,
        }
    }

    /// Current emulated time in CPU cycles.
    pub fn now(&self) -> u64 {
        self.scheduler.now()
    }

    fn update_interrupt_lines(&mut self) {
        if self.bus.mmio.ppc_external_interrupt() {
            self.cpu.pending |= pending::EXTERNAL;
        } else {
            self.cpu.pending &= !pending::EXTERNAL;
        }
    }

    /// Advances time by `cycles` without executing (used after each slice).
    fn advance_time(&mut self, cycles: u64) -> Vec<Event> {
        self.timebase.advance(&mut self.cpu, cycles);
        let fired = self.scheduler.advance(cycles);
        self.bus.mmio.advance_to(self.scheduler.now());
        self.update_interrupt_lines();
        fired.into_iter().map(|(_, e)| e).collect()
    }

    /// Runs for (approximately) `cycles` CPU cycles. Returns early on a
    /// [`Event::Stop`].
    pub fn run_cycles(&mut self, cycles: u64) -> Result<(), DispatchError> {
        let end = self.now() + cycles;
        self.update_interrupt_lines();
        while self.now() < end {
            let mut slice = (end - self.now()).min(self.max_slice);
            if let Some(n) = self.scheduler.cycles_until_next() {
                slice = slice.min(n.max(1));
            }
            if let Some(n) = self.timebase.cycles_until_decrementer(&self.cpu) {
                slice = slice.min(n.max(1));
            }
            slice = slice.min(self.bus.mmio.cycles_until_alarm().max(1));
            let steps = (slice / self.cycles_per_instruction).max(1);
            let before = self.dispatcher.stats;
            self.dispatcher
                .run(&mut self.cpu, &mut self.bus, NO_STOP, steps)?;
            let s = self.dispatcher.stats;
            let taken =
                (s.interpreted - before.interpreted) + (s.native_calls - before.native_calls);
            let used = taken.max(1) * self.cycles_per_instruction;
            if self.advance_time(used).contains(&Event::Stop) {
                break;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bn_aot_dispatcher::NoBackend;
    use bn_hollywood::{armctrl, hw_irq, pi_cause, ppcctrl};
    use bn_ppc_asm::Asm;
    use bn_ppc_registers::msr;

    const CODE: u32 = 0x3000;
    const FLAG: u32 = 0x8000;

    fn load(m: &mut Machine<NoBackend>, addr: u32, a: Asm) {
        let words = a.finish().unwrap();
        for (i, w) in words.iter().enumerate() {
            m.bus.ram.mem1[addr as usize + 4 * i..addr as usize + 4 * i + 4]
                .copy_from_slice(&w.to_be_bytes());
        }
    }

    fn read32(m: &Machine<NoBackend>, addr: u32) -> u32 {
        u32::from_be_bytes(
            m.bus.ram.mem1[addr as usize..addr as usize + 4]
                .try_into()
                .unwrap(),
        )
    }

    /// Main loop: enable EE, spin incrementing r3 until FLAG becomes nonzero.
    fn spin_until_flag(a: &mut Asm) {
        a.li32(9, FLAG);
        a.mfmsr(4).ori(4, 4, msr::EE as u16).mtmsr(4);
        let top = a.label();
        a.bind(top);
        a.addi(3, 3, 1).lwz(5, 9, 0).cmpwi(0, 5, 0).beq(0, top);
        let done = a.label();
        a.bind(done);
        a.b(done);
    }

    #[test]
    fn decrementer_interrupt_reaches_handler() {
        let mut m = Machine::new(NoBackend);
        let mut a = Asm::new(CODE);
        a.li(4, 50).mtspr(22, 4); // DEC = 50 ticks
        spin_until_flag(&mut a);
        load(&mut m, CODE, a);
        // Decrementer handler: FLAG = 0x900; rfi.
        let mut h = Asm::new(0x900);
        h.li32(9, FLAG).li(10, 0x900).stw(10, 9, 0).rfi();
        load(&mut m, 0x900, h);
        m.cpu.pc = CODE;
        m.run_cycles(5_000).unwrap();
        assert_eq!(read32(&m, FLAG), 0x900);
        assert!(m.cpu.gpr[3] > 10, "main loop ran before the interrupt");
        assert!(m.cpu.tbl >= 50);
        // The interrupt happened once the decrementer passed zero (~51 ticks).
        assert!(m.cpu.srr0 >= CODE && m.cpu.srr0 < CODE + 0x100);
    }

    #[test]
    fn ipc_round_trip_with_external_interrupt() {
        let mut m = Machine::new(NoBackend);
        let mut a = Asm::new(CODE);
        // Park the decrementer far away (it starts at 0 and would fire).
        a.li32(4, 0x7FFF_FFFF).mtspr(22, 4);
        a.lis(8, 0x0D00).lis(7, 0x0C00).ori(7, 7, 0x3000);
        a.li32(4, pi_cause::HOLLYWOOD).stw(4, 7, 4); // PI mask
        a.li32(4, hw_irq::IPC_PPC).stw(4, 8, 0x34); // PPCIRQMASK
        a.li32(4, 0xC0FF_EE00).stw(4, 8, 0); // PPCMSG
        a.li(4, (ppcctrl::X1 | ppcctrl::IY1) as i16).stw(4, 8, 4); // send
        spin_until_flag(&mut a);
        load(&mut m, CODE, a);
        // External interrupt handler: FLAG = ARMMSG; ack Y1 and the flag.
        let mut h = Asm::new(0x500);
        h.lis(8, 0x0D00).lwz(10, 8, 8).li32(9, FLAG).stw(10, 9, 0);
        h.li(4, (ppcctrl::Y1 | ppcctrl::IY1) as i16).stw(4, 8, 4);
        h.li32(4, hw_irq::IPC_PPC).stw(4, 8, 0x30).rfi();
        load(&mut m, 0x500, h);
        m.cpu.pc = CODE;

        m.run_cycles(200).unwrap();
        // Starlet side (played by the test): sees the command, replies.
        let hw = &mut m.bus.mmio;
        assert!(hw.ipc.x1);
        assert_eq!(hw.ipc.ppc_msg, 0xC0FF_EE00);
        hw.arm_write(0x08, 0x5EED_0001).unwrap();
        hw.arm_write(0x0C, armctrl::X1 | armctrl::Y1).unwrap();
        assert_eq!(read32(&m, FLAG), 0);
        m.run_cycles(2_000).unwrap();
        assert_eq!(read32(&m, FLAG), 0x5EED_0001);
        assert!(!m.bus.mmio.ipc.y1, "Broadway acknowledged Y1");
        assert!(!m.bus.mmio.ppc_external_interrupt());
        assert_eq!(m.cpu.msr & msr::EE, msr::EE, "rfi restored EE");
    }

    #[test]
    fn stop_event_and_unimplemented_mmio() {
        let mut m = Machine::new(NoBackend);
        let mut a = Asm::new(CODE);
        let top = a.label();
        a.bind(top);
        a.addi(3, 3, 1).b(top);
        load(&mut m, CODE, a);
        m.cpu.pc = CODE;
        m.scheduler.schedule_in(300, Event::Stop);
        m.run_cycles(1_000_000).unwrap();
        assert_eq!(m.now(), 300);

        // Touching an unimplemented device is a reported error, not a silent zero.
        let mut m = Machine::new(NoBackend);
        let mut a = Asm::new(CODE);
        a.lis(8, 0x0C00).ori(8, 8, 0x2000).lwz(3, 8, 0); // VI
        load(&mut m, CODE, a);
        m.cpu.pc = CODE;
        let err = m.run_cycles(100).unwrap_err();
        assert!(err.to_string().contains("0x0C002000"), "{err}");
    }
}
