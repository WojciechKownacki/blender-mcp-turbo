//! A small baseline JPEG encoder: 4:4:4, the standard Huffman tables of ITU-T T.81.
//!
//! Pictures go to a model over the network, so they should be small, and they are made
//! while someone waits, so they should be quick. Each row of blocks is an independent
//! restart interval, which lets several threads encode one picture.

use std::num::NonZero;
use std::thread;

const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[rustfmt::skip]
const LUMA_QUANT: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55,
    14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62,
    18, 22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92,
    49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103, 99,
];

#[rustfmt::skip]
const CHROMA_QUANT: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99,
    24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

/// A Huffman table as the standard writes it: how many codes of each length, then the symbols.
struct Table {
    lengths: [u8; 16],
    symbols: &'static [u8],
}

const DC_SYMBOLS: &[u8] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];

const DC_LUMA: Table = Table {
    lengths: [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0],
    symbols: DC_SYMBOLS,
};

const DC_CHROMA: Table = Table {
    lengths: [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0],
    symbols: DC_SYMBOLS,
};

#[rustfmt::skip]
const AC_LUMA: Table = Table {
    lengths: [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d],
    symbols: &[
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
        0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0,
        0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28,
        0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
        0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
        0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
        0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7,
        0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5,
        0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2,
        0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
        0xf9, 0xfa,
    ],
};

#[rustfmt::skip]
const AC_CHROMA: Table = Table {
    lengths: [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77],
    symbols: &[
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
        0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0,
        0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26,
        0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
        0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
        0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
        0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5,
        0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
        0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda,
        0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8,
        0xf9, 0xfa,
    ],
};

/// Code and code length for every symbol.
type Codes = [(u16, u8); 256];

const fn codes(table: &Table) -> Codes {
    let mut out = [(0, 0); 256];
    let (mut code, mut next, mut length) = (0u16, 0, 0);
    while length < 16 {
        let mut left = table.lengths[length];
        while left > 0 {
            out[table.symbols[next] as usize] = (code, length as u8 + 1);
            code += 1;
            next += 1;
            left -= 1;
        }
        code = code.wrapping_shl(1);
        length += 1;
    }
    out
}

static DC_CODES: [Codes; 2] = [codes(&DC_LUMA), codes(&DC_CHROMA)];
static AC_CODES: [Codes; 2] = [codes(&AC_LUMA), codes(&AC_CHROMA)];

struct Bits {
    out: Vec<u8>,
    buffer: u64,
    count: u32,
}

impl Bits {
    fn put(&mut self, code: u16, length: u8) {
        self.buffer = self.buffer << length | u64::from(code);
        self.count += u32::from(length);
        while self.count >= 8 {
            self.count -= 8;
            let byte = (self.buffer >> self.count) as u8;
            self.out.push(byte);
            if byte == 0xff {
                self.out.push(0); // a data byte that looks like a marker
            }
        }
    }

    /// Fills the last byte with ones, as the standard asks before a marker.
    fn flush(&mut self) {
        let missing = (8 - self.count % 8) % 8;
        self.put((1 << missing) - 1, missing as u8);
        self.buffer = 0;
        self.count = 0;
    }
}

/// The number of bits in `value`, and those bits: negative numbers are stored minus one.
fn magnitude(value: i32) -> (u8, u16) {
    let bits = 32 - value.unsigned_abs().leading_zeros();
    let low = if value < 0 { value - 1 } else { value };
    (bits as u8, (low & ((1 << bits) - 1)) as u16)
}

/// One pass of the AAN forward DCT over eight values that lie `step` apart.
fn dct_pass(d: &mut [f32; 64], at: usize, step: usize) {
    let i = |k: usize| at + k * step;
    let (s07, d07) = (d[i(0)] + d[i(7)], d[i(0)] - d[i(7)]);
    let (s16, d16) = (d[i(1)] + d[i(6)], d[i(1)] - d[i(6)]);
    let (s25, d25) = (d[i(2)] + d[i(5)], d[i(2)] - d[i(5)]);
    let (s34, d34) = (d[i(3)] + d[i(4)], d[i(3)] - d[i(4)]);

    let (a0, a3) = (s07 + s34, s07 - s34);
    let (a1, a2) = (s16 + s25, s16 - s25);
    d[i(0)] = a0 + a1;
    d[i(4)] = a0 - a1;
    let z1 = (a2 + a3) * std::f32::consts::FRAC_1_SQRT_2;
    d[i(2)] = a3 + z1;
    d[i(6)] = a3 - z1;

    let (b0, b1, b2) = (d34 + d25, d25 + d16, d16 + d07);
    let z5 = (b0 - b2) * 0.382_683_43;
    let z2 = b0 * 0.541_196_1 + z5;
    let z4 = b2 * 1.306_563 + z5;
    let z3 = b1 * std::f32::consts::FRAC_1_SQRT_2;
    let (z11, z13) = (d07 + z3, d07 - z3);
    d[i(5)] = z13 + z2;
    d[i(3)] = z13 - z2;
    d[i(1)] = z11 + z4;
    d[i(7)] = z11 - z4;
}

