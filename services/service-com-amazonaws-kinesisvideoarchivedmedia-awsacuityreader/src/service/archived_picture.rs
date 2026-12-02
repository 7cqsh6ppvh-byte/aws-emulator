// SPDX-License-Identifier: CC0-1.0

//! The PICTURE one archived fragment shows at an instant of its own playback: the
//! frame of its video track that is on display there, decoded into the red-green-blue
//! samples an image is generated from.
//!
//! Kinesis Video Streams archives every fragment as a Matroska document carrying coded
//! H.264 video, so the frame an image is generated from is not the stored bytes
//! themselves — it is a coded picture INSIDE them. The container is read by the one
//! reader this plane has ([`super`]) and the coded picture is decoded by the maintained
//! H.264 codec, in this process, bounded by a step budget and the frame ceiling the
//! caller states.
//!
//! It lives beside the container reader rather than inside one operation because what a
//! fragment's media CARRIES is a property of the archive, not of the reader: the clip and
//! the playback plane carry those coded pictures through to a player, and `GetImages` is
//! the reader that has to decode one.

// `YUVSource` is what states a decoded picture's geometry.
use ::openh264::formats::YUVSource;
use ::service_common::h264_mp4;

use super::{is_delimited, read_codec_private, read_fragment, ArchivedFrame, DecoderConfiguration};

/// How many coded pictures ONE image is decoded through at most: the step budget of that
/// decode, so the work one sampled instant can ask for is bounded whatever a producer
/// archived. A picture is decoded from the random-access point that opens it, and a
/// fragment carrying more frames than this between that point and the instant asked for
/// is decoded from inside the budget instead.
const MAX_DECODED_FRAMES: usize = 600;

/// How many bytes one pixel of a decoded picture is held in: its red, green and blue
/// samples.
const BYTES_PER_PIXEL: u64 = 3;

/// The ceilings one picture is decoded under, which belong to the READER asking for it:
/// the archived bytes are whatever a producer ingested, so what they may expand into is
/// bounded by the budget the operation generating an image already states.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PictureBudget {
    /// The largest side one decoded picture may have, in pixels.
    pub(crate) max_side: u32,
    /// The most pixels one decoded picture may hold.
    pub(crate) max_pixels: u64,
}

/// The picture `media` shows `offset_millis` into its own playback, or `None` when those
/// bytes carry no coded picture this emulator can read.
///
/// `offset_millis` is measured from the fragment's own start — the instant an image was
/// asked for, less the timestamp the archive stamped the fragment at — so the picture is
/// the one a player would have on display there: the last frame of the video track shown
/// at or before that offset. An offset before the fragment's first frame shows that first
/// frame.
pub(crate) fn picture_at(
    media: &[u8],
    offset_millis: i64,
    budget: PictureBudget,
) -> Option<::image::DynamicImage> {
    let read = read_fragment(media).ok()?;
    // The codec this decoder reads is H.264, so a fragment of the producer's other
    // documented codec carries no picture THIS reader can decode — which is the
    // caller's "no image could be generated from this media" rather than a
    // requirement on the media.
    let DecoderConfiguration::Avc(record) =
        read_codec_private(&read.track, read.codec).ok()?
    else {
        return None;
    };
    let shown = shown_frame(&read.frames, offset_millis)?;

    // The frames the decode may walk: the one on display and, before it, at most the step
    // budget of them — the frames it could be coded against. Bounded twice over, so no
    // archived fragment can make one image's decode grow without limit: by that budget,
    // and by the ceilings the store already puts on the media one fragment holds.
    let first = shown.saturating_sub(MAX_DECODED_FRAMES.saturating_sub(1));
    let frames = read.frames.get(first..=shown)?;
    // The frame ON DISPLAY has to frame its own bytes, because it is the picture the
    // instant asked for: a fragment whose shown frame does not is a fragment carrying no
    // frame for that instant, never an earlier picture served in its place. The frames
    // BEFORE it are only references, so one of those that does not frame its bytes is left
    // out of the walk and the pictures that do not depend on it still decode.
    let (shown_frame_bytes, references) = frames.split_last()?;
    let mut walk: Vec<Vec<u8>> = references
        .iter()
        .filter_map(|frame| annex_b_frame(frame, record.length_size))
        .collect();
    walk.push(annex_b_frame(shown_frame_bytes, record.length_size)?);
    // Decoding STARTS at the picture that opens the one asked for, because a predicted
    // picture is only the producer's picture when the pictures it refers to were decoded
    // first.
    let opened = opened_at(&walk);

    // The parameter sets the track declares live in its codec private data rather than in
    // a frame, so every packet handed to the decoder carries them.
    let parameter_sets = h264_mp4::annex_b_parameter_sets(&[
        record.seq_param_set.clone(),
        record.pic_param_set.clone(),
    ]);
    let mut decoder = ::openh264::decoder::Decoder::with_api_config(
        ::openh264::OpenH264API::from_source(),
        ::openh264::decoder::DecoderConfig::new(),
    )
    .ok()?;

    // ONE decoder for the whole walk, so the picture asked for is decoded against the
    // pictures it was coded against, exactly as the archived media itself was.
    let mut latest: Option<(u32, u32, Vec<u8>)> = None;
    for frame in walk.get(opened..)? {
        let mut packet = parameter_sets.clone();
        packet.extend_from_slice(frame);
        let Ok(Some(picture)) = decoder.decode(&packet) else {
            // A frame that yielded no picture leaves the previous one on display.
            continue;
        };
        // A picture past the budget is no image at all, rather than the picture before
        // it: the instant asked for is covered by media this emulator will not draw.
        latest = Some(drawn(&picture, budget)?);
    }

    let (width, height, rgb) = latest?;
    Some(::image::DynamicImage::ImageRgb8(
        ::image::RgbImage::from_raw(width, height, rgb)?,
    ))
}

