// SPDX-License-Identifier: CC0-1.0

//! Reading a page drawn SMALL and ENLARGED, off the recogniser itself.
//!
//! A page whose text is a handful of pixels tall is enlarged before it is submitted, which is
//! how a screen capture, a thumbnail or a low-resolution scan reaches this service legible.
//! Resampling a page several times larger leaves every stroke a SOFT ramp pixels wide rather
//! than an edge, and takes ink off the thin ones: the counters of a `B` or an `8` smudge, a
//! bar or a hook loses most of itself to the floor that tells ink from ground, and the halos
//! of two letters the page set a pixel apart meet. None of that is the character a stroke
//! draws, so the rule here is the module's own: the characters reported are the characters
//! drawn, whatever the page was drawn at and however much larger it was made.
//!
//! What such a page asks of the naming, which [`super::probe`] and [`super::tokens`] do not,
//! is that the ink the enlargement LEFT of a character still names that character and not the
//! one the bank draws with as little ink — a `D` for a `B`, an `F` for an `E`, a bracket for a
//! `J`, each of which is its own character with a stroke missing.
//!
//! The rows draw a label and a TOKEN of capitals and figures — a run no dictionary holds, so
//! every character of it is named from the ink alone — at the sizes a small page is set at,
//! and the same rule over the service's own wire is `tests/all/enlarged_pages.rs`.

use super::*;

/// The alphabet the tokens are drawn from: capitals and figures with the glyph pairs no
/// reader tells apart at a legible size left out (`0`/`O`, `1`/`I`, `Q`).
const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPRSTUVWXYZ";

/// How many times larger the pages below are made: enough that a page drawn a dozen pixels
/// to the line is legible, which is why a caller enlarges one at all.
const LARGER: u32 = 6;

/// A token of eight characters of [`ALPHABET`] from `from`, the blocks of that alphabet taken
/// in turn so every character of it is drawn by some row.
fn token(from: usize) -> String {
    (0..8)
        .map(|at| ALPHABET[(from + at) % ALPHABET.len()] as char)
        .collect()
}

/// Draw `lines` with the proportional outline face at `size` pixels and enlarge the page
/// `LARGER` times, as a PNG.
///
/// The enlargement is the `image` crate's Lanczos resampling, which is what an image editor,
/// a viewer or a browser enlarges a page with: the filter reconstructs the page's own ink
/// between its pixels, so every stroke of the result is a ramp several pixels wide.
fn page(lines: &[&str], size: f32) -> Vec<u8> {
    let ground = 245u8;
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

/// The characters of `text`, with the spaces left out: where a line is broken into words is
/// the separation rule's ([`super::figures`]), not this one's.
fn characters(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

/// A page drawn small and enlarged is read as the characters it was drawn with, at each of
/// the sizes a small page is set at.
#[test]
fn an_enlarged_page_is_read_as_the_characters_drawn() {
    for (from, size) in [(0usize, 10.0f32), (8, 12.0), (16, 13.0), (23, 12.0)] {
        let token = token(from);
        let label = format!("SIM2REAL     {token}");
        let lines = [label.as_str(), "TEXTRACT     CHECK"];
        let read = read_raster(&page(&lines, size), ImageFormat::Png).unwrap_or_else(|error| {
            panic!("case {token:?} at {size} pixels: the page must be read, got {error:?}")
        });
        assert_eq!(
            characters(&read.text),
            characters(&lines.join("")),
            "case {token:?} at {size} pixels, enlarged {LARGER} times: the characters drawn \
             must be the characters read, got {:?}",
            read.text
        );
        assert!(
            read.confidence > 0.0 && read.confidence <= 100.0,
            "case {token:?} at {size} pixels: the confidence reported must be the score the \
             characters were read with, got {}",
            read.confidence
        );
    }
}
