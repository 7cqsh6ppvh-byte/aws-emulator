// SPDX-License-Identifier: CC0-1.0

//! Reading the LABEL/VALUE lines of a receipt drawn small and enlarged: the lines a page
//! whose text names what it reports is set in, off the recogniser itself.
//!
//! A receipt names a total, a date and a subtotal and sets the value of each beside its
//! label, so its lines carry what [`super::upscaled`] and [`super::diag`] leave out: the
//! PUNCTUATION a page sets inside a word — the point of an amount, the solidus of a date, a
//! currency sign — set tight against the figures beside it, and the figures a face cuts from
//! the same letterforms as its round capitals. Both are what a page drawn a dozen pixels to
//! the line and enlarged to be legible loses first: enlarging spreads every stroke into the
//! one beside it, so a point or a solidus reaches the recogniser as part of the figure it
//! stands against, and a figure reaches it as ink that meets the round capital's own as
//! closely as its own.
//!
//! The rule is the module's own, and it holds for every character alike: the characters
//! reported are the characters drawn — no mark of punctuation swallowed, no character
//! invented, no figure read as the letter its letterform is shared with.
//!
//! The rows draw the label/value lines a receipt sets — a total, a subtotal, a date, an
//! amount, an order number — at the sizes a small page is set at, and enlarge each of them,
//! so what varies is the characters drawn and the size they were drawn at.

use super::*;

/// How many times larger the pages below are made: enough that a page drawn a dozen pixels
/// to the line is legible, which is why a caller enlarges one at all.
const LARGER: u32 = 6;

/// Draw `lines` with the proportional outline face at `size` pixels and enlarge the page
/// `LARGER` times, as a PNG.
///
/// The enlargement is the `image` crate's Lanczos resampling, which is what an image editor,
/// a viewer or a browser enlarges a page with: every stroke of the result is a ramp several
/// pixels wide, and the ramps of two marks the page set a pixel apart meet.
fn page(lines: &[&str], size: f32) -> Vec<u8> {
    let ground = 255u8;
    let font = fontdue::Font::from_bytes(ttf_noto_sans::REGULAR, fontdue::FontSettings::default())
        .expect("the embedded outline face parses");
    let metrics = font
        .horizontal_line_metrics(size)
        .expect("the outline face sets its lines");
    let pitch = metrics.new_line_size.ceil() as usize;
    let margin = (size * 1.5).ceil() as usize;
    let width = margin * 2
        + lines
            .iter()
            .map(|line| {
                line.chars()
                    .map(|ch| font.metrics(ch, size).advance_width.ceil() as usize)
                    .sum::<usize>()
            })
            .max()
            .unwrap_or(0);
    let height = margin * 2 + lines.len() * pitch;
    let mut drawn =
        image::GrayImage::from_pixel(width as u32, height as u32, image::Luma([ground]));
    for (row, line) in lines.iter().enumerate() {
        let baseline = margin + row * pitch + metrics.ascent.ceil() as usize;
        let mut pen = margin as f32;
        for ch in line.chars() {
            let (glyph, bitmap) = font.rasterize(ch, size);
            for y in 0..glyph.height {
                for x in 0..glyph.width {
                    let coverage = bitmap[y * glyph.width + x];
                    if coverage == 0 {
                        continue;
                    }
                    // `ymin` is how far the foot of the glyph's ink box stands above the
                    // baseline, so its top row is that much more than its height above it.
                    let at_x = pen as isize + glyph.xmin as isize + x as isize;
                    let above = glyph.height as isize + glyph.ymin as isize;
                    let at_y = baseline as isize - above + y as isize;
                    if at_x < 0 || at_y < 0 || at_x >= width as isize || at_y >= height as isize {
                        continue;
                    }
                    let (at_x, at_y) = (at_x as u32, at_y as u32);
                    let held = drawn.get_pixel(at_x, at_y).0[0];
                    drawn.put_pixel(
                        at_x,
                        at_y,
                        image::Luma([held.min(ground.saturating_sub(coverage))]),
                    );
                }
            }
            pen += font.metrics(ch, size).advance_width;
        }
    }
    let enlarged = image::imageops::resize(
        &drawn,
        width as u32 * LARGER,
        height as u32 * LARGER,
        image::imageops::FilterType::Lanczos3,
    );
    let mut out = Cursor::new(Vec::new());
    enlarged
        .write_to(&mut out, ImageFormat::Png)
        .expect("a grey page encodes as a PNG");
    out.into_inner()
}

/// The lines each row draws: the label/value lines a receipt sets, with the point of an
/// amount, the solidus of a date and a currency sign set tight against their figures, and
/// with the figure `0` standing among figures and the letter `O` among letters.
const RECEIPTS: &[&[&str]] = &[
    &["RECEIPT", "TOTAL $12.34", "DATE 01/02/2023"],
    &["SUBTOTAL $9.00", "DATE 11/30/2026"],
    &["INVOICE 7/8", "TAX $1.50", "CASH $25.00"],
    &["ORDER NO 4821", "TOTAL DUE $6.70"],
];

/// A receipt's label/value lines are read as the characters they were drawn with, at the
/// sizes a small page is set at and enlarged to be legible.
#[test]
fn a_receipt_is_read_as_the_characters_drawn() {
    for size in [12.0f32, 16.0, 24.0] {
        for lines in RECEIPTS {
            let read = read_raster(&page(lines, size), ImageFormat::Png).unwrap_or_else(|error| {
                panic!("case {lines:?} at {size} pixels: the page must be read, got {error:?}")
            });
            let got: Vec<String> = read
                .text
                .lines()
                .map(|line| line.trim().to_string())
                .filter(|line| !line.is_empty())
                .collect();
            let drawn: Vec<String> = lines.iter().map(ToString::to_string).collect();
            assert_eq!(
                got, drawn,
                "case {lines:?} at {size} pixels, enlarged {LARGER} times: the characters \
                 drawn must be the characters read"
            );
            assert!(
                read.confidence > 0.0 && read.confidence <= 100.0,
                "case {lines:?} at {size} pixels: the confidence reported must be the score \
                 the characters were read with, got {}",
                read.confidence
            );
        }
    }
}
