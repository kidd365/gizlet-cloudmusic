use image::{ImageBuffer, Rgba};
use std::io::Cursor;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn get(&self, row: usize, col: usize) -> bool {
        self.modules[row * self.size + col]
    }

    pub fn to_png(&self, pixel_size: u32, quiet: u32) -> Option<Vec<u8>> {
        let total_modules = self.size as u32 + quiet * 2;
        let scale = (pixel_size / total_modules).max(2);
        let side = total_modules * scale;
        let mut buffer = ImageBuffer::from_pixel(side, side, Rgba([255, 255, 255, 255]));
        for row in 0..self.size {
            for col in 0..self.size {
                if self.get(row, col) {
                    let x0 = (col as u32 + quiet) * scale;
                    let y0 = (row as u32 + quiet) * scale;
                    for dy in 0..scale {
                        for dx in 0..scale {
                            buffer.put_pixel(x0 + dx, y0 + dy, Rgba([18, 18, 22, 255]));
                        }
                    }
                }
            }
        }
        let mut bytes = Vec::new();
        image::DynamicImage::ImageRgba8(buffer)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .ok()?;
        Some(bytes)
    }
}

struct VersionSpec {
    version: usize,
    ec_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
    align: &'static [usize],
}

const VERSIONS: [VersionSpec; 12] = [
    VersionSpec { version: 1, ec_per_block: 7, g1_blocks: 1, g1_data: 19, g2_blocks: 0, g2_data: 0, align: &[] },
    VersionSpec { version: 2, ec_per_block: 10, g1_blocks: 1, g1_data: 34, g2_blocks: 0, g2_data: 0, align: &[6, 18] },
    VersionSpec { version: 3, ec_per_block: 15, g1_blocks: 1, g1_data: 55, g2_blocks: 0, g2_data: 0, align: &[6, 22] },
    VersionSpec { version: 4, ec_per_block: 20, g1_blocks: 1, g1_data: 80, g2_blocks: 0, g2_data: 0, align: &[6, 26] },
    VersionSpec { version: 5, ec_per_block: 26, g1_blocks: 1, g1_data: 108, g2_blocks: 0, g2_data: 0, align: &[6, 30] },
    VersionSpec { version: 6, ec_per_block: 18, g1_blocks: 2, g1_data: 68, g2_blocks: 0, g2_data: 0, align: &[6, 34] },
    VersionSpec { version: 7, ec_per_block: 20, g1_blocks: 2, g1_data: 78, g2_blocks: 0, g2_data: 0, align: &[6, 22, 38] },
    VersionSpec { version: 8, ec_per_block: 24, g1_blocks: 2, g1_data: 97, g2_blocks: 0, g2_data: 0, align: &[6, 24, 42] },
    VersionSpec { version: 9, ec_per_block: 30, g1_blocks: 2, g1_data: 116, g2_blocks: 0, g2_data: 0, align: &[6, 26, 46] },
    VersionSpec { version: 10, ec_per_block: 18, g1_blocks: 2, g1_data: 68, g2_blocks: 2, g2_data: 69, align: &[6, 28, 50] },
    VersionSpec { version: 11, ec_per_block: 20, g1_blocks: 4, g1_data: 81, g2_blocks: 0, g2_data: 0, align: &[6, 30, 54] },
    VersionSpec { version: 12, ec_per_block: 24, g1_blocks: 2, g1_data: 92, g2_blocks: 2, g2_data: 93, align: &[6, 32, 58] },
];

