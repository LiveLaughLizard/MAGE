//! Paint local annotations directly on the captured pixels, without a window or system font.

use super::action::Action;
use image::{Rgba, RgbaImage};

const INK: Rgba<u8> = Rgba([222, 30, 62, 255]);
const WHITE: Rgba<u8> = Rgba([255; 4]);

fn edge(value: f64, size: u32) -> Result<f64, String> {
    if size == 0 || !(0.0..=1000.0).contains(&value) {
        return Err("The annotation must be inside a nonempty image.".into());
    }
    Ok(value * f64::from(size) / 1000.0)
}

fn point(x: f64, y: f64, image: &RgbaImage) -> Result<(i64, i64), String> {
    let pixel = |v, size| edge(v, size).map(|p| (p as i64).min(i64::from(size) - 1));
    Ok((pixel(x, image.width())?, pixel(y, image.height())?))
}

// Round outwards so even a selection narrower than one pixel includes its source pixel.
fn region(
    image: &RgbaImage,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(u32, u32, u32, u32), String> {
    let left = edge(x, image.width())? as u32;
    let top = edge(y, image.height())? as u32;
    let right = edge(x + width, image.width())?.ceil() as u32;
    let bottom = edge(y + height, image.height())?.ceil() as u32;
    if width <= 0.0 || height <= 0.0 || left >= right || top >= bottom {
        return Err("Select a region with positive width and height.".into());
    }
    Ok((left, top, right - left, bottom - top))
}

pub fn crop(image: &RgbaImage, action: &Action) -> Result<RgbaImage, String> {
    let Action::CopyRegion {
        x,
        y,
        width,
        height,
    } = *action
    else {
        return Err("Expected a copy region action.".into());
    };
    let (x, y, w, h) = region(image, x, y, width, height)?;
    Ok(image::imageops::crop_imm(image, x, y, w, h).to_image())
}

fn fill(image: &mut RgbaImage, x: i64, y: i64, w: i64, h: i64, color: Rgba<u8>) {
    for row in y.max(0)..(y + h).min(i64::from(image.height())) {
        for col in x.max(0)..(x + w).min(i64::from(image.width())) {
            image.put_pixel(col as u32, row as u32, color);
        }
    }
}

pub fn draw(image: &mut RgbaImage, action: &Action) -> Result<(), String> {
    match *action {
        Action::Label { ref text, x, y } => {
            let (x, y) = point(x, y, image)?;
            badge(image, x, y, text);
        }
        Action::Box {
            x,
            y,
            width,
            height,
        } => {
            let (x, y, w, h) = region(image, x, y, width, height)?;
            let (x, y, w, h) = (i64::from(x), i64::from(y), i64::from(w), i64::from(h));
            let (dx, dy) = (3.min(w), 3.min(h));
            for left in [x, x + w - dx] {
                fill(image, left, y, dx, h, INK);
            }
            for top in [y, y + h - dy] {
                fill(image, x, top, w, dy, INK);
            }
        }
        Action::Line {
            x,
            y,
            width,
            height,
        } => {
            let (x0, y0) = point(x, y, image)?;
            let (x1, y1) = point(x + width, y + height, image)?;
            let (dx, dy) = (x1 - x0, y1 - y0);
            let steps = dx.abs().max(dy.abs()).max(1);
            for i in 0..=steps {
                fill(
                    image,
                    x0 + dx * i / steps - 1,
                    y0 + dy * i / steps - 1,
                    3,
                    3,
                    INK,
                );
            }
        }
        _ => return Err("Expected a label, box or line.".into()),
    }
    Ok(())
}

pub fn number(image: &mut RgbaImage, x: i32, y: i32, n: usize) {
    badge(image, x.into(), y.into(), &n.to_string());
}

fn badge(image: &mut RgbaImage, x: i64, y: i64, text: &str) {
    let (w, h) = (i64::from(image.width()), i64::from(image.height()));
    if x < 0 || y < 0 || x >= w || y >= h {
        return;
    }
    let count = text.chars().take((w / 12 + 1) as usize).count();
    let width = 6 + 12 * count as i64;
    let x = x.min(w - width).max(0);
    let y = y.min(h - 22).max(0);
    fill(image, x, y, width, 22, INK);
    for (index, c) in text.chars().take(count).enumerate() {
        for (col, bits) in glyph(c).into_iter().enumerate() {
            for row in 0..7 {
                if bits & (1 << row) != 0 {
                    fill(
                        image,
                        x + 4 + 12 * index as i64 + 2 * col as i64,
                        y + 4 + 2 * row,
                        2,
                        2,
                        WHITE,
                    );
                }
            }
        }
    }
}

// Each byte is one column, with the top pixel in the low bit.
fn glyph(c: char) -> [u8; 5] {
    match c {
        ' ' => [0; 5],
        '!' => [0, 0, 95, 0, 0],
        '"' => [0, 7, 0, 7, 0],
        '#' => [20, 127, 20, 127, 20],
        '$' => [36, 42, 127, 42, 18],
        '%' => [99, 19, 8, 100, 99],
        '&' => [54, 73, 85, 34, 80],
        '\'' => [0, 0, 7, 0, 0],
        '(' => [0, 28, 34, 65, 0],
        ')' => [0, 65, 34, 28, 0],
        '*' => [20, 8, 62, 8, 20],
        '+' => [8, 8, 62, 8, 8],
        ',' => [0, 64, 48, 0, 0],
        '-' => [8; 5],
        '.' => [0, 96, 96, 0, 0],
        '/' => [64, 32, 16, 8, 4],
        '0' => [62, 81, 73, 69, 62],
        '1' => [0, 66, 127, 64, 0],
        '2' => [98, 81, 73, 73, 70],
        '3' => [34, 65, 73, 73, 54],
        '4' => [24, 20, 18, 127, 16],
        '5' => [39, 69, 69, 69, 57],
        '6' => [62, 73, 73, 73, 50],
        '7' => [1, 113, 9, 5, 3],
        '8' => [54, 73, 73, 73, 54],
        '9' => [38, 73, 73, 73, 62],
        ':' => [0, 54, 54, 0, 0],
        ';' => [0, 64, 54, 0, 0],
        '<' => [8, 20, 34, 65, 0],
        '=' => [20; 5],
        '>' => [0, 65, 34, 20, 8],
        '@' => [62, 65, 93, 85, 30],
        'A' => [126, 9, 9, 9, 126],
        'B' => [127, 73, 73, 73, 54],
        'C' => [62, 65, 65, 65, 34],
        'D' => [127, 65, 65, 34, 28],
        'E' => [127, 73, 73, 73, 65],
        'F' => [127, 9, 9, 9, 1],
        'G' => [62, 65, 73, 73, 58],
        'H' => [127, 8, 8, 8, 127],
        'I' => [0, 65, 127, 65, 0],
        'J' => [32, 64, 65, 63, 1],
        'K' => [127, 8, 20, 34, 65],
        'L' => [127, 64, 64, 64, 64],
        'M' => [127, 2, 12, 2, 127],
        'N' => [127, 4, 8, 16, 127],
        'O' => [62, 65, 65, 65, 62],
        'P' => [127, 9, 9, 9, 6],
        'Q' => [62, 65, 81, 33, 94],
        'R' => [127, 9, 25, 41, 70],
        'S' => [38, 73, 73, 73, 50],
        'T' => [1, 1, 127, 1, 1],
        'U' => [63, 64, 64, 64, 63],
        'V' => [31, 32, 64, 32, 31],
        'W' => [63, 64, 56, 64, 63],
        'X' => [99, 20, 8, 20, 99],
        'Y' => [3, 4, 120, 4, 3],
        'Z' => [97, 81, 73, 69, 67],
        '[' => [0, 127, 65, 65, 0],
        '\\' => [4, 8, 16, 32, 64],
        ']' => [0, 65, 65, 127, 0],
        '^' => [4, 2, 1, 2, 4],
        '_' => [64; 5],
        '`' => [0, 1, 2, 4, 0],
        'a' => [32, 84, 84, 84, 120],
        'b' => [127, 72, 68, 68, 56],
        'c' => [56, 68, 68, 68, 40],
        'd' => [56, 68, 68, 72, 127],
        'e' => [56, 84, 84, 84, 24],
        'f' => [8, 126, 9, 1, 2],
        'g' => [12, 82, 82, 82, 62],
        'h' => [127, 8, 4, 4, 120],
        'i' => [0, 68, 125, 64, 0],
        'j' => [32, 64, 68, 61, 0],
        'k' => [127, 16, 40, 68, 0],
        'l' => [0, 65, 127, 64, 0],
        'm' => [124, 4, 120, 4, 120],
        'n' => [124, 8, 4, 4, 120],
        'o' => [56, 68, 68, 68, 56],
        'p' => [126, 18, 18, 18, 12],
        'q' => [12, 18, 18, 18, 126],
        'r' => [124, 8, 4, 4, 8],
        's' => [72, 84, 84, 84, 36],
        't' => [4, 63, 68, 64, 32],
        'u' => [60, 64, 64, 32, 124],
        'v' => [28, 32, 64, 32, 28],
        'w' => [60, 64, 48, 64, 60],
        'x' => [68, 40, 16, 40, 68],
        'y' => [12, 80, 80, 80, 60],
        'z' => [68, 100, 84, 76, 68],
        '{' => [8, 54, 65, 65, 0],
        '|' => [0, 0, 127, 0, 0],
        '}' => [0, 65, 65, 54, 8],
        '~' => [8, 4, 8, 16, 8],
        _ => [2, 1, 81, 9, 6],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_rounds_out_and_preserves_alpha() {
        let image = RgbaImage::from_fn(5, 3, |x, y| Rgba([x as u8, y as u8, 0, 42]));
        let action = Action::CopyRegion {
            x: 500.,
            y: 500.,
            width: 500.,
            height: 500.,
        };
        let part = crop(&image, &action).unwrap();
        assert_eq!(part.dimensions(), (3, 2));
        assert_eq!(part[(0, 0)], image[(2, 1)]);
        assert_eq!(part[(2, 1)], image[(4, 2)]);
    }

    #[test]
    fn empty_and_invalid_regions_fail() {
        for width in [0., -1., f64::NAN, 1001.] {
            let action = Action::CopyRegion {
                x: 0.,
                y: 0.,
                width,
                height: 500.,
            };
            assert!(crop(&RgbaImage::new(32, 32), &action).is_err());
        }
    }

    #[test]
    fn box_is_hollow_and_line_reaches_edges() {
        let mut image = RgbaImage::new(40, 20);
        draw(
            &mut image,
            &Action::Box {
                x: 250.,
                y: 250.,
                width: 500.,
                height: 500.,
            },
        )
        .unwrap();
        assert_eq!(image[(10, 5)], INK);
        assert_eq!(image[(29, 14)], INK);
        assert_ne!(image[(20, 10)], INK);
        draw(
            &mut image,
            &Action::Line {
                x: 0.,
                y: 0.,
                width: 1000.,
                height: 1000.,
            },
        )
        .unwrap();
        for p in [(0, 0), (20, 10), (39, 19)] {
            assert_eq!(image[p], INK);
        }
    }

    #[test]
    fn number_uses_pixels_and_label_uses_normalized_coordinates() {
        let mut image = RgbaImage::new(120, 60);
        number(&mut image, 60, 30, 12);
        assert_eq!(image[(60, 30)], INK);
        assert!(image.pixels().any(|p| *p == WHITE));
        let mut other = RgbaImage::new(120, 60);
        draw(
            &mut other,
            &Action::Label {
                text: "12".into(),
                x: 500.,
                y: 500.,
            },
        )
        .unwrap();
        assert_eq!(image, other);
    }
}