/// Quantisation steps, and the factors that apply them together with the DCT's own scaling.
struct Quant {
    steps: [u8; 64],
    factors: [f32; 64],
}

fn quant(base: &[u8; 64], quality: u32) -> Quant {
    let scale = if quality < 50 {
        5000 / quality
    } else {
        200 - 2 * quality
    };
    let steps = base.map(|step| ((u32::from(step) * scale + 50) / 100).clamp(1, 255) as u8);
    const AAN: [f32; 8] = [
        1.0,
        1.387_039_8,
        1.306_563,
        1.175_875_6,
        1.0,
        0.785_694_96,
        0.541_196_1,
        0.275_899_38,
    ];
    let factors =
        std::array::from_fn(|i| 1.0 / (f32::from(steps[i]) * AAN[i / 8] * AAN[i % 8] * 8.0));
    Quant { steps, factors }
}

fn encode_block(
    bits: &mut Bits,
    block: &mut [f32; 64],
    quant: &Quant,
    kind: usize,
    previous: &mut i32,
) {
    for row in 0..8 {
        dct_pass(block, row * 8, 1);
    }
    for column in 0..8 {
        dct_pass(block, column, 8);
    }
    let levels: [i32; 64] =
        std::array::from_fn(|i| (block[i] * quant.factors[i]).round_ties_even() as i32);

    let (size, low) = magnitude(levels[0] - *previous);
    *previous = levels[0];
    let (code, length) = DC_CODES[kind][size as usize];
    bits.put(code, length);
    bits.put(low, size);

    let table = &AC_CODES[kind];
    let mut zeros = 0;
    for &place in &ZIGZAG[1..] {
        let level = levels[place as usize];
        if level == 0 {
            zeros += 1;
            continue;
        }
        while zeros >= 16 {
            let (code, length) = table[0xf0];
            bits.put(code, length);
            zeros -= 16;
        }
        let (size, low) = magnitude(level);
        let (code, length) = table[zeros << 4 | size as usize];
        bits.put(code, length);
        bits.put(low, size);
        zeros = 0;
    }
    if zeros > 0 {
        let (code, length) = table[0];
        bits.put(code, length);
    }
}

/// Encodes one row of blocks, from pixel row `top`.
fn encode_row(
    rgb: &[u8],
    width: usize,
    height: usize,
    top: usize,
    quants: &[Quant; 2],
    bits: &mut Bits,
) {
    let mut previous = [0i32; 3];
    for left in (0..width).step_by(8) {
        let mut planes = [[0f32; 64]; 3];
        for y in 0..8 {
            let line = (top + y).min(height - 1) * width;
            for x in 0..8 {
                let at = (line + (left + x).min(width - 1)) * 3;
                let [r, g, b] = [rgb[at], rgb[at + 1], rgb[at + 2]].map(f32::from);
                let place = y * 8 + x;
                planes[0][place] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                planes[1][place] = -0.168_736 * r - 0.331_264 * g + 0.5 * b;
                planes[2][place] = 0.5 * r - 0.418_688 * g - 0.081_312 * b;
            }
        }
        for (channel, plane) in planes.iter_mut().enumerate() {
            let kind = channel.min(1);
            encode_block(bits, plane, &quants[kind], kind, &mut previous[channel]);
        }
    }
    bits.flush();
}

fn segment(out: &mut Vec<u8>, marker: u8, content: &[&[u8]]) {
    let length: usize = content.iter().map(|part| part.len()).sum();
    out.extend_from_slice(&[0xff, marker]);
    out.extend_from_slice(&((length + 2) as u16).to_be_bytes());
    content.iter().for_each(|part| out.extend_from_slice(part));
}