pub fn encode(text: &str) -> Option<QrMatrix> {
    let payload = text.as_bytes();
    let spec = VERSIONS.iter().find(|spec| {
        let total_data = spec.g1_blocks * spec.g1_data + spec.g2_blocks * spec.g2_data;
        let count_bits = if spec.version < 10 { 8 } else { 16 };
        4 + count_bits + payload.len() * 8 <= total_data * 8
    })?;

    let total_data = spec.g1_blocks * spec.g1_data + spec.g2_blocks * spec.g2_data;
    let count_bits = if spec.version < 10 { 8 } else { 16 };

    let mut bits = Vec::with_capacity(total_data * 8);
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, payload.len() as u32, count_bits);
    for &byte in payload {
        push_bits(&mut bits, u32::from(byte), 8);
    }
    let terminator = (total_data * 8 - bits.len()).min(4);
    push_bits(&mut bits, 0, terminator);
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut data = Vec::with_capacity(total_data);
    for chunk in bits.chunks_exact(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        data.push(byte);
    }
    let pad_bytes = [0xECu8, 0x11u8];
    let mut pad_index = 0;
    while data.len() < total_data {
        data.push(pad_bytes[pad_index & 1]);
        pad_index += 1;
    }

    let codewords = interleave_with_ec(&data, spec);
    let size = 17 + 4 * spec.version;
    let mut base = vec![false; size * size];
    let mut function = vec![false; size * size];

    place_finder(&mut base, &mut function, size, 0, 0);
    place_finder(&mut base, &mut function, size, 0, size - 7);
    place_finder(&mut base, &mut function, size, size - 7, 0);
    place_timing(&mut base, &mut function, size);
    place_alignment(&mut base, &mut function, size, spec.align);
    reserve_format(&mut base, &mut function, size);
    if spec.version >= 7 {
        place_version(&mut base, &mut function, size, spec.version);
    }
    place_codewords(&mut base, &function, size, &codewords);

    let mut best_penalty = u32::MAX;
    let mut best_modules = Vec::new();
    for mask in 0..8u8 {
        let mut candidate = base.clone();
        apply_mask(&mut candidate, &function, size, mask);
        write_format(&mut candidate, size, mask);
        let score = penalty(&candidate, size);
        if score < best_penalty {
            best_penalty = score;
            best_modules = candidate;
        }
    }
    Some(QrMatrix {
        size,
        modules: best_modules,
    })
}

fn push_bits(out: &mut Vec<bool>, value: u32, count: usize) {
    for shift in (0..count).rev() {
        out.push(((value >> shift) & 1) != 0);
    }
}

fn interleave_with_ec(data: &[u8], spec: &VersionSpec) -> Vec<u8> {
    let generator = rs_generator(spec.ec_per_block);
    let mut data_blocks = Vec::with_capacity(spec.g1_blocks + spec.g2_blocks);
    let mut ec_blocks = Vec::with_capacity(spec.g1_blocks + spec.g2_blocks);
    let mut offset = 0;
    for _ in 0..spec.g1_blocks {
        let slice = &data[offset..offset + spec.g1_data];
        ec_blocks.push(rs_remainder(slice, &generator));
        data_blocks.push(slice);
        offset += spec.g1_data;
    }
    for _ in 0..spec.g2_blocks {
        let slice = &data[offset..offset + spec.g2_data];
        ec_blocks.push(rs_remainder(slice, &generator));
        data_blocks.push(slice);
        offset += spec.g2_data;
    }
    let max_data = spec.g1_data.max(spec.g2_data);
    let mut result = Vec::with_capacity(data.len() + ec_blocks.len() * spec.ec_per_block);
    for index in 0..max_data {
        for block in &data_blocks {
            if let Some(&byte) = block.get(index) {
                result.push(byte);
            }
        }
    }
    for index in 0..spec.ec_per_block {
        for block in &ec_blocks {
            result.push(block[index]);
        }
    }
    result
}

