// SPDX-License-Identifier: CC0-1.0

//! WHERE the PAGE sits on the submitted raster: the sheet its marks stand on, measured off
//! the pixels.
//!
//! A raster submitted to Amazon Textract is ONE page (`Block$Page`: "A scanned image
//! (JPEG/PNG) provided to an asynchronous operation, even if it contains multiple document
//! pages, is considered a single-page document"), and `Block$BoundingBox` is "the bounding
//! box around the DETECTED page, text, …" — so what a `PAGE` block reports is where that one
//! page was found on what was submitted. A page rendered or scanned as a page covers the
//! whole raster; a page photographed or scanned inside a larger frame covers the part of it
//! the sheet sits in, and the frame around it is no part of any page.
//!
//! The two are told apart by measurement rather than by construction. A frame is a band of
//! ONE tone that reaches every corner of the raster, and what it leaves is a sheet standing
//! on a tone of its own — the tone the page's marks stand on. So the band is taken in from
//! the four edges and then CHECKED against the ring of pixels just inside it: the margin of a
//! framed sheet carries that sheet's own ground and next to none of the band's tone, while a
//! band of the page's OWN ground is the page's margins — taken in as far as the page's marks,
//! with more of that same ground lying between them — and the page then covers the whole
//! raster. The extent is therefore never the extent of the page's INK, which is the extent of
//! the blocks the page was read into rather than of the page they were detected on.
//!
//! A band is read as a frame only where it reaches EVERY corner of the raster. A sheet that
//! runs off one edge — so part of the raster's border is sheet and part of it is whatever
//! lies beside it — is measured over the whole raster instead: the corners disagree, so
//! nothing here establishes where such a sheet ends, and the whole of what was examined for
//! a page is the one answer that claims no boundary that was not measured.

use image::GrayImage;

use super::*;

/// How far apart two grey levels may lie and still be the same tone of one page, in grey
/// levels.
///
/// A scan or a photograph does not carry a flat tone: sensor noise, lossy coding and uneven
/// lighting move a sheet's own level about by a few levels across the page, so a margin is
/// needed to read one tone as one tone. It is held well under [`MIN_INK_CONTRAST`], the
/// separation at which two levels are a page's ink and its ground rather than one tone plus
/// noise, so no band whose tone is the page's own ground can be read as a frame.
const SAME_TONE: f32 = 10.0;

/// How much of the ring just inside a band may carry the band's own tone for the band to be
/// a frame around a page rather than the margins of one, as a share of that ring.
///
/// The margin of a sheet a frame surrounds carries the sheet's ground, so none of the ring
/// carries the frame's tone — bar the odd pixel where a mark of the page is drawn right at
/// the sheet's edge and its anti-aliased edge passes through that tone. The margins of an
/// unframed page are that page's own ground, so nearly the whole ring carries it.
const BAND_INSIDE_A_FRAME: f32 = 0.1;

/// A rectangle of the raster, in pixels, as `x0..=x1` by `y0..=y1`.
struct Bounds {
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
}

/// Where the PAGE was detected on the submitted raster, as fractions of the raster's own
/// width and height, measured in the frame the page was submitted in.
pub(super) fn detected_page(gray: &GrayImage) -> Rect {
    let (width, height) = (gray.width() as usize, gray.height() as usize);
    if width == 0 || height == 0 {
        return Rect::whole_page();
    }
    let whole = Bounds {
        x0: 0,
        x1: width - 1,
        y0: 0,
        y1: height - 1,
    };
    let page = framed_page(gray, &whole).unwrap_or(whole);
    let page_width = width as f32;
    let page_height = height as f32;
    Rect {
        left: (page.x0 as f32 / page_width).clamp(0.0, 1.0),
        top: (page.y0 as f32 / page_height).clamp(0.0, 1.0),
        width: ((page.x1 + 1 - page.x0) as f32 / page_width).clamp(0.0, 1.0),
        height: ((page.y1 + 1 - page.y0) as f32 / page_height).clamp(0.0, 1.0),
    }
}

