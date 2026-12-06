// SPDX-License-Identifier: CC0-1.0

//! Where a line of a page drawn SMALL and ENLARGED separates its WORDS, off the recogniser
//! itself: the separation stage of [`super::read_raster`], over the letterforms a word
//! really holds.
//!
//! The rule: a run of characters a page draws with no whitespace between them is ONE word,
//! and only whitespace the page drew separates two of them. What makes that hard on a page
//! set a dozen pixels to the line and enlarged to be legible is that the gap two marks
//! leave is a property of the two LETTERFORMS the face set them in ([`super::spacing`]) —
//! a `T` and a `J` set side by side all but touch, while a bare stem inks a sliver of its
//! own advance and leaves a gap as wide as a space's either side of it — and the page's own
//! gaps carry, on top of that, the halo the enlargement spread either side of every stroke.
//! A word holding a bare stem, a figure or a mark of punctuation is therefore exactly where
//! a reading that measures a gap against the wrong letterform invents a word break.
//!
//! The rows differ along what the rule generalises over: the characters the line is set with
//! (a word of capitals around a bare stem, a labelled field, a date of figures, a token that
//! mixes letters and figures), how many words each line holds, and the size the page was
//! drawn at before it was enlarged. What the characters come back AS is
//! [`super::upscaled`]'s assertion; what these rows pin is how many words they are separated
//! into, and that the words the TEXT reports are the words that were MEASURED.
//!
//! The same rows for a face the recogniser holds no template of at all are
//! [`super::separated_words_of_another_face`]'s, and the same rule over the service's own
//! wire is `tests/all/zzz_corpus_probe.rs`.
//!
//! TODO: this file belongs at `src/state/ocr/separated_words.rs`, which is the module it is
//! declared as; it is reached through a `#[path]` override only because the tooling that
//! added it could create a file but not rename one. Rename it and drop the override on the
//! next touch of this module.

use super::*;

/// How much larger the pages below are made: enough that a page drawn a dozen pixels to the
/// line is legible, which is why a caller enlarges one at all.
pub(super) const LARGER: u32 = 6;

/// The lines the rows are set from: a word of capitals standing around a BARE STEM, a
/// labelled field of small letters, a date of figures, and a token that mixes the two
/// classes — the words whose letterforms leave a gap nothing like a space.
pub(super) const PAGES: &[&[&str]] = &[
    &["BIRCH", "GRANITE", "SLATE"],
    &["Name: John Smith", "Date: 01/02/2024"],
    &["SIM2REAL BC7LM4GJ", "TEXTRACT CHECK"],
];

/// Draw `lines` with the proportional outline face `face` at `size` pixels and enlarge the
/// page [`LARGER`] times.
///
/// The enlargement is the `image` crate's Lanczos resampling, which is what an image editor,
/// a viewer or a browser enlarges a page with: every stroke of the result is a ramp several
/// pixels wide, so the gaps of the page carry that ramp either side of them.
pub(super) fn drawn(lines: &[&str], face: &'static [u8], size: f32) -> image::GrayImage {
    let ground = 245u8;
    let font = fontdue::Font::from_bytes(face, fontdue::FontSettings::default())
        .expect("the outline face parses");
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
    let mut page =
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
                    let held = page.get_pixel(at_x, at_y).0[0];
                    page.put_pixel(
                        at_x,
                        at_y,
                        image::Luma([held.min(ground.saturating_sub(coverage))]),
                    );
                }
            }
            pen += font.metrics(ch, size).advance_width;
        }
    }
    image::imageops::resize(
        &page,
        width as u32 * LARGER,
        height as u32 * LARGER,
        image::imageops::FilterType::Lanczos3,
    )
}

/// Every page of [`PAGES`], drawn in `face` at `size` and enlarged, is separated into the
/// words it was set with: one word per run of characters the page drew with no whitespace in
/// it, and one word break per run of whitespace it drew.
pub(super) fn each_page_is_separated_into_the_words_it_was_set_with(
    name: &str,
    face: &'static [u8],
    size: f32,
) {
    for lines in PAGES {
        let case = format!("{lines:?} set in {name} at {size} pixels, enlarged {LARGER} times");
        let read = read_pixels(&drawn(lines, face, size))
            .unwrap_or_else(|error| panic!("case {case}: the page must be read, got {error:?}"));
        let read_lines: Vec<&str> = read.text.lines().collect();
        assert_eq!(
            read_lines.len(),
            lines.len(),
            "case {case}: a page of {} lines of ink is read as that many lines, got {:?}",
            lines.len(),
            read.text
        );
        for (at, (drawn_line, read_line)) in lines.iter().zip(read_lines.iter()).enumerate() {
            let drawn_words: Vec<&str> = drawn_line.split_whitespace().collect();
            let read_words: Vec<&str> = read_line.split_whitespace().collect();
            assert_eq!(
                read_words.len(),
                drawn_words.len(),
                "case {case}: line {at} draws the {} words {drawn_words:?} with whitespace \
                 between them and nowhere else, so it is separated into that many, got \
                 {read_words:?}",
                drawn_words.len()
            );
            // The words the TEXT reports and the words that were MEASURED are one list, so a
            // reading cannot report a word it measured nothing for.
            let measured = read.lines.get(at).map_or(0, |line| line.words.len());
            assert_eq!(
                measured,
                drawn_words.len(),
                "case {case}: line {at} must measure the same {} words its text reports, got \
                 {measured} measured against {read_words:?}",
                drawn_words.len()
            );
        }
    }
}

/// The reference proportional face at the SMALLEST size a page is set at.
#[test]
fn a_page_set_at_ten_pixels_is_separated_into_the_words_it_was_set_with() {
    each_page_is_separated_into_the_words_it_was_set_with(
        "the reference face",
        ttf_noto_sans::REGULAR,
        10.0,
    );
}

/// The same a size up.
#[test]
fn a_page_set_at_eleven_pixels_is_separated_into_the_words_it_was_set_with() {
    each_page_is_separated_into_the_words_it_was_set_with(
        "the reference face",
        ttf_noto_sans::REGULAR,
        11.0,
    );
}

/// The same again, at the size a small document is most often set at.
#[test]
fn a_page_set_at_twelve_pixels_is_separated_into_the_words_it_was_set_with() {
    each_page_is_separated_into_the_words_it_was_set_with(
        "the reference face",
        ttf_noto_sans::REGULAR,
        12.0,
    );
}
