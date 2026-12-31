//! FT8 LDPC(174, 91) encoder and fixed-point scaled min-sum belief propagation decoder.

use crate::crc::{add_crc, check_crc};
use crate::tables::{COSTAS, GRAY_MAP, LDPC_GEN, LDPC_GEN_87, LDPC_NM, LDPC_NM_87};

pub const N_BITS: usize = 174;
pub const K_BITS: usize = 91;
pub const M_BITS: usize = 83;
pub const K_BITS_87: usize = 87;
pub const M_BITS_87: usize = 87;
pub const N_SYMBOLS: usize = 79;

/// Encode 91 bits (77 payload + 14 CRC, MSB-first in `a91[0..12]`) into a 174-bit codeword (`out[0..22]`).
pub fn encode_ldpc(a91: &[u8; 12]) -> [u8; 22] {
    let mut cw = [0u8; 22];
    cw[..12].copy_from_slice(a91);
    cw[11] &= 0xE0; // keep top 91 bits (bits 0..90)
    for m in 0..M_BITS {
        let mut acc = 0u8;
        for b in 0..12 {
            acc ^= a91[b] & LDPC_GEN[m][b];
        }
        if (acc.count_ones() & 1) != 0 {
            let bit = K_BITS + m;
            cw[bit >> 3] |= 0x80 >> (bit & 7);
        }
    }
    cw
}

/// Encode 87 bits (75 JS8 payload + 12 CRC, MSB-first in `info87[0..11]`) into a 174-bit JS8Call v2
/// `LDPC(174, 87)` codeword (`out[0..22]`): bits `0..87` are parity, bits `87..174` are info+CRC.
pub fn encode_ldpc_87(info87: &[u8; 11]) -> [u8; 22] {
    let mut cw = [0u8; 22];
    for p in 0..M_BITS_87 {
        let mut acc = 0u8;
        for b in 0..11 {
            acc ^= info87[b] & LDPC_GEN_87[p][b];
        }
        if (acc.count_ones() & 1) != 0 {
            cw[p >> 3] |= 0x80 >> (p & 7);
        }
    }
    for i in 0..K_BITS_87 {
        if ((info87[i >> 3] >> (7 - (i & 7))) & 1) != 0 {
            let bit = M_BITS_87 + i;
            cw[bit >> 3] |= 0x80 >> (bit & 7);
        }
    }
    cw
}

/// Encode a 77-bit FT8 payload into 79 8-GFSK channel symbols (`0..=7`), including CRC-14,
/// LDPC(174, 91), 3-bit Gray mapping, and the three 7-symbol Costas sync arrays.
pub fn encode_tones(payload: &[u8; 10]) -> [u8; N_SYMBOLS] {
    let a91 = add_crc(payload);
    let cw = encode_ldpc(&a91);
    let mut tones = [0u8; N_SYMBOLS];
    tones[0..7].copy_from_slice(&COSTAS);
    tones[36..43].copy_from_slice(&COSTAS);
    tones[72..79].copy_from_slice(&COSTAS);

    let get_bit = |i: usize| -> u8 { (cw[i >> 3] >> (7 - (i & 7))) & 1 };
    let mut data_sym = 0usize;
    for k in 0..N_SYMBOLS {
        if k < 7 || (36..43).contains(&k) || k >= 72 {
            continue;
        }
        let b = data_sym * 3;
        let idx = ((get_bit(b) << 2) | (get_bit(b + 1) << 1) | get_bit(b + 2)) as usize;
        tones[k] = GRAY_MAP[idx];
        data_sym += 1;
    }
    tones
}

/// Scratch buffer for LDPC(174, 91) and LDPC(174, 87) belief propagation (`1,654 B`, fits inside `fft_z` union).
pub struct BpScratch {
    /// Check-to-variable messages (`up to 87 x 7`).
    c2v: [[i8; 7]; M_BITS_87],
    /// Posterior LLR per variable node.
    post: [i16; N_BITS],
    /// Next-iteration posterior accumulator (eliminates `v2c` & flash `LDPC_MN`).
    next_post: [i16; N_BITS],
    /// Best posterior LLR snapshot (from the iteration with fewest unsatisfied parity checks) for OSD.
    best_post: [i16; N_BITS],
    /// Minimum unsatisfied parity checks seen during the last `decode_bp` run (gates OSD on noise).
    best_errs: u8,
}

impl BpScratch {
    pub const fn new() -> Self {
        Self {
            c2v: [[0; 7]; M_BITS_87],
            post: [0; N_BITS],
            next_post: [0; N_BITS],
            best_post: [0; N_BITS],
            best_errs: M_BITS_87 as u8,
        }
    }

    #[inline]
    pub fn best_post(&self) -> &[i16; N_BITS] {
        &self.best_post
    }

