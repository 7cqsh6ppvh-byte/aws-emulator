// SPDX-License-Identifier: CC0-1.0

//! The PICTURES a PDF page draws, read off their own pixels.
//!
//! A PDF page carries its characters one of two ways, and a reader of PDF documents has to
//! read both. A page that SETS text states those characters in its content stream, which is
//! what [`super::read_pages`] parses. A SCANNED page states no text at all: it draws a
//! picture of the page — the samples a scanner or a renderer produced — and the characters
//! are in those pixels, exactly as they are in a PNG or a JPEG submitted on its own. So a
//! page this module is asked about is a page whose content stream showed no text, and what
//! it does is hand that page's pixels to the ONE recogniser every raster read of this service
//! goes through ([`ocr::read_pixels`]), so a scanned page answers with the characters,
//! geometry and confidences its ink was measured with and not with a template or a guess.
//!
//! What a page draws is read off the object graph the parser produced: the page's
//! `/Resources`, inherited from its `/Parent` when the page itself names none, name its
//! `/XObject`s, and the ones whose `/Subtype` is `/Image` are its pictures. Each of them is
//! taken as the pixels the document itself carries:
//!
//! * a picture stated with the JPEG codec (`/DCTDecode`) is a raster document in its own
//!   right, so its bytes go through the same decode a submitted JPEG does;
//! * a picture stated as SAMPLES — uncompressed, or behind the deflate filter a PDF states a
//!   compressed picture with — is the grid of grey or colour values its `/Width`, `/Height`,
//!   `/ColorSpace` and `/BitsPerComponent` describe, read into one page of pixels;
//! * a picture in a codec nothing here decodes (`/JPXDecode`, `/CCITTFaxDecode`,
//!   `/JBIG2Decode`), behind a chain of transports this does not reproduce, in a colour space
//!   that needs the document's own palette, or at a sample depth between the two this reads,
//!   is a picture whose pixels are not established, so nothing is read off it — a page of them
//!   is a page with no words rather than a page of invented ones.
//!
//! WHAT BOUNDS IT: a picture is admitted only inside the ceilings every raster read of this
//! service is held to ([`ocr::MAX_RASTER_SIDE`], [`ocr::MAX_RASTER_PIXELS`]), checked against
//! what the picture's own dictionary DECLARES before its samples are expanded and again by
//! the recogniser against the pixels that really arrived; the expansion of its stream is
//! bounded by that declared frame WHILE it is decoded, so a picture declaring a small frame
//! and carrying a stream that would inflate to gigabytes produces one frame of samples and
//! stops ([`samples_of`]); at most [`MAX_PICTURES_PER_PAGE`] pictures of one page are read;
//! and the parse's own deadline is observed between them, so a document of many pictures is
//! abandoned at the budget like any other.
//!
//! The geometry a block reports is measured off the pixels the characters were read from,
//! which for a scanned page — one picture, covering the page — is the page itself. A page
//! that draws SEVERAL pictures has as many frames as pictures, and a rectangle measured in
//! one of them says nothing about where it sits on the page, so such a page reports its text
//! with nothing measured ([`super::super::MeasuredPage::default`]) and its blocks are laid
//! out on the character grid instead: a position nothing measured is not reported as one.

use std::io::Read;
use std::time::Instant;

use ::image::{GrayImage, ImageFormat, Luma};
use ::lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::super::{ocr, MeasuredPage, Unreadable};

/// How many pictures of ONE page are read.
///
/// NOT an AWS limit: recognising a picture costs a reading of a page, so this bounds what one
/// page of a caller's document can make this service recognise. A scanned page draws ONE
/// picture — the scan — and a page that draws more than this many is a page of illustrations
/// rather than a page of text.
pub const MAX_PICTURES_PER_PAGE: usize = 8;

/// How far up the `/Parent` chain a page's inherited `/Resources` are looked for.
///
/// NOT a PDF limit: the page tree is the caller's own graph, so the walk is bounded rather
/// than followed to wherever it leads. A page tree of ordinary depth is a page, its pages
/// node and the catalog.
const MAX_INHERITANCE: usize = 32;

/// What one page's pictures were read as.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawn {
    /// The characters recognised on them, one line per line of ink.
    pub text: String,
    /// The mean score those characters were recognised with.
    pub confidence: f32,
    /// Where they were measured: the picture's own lines and the page it was detected on,
    /// for a page that drew ONE picture, and nothing measured for a page that drew several.
    pub measured: MeasuredPage,
}