/// The page a FRAME leaves on this raster, or `None` when nothing frames it.
///
/// The candidate band is the tone the raster's four corners agree on; it is taken in from
/// the four edges, and what it leaves is a page only if the ring just inside the band
/// carries a ground of its own. A raster whose corners do not agree on a tone is framed by
/// nothing, and neither is one whose band is the page's own margins.
fn framed_page(gray: &GrayImage, whole: &Bounds) -> Option<Bounds> {
    let band = corner_tone(gray, whole)?;
    let is_band = |x: usize, y: usize| {
        let level = f32::from(gray.get_pixel(x as u32, y as u32).0[0]);
        (level - band).abs() <= SAME_TONE
    };
    // Take the band in from each edge: a row or a column carrying nothing but its tone
    // carries no part of a page.
    let mut y0 = whole.y0;
    while y0 <= whole.y1 && (whole.x0..=whole.x1).all(|x| is_band(x, y0)) {
        y0 += 1;
    }
    if y0 > whole.y1 {
        // The raster carries one tone and nothing else: no page was found inside it, so the
        // page is reported over the whole of what was submitted, which is the whole of what
        // was examined for it.
        return None;
    }
    let mut y1 = whole.y1;
    while y1 > y0 && (whole.x0..=whole.x1).all(|x| is_band(x, y1)) {
        y1 -= 1;
    }
    let mut x0 = whole.x0;
    while x0 <= whole.x1 && (y0..=y1).all(|y| is_band(x0, y)) {
        x0 += 1;
    }
    // The column scan always stops inside the raster: row `y0` is the first row that is not
    // all band, so some column of it is not band either. The bound is kept so the scan
    // cannot walk off the raster if that ever stops holding.
    if x0 > whole.x1 {
        return None;
    }
    let mut x1 = whole.x1;
    while x1 > x0 && (y0..=y1).all(|y| is_band(x1, y)) {
        x1 -= 1;
    }
    let page = Bounds { x0, x1, y0, y1 };
    // What the band left is a page only if its margin stands on a ground of its own: a band
    // of the page's own tone is that page's margins, and taking those in would report the
    // extent of the page's ink instead of the extent of the page.
    if band_share(gray, &page, band) > BAND_INSIDE_A_FRAME {
        return None;
    }
    Some(page)
}

/// How much of the ring of pixels just inside `page` carries `band`'s own tone, as a share
/// of that ring.
fn band_share(gray: &GrayImage, page: &Bounds, band: f32) -> f32 {
    let mut ring = 0usize;
    let mut carried = 0usize;
    let mut take = |x: usize, y: usize| {
        let level = f32::from(gray.get_pixel(x as u32, y as u32).0[0]);
        ring += 1;
        if (level - band).abs() <= SAME_TONE {
            carried += 1;
        }
    };
    for x in page.x0..=page.x1 {
        take(x, page.y0);
        take(x, page.y1);
    }
    for y in page.y0..=page.y1 {
        take(page.x0, y);
        take(page.x1, y);
    }
    if ring == 0 {
        return 0.0;
    }
    carried as f32 / ring as f32
}

/// The tone the raster's four corners agree on, or `None` when they do not: a band that
/// frames the page reaches every corner of the raster, so corners carrying different tones
/// are no band.
fn corner_tone(gray: &GrayImage, whole: &Bounds) -> Option<f32> {
    let corners = [
        (whole.x0, whole.y0),
        (whole.x1, whole.y0),
        (whole.x0, whole.y1),
        (whole.x1, whole.y1),
    ];
    let levels: Vec<f32> = corners
        .iter()
        .map(|(x, y)| f32::from(gray.get_pixel(*x as u32, *y as u32).0[0]))
        .collect();
    // The corners agree when every pair of them does, so a band whose two sides carry two
    // tones is no band however near their mean each side lies.
    let lowest = levels.iter().copied().fold(f32::MAX, f32::min);
    let highest = levels.iter().copied().fold(f32::MIN, f32::max);
    if highest - lowest > SAME_TONE {
        return None;
    }
    Some(levels.iter().sum::<f32>() / levels.len() as f32)
}
