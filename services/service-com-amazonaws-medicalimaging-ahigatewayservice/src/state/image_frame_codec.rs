// SPDX-License-Identifier: CC0-1.0

//! The form an image frame's pixel data is STORED and SERVED in: a JPEG 2000 file.
//!
//! `GetImageFrame` hands a caller the frame as a JPEG 2000 file — a JP2 container whose
//! codestream carries the frame's samples — which is the container a DICOM client decodes
//! a frame of an image set with. An import therefore does not keep the raster a DICOM
//! instance carried: it ENCODES that raster once, with a maintained JPEG 2000 codec, and
//! stores the encoded file as the frame's payload, so what a read serves is the stored
//! bytes and the geometry a decoder reads out of them is the geometry the instance
//! declared.
//!
//! The geometry comes from the instance's own image pixel description — Columns, Rows,
//! Samples per Pixel and Bits Allocated ([`super::PixelDescription`]) — because those
//! attributes are what describe the raster the pixel data is: the codestream's image
//! size, its component count and its sample precision are read off them and nothing
//! else. The encode is REVERSIBLE, so the samples a decoder reads back are the samples
//! the instance carried.
//!
//! Pixel data whose bytes are not the raster the instance declares carries no geometry a
//! codestream could be written for, and is stored as it arrived: the service never writes
//! a codestream claiming a geometry its samples do not fill. The same holds for a raster
//! the codec does not carry back unchanged — an encode is kept only when DECODING it
//! returns the samples that went into it ([`encode_jpeg2000`]), so a read can never serve
//! a file whose samples differ from the ones the instance delivered.
//!
//! Nothing here is sized from a declared number: the geometry has to account for exactly
//! the bytes the frame holds before any sample is laid out, so what is allocated is
//! bounded by the pixel data itself.

use ::openjp2::{ColorSpace, CoreImage, EncodeParameters, Image};

use super::PixelDescription;

/// The 12-byte JP2 signature box every JPEG 2000 FILE opens with (ISO/IEC 15444-1, the
/// box length, the type `jP  ` and the signature `0d0a870a`) — the bytes a decoder
/// recognises a JP2 file by, and what [`is_jpeg2000_file`] tests a stored frame against.
pub const JP2_SIGNATURE_BOX: [u8; 12] = [
    0x00, 0x00, 0x00, 0x0c, 0x6a, 0x50, 0x20, 0x20, 0x0d, 0x0a, 0x87, 0x0a,
];

/// The sample widths a raster is laid out in, as DICOM's Bits Allocated spells them: one
/// byte per sample, or two little-endian bytes per sample. Pixel data declaring any other
/// width is not laid out at all rather than laid out wrongly — the rule
/// [`super::PixelDescription::frame_metadata`] measures a sample range by.
const SUPPORTED_BITS_ALLOCATED: [u32; 2] = [8, 16];

/// How many components one codestream this service writes carries at most: the Samples
/// per Pixel of a colour raster with an alpha channel, which is the widest layout DICOM's
/// photometric interpretations give one frame without a palette.
const MAX_SAMPLES_PER_PIXEL: u32 = 4;

/// Whether `payload` is a JPEG 2000 file — it opens with [`JP2_SIGNATURE_BOX`].
pub fn is_jpeg2000_file(payload: &[u8]) -> bool {
    payload.starts_with(&JP2_SIGNATURE_BOX)
}

/// The bytes one image frame is STORED as: `pixel_data` encoded as a JPEG 2000 file under
/// the image pixel description `description`, or those bytes themselves when the
/// description does not describe the raster they hold.
///
/// The one place the stored form of a frame is decided, so an import, a copy and a read
/// cannot disagree about what an image set holds.
pub fn frame_payload(description: &PixelDescription, pixel_data: Vec<u8>) -> Vec<u8> {
    match encode_jpeg2000(description, &pixel_data) {
        Some(encoded) => encoded,
        None => pixel_data,
    }
}