/// Encodes tightly packed RGB rows, top row first. Both sides must fit into 16 bits.
pub fn encode(rgb: &[u8], width: usize, height: usize, quality: u32) -> Vec<u8> {
    assert!(width > 0 && height > 0 && width <= 65535 && height <= 65535);
    assert_eq!(rgb.len(), width * height * 3);
    let quants = [quant(&LUMA_QUANT, quality), quant(&CHROMA_QUANT, quality)];
    let size = [(height as u16).to_be_bytes(), (width as u16).to_be_bytes()].concat();

    let mut out = Vec::with_capacity(rgb.len() / 12 + 1024);
    out.extend_from_slice(&[0xff, 0xd8]);
    segment(&mut out, 0xe0, &[b"JFIF\0", &[1, 1, 0, 0, 1, 0, 1, 0, 0]]);
    for (id, quant) in quants.iter().enumerate() {
        segment(
            &mut out,
            0xdb,
            &[
                &[id as u8],
                &ZIGZAG.map(|place| quant.steps[place as usize]),
            ],
        );
    }
    segment(
        &mut out,
        0xc0,
        &[&[8], &size, &[3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]],
    );
    for (id, table) in [
        (0x00, &DC_LUMA),
        (0x10, &AC_LUMA),
        (0x01, &DC_CHROMA),
        (0x11, &AC_CHROMA),
    ] {
        segment(&mut out, 0xc4, &[&[id], &table.lengths, table.symbols]);
    }
    segment(&mut out, 0xdd, &[&(width.div_ceil(8) as u16).to_be_bytes()]);
    segment(&mut out, 0xda, &[&[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]]);

    let rows = height.div_ceil(8);
    let threads = thread::available_parallelism()
        .map_or(1, NonZero::get)
        .min(8);
    let threads = if width * height < 100_000 {
        1
    } else {
        threads.min(rows)
    };
    let share = rows.div_ceil(threads);
    let parts: Vec<Vec<u8>> = thread::scope(|scope| {
        let workers: Vec<_> = (0..rows)
            .step_by(share)
            .map(|first| {
                let quants = &quants;
                let work = move || {
                    let mut bits = Bits {
                        out: Vec::new(),
                        buffer: 0,
                        count: 0,
                    };
                    for row in first..(first + share).min(rows) {
                        encode_row(rgb, width, height, row * 8, quants, &mut bits);
                        if row + 1 < rows {
                            bits.out.extend_from_slice(&[0xff, 0xd0 + (row % 8) as u8]);
                        }
                    }
                    bits.out
                };
                scope.spawn(work)
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().expect("encoder thread"))
            .collect()
    });
    parts.iter().for_each(|part| out.extend_from_slice(part));
    out.extend_from_slice(&[0xff, 0xd9]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_tables_are_complete() {
        for table in [&DC_LUMA, &DC_CHROMA, &AC_LUMA, &AC_CHROMA] {
            let count: usize = table.lengths.iter().map(|&n| n as usize).sum();
            assert_eq!(count, table.symbols.len());
        }
        assert_eq!(codes(&DC_LUMA)[0], (0b00, 2));
        assert_eq!(codes(&AC_LUMA)[0x00], (0b1010, 4)); // end of block
        assert_eq!(codes(&AC_LUMA)[0xf0], (0b111_1111_1001, 11)); // sixteen zeros
        assert_eq!(codes(&AC_CHROMA)[0x00], (0b00, 2));
    }

    #[test]
    fn magnitudes_follow_the_standard() {
        assert_eq!(magnitude(0), (0, 0));
        assert_eq!(magnitude(1), (1, 1));
        assert_eq!(magnitude(-1), (1, 0));
        assert_eq!(magnitude(5), (3, 0b101));
        assert_eq!(magnitude(-5), (3, 0b010));
    }

    #[test]
    fn the_transform_finds_a_flat_block() {
        let mut block = [10.0; 64];
        for row in 0..8 {
            dct_pass(&mut block, row * 8, 1);
        }
        for column in 0..8 {
            dct_pass(&mut block, column, 8);
        }
        assert!((block[0] - 640.0).abs() < 0.01);
        assert!(block[1..].iter().all(|value| value.abs() < 0.01));
    }

    #[test]
    fn every_size_gives_whole_markers() {
        for (width, height) in [(1, 1), (7, 9), (8, 8), (17, 64), (640, 480)] {
            let rgb: Vec<u8> = (0..width * height * 3)
                .map(|i| (i * 7 % 251) as u8)
                .collect();
            let jpeg = encode(&rgb, width, height, 85);
            assert_eq!(&jpeg[..2], &[0xff, 0xd8]);
            assert_eq!(&jpeg[jpeg.len() - 2..], &[0xff, 0xd9]);
            let restarts = jpeg
                .windows(2)
                .filter(|pair| pair[0] == 0xff && (0xd0..=0xd7).contains(&pair[1]))
                .count();
            assert_eq!(restarts, height.div_ceil(8) - 1);
        }
    }
}
