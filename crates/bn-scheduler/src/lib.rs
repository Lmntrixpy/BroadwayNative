//! # bn-scheduler
//!
//! Deterministic event scheduling in Broadway CPU cycles, and the
//! time base / decrementer.
//!
//! Clocks (Wii): Broadway core 729 MHz, bus 243 MHz; the time base and the
//! decrementer tick at bus/4 = 60.75 MHz, i.e. once every
//! [`CPU_CYCLES_PER_TB_TICK`] CPU cycles.
//!
//! **Approximation:** BroadwayNative does not model instruction timing. The
//! machine charges a fixed number of cycles per executed instruction
//! (configurable in `bn-machine`), so absolute timing is approximate while
//! the *ordering* of events is exact and deterministic.

use bn_ppc_registers::{pending, CpuState};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

pub const CPU_CLOCK_HZ: u64 = 729_000_000;
pub const BUS_CLOCK_HZ: u64 = 243_000_000;
pub const CPU_CYCLES_PER_TB_TICK: u64 = 12;

/// A pending event: fires at `time`; equal times fire in scheduling order.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Entry<E: Ord> {
    time: u64,
    seq: u64,
    event: E,
}

/// Event queue over cycle time.
#[derive(Debug, Clone)]
pub struct Scheduler<E: Ord + Clone> {
    now: u64,
    seq: u64,
    queue: BinaryHeap<Reverse<Entry<E>>>,
}

impl<E: Ord + Clone> Default for Scheduler<E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E: Ord + Clone> Scheduler<E> {
    pub fn new() -> Self {
        Self {
            now: 0,
            seq: 0,
            queue: BinaryHeap::new(),
        }
    }

    /// Current time in CPU cycles.
    pub fn now(&self) -> u64 {
        self.now
    }

    pub fn schedule_at(&mut self, time: u64, event: E) {
        let time = time.max(self.now);
        self.seq += 1;
        self.queue.push(Reverse(Entry {
            time,
            seq: self.seq,
            event,
        }));
    }

    pub fn schedule_in(&mut self, delay: u64, event: E) {
        self.schedule_at(self.now.saturating_add(delay), event);
    }

    /// Removes all pending events matching `pred`; returns how many.
    pub fn cancel(&mut self, mut pred: impl FnMut(&E) -> bool) -> usize {
        let before = self.queue.len();
        let kept: Vec<_> = std::mem::take(&mut self.queue)
            .into_iter()
            .filter(|Reverse(e)| !pred(&e.event))
            .collect();
        self.queue = kept.into_iter().collect();
        before - self.queue.len()
    }

    /// Time of the next event, if any.
    pub fn next_time(&self) -> Option<u64> {
        self.queue.peek().map(|Reverse(e)| e.time)
    }

    /// Cycles until the next event (`None` if the queue is empty).
    pub fn cycles_until_next(&self) -> Option<u64> {
        self.next_time().map(|t| t - self.now)
    }

    pub fn pending(&self) -> usize {
        self.queue.len()
    }

    /// Advances time by `cycles` and returns the events that became due, in
    /// order (each with its scheduled time).
    pub fn advance(&mut self, cycles: u64) -> Vec<(u64, E)> {
        let target = self.now.saturating_add(cycles);
        let mut fired = Vec::new();
        while let Some(Reverse(e)) = self.queue.peek() {
            if e.time > target {
                break;
            }
            let Reverse(e) = self.queue.pop().unwrap();
            fired.push((e.time, e.event));
        }
        self.now = target;
        fired
    }
}

/// Advances the time base and decrementer by CPU cycles, keeping the
/// sub-tick remainder so no time is lost across calls.
#[derive(Debug, Clone, Default)]
pub struct TimeBase {
    remainder: u64,
}

impl TimeBase {
    /// Applies `cycles` of elapsed CPU time. Raises the decrementer
    /// interrupt (pending, delivered when MSR[EE]=1) when the decrementer's
    /// most significant bit changes from 0 to 1, as on the 750.
    pub fn advance(&mut self, cpu: &mut CpuState, cycles: u64) {
        let total = self.remainder + cycles;
        let ticks = total / CPU_CYCLES_PER_TB_TICK;
        self.remainder = total % CPU_CYCLES_PER_TB_TICK;
        if ticks == 0 {
            return;
        }
        let tb = cpu.time_base().wrapping_add(ticks);
        cpu.tbu = (tb >> 32) as u32;
        cpu.tbl = tb as u32;
        let old = cpu.dec;
        // 0 -> 1 transition of bit 0 (MSB): the decrementer passed zero.
        let crossed = old & 0x8000_0000 == 0 && ticks > old as u64;
        cpu.dec = old.wrapping_sub(ticks as u32); // modulo 2^32
        if crossed {
            cpu.pending |= pending::DECREMENTER;
        }
    }

    /// CPU cycles until the decrementer next passes zero (`None` if it is
    /// already negative, i.e. the next crossing is ~2^31 ticks away).
    pub fn cycles_until_decrementer(&self, cpu: &CpuState) -> Option<u64> {
        if cpu.dec & 0x8000_0000 != 0 {
            return None;
        }
        Some(((cpu.dec as u64 + 1) * CPU_CYCLES_PER_TB_TICK).saturating_sub(self.remainder))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_fire_in_order_and_fifo_on_ties() {
        let mut s = Scheduler::new();
        s.schedule_in(100, "c");
        s.schedule_in(10, "a");
        s.schedule_in(10, "b");
        s.schedule_in(500, "late");
        assert_eq!(s.cycles_until_next(), Some(10));
        assert_eq!(s.advance(9), vec![]);
        assert_eq!(s.advance(91), vec![(10, "a"), (10, "b"), (100, "c")]);
        assert_eq!(s.now(), 100);
        assert_eq!(s.cancel(|e| *e == "late"), 1);
        assert_eq!(s.pending(), 0);
        s.schedule_at(50, "past");
        assert_eq!(
            s.advance(0),
            vec![(100, "past")],
            "events in the past fire now"
        );
    }

    #[test]
    fn timebase_and_decrementer() {
        let mut cpu = CpuState::new();
        let mut tb = TimeBase::default();
        cpu.dec = 10;
        tb.advance(&mut cpu, 11 * 12 - 1); // 10 ticks, remainder 11
        assert_eq!(cpu.tbl, 10);
        assert_eq!(cpu.dec, 0);
        assert_eq!(cpu.pending, 0);
        assert_eq!(tb.cycles_until_decrementer(&cpu), Some(1));
        tb.advance(&mut cpu, 1); // one more tick: 0 -> 0xFFFFFFFF
        assert_eq!(cpu.dec, u32::MAX);
        assert_eq!(cpu.pending & pending::DECREMENTER, pending::DECREMENTER);
        assert_eq!(tb.cycles_until_decrementer(&cpu), None);
        // Already negative: no new interrupt.
        cpu.pending = 0;
        tb.advance(&mut cpu, 1200);
        assert_eq!(cpu.pending, 0);
    }

    #[test]
    fn timebase_carries_into_upper_word() {
        let mut cpu = CpuState::new();
        cpu.tbl = u32::MAX;
        cpu.dec = 0x8000_0000;
        TimeBase::default().advance(&mut cpu, 24);
        assert_eq!((cpu.tbu, cpu.tbl), (1, 1));
    }
}
