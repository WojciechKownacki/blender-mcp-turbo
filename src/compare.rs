//! Compares the outline of a model with that of a reference picture.
//!
//! Both outlines are brought to the same height and centred; what is left over on either side
//! is what differs. The measure is the usual one for outlines: shared area over total area.

use crate::jpeg;
use serde::Deserialize;
use serde_json::json;

/// Height of both outlines in the comparison, and the square around them.
const TALL: usize = 400;
const SIDE: usize = 448;
const BANDS: usize = 10;
/// How far a colour must be from the background to belong to the subject.
const DIFFERENT: i32 = 36;

#[derive(Deserialize)]
struct Size {
    width: usize,
    height: usize,
}

#[derive(Deserialize)]
struct Sizes {
    outline: Size,
    reference: Size,
}

/// Which pixels belong to the subject, rows from the bottom up, and its box.
struct Mask {
    width: usize,
    inside: Vec<bool>,
    left: usize,
    bottom: usize,
    wide: usize,
    tall: usize,
}

impl Mask {
    fn new(width: usize, inside: Vec<bool>, whose: &str) -> Result<Mask, String> {
        let points = || (0..inside.len()).filter(|index| inside[*index]);
        let nothing = || format!("there is nothing to see in the {whose}");
        let left = points()
            .map(|index| index % width)
            .min()
            .ok_or_else(nothing)?;
        let right = points()
            .map(|index| index % width)
            .max()
            .ok_or_else(nothing)?;
        let bottom = points().next().ok_or_else(nothing)? / width;
        let top = points().next_back().ok_or_else(nothing)? / width;
        let (wide, tall) = (right - left + 1, top - bottom + 1);
        Ok(Mask {
            width,
            inside,
            left,
            bottom,
            wide,
            tall,
        })
    }

    /// Where a point of the comparison lies in the original, if inside of it.
    /// `x` counts from the middle, `y` from the top of the subject, both in shares of its height.
    fn source(&self, x: f64, y: f64) -> Option<usize> {
        let tall = self.tall as f64;
        let column = self.left as f64 + self.wide as f64 / 2.0 + x * tall;
        let row = self.bottom as f64 + (1.0 - y) * tall;
        let rows = self.inside.len() / self.width;
        let fits = column >= 0.0 && row >= 0.0 && column < self.width as f64 && row < rows as f64;
        fits.then(|| row as usize * self.width + column as usize)
    }

    fn at(&self, x: f64, y: f64) -> bool {
        self.source(x, y).is_some_and(|index| self.inside[index])
    }
}

/// The subject of a picture: what is opaque, or what differs from the colour of the border.
fn subject(pixels: &[[u8; 4]], width: usize) -> Vec<bool> {
    let clear = pixels.iter().filter(|pixel| pixel[3] < 128).count();
    if clear * 50 > pixels.len() {
        return pixels.iter().map(|pixel| pixel[3] >= 128).collect();
    }
    let rows = pixels.len() / width;
    let border: Vec<[u8; 4]> = (0..pixels.len())
        .filter(|index| {
            let (x, y) = (index % width, index / width);
            x == 0 || y == 0 || x == width - 1 || y == rows - 1
        })
        .map(|index| pixels[index])
        .collect();
    let background = [0, 1, 2].map(|channel| {
        let mut values: Vec<u8> = border.iter().map(|pixel| pixel[channel]).collect();
        values.sort_unstable();
        i32::from(values[values.len() / 2])
    });
    pixels
        .iter()
        .map(|pixel| (0..3).any(|c| (i32::from(pixel[c]) - background[c]).abs() > DIFFERENT))
        .collect()
}