fn gf_mul(mut left: u8, mut right: u8) -> u8 {
    let mut product = 0u8;
    for _ in 0..8 {
        if (right & 1) != 0 {
            product ^= left;
        }
        let carry = (left & 0x80) != 0;
        left <<= 1;
        if carry {
            left ^= 0x1D;
        }
        right >>= 1;
    }
    product
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![0u8; degree];
    poly[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for index in 0..degree {
            poly[index] = gf_mul(poly[index], root);
            if index + 1 < degree {
                poly[index] ^= poly[index + 1];
            }
        }
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], generator: &[u8]) -> Vec<u8> {
    let mut remainder = vec![0u8; generator.len()];
    for &byte in data {
        let factor = byte ^ remainder[0];
        remainder.rotate_left(1);
        let last = remainder.len() - 1;
        remainder[last] = 0;
        for (slot, &coeff) in remainder.iter_mut().zip(generator.iter()) {
            *slot ^= gf_mul(coeff, factor);
        }
    }
    remainder
}

fn set_func(modules: &mut [bool], function: &mut [bool], size: usize, row: usize, col: usize, dark: bool) {
    let index = row * size + col;
    modules[index] = dark;
    function[index] = true;
}

fn place_finder(modules: &mut [bool], function: &mut [bool], size: usize, top: usize, left: usize) {
    for dy in -1i32..=7 {
        for dx in -1i32..=7 {
            let row = top as i32 + dy;
            let col = left as i32 + dx;
            if row < 0 || col < 0 || row >= size as i32 || col >= size as i32 {
                continue;
            }
            let dist = (dy - 3).abs().max((dx - 3).abs());
            let dark = (0..=6).contains(&dy) && (0..=6).contains(&dx) && (dist == 0 || dist == 1 || dist == 3);
            set_func(modules, function, size, row as usize, col as usize, dark);
        }
    }
}

fn place_timing(modules: &mut [bool], function: &mut [bool], size: usize) {
    for index in 8..(size - 8) {
        let dark = index % 2 == 0;
        set_func(modules, function, size, 6, index, dark);
        set_func(modules, function, size, index, 6, dark);
    }
}

fn place_alignment(modules: &mut [bool], function: &mut [bool], size: usize, centers: &[usize]) {
    for &cy in centers {
        for &cx in centers {
            let overlaps_finder = (cy <= 8 && cx <= 8)
                || (cy <= 8 && cx >= size - 9)
                || (cy >= size - 9 && cx <= 8);
            if overlaps_finder {
                continue;
            }
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    let dark = dy.abs().max(dx.abs()) != 1;
                    set_func(
                        modules,
                        function,
                        size,
                        (cy as i32 + dy) as usize,
                        (cx as i32 + dx) as usize,
                        dark,
                    );
                }
            }
        }
    }
}

fn reserve_format(modules: &mut [bool], function: &mut [bool], size: usize) {
    for index in 0..=8 {
        if index != 6 {
            set_func(modules, function, size, 8, index, false);
            set_func(modules, function, size, index, 8, false);
        }
    }
    for index in (size - 8)..size {
        set_func(modules, function, size, 8, index, false);
    }
    for index in (size - 7)..size {
        set_func(modules, function, size, index, 8, false);
    }
    set_func(modules, function, size, size - 8, 8, true);
}

fn version_bits(version: usize) -> u32 {
    let mut rem = (version as u32) << 12;
    for bit in (12..=17).rev() {
        if (rem >> bit) & 1 != 0 {
            rem ^= 0x1F25 << (bit - 12);
        }
    }
    ((version as u32) << 12) | rem
}

fn place_version(modules: &mut [bool], function: &mut [bool], size: usize, version: usize) {
    let bits = version_bits(version);
    for index in 0..18 {
        let dark = ((bits >> index) & 1) != 0;
        let row = size - 11 + (index % 3);
        let col = index / 3;
        set_func(modules, function, size, row, col, dark);
        set_func(modules, function, size, col, row, dark);
    }
}

fn format_bits(mask: u8) -> u32 {
    let data = (0b01u32 << 3) | u32::from(mask & 7);
    let mut rem = data << 10;
    for bit in (10..=14).rev() {
        if (rem >> bit) & 1 != 0 {
            rem ^= 0x537 << (bit - 10);
        }
    }
    ((data << 10) | rem) ^ 0x5412
}

