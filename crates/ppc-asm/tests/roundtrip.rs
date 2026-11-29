//! Every encoder method must produce a word the decoder maps to the intended opcode.
use bn_ppc_asm::Asm;
use bn_ppc_decoder::{decode, Opcode as O};

#[test]
fn encoder_decoder_roundtrip() {
    let mut a = Asm::new(0);
    let l = a.label();
    a.bind(l);
    let mut expect = Vec::new();
    macro_rules! t { ($op:expr, $($call:tt)*) => {{ a.$($call)*; expect.push($op); }}; }
    t!(O::Addi, addi(1, 2, 3)); t!(O::Addis, addis(1, 2, 3)); t!(O::Addic, addic(1, 2, 3)); t!(O::AddicRc, addic_rc(1, 2, 3));
    t!(O::Subfic, subfic(1, 2, 3)); t!(O::Mulli, mulli(1, 2, 3)); t!(O::Add, add(1, 2, 3)); t!(O::Addc, addco(1, 2, 3));
    t!(O::Adde, adde_rc(1, 2, 3)); t!(O::Subf, subf(1, 2, 3)); t!(O::Subfc, subfc(1, 2, 3)); t!(O::Subfe, subfe(1, 2, 3));
    t!(O::Mullw, mullw(1, 2, 3)); t!(O::Divw, divw(1, 2, 3)); t!(O::Divwu, divwuo(1, 2, 3)); t!(O::Mulhw, mulhw(1, 2, 3));
    t!(O::Mulhwu, mulhwu(1, 2, 3)); t!(O::Addze, addze(1, 2)); t!(O::Addme, addme(1, 2)); t!(O::Subfze, subfze(1, 2));
    t!(O::Subfme, subfme(1, 2)); t!(O::Neg, neg(1, 2)); t!(O::Ori, ori(1, 2, 3)); t!(O::Oris, oris(1, 2, 3));
    t!(O::Xori, xori(1, 2, 3)); t!(O::Xoris, xoris(1, 2, 3)); t!(O::Andi, andi_rc(1, 2, 3)); t!(O::Andis, andis_rc(1, 2, 3));
    t!(O::And, and(1, 2, 3)); t!(O::Andc, andc(1, 2, 3)); t!(O::Or, or(1, 2, 3)); t!(O::Orc, orc(1, 2, 3));
    t!(O::Xor, xor(1, 2, 3)); t!(O::Nor, nor(1, 2, 3)); t!(O::Nand, nand(1, 2, 3)); t!(O::Eqv, eqv(1, 2, 3));
    t!(O::Slw, slw(1, 2, 3)); t!(O::Srw, srw(1, 2, 3)); t!(O::Sraw, sraw(1, 2, 3)); t!(O::Srawi, srawi(1, 2, 3));
    t!(O::Extsb, extsb(1, 2)); t!(O::Extsh, extsh(1, 2)); t!(O::Cntlzw, cntlzw(1, 2));
    t!(O::Rlwinm, rlwinm(1, 2, 3, 4, 5)); t!(O::Rlwimi, rlwimi(1, 2, 3, 4, 5)); t!(O::Rlwnm, rlwnm(1, 2, 3, 4, 5));
    t!(O::Cmp, cmpw(1, 2, 3)); t!(O::Cmpl, cmplw(1, 2, 3)); t!(O::Cmpi, cmpwi(1, 2, 3)); t!(O::Cmpli, cmplwi(1, 2, 3));
    t!(O::B, b(l)); t!(O::B, bl(l)); t!(O::Bc, beq(0, l)); t!(O::Bc, bdnz(l)); t!(O::Bclr, blr()); t!(O::Bcctr, bctrl());
    t!(O::Crand, crand(1, 2, 3)); t!(O::Cror, cror(1, 2, 3)); t!(O::Crxor, crxor(1, 2, 3)); t!(O::Crnor, crnor(1, 2, 3));
    t!(O::Crandc, crandc(1, 2, 3)); t!(O::Creqv, creqv(1, 2, 3)); t!(O::Mcrf, mcrf(1, 2)); t!(O::Mfcr, mfcr(1));
    t!(O::Mtcrf, mtcrf(0xFF, 1)); t!(O::Mcrxr, mcrxr(1)); t!(O::Mfspr, mflr(1)); t!(O::Mtspr, mtctr(1));
    t!(O::Mfmsr, mfmsr(1)); t!(O::Mtmsr, mtmsr(1)); t!(O::Mftb, mftb(1, 268));
    t!(O::Lwz, lwz(1, 2, 4)); t!(O::Lwzu, lwzu(1, 2, 4)); t!(O::Lbz, lbz(1, 2, 4)); t!(O::Lbzu, lbzu(1, 2, 4));
    t!(O::Stw, stw(1, 2, 4)); t!(O::Stwu, stwu(1, 2, 4)); t!(O::Stb, stb(1, 2, 4)); t!(O::Stbu, stbu(1, 2, 4));
    t!(O::Lhz, lhz(1, 2, 4)); t!(O::Lhzu, lhzu(1, 2, 4)); t!(O::Lha, lha(1, 2, 4)); t!(O::Lhau, lhau(1, 2, 4));
    t!(O::Sth, sth(1, 2, 4)); t!(O::Sthu, sthu(1, 2, 4)); t!(O::Lmw, lmw(1, 2, 4)); t!(O::Stmw, stmw(1, 2, 4));
    t!(O::Lfs, lfs(1, 2, 4)); t!(O::Lfd, lfd(1, 2, 4)); t!(O::Stfs, stfs(1, 2, 4)); t!(O::Stfd, stfd(1, 2, 4));
    t!(O::Lfsu, lfsu(1, 2, 4)); t!(O::Lfdu, lfdu(1, 2, 4)); t!(O::Stfsu, stfsu(1, 2, 4)); t!(O::Stfdu, stfdu(1, 2, 4));
    t!(O::Lwzx, lwzx(1, 2, 3)); t!(O::Lwzux, lwzux(1, 2, 3)); t!(O::Lbzx, lbzx(1, 2, 3)); t!(O::Lbzux, lbzux(1, 2, 3));
    t!(O::Lhzx, lhzx(1, 2, 3)); t!(O::Lhzux, lhzux(1, 2, 3)); t!(O::Lhax, lhax(1, 2, 3)); t!(O::Lhaux, lhaux(1, 2, 3));
    t!(O::Stwx, stwx(1, 2, 3)); t!(O::Stwux, stwux(1, 2, 3)); t!(O::Stbx, stbx(1, 2, 3)); t!(O::Stbux, stbux(1, 2, 3));
    t!(O::Sthx, sthx(1, 2, 3)); t!(O::Sthux, sthux(1, 2, 3)); t!(O::Lwbrx, lwbrx(1, 2, 3)); t!(O::Lhbrx, lhbrx(1, 2, 3));
    t!(O::Stwbrx, stwbrx(1, 2, 3)); t!(O::Sthbrx, sthbrx(1, 2, 3)); t!(O::Lwarx, lwarx(1, 2, 3)); t!(O::Stwcx, stwcx_rc(1, 2, 3));
    t!(O::Lswx, lswx(1, 2, 3)); t!(O::Stswx, stswx(1, 2, 3)); t!(O::Lswi, lswi(1, 2, 3)); t!(O::Stswi, stswi(1, 2, 3));
    t!(O::Lfsx, lfsx(1, 2, 3)); t!(O::Lfdx, lfdx(1, 2, 3)); t!(O::Stfsx, stfsx(1, 2, 3)); t!(O::Stfdx, stfdx(1, 2, 3));
    t!(O::Stfiwx, stfiwx(1, 2, 3)); t!(O::Dcbz, dcbz(1, 2)); t!(O::Dcbf, dcbf(1, 2)); t!(O::Icbi, icbi(1, 2));
    t!(O::Fadd, fadd(1, 2, 3)); t!(O::Fsub, fsub(1, 2, 3)); t!(O::Fdiv, fdiv(1, 2, 3)); t!(O::Fmul, fmul(1, 2, 3));
    t!(O::Fadds, fadds(1, 2, 3)); t!(O::Fsubs, fsubs(1, 2, 3)); t!(O::Fdivs, fdivs(1, 2, 3)); t!(O::Fmuls, fmuls(1, 2, 3));
    t!(O::Fmadd, fmadd(1, 2, 3, 4)); t!(O::Fmsub, fmsub(1, 2, 3, 4)); t!(O::Fnmadd, fnmadd(1, 2, 3, 4)); t!(O::Fnmsub, fnmsub(1, 2, 3, 4));
    t!(O::Fmadds, fmadds(1, 2, 3, 4)); t!(O::Fmsubs, fmsubs(1, 2, 3, 4)); t!(O::Fnmadds, fnmadds(1, 2, 3, 4)); t!(O::Fnmsubs, fnmsubs(1, 2, 3, 4));
    t!(O::Fsel, fsel(1, 2, 3, 4)); t!(O::Fmr, fmr(1, 2)); t!(O::Fneg, fneg(1, 2)); t!(O::Fabs, fabs(1, 2)); t!(O::Fnabs, fnabs(1, 2));
    t!(O::Frsp, frsp(1, 2)); t!(O::Fctiw, fctiw(1, 2)); t!(O::Fctiwz, fctiwz(1, 2)); t!(O::Fres, fres(1, 2)); t!(O::Frsqrte, frsqrte(1, 2));
    t!(O::Fcmpu, fcmpu(1, 2, 3)); t!(O::Fcmpo, fcmpo(1, 2, 3)); t!(O::Mffs, mffs(1)); t!(O::Mtfsf, mtfsf(0xFF, 1));
    t!(O::PsAdd, ps_add(1, 2, 3)); t!(O::PsSub, ps_sub(1, 2, 3)); t!(O::PsDiv, ps_div(1, 2, 3)); t!(O::PsMul, ps_mul(1, 2, 3));
    t!(O::PsMuls0, ps_muls0(1, 2, 3)); t!(O::PsMuls1, ps_muls1(1, 2, 3)); t!(O::PsMadd, ps_madd(1, 2, 3, 4));
    t!(O::PsMsub, ps_msub(1, 2, 3, 4)); t!(O::PsNmadd, ps_nmadd(1, 2, 3, 4)); t!(O::PsNmsub, ps_nmsub(1, 2, 3, 4));
    t!(O::PsMadds0, ps_madds0(1, 2, 3, 4)); t!(O::PsMadds1, ps_madds1(1, 2, 3, 4)); t!(O::PsSum0, ps_sum0(1, 2, 3, 4));
    t!(O::PsSum1, ps_sum1(1, 2, 3, 4)); t!(O::PsSel, ps_sel(1, 2, 3, 4)); t!(O::PsMr, ps_mr(1, 2)); t!(O::PsNeg, ps_neg(1, 2));
    t!(O::PsAbs, ps_abs(1, 2)); t!(O::PsNabs, ps_nabs(1, 2)); t!(O::PsMerge00, ps_merge(0, 1, 2, 3)); t!(O::PsMerge11, ps_merge(3, 1, 2, 3));
    t!(O::PsCmpu0, ps_cmpu0(1, 2, 3)); t!(O::PsqL, psq_l(1, 2, -4, true, 3)); t!(O::PsqSt, psq_st(1, 2, 8, false, 7));
    t!(O::Sc, sc()); t!(O::Rfi, rfi()); t!(O::Sync, sync()); t!(O::Isync, isync()); t!(O::Twi, twi(4, 1, 2)); t!(O::Tw, trap());
    let words = a.finish().unwrap();
    assert_eq!(words.len(), expect.len());
    for (i, (w, e)) in words.iter().zip(&expect).enumerate() {
        let got = decode(*w).unwrap_or_else(|err| panic!("#{i}: {err}")).op;
        assert_eq!(got, *e, "#{i}: word 0x{w:08X}");
    }
}
