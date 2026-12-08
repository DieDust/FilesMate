//! Pure-Rust ISO/IEC 18004 QR Code matrix generator (Byte mode, ECC-L, Versions 1..=8).
//! Zero external dependencies; renders razor-sharp vector modules directly in GPUI.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }
}

struct VersionSpec {
    version: usize,
    total_codewords: usize,
    ec_per_block: usize,
    blocks: usize,
    align: &'static [usize],
}

// ISO/IEC 18004 Error Correction Level L (up to ~192 bytes in Version 8).
const SPECS_L: [VersionSpec; 8] = [
    VersionSpec { version: 1, total_codewords: 26, ec_per_block: 7, blocks: 1, align: &[] },
    VersionSpec { version: 2, total_codewords: 44, ec_per_block: 10, blocks: 1, align: &[6, 18] },
    VersionSpec { version: 3, total_codewords: 70, ec_per_block: 15, blocks: 1, align: &[6, 22] },
    VersionSpec { version: 4, total_codewords: 100, ec_per_block: 20, blocks: 1, align: &[6, 26] },
    VersionSpec { version: 5, total_codewords: 134, ec_per_block: 26, blocks: 1, align: &[6, 30] },
    VersionSpec { version: 6, total_codewords: 172, ec_per_block: 18, blocks: 2, align: &[6, 34] },
    VersionSpec { version: 7, total_codewords: 196, ec_per_block: 20, blocks: 2, align: &[6, 22, 38] },
    VersionSpec { version: 8, total_codewords: 242, ec_per_block: 24, blocks: 2, align: &[6, 24, 42] },
];

pub fn encode_str(text: &str) -> Option<QrMatrix> {
    let data = text.as_bytes();
    let spec = SPECS_L.iter().find(|s| {
        let data_cw = s.total_codewords - s.ec_per_block * s.blocks;
        // 4 bits mode (0100) + 8 bits len + 8*data + 4 bits terminator <= data_cw*8
        (4 + 8 + data.len() * 8) <= data_cw * 8
    })?;

    let data_cw = spec.total_codewords - spec.ec_per_block * spec.blocks;
    let mut bits = Vec::with_capacity(data_cw * 8);
    push_bits(&mut bits, 0b0100, 4); // Byte mode
    push_bits(&mut bits, data.len() as u32, 8);
    for &b in data {
        push_bits(&mut bits, b as u32, 8);
    }
    let rem = (data_cw * 8).saturating_sub(bits.len());
    push_bits(&mut bits, 0, rem.min(4));
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut codewords = Vec::with_capacity(data_cw);
    for chunk in bits.chunks(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        codewords.push(byte);
    }
    let pad = [0xECu8, 0x11u8];
    let mut pad_idx = 0;
    while codewords.len() < data_cw {
        codewords.push(pad[pad_idx % 2]);
        pad_idx += 1;
    }

    // Split into blocks & compute Reed-Solomon ECC
    let block_data_len = data_cw / spec.blocks;
    let mut data_blocks = Vec::with_capacity(spec.blocks);
    let mut ec_blocks = Vec::with_capacity(spec.blocks);
    let gen_poly = rs_generator(spec.ec_per_block);
    for b in 0..spec.blocks {
        let slice = &codewords[b * block_data_len..(b + 1) * block_data_len];
        data_blocks.push(slice.to_vec());
        ec_blocks.push(rs_remainder(slice, &gen_poly));
    }

    let mut final_cw = Vec::with_capacity(spec.total_codewords);
    for i in 0..block_data_len {
        for blk in &data_blocks {
            final_cw.push(blk[i]);
        }
    }
    for i in 0..spec.ec_per_block {
        for ec in &ec_blocks {
            final_cw.push(ec[i]);
        }
    }

    let size = spec.version * 4 + 17;
    let mut modules = vec![false; size * size];
    let mut is_func = vec![false; size * size];

    draw_finder(&mut modules, &mut is_func, size, 0, 0);
    draw_finder(&mut modules, &mut is_func, size, size - 7, 0);
    draw_finder(&mut modules, &mut is_func, size, 0, size - 7);
    draw_timing(&mut modules, &mut is_func, size);
    draw_alignments(&mut modules, &mut is_func, size, spec.align);
    reserve_format_and_version(&mut modules, &mut is_func, size, spec.version);
    place_data(&mut modules, &is_func, size, &final_cw);

    // Pick best mask 0..8 minimizing penalty
    let mut best_mask = 0u8;
    let mut best_penalty = u32::MAX;
    let mut best_modules = modules.clone();
    for mask in 0..8u8 {
        let mut candidate = modules.clone();
        apply_mask(&mut candidate, &is_func, size, mask);
        draw_format_bits(&mut candidate, size, mask);
        if spec.version >= 7 {
            draw_version_bits(&mut candidate, size, spec.version);
        }
        let penalty = penalty_score(&candidate, size);
        if penalty < best_penalty {
            best_penalty = penalty;
            best_mask = mask;
            best_modules = candidate;
        }
    }
    let _ = best_mask;

    Some(QrMatrix {
        size,
        modules: best_modules,
    })
}

