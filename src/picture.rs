//! Turns raw pixels from Blender into one labelled JPEG in base64.

use crate::jpeg;
use serde::Deserialize;

const QUALITY: u32 = 88;
const GAP: usize = 2;
const LABEL_SCALE: usize = 2;

/// Pixel layout of the body, as the add-on describes it: equally sized RGBA tiles.
#[derive(Deserialize)]
pub struct Tiles {
    width: usize,
    height: usize,
    /// One per tile, or none for a single unlabelled picture.
    labels: Vec<String>,
    bottom_up: bool,
}

/// Lays the tiles out in a grid and encodes the result.
pub fn encode(tiles: &Tiles, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let (width, height) = (tiles.width, tiles.height);
    let size = width * height * 4;
    let count = tiles.labels.len().max(1);
    if size == 0 || rgba.len() != size * count {
        return Err("Blender sent a picture of the wrong size".into());
    }
    let columns = (1..).find(|side| side * side >= count).unwrap_or(1);
    let rows = count.div_ceil(columns);
    let full_width = columns * (width + GAP) - GAP;
    let full_height = rows * (height + GAP) - GAP;
    let mut rgb = vec![255u8; full_width * full_height * 3];
    for (index, tile) in rgba.chunks_exact(size).enumerate() {
        let left = index % columns * (width + GAP);
        let top = index / columns * (height + GAP);
        for (y, line) in tile.chunks_exact(width * 4).enumerate() {
            let y = top + if tiles.bottom_up { height - 1 - y } else { y };
            let start = (y * full_width + left) * 3;
            let target = rgb[start..start + width * 3].as_chunks_mut::<3>().0;
            for (to, from) in target.iter_mut().zip(line.as_chunks::<4>().0) {
                *to = [from[0], from[1], from[2]];
            }
        }
        if let Some(label) = tiles.labels.get(index) {
            draw_label(&mut rgb, full_width, left, top, label, width);
        }
    }
    Ok(jpeg::encode(&rgb, full_width, full_height, QUALITY))
}

/// Writes white text on a dark strip in the corner of a tile.
fn draw_label(rgb: &mut [u8], stride: usize, left: usize, top: usize, label: &str, room: usize) {
    let advance = 6 * LABEL_SCALE;
    let letters = label.chars().take((room - 8) / advance);
    let width = letters.clone().count() * advance + 6;
    let height = 7 * LABEL_SCALE + 6;
    let mut paint = |x: usize, y: usize, value: u8| {
        let at = ((top + y) * stride + left + x) * 3;
        rgb[at..at + 3].fill(value);
    };
    for y in 0..height {
        (0..width).for_each(|x| paint(x, y, 24));
    }
    for (place, letter) in letters.enumerate() {
        for (row, bits) in glyph(letter).into_iter().enumerate() {
            for column in (0..5).filter(|column| bits >> (4 - column) & 1 == 1) {
                for step in 0..LABEL_SCALE * LABEL_SCALE {
                    let x = 4 + place * advance + column * LABEL_SCALE + step % LABEL_SCALE;
                    paint(x, 3 + row * LABEL_SCALE + step / LABEL_SCALE, 255);
                }
            }
        }
    }
}

/// Five by seven dots, one byte per row. Only what labels need: letters, digits, signs.
#[rustfmt::skip]
fn glyph(letter: char) -> [u8; 7] {
    match letter.to_ascii_lowercase() {
        'a' => [0x0e, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'b' => [0x1e, 0x11, 0x11, 0x1e, 0x11, 0x11, 0x1e],
        'c' => [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e],
        'd' => [0x1e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1e],
        'e' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f],
        'f' => [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10],
        'g' => [0x0e, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0f],
        'h' => [0x11, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11],
        'i' => [0x0e, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0e],
        'j' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0c],
        'k' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'l' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1f],
        'm' => [0x11, 0x1b, 0x15, 0x15, 0x11, 0x11, 0x11],
        'n' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'o' => [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'p' => [0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10],
        'q' => [0x0e, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0d],
        'r' => [0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11],
        's' => [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e],
        't' => [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'u' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e],
        'v' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0a, 0x04],
        'w' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1b, 0x11],
        'x' => [0x11, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x11],
        'y' => [0x11, 0x11, 0x0a, 0x04, 0x04, 0x04, 0x04],
        'z' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1f],
        '0' => [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e],
        '1' => [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e],
        '2' => [0x0e, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1f],
        '3' => [0x1e, 0x01, 0x01, 0x0e, 0x01, 0x01, 0x1e],
        '4' => [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02],
        '5' => [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e],
        '6' => [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e],
        '7' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e],
        '9' => [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c],
        '-' => [0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1f],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0c, 0x0c],
        _ => [0x00; 7],
    }
}

pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for group in bytes.chunks(3) {
        let bits = group.iter().enumerate().fold(0u32, |bits, (place, &byte)| {
            bits | u32::from(byte) << (16 - 8 * place)
        });
        for place in 0..4 {
            out.push(if place <= group.len() {
                ALPHABET[(bits >> (18 - 6 * place) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_rfc() {
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
        assert_eq!(base64(&[0xff, 0xef, 0xbe]), "/+++");
    }

    #[test]
    fn tiles_must_match_their_description() {
        let tiles = |labels: &[&str]| Tiles {
            width: 64,
            height: 32,
            labels: labels.iter().map(|label| label.to_string()).collect(),
            bottom_up: true,
        };
        let pixels = vec![128u8; 64 * 32 * 4 * 3];
        assert!(
            encode(
                &tiles(&["front", "right", "a very long label indeed"]),
                &pixels
            )
            .is_ok()
        );
        assert!(encode(&tiles(&["front", "right"]), &pixels).is_err());
        assert!(encode(&tiles(&[]), &pixels[..64 * 32 * 4]).is_ok());
        assert!(encode(&tiles(&[]), &[]).is_err());
    }
}
