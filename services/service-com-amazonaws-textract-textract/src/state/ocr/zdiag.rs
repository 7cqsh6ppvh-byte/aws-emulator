// SPDX-License-Identifier: CC0-1.0

//! Reading a page whose strokes kept their ANTI-ALIASED EDGE: the words a line is separated
//! into are the words it was set with, whether the floor telling ink from ground took that
//! edge off every stroke or left it on.
//!
//! A proportional face sets every character in the width of its own ink plus the side bearings
//! its letterform leaves, and a word space is the gap two characters leave PAST those bearings
//! ([`super::spacing`]). What moves every one of those gaps is where the floor telling ink from
//! ground falls: a page whose strokes lost their soft edge to it leaves every gap of a line
//! WIDER than its letterforms do, and a page whose strokes kept that edge leaves every gap
//! NARROWER by as much — so the spaces of a page of the second kind measure no wider than the
//! bearings of a page of the first, and a reading that holds its boundary against the
//! letterforms alone runs two words into one.
//!
//! The rows differ along what the rule generalises over: how much of an edge the page's strokes
//! carry (drawn as the rasteriser cut them, grown a column either side, and faded into the
//! ground) and the type size the page is set at. Every page is rendered here from known text,
//! so the assertion is a round trip through real pixels: what the characters come back AS is
//! [`super::probe`]'s and the crate's raster suites' assertion, while what this one pins is how
//! many words they are separated into.
//!
//! TODO: this file belongs at `src/state/ocr/spread_ink.rs`, which is the module it is declared
//! as; it is reached through a `#[path]` override only because the tooling that added it could
//! create a file but neither rename nor delete one. Rename it and drop the override on the next
//! touch of this module.

use super::*;

/// The level a blank pixel of these pages carries.
const GROUND: u8 = 245;

/// Draw `lines` with the proportional outline face rasterised at `size` pixels, as the grey
/// levels of a page: one byte of ink per pixel of each glyph's own ink box, every letter
/// advanced by its own width.
fn drawn(lines: &[&str], size: f32) -> image::GrayImage {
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
    let mut page =
        image::GrayImage::from_pixel(width as u32, height as u32, image::Luma([GROUND]));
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
                    let at_x = pen as isize + glyph.xmin as isize + x as isize;
                    let above = glyph.height as isize + glyph.ymin as isize;
                    let at_y = baseline as isize - above + y as isize;
                    if at_x < 0 || at_y < 0 || at_x >= width as isize || at_y >= height as isize {
                        continue;
                    }
                    let ground = page.get_pixel(at_x as u32, at_y as u32).0[0];
                    let level = ground.min(GROUND.saturating_sub(coverage));
                    page.put_pixel(at_x as u32, at_y as u32, image::Luma([level]));
                }
            }
            pen += font.metrics(ch, size).advance_width;
        }
    }
    page
}

/// Every pixel of `page` takes the darkest level within `reach` columns and rows of itself:
/// the ink a stroke carries past its own outline where the floor keeps its soft edge.
fn grown(page: &image::GrayImage, reach: i64) -> image::GrayImage {
    let (width, height) = (page.width() as i64, page.height() as i64);
    let mut out = page.clone();
    for y in 0..height {
        for x in 0..width {
            let mut darkest = u8::MAX;
            for dy in -reach..=reach {
                for dx in -reach..=reach {
                    let (at_x, at_y) = (x + dx, y + dy);
                    if at_x < 0 || at_y < 0 || at_x >= width || at_y >= height {
                        continue;
                    }
                    darkest = darkest.min(page.get_pixel(at_x as u32, at_y as u32).0[0]);
                }
            }
            out.put_pixel(x as u32, y as u32, image::Luma([darkest]));
        }
    }
    out
}

/// Every pixel of `page` takes the mean level of itself and its neighbours, so every stroke
/// fades into the ground over a column either side of itself.
fn faded(page: &image::GrayImage) -> image::GrayImage {
    let (width, height) = (page.width() as i64, page.height() as i64);
    let mut out = page.clone();
    for y in 0..height {
        for x in 0..width {
            let mut total = 0u32;
            let mut count = 0u32;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (at_x, at_y) = (x + dx, y + dy);
                    if at_x < 0 || at_y < 0 || at_x >= width || at_y >= height {
                        continue;
                    }
                    total += u32::from(page.get_pixel(at_x as u32, at_y as u32).0[0]);
                    count += 1;
                }
            }
            let level = u8::try_from(total / count.max(1)).unwrap_or(u8::MAX);
            out.put_pixel(x as u32, y as u32, image::Luma([level]));
        }
    }
    out
}

/// `page` as the PNG bytes a document carries.
fn encoded(page: &image::GrayImage) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    page.write_to(&mut out, ImageFormat::Png)
        .expect("a grey page encodes as a PNG");
    out.into_inner()
}

/// How the ink of one row's page carries its edges.
#[derive(Debug, Clone, Copy)]
enum Edge {
    /// Drawn as the rasteriser cut it.
    Cut,
    /// Every stroke grown a column either side of itself.
    Grown,
    /// Every stroke faded into the ground over a column either side of itself.
    ///
    /// Both of these are drawn only on a page set large enough for a column to be a PART of a
    /// stroke rather than the whole of one: at a dozen pixels to the line a stroke IS one
    /// column, so moving its edges a column closes every counter the face draws and leaves a
    /// page of ink no reading could name the characters of — which is a page nothing promises a
    /// word count for.
    Faded,
}

/// A page set with one labelled line of three words is read as three words, whatever its
/// strokes carry at their edges and whatever size it is set at.
#[test]
fn a_page_whose_strokes_kept_their_edge_is_read_as_the_words_it_was_set_with() {
    // Capitals, small letters, the punctuation a label is set with and a number: the gaps a
    // labelled line of a form leaves.
    let lines = ["Account Number: 48213"];
    let set: Vec<&str> = lines[0].split_whitespace().collect();
    let rows: &[(f32, Edge)] = &[
        (12.0, Edge::Cut),
        (20.0, Edge::Cut),
        (20.0, Edge::Grown),
        (20.0, Edge::Faded),
        (24.0, Edge::Grown),
        (24.0, Edge::Faded),
    ];
    for (size, edge) in rows.iter().copied() {
        let page = drawn(&lines, size);
        let page = match edge {
            Edge::Cut => page,
            Edge::Grown => grown(&page, 1),
            Edge::Faded => faded(&page),
        };
        {
            let case = format!("{edge:?} edges at {size} pixels");
            let read = read_raster(&encoded(&page), ImageFormat::Png)
                .unwrap_or_else(|error| panic!("case {case}: the page must be read, got {error:?}"));
            let read_lines: Vec<&str> = read
                .text
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect();
            assert_eq!(
                read_lines.len(),
                1,
                "case {case}: one line of ink is read as one line, got {read_lines:?}"
            );
            let words: Vec<&str> = read_lines[0].split_whitespace().collect();
            assert_eq!(
                words.len(),
                set.len(),
                "case {case}: the line sets {} words ({set:?}), so it must be separated into \
                 that many, got {words:?}",
                set.len()
            );
            // And the measured words are the same words the text was separated into, so a
            // block's geometry and its text describe one and the same run of ink.
            let measured = read
                .lines
                .first()
                .map(|line| line.words.len())
                .unwrap_or_default();
            assert_eq!(
                measured,
                set.len(),
                "case {case}: the words measured on the page are the words its text was \
                 separated into, got {measured} against {words:?}"
            );
        }
    }
}