fn push_bits(out: &mut Vec<bool>, val: u32, count: usize) {
    for i in (0..count).rev() {
        out.push(((val >> i) & 1) != 0);
    }
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            p ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    p
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &coeff) in poly.iter().enumerate() {
            next[i] ^= coeff;
            next[i + 1] ^= gf_mul(coeff, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], gen_poly: &[u8]) -> Vec<u8> {
    let deg = gen_poly.len() - 1;
    let mut rem = vec![0u8; deg];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[deg - 1] = 0;
        for (r, &g) in rem.iter_mut().zip(gen_poly.iter().skip(1)) {
            *r ^= gf_mul(g, factor);
        }
    }
    rem
}

fn set_func(modules: &mut [bool], is_func: &mut [bool], size: usize, x: isize, y: isize, dark: bool) {
    if x >= 0 && y >= 0 && (x as usize) < size && (y as usize) < size {
        let idx = (y as usize) * size + (x as usize);
        modules[idx] = dark;
        is_func[idx] = true;
    }
}

fn draw_finder(modules: &mut [bool], is_func: &mut [bool], size: usize, ox: usize, oy: usize) {
    for dy in -1..=7isize {
        for dx in -1..=7isize {
            let dist = dx.min(6 - dx).min(dy).min(6 - dy);
            let dark = (dx >= 0 && dx <= 6 && dy >= 0 && dy <= 6) && (dist == 0 || dist >= 2);
            set_func(modules, is_func, size, ox as isize + dx, oy as isize + dy, dark);
        }
    }
}

fn draw_timing(modules: &mut [bool], is_func: &mut [bool], size: usize) {
    for i in 8..(size - 8) {
        let dark = i % 2 == 0;
        set_func(modules, is_func, size, i as isize, 6, dark);
        set_func(modules, is_func, size, 6, i as isize, dark);
    }
}

fn draw_alignments(modules: &mut [bool], is_func: &mut [bool], size: usize, coords: &[usize]) {
    for &cy in coords {
        for &cx in coords {
            let near_tl = cx <= 8 && cy <= 8;
            let near_tr = cx >= size - 9 && cy <= 8;
            let near_bl = cx <= 8 && cy >= size - 9;
            if near_tl || near_tr || near_bl {
                continue;
            }
            for dy in -2..=2isize {
                for dx in -2..=2isize {
                    let dist = dx.abs().max(dy.abs());
                    let dark = dist != 1;
                    set_func(modules, is_func, size, cx as isize + dx, cy as isize + dy, dark);
                }
            }
        }
    }
}

fn reserve_format_and_version(modules: &mut [bool], is_func: &mut [bool], size: usize, version: usize) {
    for i in 0..9 {
        if i != 6 {
            set_func(modules, is_func, size, 8, i as isize, false);
            set_func(modules, is_func, size, i as isize, 8, false);
        }
    }
    for i in 0..8 {
        set_func(modules, is_func, size, (size - 1 - i) as isize, 8, false);
        set_func(modules, is_func, size, 8, (size - 1 - i) as isize, false);
    }
    set_func(modules, is_func, size, 8, (size - 8) as isize, true); // dark module
    if version >= 7 {
        for i in 0..6 {
            for j in 0..3 {
                set_func(modules, is_func, size, (size - 11 + j) as isize, i as isize, false);
                set_func(modules, is_func, size, i as isize, (size - 11 + j) as isize, false);
            }
        }
    }
}

