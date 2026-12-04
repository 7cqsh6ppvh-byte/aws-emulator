// SPDX-License-Identifier: CC0-1.0

//! Telling a FIGURE from the LETTER a face cuts from the same letterform, off the recogniser
//! itself.
//!
//! A sans-serif face cuts some of its figures and its letters from one letterform — the ring of
//! its `0` against the ring of its `O`, the spine of its `5` against the spine of its `S` — and
//! what separates the two is the WIDTH that face sets each at, measured inside the one face the
//! mark was read from ([`super::glyphs::set_apart`]). What it is NOT is the class of the
//! characters standing beside the mark: a word that mixes letters and figures is an identifier,
//! a plate or a part number, and the figure inside it is still a figure. Only where the word is
//! a NUMBER — figures and the marks a number is written with ([`super::NUMBER_MARKS`]) — is an
//! undecided mark read as the figure of its pair, because every character of a number is a
//! figure.
//!
//! The rows draw each such pair's figure among LETTERS, the same figure inside a number and the
//! LETTER of the pair in the figure's own place, at the sizes a page is set at, and a TOKEN that
//! mixes the two classes — the one word that can say nothing about its own characters. A number
//! written with the marks numbers carry — the point of an amount, the solidus of a date — is
//! [`super::receipts`]', and a page drawn small and enlarged is [`super::upscaled`]'. The same
//! rule over the service's own wire is `tests/all/figure_and_letter_letterforms.rs`.
//!
//! TODO: this file belongs at `src/state/ocr/letterforms.rs`, which is the module it is declared
//! as; it is reached through a `#[path]` override only because the tooling that added it could
//! create a file but not rename one. Rename it and drop the override on the next touch of this
//! module.

use super::*;

/// The figure/letter pairs a sans-serif face cuts from ONE letterform, so that what tells them
/// apart is a width rather than a stroke, with the renderings each is asserted over.
///
/// Source: the glyph pairs this crate's own token alphabets leave out as the ones no reader
/// tells apart at a legible size (`super::upscaled::ALPHABET` drops `0`/`O` and `1`/`I`),
/// together with the remaining figures a grotesque draws on a letter's own letterform. The bare
/// stems (`1`, `I`, `l`) are a different rule's — which of them a stem is, is read off the word
/// it stands in ([`super::settle_stems`]).
///
/// `0`/`O` differ in NOTHING but a width, and at the sizes a page is set at that width is the
/// comparison; the rest differ by a stroke of the letterform as well.
const PAIRS: &[(char, char)] = &[('0', 'O'), ('5', 'S'), ('8', 'B'), ('6', 'G'), ('2', 'Z')];

/// The sizes, in pixels, the outline face is rasterised at for each row.
const SIZES: &[f32] = &[18.0, 24.0];

/// Draw `lines` with the proportional outline face at `size` pixels, enlarge the page `larger`
/// times, and encode it as a PNG.
fn page(lines: &[&str], size: f32, larger: u32) -> Vec<u8> {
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
    let drawn = if larger > 1 {
        image::imageops::resize(
            &drawn,
            width as u32 * larger,
            height as u32 * larger,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        drawn
    };
    let mut out = Cursor::new(Vec::new());
    drawn
        .write_to(&mut out, ImageFormat::Png)
        .expect("a grey page encodes as a PNG");
    out.into_inner()
}

/// The characters of `text`, with the whitespace left out: WHERE a line is broken into words is
/// the separation rule's ([`super::figures`]), not this one's.
fn characters(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_whitespace()).collect()
}

/// A figure standing among LETTERS is read as that figure, the letter of its own letterform is
/// read as that letter, and a figure inside a NUMBER is read as a figure.
#[test]
fn a_figure_and_the_letter_of_its_letterform_are_read_as_drawn() {
    for (figure, letter) in PAIRS {
        let token = format!("AX{figure}MK");
        let amount = format!("4{figure}21");
        let word = format!("AX{letter}MK");
        let lines = [token.as_str(), amount.as_str(), word.as_str()];
        for size in SIZES {
            let case = format!("{figure:?}/{letter:?} at {size} pixels");
            let read = read_raster(&page(&lines, *size, 1), ImageFormat::Png).unwrap_or_else(
                |error| panic!("case {case:?}: the page must be read, got {error:?}"),
            );
            assert_eq!(
                characters(&read.text),
                characters(&lines.join("")),
                "case {case:?}: the characters drawn must be the characters read, got {:?}",
                read.text
            );
        }
    }
}

/// A TOKEN that mixes letters and figures is read character for character: the figures inside it
/// are not read as the letters they share a letterform with, nor the letters as the figures.
///
/// The one word that can say nothing about its own characters, which is why the rule is the
/// ink's: a token no dictionary holds, mixing the two classes, is neither a number nor a word of
/// letters.
#[test]
fn a_token_mixing_letters_and_figures_is_read_as_drawn() {
    // Letters and figures of one letterform side by side (`8`/`B`, `5`/`S`, `6`/`G`, `2`/`Z`),
    // with the label and the second line the crate's other token pages carry.
    for token in ["K8M5P6T2", "B5G8Z2SK"] {
        for size in SIZES {
            let label = format!("SIM2REAL     {token}");
            let lines = [label.as_str(), "TEXTRACT     CHECK"];
            let case = format!("{token:?} at {size} pixels");
            let read = read_raster(&page(&lines, *size, 1), ImageFormat::Png).unwrap_or_else(
                |error| panic!("case {case:?}: the page must be read, got {error:?}"),
            );
            assert_eq!(
                characters(&read.text),
                characters(&lines.join("")),
                "case {case:?}: the characters drawn must be the characters read, got {:?}",
                read.text
            );
        }
    }
}