fn write_format(modules: &mut [bool], size: usize, mask: u8) {
    let bits = format_bits(mask);
    let bit = |index: u32| ((bits >> index) & 1) != 0;
    for col in 0..=5 {
        modules[8 * size + col] = bit(14 - col as u32);
    }
    modules[8 * size + 7] = bit(8);
    modules[8 * size + 8] = bit(7);
    modules[7 * size + 8] = bit(6);
    for row in 0..=5 {
        modules[row * size + 8] = bit(row as u32);
    }
    for offset in 0..7 {
        modules[(size - 1 - offset) * size + 8] = bit(14 - offset as u32);
    }
    for offset in 0..8 {
        modules[8 * size + (size - 8 + offset)] = bit(7 - offset as u32);
    }
}

fn place_codewords(modules: &mut [bool], function: &[bool], size: usize, codewords: &[u8]) {
    let mut bit_index = 0usize;
    let total_bits = codewords.len() * 8;
    let mut col = size as i32 - 1;
    let mut upward = true;
    while col >= 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..size {
            let row = if upward { size - 1 - step } else { step };
            for delta in 0..2 {
                let current_col = col - delta;
                if current_col < 0 {
                    continue;
                }
                let index = row * size + current_col as usize;
                if function[index] {
                    continue;
                }
                let dark = if bit_index < total_bits {
                    let byte = codewords[bit_index / 8];
                    ((byte >> (7 - (bit_index % 8))) & 1) != 0
                } else {
                    false
                };
                modules[index] = dark;
                bit_index += 1;
            }
        }
        upward = !upward;
        col -= 2;
    }
}

fn apply_mask(modules: &mut [bool], function: &[bool], size: usize, mask: u8) {
    for row in 0..size {
        for col in 0..size {
            let index = row * size + col;
            if function[index] {
                continue;
            }
            let invert = match mask {
                0 => (row + col) % 2 == 0,
                1 => row % 2 == 0,
                2 => col % 3 == 0,
                3 => (row + col) % 3 == 0,
                4 => (row / 2 + col / 3) % 2 == 0,
                5 => (row * col) % 2 + (row * col) % 3 == 0,
                6 => ((row * col) % 2 + (row * col) % 3) % 2 == 0,
                _ => ((row + col) % 2 + (row * col) % 3) % 2 == 0,
            };
            if invert {
                modules[index] = !modules[index];
            }
        }
    }
}

fn penalty(modules: &[bool], size: usize) -> u32 {
    let mut score = 0u32;
    for row in 0..size {
        let mut run_color = modules[row * size];
        let mut run_len = 1u32;
        for col in 1..size {
            let color = modules[row * size + col];
            if color == run_color {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    score += run_len - 2;
                }
                run_color = color;
                run_len = 1;
            }
        }
        if run_len >= 5 {
            score += run_len - 2;
        }
    }
    for col in 0..size {
        let mut run_color = modules[col];
        let mut run_len = 1u32;
        for row in 1..size {
            let color = modules[row * size + col];
            if color == run_color {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    score += run_len - 2;
                }
                run_color = color;
                run_len = 1;
            }
        }
        if run_len >= 5 {
            score += run_len - 2;
        }
    }
    for row in 0..(size - 1) {
        for col in 0..(size - 1) {
            let color = modules[row * size + col];
            if color == modules[row * size + col + 1]
                && color == modules[(row + 1) * size + col]
                && color == modules[(row + 1) * size + col + 1]
            {
                score += 3;
            }
        }
    }
    let dark = modules.iter().filter(|&&bit| bit).count() as i32;
    let total = (size * size) as i32;
    let ratio = ((dark * 20 - total * 10).abs()) / total;
    score + (ratio as u32) * 10
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_ncm_qr_url() {
        let m = encode("https://music.163.com/login?codekey=abcdef0123456789").unwrap();
        let png = m.to_png(220, 3).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }
}