    #[inline]
    pub fn best_errs(&self) -> u8 {
        self.best_errs
    }
}

/// Scratch buffer for GF(2) Ordered Statistics Decoding (`OSD-1` / partial `OSD-2`), `2,184 B`.
/// Lives in a union with `Ft8Receiver`'s `pcm_ring` (`0 B` extra static RAM).
pub struct OsdScratch {
    /// `91 x 174`-bit generator matrix rows in natural bit order `0..174` (MSB-first per `u32`).
    g: [[u32; 6]; K_BITS],
    /// Selected 91 Most Reliable Basis bit positions (kept off the DSP interrupt stack).
    mrb: [u8; K_BITS],
}

impl OsdScratch {
    pub const fn new() -> Self {
        Self { g: [[0; 6]; K_BITS], mrb: [0; K_BITS] }
    }
}

#[inline]
fn cw_extract_a91(cw: &[u32; 6], js8: bool) -> Option<[u8; 12]> {
    if js8 {
        let mut a91 = [0u8; 12];
        let mut any_one = false;
        for k in 0..K_BITS_87 {
            let b = M_BITS_87 + k;
            if ((cw[b >> 5] >> (31 - (b & 31))) & 1) != 0 {
                a91[k >> 3] |= 0x80 >> (k & 7);
                any_one = true;
            }
        }
        return (any_one && crate::js8_psk::js8_check_crc12(&a91)).then_some(a91);
    }
    let w2 = cw[2] & 0xFFFF_FFE0;
    if (cw[0] | cw[1] | w2) == 0 {
        return None;
    }
    let mut a91 = [0u8; 12];
    a91[0..4].copy_from_slice(&cw[0].to_be_bytes());
    a91[4..8].copy_from_slice(&cw[1].to_be_bytes());
    a91[8..12].copy_from_slice(&w2.to_be_bytes());
    check_crc(&a91).then_some(a91)
}

#[inline]
fn cw_non_mrb_metric(cw: &[u32; 6], llr: &[i8; N_BITS], is_mrb: &[u32; 6]) -> (i32, u8) {
    let mut d = 0i32;
    let mut errs = 0u8;
    for v in 0..N_BITS {
        if (is_mrb[v >> 5] & (1u32 << (31 - (v & 31)))) != 0 {
            continue;
        }
        let bit = ((cw[v >> 5] >> (31 - (v & 31))) & 1) != 0;
        let hard = llr[v] < 0;
        if bit != hard {
            d += (llr[v] as i32).abs();
            errs += 1;
        }
    }
    (d, errs)
}

/// Bit-parallel GF(2) Ordered Statistics Decoder (`OSD-1` + Order-2 on the 26 least-reliable MRB bits).
///
/// Ranks bits by minimum-syndrome BP posterior `|post[v]|`, reduces the `91 x 174` generator matrix
/// in-place inside `osd.g`, tests Order-0, all 91 Order-1 flips, and 325 Order-2 flips, accepting only
/// a CRC-14-valid codeword with strictly low channel-LLR correlation distance.
#[inline(never)]
pub fn decode_osd(post: &[i16; N_BITS], llr: &[i8; N_BITS], osd: &mut OsdScratch) -> Option<[u8; 12]> {
    decode_osd_mode(post, llr, osd, false)
}