/// Which frame of the video track is on display `offset_millis` into the fragment: the
/// one with the LATEST offset at or before it, and the first frame for an offset before
/// all of them.
///
/// Read on the offsets rather than on the stored order, because a producer archives its
/// frames in the order they are DECODED, which is the order they are shown in only for
/// coded video carrying no reordered picture.
///
/// `None` only for a track that carries no frame at all.
fn shown_frame(frames: &[ArchivedFrame], offset_millis: i64) -> Option<usize> {
    if frames.is_empty() {
        return None;
    }
    let shown = frames
        .iter()
        .enumerate()
        .filter(|(_, frame)| frame.offset_millis <= offset_millis)
        .max_by_key(|(_, frame)| frame.offset_millis)
        .map(|(position, _)| position);
    Some(shown.unwrap_or(0))
}

/// Where in `walk` the decode starts: the LAST frame carrying a refresh picture — the unit
/// a decoder may start at (ISO/IEC 14496-10) — and the first frame of the walk when none
/// of them does.
///
/// The frames' OWN units decide this rather than the container's keyframe flag: the flag
/// is written by whatever produced the fragment, while the unit type is what a decoder
/// acts on.
fn opened_at(walk: &[Vec<u8>]) -> usize {
    walk.iter()
        .enumerate()
        .filter(|(_, frame)| {
            h264_mp4::annex_b_units(frame)
                .iter()
                .any(|unit| unit.kind == h264_mp4::IDR_PICTURE)
        })
        .map(|(position, _)| position)
        .next_back()
        .unwrap_or(0)
}

/// One archived frame as the Annex B byte stream a decoder reads, or `None` when its own
/// length fields do not frame its bytes.
///
/// A Kinesis Video Streams producer writes its frames in the length-prefixed framing the
/// track's configuration record states; one that wrote them DELIMITED instead already
/// carries that byte stream, so those bytes are read as they are. The same reading of a
/// block's framing as the one the clip is muxed from ([`super::avcc_sample`]).
fn annex_b_frame(frame: &ArchivedFrame, length_size: usize) -> Option<Vec<u8>> {
    if is_delimited(&frame.bytes) {
        return Some(frame.bytes.clone());
    }
    let mut stream = Vec::new();
    h264_mp4::annex_b_from_avcc(&frame.bytes, length_size, &mut stream).then_some(stream)
}

/// One decoded picture as the red-green-blue samples an image is generated from, or `None`
/// for a picture past the budget the reader stated.
///
/// The geometry is the CODEC's own, so the ceiling is applied to it here: every buffer
/// sized from a decoded picture is bounded before it is allocated.
fn drawn(
    picture: &::openh264::decoder::DecodedYUV<'_>,
    budget: PictureBudget,
) -> Option<(u32, u32, Vec<u8>)> {
    let (width, height) = picture.dimensions();
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return None;
    };
    if width == 0 || height == 0 || width > budget.max_side || height > budget.max_side {
        return None;
    }
    let pixels = u64::from(width).saturating_mul(u64::from(height));
    if pixels > budget.max_pixels {
        return None;
    }
    let bytes = usize::try_from(pixels.saturating_mul(BYTES_PER_PIXEL)).ok()?;
    let mut rgb = ::std::vec![0u8; bytes];
    picture.write_rgb8(&mut rgb);
    Some((width, height, rgb))
}

#[cfg(test)]
mod tests {
    use super::{annex_b_frame, opened_at, shown_frame};
    use crate::service::archived_container::ArchivedFrame;

    /// One frame shown at `offset_millis`, carrying `bytes`.
    fn frame(offset_millis: i64, bytes: Vec<u8>) -> ArchivedFrame {
        ArchivedFrame {
            offset_millis,
            bytes,
            sync: true,
        }
    }

    /// One unit of `kind` as an Annex B byte stream carries it: the four-byte start code,
    /// the unit header, then a payload.
    fn unit(kind: u8) -> Vec<u8> {
        ::std::vec![0, 0, 0, 1, kind, 0x40, 0x41, 0x42]
    }

