//! Human-readable IR printing.

use crate::{Function, InstKind, Terminator, Type, Value};
use std::fmt::{self, Write};

impl Function {
    fn fmt_inst(&self, out: &mut String, v: Value) {
        let d = self.inst(v);
        if let Some(ty) = d.ty {
            let t = match ty {
                Type::I32 => "i32",
                Type::F64 => "f64",
            };
            let _ = write!(out, "{v}:{t} = ");
        }
        let _ = match &d.kind {
            InstKind::Const(c) => match d.ty {
                Some(Type::F64) => write!(out, "fconst {}", f64::from_bits(*c)),
                _ => write!(out, "const 0x{c:X}"),
            },
            InstKind::GetReg(r) => write!(out, "get {r}"),
            InstKind::SetReg(r, x) => write!(out, "set {r}, {x}"),
            InstKind::Unary(op, a) => write!(out, "{op:?} {a}").map(|_| ()),
            InstKind::Binary(op, a, b) => write!(out, "{op:?} {a}, {b}"),
            InstKind::Icmp(c, a, b) => write!(out, "icmp.{c:?} {a}, {b}"),
            InstKind::Select(c, a, b) => write!(out, "select {c}, {a}, {b}"),
            InstKind::Load(s, a) => write!(out, "load.{s:?} [{a}]"),
            InstKind::Store(s, a, x) => write!(out, "store.{s:?} [{a}], {x}"),
            InstKind::Phi(inc) => {
                let parts: Vec<String> = inc.iter().map(|(b, x)| format!("[{b}: {x}]")).collect();
                write!(out, "phi {}", parts.join(", "))
            }
        };
    }
}

impl fmt::Display for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "function {} (guest 0x{:08X}) entry {}",
            self.name, self.guest_entry, self.entry
        )?;
        for b in self.block_ids() {
            let bd = self.block(b);
            match bd.guest_addr {
                Some(a) => writeln!(f, "{b}:  ; guest 0x{a:08X}")?,
                None => writeln!(f, "{b}:")?,
            }
            for &v in bd.phis.iter().chain(bd.insts.iter()) {
                let mut s = String::new();
                self.fmt_inst(&mut s, v);
                writeln!(f, "    {s}")?;
            }
            let t = match &bd.term {
                Terminator::None => "<no terminator>".to_string(),
                Terminator::Jump(t) => format!("jump {t}"),
                Terminator::Branch {
                    cond,
                    then_block,
                    else_block,
                } => format!("br {cond}, {then_block}, {else_block}"),
                Terminator::CheckFault { ok, fault } => {
                    format!("checkfault ok {ok}, fault {fault}")
                }
                Terminator::Exit { pc, reason } => format!("exit {pc} ({reason:?})"),
            };
            writeln!(f, "    {t}")?;
        }
        Ok(())
    }
}