#[inline(never)]
pub fn decode_osd_mode(post: &[i16; N_BITS], llr: &[i8; N_BITS], osd: &mut OsdScratch, js8: bool) -> Option<[u8; 12]> {
    // 1. Sort bit indices 0..174 in descending order of combined reliability `|post[v]| + |llr[v]|/2`.
    let mut perm = [0u8; N_BITS];
    let mut rel = [0u16; N_BITS];
    let mut llr_sum = 0i32;
    for v in 0..N_BITS {
        perm[v] = v as u8;
        let p = post[v].unsigned_abs();
        let l = llr[v].unsigned_abs() as u16;
        rel[v] = p.saturating_add(l >> 1);
        llr_sum += l as i32;
    }
    if llr_sum < 100 {
        return None;
    }
    // Insertion sort descending by `rel` (174 elements -> ~7.5k ops, tiny stack)
    for i in 1..N_BITS {
        let idx = perm[i];
        let r = rel[idx as usize];
        let mut j = i;
        while j > 0 && rel[perm[j - 1] as usize] < r {
            perm[j] = perm[j - 1];
            j -= 1;
        }
        perm[j] = idx;
    }

    // 2. Build systematic generator matrix G in natural codeword bit order 0..174.
    //    FT8: G = [I_91 | P^T] (`k = 91`); JS8Call v2: G = [P^T | I_87] (`k = 87`).
    let k_bits = if js8 { K_BITS_87 } else { K_BITS };
    for row in &mut osd.g[..k_bits] {
        *row = [0; 6];
    }
    if js8 {
        for i in 0..K_BITS_87 {
            let col = M_BITS_87 + i;
            osd.g[i][col >> 5] |= 1u32 << (31 - (col & 31));
        }
        for p in 0..M_BITS_87 {
            let pw = p >> 5;
            let pmask = 1u32 << (31 - (p & 31));
            for i in 0..K_BITS_87 {
                if (LDPC_GEN_87[p][i >> 3] & (0x80 >> (i & 7))) != 0 {
                    osd.g[i][pw] |= pmask;
                }
            }
        }
    } else {
        for i in 0..K_BITS {
            osd.g[i][i >> 5] |= 1u32 << (31 - (i & 31));
        }
        for m in 0..M_BITS {
            let pbit = K_BITS + m;
            let pw = pbit >> 5;
            let pmask = 1u32 << (31 - (pbit & 31));
            for i in 0..K_BITS {
                if (LDPC_GEN[m][i >> 3] & (0x80 >> (i & 7))) != 0 {
                    osd.g[i][pw] |= pmask;
                }
            }
        }
    }

    // 3. Gaussian elimination (RREF) picking the `k_bits` most-reliable linearly independent columns.
    let mut rank = 0usize;
    for &col_u8 in &perm {
        if rank == k_bits {
            break;
        }
        let col = col_u8 as usize;
        let w = col >> 5;
        let mask = 1u32 << (31 - (col & 31));
        let mut piv = None;
        for r in rank..k_bits {
            if (osd.g[r][w] & mask) != 0 {
                piv = Some(r);
                break;
            }
        }
        let Some(p) = piv else { continue };
        if p != rank {
            osd.g.swap(p, rank);
        }
        let piv_row = osd.g[rank];
        for r in 0..k_bits {
            if r != rank && (osd.g[r][w] & mask) != 0 {
                for k in 0..6 {
                    osd.g[r][k] ^= piv_row[k];
                }
            }
        }
        osd.mrb[rank] = col_u8;
        rank += 1;
    }
    if rank != k_bits {
        return None;
    }

    // 4. Form Order-0 codeword `cw0` from minimum-syndrome BP hard decisions on the MRB columns.
    let mut is_mrb = [0u32; 6];
    let mut cw0 = [0u32; 6];
    for i in 0..k_bits {
        let col = osd.mrb[i] as usize;
        is_mrb[col >> 5] |= 1u32 << (31 - (col & 31));
        if post[col] < 0 {
            for k in 0..6 {
                cw0[k] ^= osd.g[i][k];
            }
        }
    }

    // Measure reliability sum ONLY on the independent non-MRB bits (83 for FT8, 87 for JS8).
    let mut non_mrb_sum = 0i32;
    for v in 0..N_BITS {
        if (is_mrb[v >> 5] & (1u32 << (31 - (v & 31)))) == 0 {
            non_mrb_sum += (llr[v] as i32).abs();
        }
    }
    if non_mrb_sum < 40 {
        return None;
    }
    let mut best_dist = (non_mrb_sum * 36) / 100;
    let max_non_mrb_errs: u8 = if js8 { 26 } else { 25 };
    let mut best_a91: Option<[u8; 12]> = None;

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn eval_cand(
        cw: &[u32; 6],
        js8: bool,
        llr: &[i8; N_BITS],
        is_mrb: &[u32; 6],
        max_errs: u8,
        best_dist: &mut i32,
        best_a91: &mut Option<[u8; 12]>,
    ) {
        if let Some(a91) = cw_extract_a91(cw, js8) {
            let (d, errs) = cw_non_mrb_metric(cw, llr, is_mrb);
            if errs <= max_errs && d < *best_dist {
                *best_dist = d;
                *best_a91 = Some(a91);
            }
        }
    }

    // Order-0 check
    eval_cand(&cw0, js8, llr, &is_mrb, max_non_mrb_errs, &mut best_dist, &mut best_a91);

    // Order-1: test all `k_bits` single-bit MRB flips
    for i in 0..k_bits {
        let mut cw = cw0;
        for k in 0..6 {
            cw[k] ^= osd.g[i][k];
        }
        eval_cand(&cw, js8, llr, &is_mrb, max_non_mrb_errs, &mut best_dist, &mut best_a91);
    }

    // Partial Order-2: test pairs among the 26 least-reliable MRB bits (325 pairs)
    if best_a91.is_none() {
        let lo = k_bits - 26;
        for i in lo..k_bits {
            let mut cw1 = cw0;
            for k in 0..6 {
                cw1[k] ^= osd.g[i][k];
            }
            for j in (i + 1)..k_bits {
                let mut cw2 = cw1;
                for k in 0..6 {
                    cw2[k] ^= osd.g[j][k];
                }
                eval_cand(&cw2, js8, llr, &is_mrb, max_non_mrb_errs, &mut best_dist, &mut best_a91);
            }
        }
    }

    best_a91
}