    /// RULE: the frame on display at an offset into a fragment is the one with the latest
    /// offset at or before it, and the first frame for an offset before any of them.
    ///
    /// The rows span both orders a producer may have archived its frames in: the order they
    /// are shown, and the order they are decoded, which differ for coded video carrying a
    /// reordered picture.
    #[test]
    fn the_frame_on_display_is_the_one_with_the_latest_offset_by_then() {
        let shown_order = [
            frame(0, unit(5)),
            frame(33, unit(1)),
            frame(66, unit(1)),
            frame(99, unit(1)),
        ];
        // The same four pictures as a producer archives them when the third is coded
        // against the fourth: decode order, in which the offsets do not ascend.
        let decode_order = [
            frame(0, unit(5)),
            frame(33, unit(1)),
            frame(99, unit(1)),
            frame(66, unit(1)),
        ];
        // (case, the frames as the fragment carries them, the offset into the fragment,
        // the frame on display)
        let rows: [(&str, &[ArchivedFrame], i64, Option<usize>); 11] = [
            ("before the first frame", &shown_order, -5, Some(0)),
            ("exactly the first frame", &shown_order, 0, Some(0)),
            ("between the first two", &shown_order, 20, Some(0)),
            ("exactly the second frame", &shown_order, 33, Some(1)),
            ("between the last two", &shown_order, 70, Some(2)),
            ("exactly the last frame", &shown_order, 99, Some(3)),
            ("past the last frame", &shown_order, 5_000, Some(3)),
            ("decode order, before the first", &decode_order, -5, Some(0)),
            ("decode order, on the reordered pair's first", &decode_order, 66, Some(3)),
            ("decode order, between the reordered pair", &decode_order, 80, Some(3)),
            ("decode order, past the last shown", &decode_order, 5_000, Some(2)),
        ];
        for (case, frames, offset, expected) in rows {
            let actual = shown_frame(frames, offset);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
        let empty: [ArchivedFrame; 0] = [];
        let actual = shown_frame(&empty, 0);
        assert_eq!(
            actual, None,
            "case \"a track with no frame\": expected None, got {actual:?}"
        );
    }

    /// RULE: the decode opens at the last refresh picture of the walk — the unit a decoder
    /// may start at — and at the walk's first frame when it carries none.
    #[test]
    fn the_decode_opens_at_the_last_refresh_picture() {
        let refresh = unit(5);
        let predicted = unit(1);
        // (case, the kinds the walk's frames carry, where the decode opens)
        let rows: [(&str, &[&Vec<u8>], usize); 5] = [
            ("one refresh picture alone", &[&refresh], 0),
            (
                "a refresh picture then predicted ones",
                &[&refresh, &predicted, &predicted],
                0,
            ),
            (
                "a later refresh picture",
                &[&refresh, &predicted, &refresh, &predicted],
                2,
            ),
            (
                "no refresh picture at all",
                &[&predicted, &predicted],
                0,
            ),
            (
                "a refresh picture at the end",
                &[&predicted, &refresh],
                1,
            ),
        ];
        for (case, kinds, expected) in rows {
            let walk: Vec<Vec<u8>> = kinds.iter().map(|bytes| (*bytes).clone()).collect();
            let actual = opened_at(&walk);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
    }

    /// One row of the framing table: a frame's bytes, the length-field width its track's
    /// record states, and the byte stream it reaches the decoder as.
    struct FramingCase {
        /// What this row is about.
        case: &'static str,
        /// The frame's own bytes, in whichever framing its producer wrote.
        bytes: Vec<u8>,
        /// The width of the length field the track's record states.
        length_size: usize,
        /// The delimited stream the decoder is handed, or `None` for a frame that
        /// reaches it not at all.
        expected: Option<Vec<u8>>,
    }

    /// RULE: a frame reaches the decoder as the delimited byte stream it reads, whichever
    /// framing the producer wrote it in; one whose length fields do not frame its own bytes
    /// reaches it not at all.
    #[test]
    fn a_frame_reaches_the_decoder_as_a_delimited_byte_stream() {
        let payload = [5u8, 0x40, 0x41];
        let mut length_prefixed = ::std::vec![0, 0, 0, 3];
        length_prefixed.extend_from_slice(&payload);
        let delimited = unit(5);
        let rows = [
            FramingCase {
                case: "the length-prefixed framing a producer writes",
                bytes: length_prefixed,
                length_size: 4,
                expected: Some([::std::vec![0, 0, 0, 1], payload.to_vec()].concat()),
            },
            FramingCase {
                case: "a frame already delimited by start codes",
                bytes: delimited.clone(),
                length_size: 4,
                expected: Some(delimited),
            },
            FramingCase {
                case: "a length field that overruns the frame",
                bytes: ::std::vec![0, 0, 0, 9, 5, 0x40],
                length_size: 4,
                expected: None,
            },
            FramingCase {
                case: "a frame shorter than its own length field",
                bytes: ::std::vec![0, 0],
                length_size: 4,
                expected: None,
            },
        ];
        for row in rows {
            let FramingCase {
                case,
                bytes,
                length_size,
                expected,
            } = row;
            let actual = annex_b_frame(&frame(0, bytes), length_size);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