/// The characters the page `page_id` DRAWS, recognised off the pixels of its pictures.
///
/// `None` when the page draws no picture, or none whose pixels this reads: a page with no
/// words rather than a refusal, exactly as a page of ink the recogniser matched nothing on
/// is. `Err` carries a ceiling the pictures of the page are over
/// ([`Unreadable::TooLarge`]), which is the one thing about them that is not a question of
/// what they show.
///
/// `deadline` is the parse's own: it is observed between the page's pictures, so a page of
/// many of them is abandoned at the budget like any other work.
pub fn read_drawn(
    document: &Document,
    page_id: ObjectId,
    deadline: Instant,
) -> Result<Option<Drawn>, Unreadable> {
    let pictures = pictures_of(document, page_id);
    let mut read: Vec<ocr::Recognised> = Vec::new();
    for picture in pictures.iter().take(MAX_PICTURES_PER_PAGE) {
        if Instant::now() >= deadline {
            return Err(super::past_deadline());
        }
        match recognised(picture) {
            Ok(Some(page)) => read.push(page),
            // A picture whose pixels are not established shows nothing this service can
            // read: the page keeps the words of the pictures that were read.
            Ok(None) => {}
            Err(reason @ Unreadable::TooLarge(_)) => return Err(reason),
            // The picture's own bytes could not be decoded, which says nothing about the
            // rest of the page.
            Err(_other) => {}
        }
    }
    let texts: Vec<&str> = read
        .iter()
        .map(|page| page.text.trim_end())
        .filter(|text| !text.is_empty())
        .collect();
    if texts.is_empty() {
        return Ok(None);
    }
    // ONE picture is the scanned page itself, so what was measured on it was measured on the
    // page; several pictures are as many frames of their own, so nothing on this page was
    // measured in the page's frame.
    let measured = match read.as_slice() {
        [only] => MeasuredPage {
            lines: only.lines.clone(),
            rotation: only.rotation,
            page: only.page.clone(),
        },
        _ => MeasuredPage::default(),
    };
    Ok(Some(Drawn {
        text: texts.join("\n"),
        confidence: mean_confidence(&read),
        measured,
    }))
}

/// The mean score the pictures of one page were recognised with, over the pictures that
/// carried text.
fn mean_confidence(read: &[ocr::Recognised]) -> f32 {
    let scored: Vec<f32> = read
        .iter()
        .filter(|page| !page.text.trim().is_empty())
        .map(|page| page.confidence)
        .collect();
    if scored.is_empty() {
        return 0.0;
    }
    scored.iter().sum::<f32>() / scored.len() as f32
}

/// The text one picture shows, recognised off its pixels.
///
/// `Ok(None)` says the picture's pixels are not established — a codec nothing here decodes, a
/// colour space or a sample depth this does not read, or a declared size no samples back.
fn recognised(picture: &Stream) -> Result<Option<ocr::Recognised>, Unreadable> {
    let (width, height) = match declared_size(&picture.dict) {
        Some(size) => size,
        None => return Ok(None),
    };
    // The ceilings against what the picture's dictionary DECLARES, before a sample of it is
    // expanded; the recogniser checks them again against the pixels that really arrived.
    if width > ocr::MAX_RASTER_SIDE
        || height > ocr::MAX_RASTER_SIDE
        || u64::from(width) * u64::from(height) > ocr::MAX_RASTER_PIXELS
    {
        return Err(Unreadable::TooLarge(format!(
            "a picture the document draws is {width}x{height} pixels; this emulator reads at \
             most {} pixels on a side and {} pixels in all",
            ocr::MAX_RASTER_SIDE,
            ocr::MAX_RASTER_PIXELS
        )));
    }
    match coding(&picture.dict) {
        // A JPEG picture is a raster document in its own right: it goes through the decode a
        // submitted JPEG goes through, limits and all.
        Coding::Jpeg => ocr::read_raster(&picture.content, ImageFormat::Jpeg).map(Some),
        Coding::Samples => match pixels(picture, width, height) {
            Some(gray) => ocr::read_pixels(&gray).map(Some),
            None => Ok(None),
        },
        Coding::Undecoded => Ok(None),
    }
}

/// How a picture's pixels are stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Coding {
    /// `/DCTDecode`: the JPEG codec, whose bytes are a raster document.
    Jpeg,
    /// Samples, behind stream filters the parser inflates (or behind none at all).
    Samples,
    /// A codec nothing on this path decodes, so the picture's pixels are not established.
    Undecoded,
}

/// How the picture `dict` describes states its pixels.
///
/// The IMAGE codecs are read off the filter chain: `/DCTDecode` is the one this decodes, and
/// the other three a PDF states a picture with (`/JPXDecode`, `/CCITTFaxDecode`,
/// `/JBIG2Decode`) are codecs nothing here reads. Everything else — the two compressed stream
/// forms, the ASCII transports, the run-length form, or no filter at all — leaves the stream
/// carrying SAMPLES, which the parser's own decode produces.
fn coding(dict: &Dictionary) -> Coding {
    let mut coding = Coding::Samples;
    for name in filters(dict) {
        match name.as_slice() {
            b"DCTDecode" | b"DCT" => coding = Coding::Jpeg,
            b"JPXDecode" | b"CCITTFaxDecode" | b"CCF" | b"JBIG2Decode" => {
                return Coding::Undecoded
            }
            _other => {}
        }
    }
    coding
}