/// The comparison as a JPEG, and the numbers as JSON.
pub fn compare(data: &str, body: &[u8]) -> Result<(Vec<u8>, String), String> {
    let sizes: Sizes = serde_json::from_str(data).map_err(|error| error.to_string())?;
    let pixels = body.as_chunks::<4>().0;
    let first = sizes.outline.width * sizes.outline.height;
    if pixels.len() != first + sizes.reference.width * sizes.reference.height {
        return Err("Blender sent a picture of the wrong size".into());
    }
    let (outline, photo) = pixels.split_at(first);
    let inside = outline.iter().map(|pixel| pixel[0] > 127).collect();
    let model = Mask::new(sizes.outline.width, inside, "view of the model")?;
    let inside = subject(photo, sizes.reference.width);
    let wanted = Mask::new(sizes.reference.width, inside, "reference picture")?;

    // Left: the picture with the outline of the model. Right: both outlines.
    let mut rgb = vec![40u8; SIDE * SIDE * 2 * 3];
    let (mut shared, mut total) = (0usize, 0usize);
    let mut widths = [[0usize; 2]; BANDS];
    let step = 1.0 / TALL as f64;
    for row in 0..SIDE {
        let y = (row as f64 - (SIDE - TALL) as f64 / 2.0 + 0.5) * step;
        for column in 0..SIDE {
            let x = (column as f64 - SIDE as f64 / 2.0 + 0.5) * step;
            let (ours, theirs) = (model.at(x, y), wanted.at(x, y));
            let left = (row * SIDE * 2 + column) * 3;
            let right = left + SIDE * 3;
            if let Some(index) = wanted.source(x, y) {
                rgb[left..left + 3].copy_from_slice(&photo[index][..3]);
            }
            let edge = ours
                && [(-1.5, 0.0), (1.5, 0.0), (0.0, -1.5), (0.0, 1.5)]
                    .iter()
                    .any(|(dx, dy)| !model.at(x + dx * step, y + dy * step));
            if edge {
                rgb[left..left + 3].copy_from_slice(&[255, 40, 40]);
            }
            let color = match (ours, theirs) {
                (true, true) => [235, 235, 235],
                (true, false) => [230, 60, 50],
                (false, true) => [60, 110, 240],
                (false, false) => [40, 40, 40],
            };
            rgb[right..right + 3].copy_from_slice(&color);
            shared += usize::from(ours && theirs);
            total += usize::from(ours || theirs);
            if (0.0..1.0).contains(&y) {
                let band = &mut widths[(y * BANDS as f64) as usize];
                band[0] += usize::from(theirs);
                band[1] += usize::from(ours);
            }
        }
    }
    let round = |value: f64| (value * 1000.0).round() / 1000.0;
    // Mean width of a band as a share of the height.
    let share = |count: usize| round(count as f64 / (TALL * TALL / BANDS) as f64);
    let proportion = |mask: &Mask| round(mask.wide as f64 / mask.tall as f64);
    let bands: Vec<_> = widths
        .map(|[theirs, ours]| [share(theirs), share(ours)])
        .into();
    let info = json!({
        "overlap": round(shared as f64 / total.max(1) as f64),
        "width_to_height": { "reference": proportion(&wanted), "model": proportion(&model) },
        "bands_top_to_bottom": { "columns": ["reference", "model"], "widths": bands },
    });
    Ok((jpeg::encode(&rgb, SIDE * 2, SIDE, 85), info.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// A picture with a filled rectangle, given in pixels from the lower left.
    fn picture(
        size: usize,
        from: [usize; 2],
        to: [usize; 2],
        on: [u8; 4],
        off: [u8; 4],
    ) -> Vec<u8> {
        (0..size * size)
            .flat_map(|index| {
                let (x, y) = (index % size, index / size);
                let inside = (from[0]..to[0]).contains(&x) && (from[1]..to[1]).contains(&y);
                if inside { on } else { off }
            })
            .collect()
    }

    fn numbers(reference: Vec<u8>) -> Result<Value, String> {
        let white = [255; 4];
        let mut body = picture(100, [30, 10], [70, 90], white, [0, 0, 0, 255]);
        body.extend(reference);
        let data = r#"{"outline":{"width":100,"height":100},"reference":{"width":50,"height":50}}"#;
        let (jpeg, info) = compare(data, &body)?;
        assert!(jpeg.starts_with(&[0xff, 0xd8]));
        Ok(serde_json::from_str(&info).unwrap())
    }

    #[test]
    fn the_same_shape_matches_at_any_size_and_place() {
        // Half as large and off centre, dark on a light wall.
        let info = numbers(picture(
            50,
            [2, 5],
            [22, 45],
            [90, 60, 30, 255],
            [230, 228, 220, 255],
        ))
        .unwrap();
        assert!(info["overlap"].as_f64().unwrap() > 0.97, "{info}");
        assert_eq!(
            info["width_to_height"],
            json!({ "reference": 0.5, "model": 0.5 })
        );
    }

    #[test]
    fn a_wider_reference_shows_in_every_band() {
        // Transparent background instead of a plain one.
        let info = numbers(picture(50, [5, 5], [45, 45], [90, 60, 30, 255], [0; 4])).unwrap();
        assert!(
            (info["overlap"].as_f64().unwrap() - 0.5).abs() < 0.03,
            "{info}"
        );
        for band in info["bands_top_to_bottom"]["widths"].as_array().unwrap() {
            assert!(band[0].as_f64().unwrap() > 1.8 * band[1].as_f64().unwrap());
        }
    }

    #[test]
    fn an_empty_reference_is_an_error() {
        assert!(
            numbers(vec![200; 50 * 50 * 4])
                .unwrap_err()
                .contains("reference")
        );
    }
}