fn place_data(modules: &mut [bool], is_func: &[bool], size: usize, codewords: &[u8]) {
    let mut bit_idx = 0usize;
    let total_bits = codewords.len() * 8;
    let mut right = size as isize - 1;
    let mut upward = true;
    while right >= 1 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..size {
            let y = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let x = (right - dx) as usize;
                let idx = y * size + x;
                if !is_func[idx] {
                    let dark = if bit_idx < total_bits {
                        ((codewords[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    modules[idx] = dark;
                    bit_idx += 1;
                }
            }
        }
        right -= 2;
        upward = !upward;
    }
}

fn apply_mask(modules: &mut [bool], is_func: &[bool], size: usize, mask: u8) {
    for y in 0..size {
        for x in 0..size {
            let idx = y * size + x;
            if is_func[idx] {
                continue;
            }
            let invert = match mask {
                0 => (x + y) % 2 == 0,
                1 => y % 2 == 0,
                2 => x % 3 == 0,
                3 => (x + y) % 3 == 0,
                4 => ((y / 2) + (x / 3)) % 2 == 0,
                5 => ((x * y) % 2) + ((x * y) % 3) == 0,
                6 => (((x * y) % 2) + ((x * y) % 3)) % 2 == 0,
                _ => (((x + y) % 2) + ((x * y) % 3)) % 2 == 0,
            };
            if invert {
                modules[idx] = !modules[idx];
            }
        }
    }
}

fn draw_format_bits(modules: &mut [bool], size: usize, mask: u8) {
    // ECC Level L = 0b01
    let data: u32 = (0b01 << 3) | u32::from(mask);
    let mut rem = data << 10;
    for i in (0..5).rev() {
        if (rem >> (i + 10)) & 1 != 0 {
            rem ^= 0x537 << i;
        }
    }
    let bits = ((data << 10) | rem) ^ 0x5412;
    let bit = |i: u32| ((bits >> i) & 1) != 0;

    for i in 0..6 {
        modules[i * size + 8] = bit(i as u32);
    }
    modules[7 * size + 8] = bit(6);
    modules[8 * size + 8] = bit(7);
    modules[8 * size + 7] = bit(8);
    for i in 9..15 {
        modules[8 * size + (14 - i)] = bit(i as u32);
    }
    for i in 0..8 {
        modules[8 * size + (size - 1 - i)] = bit(i as u32);
    }
    for i in 8..15 {
        modules[(size - 15 + i) * size + 8] = bit(i as u32);
    }
}

fn draw_version_bits(modules: &mut [bool], size: usize, version: usize) {
    let mut rem = (version as u32) << 12;
    for i in (0..6).rev() {
        if (rem >> (i + 12)) & 1 != 0 {
            rem ^= 0x1F25 << i;
        }
    }
    let bits = ((version as u32) << 12) | rem;
    for i in 0..18 {
        let dark = ((bits >> i) & 1) != 0;
        let a = size - 11 + (i % 3);
        let b = i / 3;
        modules[b * size + a] = dark;
        modules[a * size + b] = dark;
    }
}

fn penalty_score(modules: &[bool], size: usize) -> u32 {
    let mut score = 0u32;
    for y in 0..size {
        let mut run = 1u32;
        for x in 1..size {
            if modules[y * size + x] == modules[y * size + x - 1] {
                run += 1;
                if run == 5 {
                    score += 3;
                } else if run > 5 {
                    score += 1;
                }
            } else {
                run = 1;
            }
        }
    }
    for x in 0..size {
        let mut run = 1u32;
        for y in 1..size {
            if modules[y * size + x] == modules[(y - 1) * size + x] {
                run += 1;
                if run == 5 {
                    score += 3;
                } else if run > 5 {
                    score += 1;
                }
            } else {
                run = 1;
            }
        }
    }
    for y in 0..(size - 1) {
        for x in 0..(size - 1) {
            let c = modules[y * size + x];
            if c == modules[y * size + x + 1]
                && c == modules[(y + 1) * size + x]
                && c == modules[(y + 1) * size + x + 1]
            {
                score += 3;
            }
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_encodes_lan_webdrop_url_with_valid_finders() {
        let m = encode_str("http://192.168.1.24:53318/s/k8m2p9x1").expect("qr encode");
        assert!(m.size >= 29);
        assert!(m.get(0, 0));
        assert!(m.get(6, 0));
        assert!(!m.get(1, 1));
        assert!(m.get(3, 3));
        assert!(m.get(m.size - 1, 0));
        assert!(m.get(0, m.size - 1));
    }
}