/// The filter names `dict` declares, in the order the parser applies them.
fn filters(dict: &Dictionary) -> Vec<Vec<u8>> {
    match dict.get(b"Filter") {
        Ok(Object::Name(name)) => vec![name.clone()],
        Ok(Object::Array(entries)) => entries
            .iter()
            .filter_map(|entry| match entry {
                Object::Name(name) => Some(name.clone()),
                _other => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The size the picture `dict` describes declares, when it declares a usable one.
fn declared_size(dict: &Dictionary) -> Option<(u32, u32)> {
    let width = positive(dict, b"Width")?;
    let height = positive(dict, b"Height")?;
    Some((width, height))
}

/// The positive whole number `key` carries, if it carries one.
fn positive(dict: &Dictionary, key: &[u8]) -> Option<u32> {
    let value = match dict.get(key) {
        Ok(Object::Integer(value)) => *value,
        Ok(Object::Real(value)) => *value as i64,
        _ => return None,
    };
    u32::try_from(value).ok().filter(|value| *value > 0)
}

/// One page of pixels from a picture stated as SAMPLES.
///
/// `None` when the samples are in a form this does not read — a colour space that needs the
/// document's own palette, a sample depth between the two read here, a filter chain this does
/// not decode, a picture declared as a mask rather than as pixels — or when fewer samples
/// arrived than the declared size needs: a page of pixels is reported only where the picture
/// really carries them.
///
/// HOW MANY SAMPLES ARE TAKEN IN IS DECIDED BEFORE ANY ARE: the picture's own declared
/// geometry — already held to the raster ceilings by [`recognised`] — says exactly how many
/// bytes one page of its pixels is, and that is the most the decode below is allowed to
/// produce ([`samples_of`]). So a picture declaring a small frame while carrying a stream
/// that inflates to gigabytes expands to the bytes its frame needs and not one more.
fn pixels(picture: &Stream, width: u32, height: u32) -> Option<GrayImage> {
    // A mask says which pixels of ANOTHER picture are painted rather than carrying a page of
    // its own, so there is no page of pixels here to read.
    if matches!(picture.dict.get(b"ImageMask"), Ok(Object::Boolean(true))) {
        return None;
    }
    let depth = positive(&picture.dict, b"BitsPerComponent").unwrap_or(8);
    let components = components(&picture.dict)?;
    let (columns, rows) = (width as usize, height as usize);
    // The bytes one ROW of this picture's samples takes, which is what the whole frame's
    // length is a multiple of.
    let stride = match depth {
        8 => columns.checked_mul(components)?,
        // One bit a pixel, which is how a scan of a page of text is often stated: a row
        // starts on a byte boundary.
        1 if components == 1 => columns.div_ceil(8),
        _other => return None,
    };
    let samples = samples_of(picture, stride.checked_mul(rows)?)?;
    match (depth, components) {
        // Grey samples are a page of pixels as they stand.
        (8, 1) => GrayImage::from_raw(width, height, samples),
        // Colour samples are converted by the same luminance conversion every raster this
        // service decodes goes through (`image`'s own), so a colour picture inside a PDF and
        // the same picture submitted on its own carry the same ink.
        (8, 3) => ::image::RgbImage::from_raw(width, height, samples)
            .map(|rgb| ::image::DynamicImage::ImageRgb8(rgb).into_luma8()),
        // CMYK samples are the INK each plate lays down — all zero is the bare page and a
        // full black plate is black — so what light is left of a channel is what neither its
        // own plate nor the black plate took.
        (8, 4) => {
            let colour: Vec<u8> = samples
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|pixel| {
                    let black = pixel[3];
                    [
                        left_of(pixel[0], black),
                        left_of(pixel[1], black),
                        left_of(pixel[2], black),
                    ]
                })
                .collect();
            ::image::RgbImage::from_raw(width, height, colour)
                .map(|rgb| ::image::DynamicImage::ImageRgb8(rgb).into_luma8())
        }
        // One bit a pixel: a set bit is the lighter of the two values the colour space runs
        // between.
        (1, _) => Some(GrayImage::from_fn(width, height, |x, y| {
            let byte = samples[y as usize * stride + x as usize / 8];
            let set = byte >> (7 - (x % 8)) & 1 == 1;
            Luma([if set { u8::MAX } else { 0 }])
        })),
        _other => None,
    }
}

/// How much light one CMYK channel is left with: what its own plate did not take, less what
/// the black plate took of that.
fn left_of(ink: u8, black: u8) -> u8 {
    let left = u32::from(u8::MAX - ink) * u32::from(u8::MAX - black) / u32::from(u8::MAX);
    u8::try_from(left).unwrap_or(u8::MAX)
}

/// Exactly `needed` bytes of `picture`'s samples, decoded through the filter the stream
/// declares and BOUNDED BY `needed`: `None` when the decode produced fewer than that, or when
/// the stream is behind a filter chain this does not decode.
///
/// `needed` is the length of one page of this picture's pixels, computed from the geometry the
/// picture declares and already held to the raster ceilings, so the decode can neither
/// allocate nor hold more than one frame of the picture it is reading however far the caller's
/// own stream would expand. The bound is applied DURING the decode, by reading the decoder
/// through it, rather than to what a finished decode produced.
///
/// The deflate filter is the one a PDF states a compressed picture with, and the parser
/// inflates it; a picture behind another transport, or behind a chain of them, is one whose
/// samples this does not establish, which is a page with no words rather than a refusal.
fn samples_of(picture: &Stream, needed: usize) -> Option<Vec<u8>> {
    match filters(&picture.dict).as_slice() {
        // No filter at all: the stream carries the samples itself.
        [] => picture.content.get(..needed).map(<[u8]>::to_vec),
        [only] if matches!(only.as_slice(), b"FlateDecode" | b"Fl") => {
            // A PDF's deflate stream carries the zlib header the format states it with; a
            // document written without one is still read by the parsers that open it, so the
            // raw stream is tried too, exactly as the expansion measurement does.
            drained(
                ::flate2::read::ZlibDecoder::new(picture.content.as_slice()),
                needed,
            )
            .or_else(|| {
                drained(
                    ::flate2::read::DeflateDecoder::new(picture.content.as_slice()),
                    needed,
                )
            })
        }
        _other => None,
    }
}

/// `needed` bytes read out of `reader`, and no more: `None` when fewer arrived, since a frame
/// short of its own samples is not a page of pixels.
fn drained(reader: impl Read, needed: usize) -> Option<Vec<u8>> {
    let mut samples: Vec<u8> = Vec::new();
    let mut bounded = reader.take(needed as u64);
    bounded.read_to_end(&mut samples).ok()?;
    (samples.len() == needed).then_some(samples)
}

/// How many samples one pixel of the picture `dict` describes carries, for the colour spaces
/// whose samples stand on their own.
///
/// An INDEXED space's samples are positions in a palette the document carries, and a space
/// named through a reference or a function is one whose samples say nothing without it, so
/// neither is read here.
fn components(dict: &Dictionary) -> Option<usize> {
    let Ok(Object::Name(space)) = dict.get(b"ColorSpace") else {
        return None;
    };
    match space.as_slice() {
        b"DeviceGray" | b"CalGray" | b"G" => Some(1),
        b"DeviceRGB" | b"CalRGB" | b"RGB" => Some(3),
        b"DeviceCMYK" | b"CMYK" => Some(4),
        _other => None,
    }
}

/// The pictures the page `page_id` draws: the `/XObject`s of its own resources whose
/// `/Subtype` is `/Image`, in the order the resources name them.
fn pictures_of(document: &Document, page_id: ObjectId) -> Vec<&Stream> {
    let Some(resources) = resources_of(document, page_id) else {
        return Vec::new();
    };
    let Some(Object::Dictionary(objects)) = resolved(document, resources.get(b"XObject").ok())
    else {
        return Vec::new();
    };
    objects
        .iter()
        .filter_map(|(_name, object)| match resolved(document, Some(object)) {
            Some(Object::Stream(stream)) => Some(stream),
            _other => None,
        })
        .filter(|stream| {
            matches!(stream.dict.get(b"Subtype"), Ok(Object::Name(name)) if name == b"Image")
        })
        .collect()
}

/// The resources in force on the page `page_id`: its own `/Resources`, or the nearest its
/// `/Parent` chain carries, which is where a page tree states the resources its pages share.
fn resources_of(document: &Document, page_id: ObjectId) -> Option<&Dictionary> {
    let mut node = document.get_dictionary(page_id).ok()?;
    for _ in 0..MAX_INHERITANCE {
        if let Some(Object::Dictionary(resources)) = resolved(document, node.get(b"Resources").ok())
        {
            return Some(resources);
        }
        match resolved(document, node.get(b"Parent").ok()) {
            Some(Object::Dictionary(parent)) => node = parent,
            _other => return None,
        }
    }
    None
}

/// `object` itself, or the object it refers to.
fn resolved<'a>(document: &'a Document, object: Option<&'a Object>) -> Option<&'a Object> {
    match object? {
        Object::Reference(id) => document.get_object(*id).ok(),
        other => Some(other),
    }
}