/// Count unsatisfied parity checks and extract verified `a91` when syndrome == 0 and CRC passes.
fn check_syndrome_and_extract(post: &[i16; N_BITS], js8: bool) -> (u8, Option<[u8; 12]>) {
    let nm: &[[u8; 7]] = if js8 { &LDPC_NM_87 } else { &LDPC_NM };
    let mut errs = 0u8;
    for row in nm {
        let mut parity = 0u8;
        for &v1 in row {
            if v1 != 0 && post[(v1 - 1) as usize] < 0 {
                parity ^= 1;
            }
        }
        errs += parity;
    }
    if errs != 0 {
        return (errs, None);
    }
    let mut a91 = [0u8; 12];
    let mut any_one = false;
    let (info_off, info_len) = if js8 { (M_BITS_87, K_BITS_87) } else { (0, K_BITS) };
    for i in 0..info_len {
        if post[info_off + i] < 0 {
            a91[i >> 3] |= 0x80 >> (i & 7);
            any_one = true;
        }
    }
    if !any_one {
        return (0, None);
    }
    let ok = if js8 {
        crate::js8_psk::js8_check_crc12(&a91)
    } else {
        check_crc(&a91)
    };
    (0, ok.then_some(a91))
}

/// Decode 174 channel LLRs (`positive => bit 0`, `negative => bit 1`) via scaled min-sum BP.
#[inline(never)]
pub fn decode_bp(llr: &[i8; N_BITS], scratch: &mut BpScratch, max_iters: usize) -> Option<[u8; 12]> {
    decode_bp_mode(llr, scratch, max_iters, false)
}

#[inline(never)]
pub fn decode_bp_mode(llr: &[i8; N_BITS], scratch: &mut BpScratch, max_iters: usize, js8: bool) -> Option<[u8; 12]> {
    let nm: &[[u8; 7]] = if js8 { &LDPC_NM_87 } else { &LDPC_NM };
    for v in 0..N_BITS {
        let x = llr[v] as i16;
        scratch.post[v] = x;
        scratch.best_post[v] = x;
    }
    for row in &mut scratch.c2v[..nm.len()] {
        *row = [0; 7];
    }
    let (mut best_errs, init_a91) = check_syndrome_and_extract(&scratch.post, js8);
    scratch.best_errs = best_errs;
    if init_a91.is_some() {
        return init_a91;
    }

    for _iter in 0..max_iters {
        for v in 0..N_BITS {
            scratch.next_post[v] = llr[v] as i16;
        }
        // Check-node update (scaled min-sum with alpha = 0.75) using `v2c = post[v] - c2v[m][j]`
        for (m, row) in nm.iter().enumerate() {
            let mut min1: i16 = 127;
            let mut min2: i16 = 127;
            let mut min1_j = 0usize;
            let mut sign_all: u8 = 0;
            let mut signs = [0u8; 7];

            for j in 0..7 {
                let v1 = row[j];
                if v1 == 0 {
                    continue;
                }
                let v = (v1 - 1) as usize;
                let msg = (scratch.post[v] - scratch.c2v[m][j] as i16).clamp(-120, 120);
                let s = if msg < 0 { 1u8 } else { 0u8 };
                signs[j] = s;
                sign_all ^= s;
                let a = msg.abs();
                if a < min1 {
                    min2 = min1;
                    min1 = a;
                    min1_j = j;
                } else if a < min2 {
                    min2 = a;
                }
            }
            // Scale by 3/4 (normalized min-sum, optimal for degree 6-7 checks)
            let s1 = ((min1 * 3) >> 2).clamp(0, 120);
            let s2 = ((min2 * 3) >> 2).clamp(0, 120);
            for j in 0..7 {
                let v1 = row[j];
                if v1 == 0 {
                    scratch.c2v[m][j] = 0;
                    continue;
                }
                let mag = if j == min1_j { s2 } else { s1 };
                let out_s = sign_all ^ signs[j];
                let c2v = if out_s != 0 { -mag } else { mag };
                scratch.c2v[m][j] = c2v as i8;
                scratch.next_post[(v1 - 1) as usize] += c2v;
            }
        }
        scratch.post = scratch.next_post;

        let (errs, a91) = check_syndrome_and_extract(&scratch.post, js8);
        if a91.is_some() {
            return a91;
        }
        if errs <= best_errs {
            best_errs = errs;
            scratch.best_errs = errs;
            scratch.best_post = scratch.post;
        }
    }
    None
}