/// `pixel_data` as a JPEG 2000 file, or `None` when `description` does not describe the
/// raster those bytes are — in which case there is no geometry to write a codestream with
/// — or when the file that was written does not decode back to those very samples.
///
/// The round trip is the test the encode has to pass: a frame is content a client decodes,
/// so a file whose samples a decoder reads back differently is not this frame, and the
/// bytes as they arrived are what the service holds instead.
fn encode_jpeg2000(description: &PixelDescription, pixel_data: &[u8]) -> Option<Vec<u8>> {
    let columns = description.columns?;
    let rows = description.rows?;
    let samples_per_pixel = description.samples_per_pixel.unwrap_or(1);
    let bits_allocated = description.bits_allocated?;
    if columns == 0
        || rows == 0
        || samples_per_pixel == 0
        || samples_per_pixel > MAX_SAMPLES_PER_PIXEL
        || !SUPPORTED_BITS_ALLOCATED.contains(&bits_allocated)
    {
        return None;
    }
    let bytes_per_sample = usize::try_from(bits_allocated / 8).ok()?;
    let samples_per_pixel_count = usize::try_from(samples_per_pixel).ok()?;
    let samples = usize::try_from(columns)
        .ok()?
        .checked_mul(usize::try_from(rows).ok()?)?
        .checked_mul(samples_per_pixel_count)?;
    // The bytes have to BE the raster the description declares: a frame of another size
    // carries no raster this geometry can be written for.
    if samples.checked_mul(bytes_per_sample)? != pixel_data.len() {
        return None;
    }
    let signed = description.pixel_representation == Some(1);

    let mut core = CoreImage::new();
    // The image's own grid: one sample per pixel of the declared raster, with its origin
    // at the grid's origin, so Xsiz - XOsiz is Columns and Ysiz - YOsiz is Rows.
    core.x0 = 0;
    core.y0 = 0;
    core.x1 = columns;
    core.y1 = rows;
    // DICOM's Samples per Pixel is the codestream's component count, and the colour space
    // follows from it: one sample per pixel is a greyscale raster, three or more are the
    // colour channels of an RGB one.
    core.color_space = if samples_per_pixel >= 3 {
        ColorSpace::Srgb
    } else {
        ColorSpace::Gray
    };
    if !core.alloc_comps(samples_per_pixel) {
        return None;
    }
    // Each component's samples, kept beside the image so the file written below can be
    // checked against them.
    let planes: Vec<Vec<i32>> = (0..samples_per_pixel_count)
        .map(|index| {
            interleaved_component(
                pixel_data,
                index,
                samples_per_pixel_count,
                bytes_per_sample,
                signed,
            )
        })
        .collect();
    {
        let components = core.comps_mut()?;
        for (component, plane) in components.iter_mut().zip(&planes) {
            component.dx = 1;
            component.dy = 1;
            component.x0 = 0;
            component.y0 = 0;
            component.w = columns;
            component.h = rows;
            // The sample precision and signedness the instance declares, so a decoder
            // reads the samples back at the width they were stored at.
            component.prec = bits_allocated;
            component.sgnd = u32::from(signed);
            component.data = plane.clone();
        }
    }
    // A JP2 FILE, not a bare codestream: the container is what a DICOM client hands to a
    // JPEG 2000 decoder, so the signature box, the file-type box and the header boxes are
    // written around the codestream the samples are coded into.
    let encoded = Image::from_core_image(core)
        .encode_jp2(EncodeParameters::new().num_resolutions(resolution_levels(columns, rows)))
        .ok()?;
    carries_samples(&encoded, &planes).then_some(encoded)
}

/// Whether the JPEG 2000 file `encoded` decodes back to the samples `planes` holds, one
/// plane per component.
fn carries_samples(encoded: &[u8], planes: &[Vec<i32>]) -> bool {
    let Ok(decoded) = Image::from_bytes(encoded) else {
        return false;
    };
    let components = decoded.components();
    components.len() == planes.len()
        && components
            .iter()
            .zip(planes)
            .all(|(component, plane)| component.data == *plane)
}

/// How many RESOLUTION levels a codestream over a `columns` x `rows` raster carries.
///
/// Each level halves the raster, so a level only exists while both sides still hold a
/// sample: the count is one plus how many times the shorter side can be halved, capped at
/// [`MAX_RESOLUTION_LEVELS`]. A count past that is not a choice but an error — a codestream
/// cannot carry a resolution its tile has no samples for — which is why the geometry
/// decides it rather than a constant.
fn resolution_levels(columns: u32, rows: u32) -> u32 {
    let shorter = columns.min(rows).max(1);
    (shorter.ilog2() + 1).min(MAX_RESOLUTION_LEVELS)
}

/// The most resolution levels a codestream this service writes carries — the default of
/// the codec it is written with, which a raster large enough to carry them all gets.
const MAX_RESOLUTION_LEVELS: u32 = 6;

/// One component's samples, read out of the interleaved raster `pixel_data` holds.
///
/// DICOM writes a colour raster sample-interleaved by pixel (R, G, B, R, G, B, …), and a
/// multi-byte sample little-endian, in every transfer syntax this service reads pixel data
/// from — so a component's samples are every `samples_per_pixel`-th sample of the raster,
/// read at that width and sign.
fn interleaved_component(
    pixel_data: &[u8],
    component: usize,
    samples_per_pixel: usize,
    bytes_per_sample: usize,
    signed: bool,
) -> Vec<i32> {
    pixel_data
        .chunks_exact(bytes_per_sample)
        .skip(component)
        .step_by(samples_per_pixel)
        .map(|sample| match (sample, signed) {
            ([low], false) => i32::from(*low),
            ([low], true) => i32::from(i8::from_le_bytes([*low])),
            ([low, high], false) => i32::from(u16::from_le_bytes([*low, *high])),
            ([low, high], true) => i32::from(i16::from_le_bytes([*low, *high])),
            // Unreachable: the chunk width is `bytes_per_sample`, which is one of
            // [`SUPPORTED_BITS_ALLOCATED`] bytes, so every chunk matched above.
            _ => 0,
        })
        .collect()
}
