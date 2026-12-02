// SPDX-License-Identifier: CC0-1.0

//! The ONE seam between an H.265 (HEVC) track and the MP4 file that carries it, for
//! every service that serves HEVC video out of this process.
//!
//! An HEVC track declares its decoder in ONE record — the
//! `HEVCDecoderConfigurationRecord` of ISO/IEC 14496-15 §8.3.3.1 — which is exactly the
//! bytes a Matroska track carries as its `CodecPrivate` and exactly the payload an MP4
//! sample entry carries in its `hvcC` box. So nothing here re-encodes a parameter set:
//! what this module does is
//!
//! * READ the record ([`read_record`]), for the three things a writer and a playlist need
//!   from it — the width of the length field framing a sample's units, the parameter sets
//!   a decoder is set up from, and the profile, tier and level an RFC 6381 codec
//!   identifier states ([`HevcRecord::codec_identifier`]);
//! * WRITE the file around a track's samples ([`mux_hevc`], [`mux_hevc_init`]) through the
//!   same maintained MP4 writer the AVC seam uses ([`crate::h264_mp4`]), with the track's
//!   own record carried into the `hvcC` box of the written sample entry, so a player sets
//!   its decoder up from what the producer declared rather than from a placeholder.
//!
//! The sample framing itself is codec-independent — a sample is its units, each prefixed
//! by its length — so [`crate::h264_mp4::Sample`] and [`crate::h264_mp4::TimedSample`]
//! are what a track's samples are handed over as, and [`length_prefixed_sample`] is the
//! one re-framing of a frame whose unit TYPES this module deliberately does not read.

use ::std::io::Cursor;

use crate::h264_mp4::{Sample, TimedSample};

/// How many bytes of the record precede its array of parameter-set units: the
/// configuration version, the profile, tier and level fields, the geometry and frame-rate
/// fields, and the count of arrays (ISO/IEC 14496-15 §8.3.3.1).
const RECORD_HEADER_BYTES: usize = 23;

/// Where the record states its `general_profile_space`, `general_tier_flag` and
/// `general_profile_idc`: the byte after the configuration version.
const PROFILE_BYTE: usize = 1;

/// Where the four bytes of `general_profile_compatibility_flags` start.
const COMPATIBILITY_FLAGS_AT: usize = 2;

/// Where the 48 bits of `general_constraint_indicator_flags` start, which run up to the
/// level byte.
const CONSTRAINT_FLAGS_AT: usize = 6;

/// Where the record states `general_level_idc`, after the 48 bits of constraint
/// indicator flags.
const LEVEL_BYTE: usize = 12;

/// Where it states `lengthSizeMinusOne`, in the low two bits of the byte before the array
/// count.
const LENGTH_SIZE_BYTE: usize = 21;

/// Where it states `numOfArrays`.
const ARRAY_COUNT_BYTE: usize = 22;

/// The `nal_unit_type` of a video parameter set (ISO/IEC 23008-2 table 7-1), one of the
/// three kinds of parameter set the record's arrays carry.
const VIDEO_PARAMETER_SET: u8 = 32;

/// The `nal_unit_type` of a sequence parameter set.
const SEQUENCE_PARAMETER_SET: u8 = 33;

/// The `nal_unit_type` of a picture parameter set.
const PICTURE_PARAMETER_SET: u8 = 34;

/// The configuration version every record of this form states.
const CONFIGURATION_VERSION: u8 = 1;

/// The four-byte length field the written track frames its samples with, which is what
/// [`length_prefixed_sample`] re-frames a frame into.
const WRITTEN_LENGTH_SIZE: usize = 4;

/// The `HEVCDecoderConfigurationRecord` an HEVC track declares, as the pieces a writer and
/// a playlist read out of it.
#[derive(Debug, Clone)]
pub struct HevcRecord {
    /// The record's own bytes, which are the payload of the written `hvcC` box.
    pub bytes: Vec<u8>,
    /// How wide the length field framing one unit of a sample is, in bytes:
    /// `lengthSizeMinusOne` plus one.
    pub length_size: usize,
    /// The parameter sets its arrays carry, in the order the record states them: what a
    /// decoder handed the byte stream of this track is set up from.
    pub parameter_sets: Vec<Vec<u8>>,
}

impl HevcRecord {
    /// The record as the WRITTEN track's `hvcC` box states it: these bytes, with
    /// `lengthSizeMinusOne` set to the width the written samples are framed with.
    ///
    /// Everything a decoder is set up from — the profile, tier and level, and the
    /// parameter sets — is the producer's own and is carried through untouched. The
    /// ONE field that is not is the framing width, because the samples themselves
    /// are re-framed on the way into the file ([`length_prefixed_sample`]), and a
    /// file whose sample entry declares one width while its samples carry another
    /// is a file no player can read. The same invariant the AVC seam keeps, where
    /// the writer regenerates `avcC` for the width it wrote.
    #[must_use]
    pub fn as_written(&self) -> Vec<u8> {
        let mut bytes = self.bytes.clone();
        if let Some(field) = bytes.get_mut(LENGTH_SIZE_BYTE) {
            let stated = u8::try_from(WRITTEN_LENGTH_SIZE - 1).unwrap_or(0b11);
            *field = (*field & !0b11) | (stated & 0b11);
        }
        bytes
    }

    /// The codec identifier a playlist or manifest names this track by, as ISO/IEC
    /// 14496-15 Annex E (RFC 6381 §3.3) spells one for HEVC: `hvc1`, the profile space
    /// and profile, the compatibility flags, the tier and level, then the constraint
    /// indicator bytes — every field read out of this record.
    ///
    /// Two spellings the annex fixes and a player checks: the compatibility flags are
    /// written with their BITS REVERSED (so the field a record states as `0x60000000`
    /// prints `6`), and a trailing run of zero constraint bytes is left out, which is
    /// why a record constraining nothing ends at its level (`hvc1.1.6.L93`).
    #[must_use]
    pub fn codec_identifier(&self) -> String {
        let byte = |at: usize| self.bytes.get(at).copied().unwrap_or_default();
        let profile = byte(PROFILE_BYTE);
        let space = match (profile >> 6) & 0b11 {
            0 => "",
            1 => "A",
            2 => "B",
            _ => "C",
        };
        let tier = match (profile >> 5) & 1 {
            0 => 'L',
            _ => 'H',
        };
        let compatibility = self
            .bytes
            .get(COMPATIBILITY_FLAGS_AT..COMPATIBILITY_FLAGS_AT + 4)
            .map_or(0u32, |bytes| {
                bytes
                    .iter()
                    .fold(0u32, |value, byte| (value << 8) | u32::from(*byte))
            })
            .reverse_bits();
        let mut codec = format!(
            "hvc1.{space}{profile_idc}.{compatibility:x}.{tier}{level}",
            profile_idc = profile & 0b1_1111,
            level = byte(LEVEL_BYTE),
        );
        // The constraint indicator bytes, most significant first, with the trailing zero
        // run omitted: a record that constrains nothing names none of them.
        let constraints: Vec<u8> = (CONSTRAINT_FLAGS_AT..LEVEL_BYTE).map(byte).collect();
        let stated = constraints
            .iter()
            .rposition(|byte| *byte != 0)
            .map_or(0, |last| last + 1);
        for byte in constraints.get(..stated).unwrap_or_default() {
            codec.push_str(&format!(".{byte:x}"));
        }
        codec
    }
}

/// `bytes` read as an `HEVCDecoderConfigurationRecord`, or `None` when they are not one.
///
/// The layout is ISO/IEC 14496-15 §8.3.3.1's, and every field this reads is one a writer
/// or a playlist needs: the record is carried into the written file whole, so the read is
/// a VALIDATION of it — a record whose arrays do not frame their own units, or that
/// carries no parameter set for a decoder to start from, is not a record a track can be
/// declared from.
#[must_use]
pub fn read_record(bytes: &[u8]) -> Option<HevcRecord> {
    if bytes.len() < RECORD_HEADER_BYTES || bytes.first() != Some(&CONFIGURATION_VERSION) {
        return None;
    }
    let length_size = usize::from(bytes.get(LENGTH_SIZE_BYTE)? & 0b11) + 1;
    let arrays = usize::from(*bytes.get(ARRAY_COUNT_BYTE)?);
    let mut parameter_sets: Vec<Vec<u8>> = Vec::new();
    let mut at = RECORD_HEADER_BYTES;
    for _ in 0..arrays {
        let kind = bytes.get(at)? & 0b11_1111;
        let count = usize::from(u16::from_be_bytes([
            *bytes.get(at + 1)?,
            *bytes.get(at + 2)?,
        ]));
        at += 3;
        for _ in 0..count {
            let length = usize::from(u16::from_be_bytes([
                *bytes.get(at)?,
                *bytes.get(at + 1)?,
            ]));
            at += 2;
            let unit = bytes.get(at..at.checked_add(length)?)?;
            at += length;
            if unit.is_empty() {
                return None;
            }
            if matches!(
                kind,
                VIDEO_PARAMETER_SET | SEQUENCE_PARAMETER_SET | PICTURE_PARAMETER_SET
            ) {
                parameter_sets.push(unit.to_vec());
            }
        }
    }
    // A record a decoder cannot be set up from declares this track's video not at all:
    // every HEVC stream is decoded against a sequence parameter set.
    if parameter_sets.is_empty() {
        return None;
    }
    Some(HevcRecord {
        bytes: bytes.to_vec(),
        length_size,
        parameter_sets,
    })
}

/// The ONE video track a [`mux_hevc`] file carries: the geometry it states, the record its
/// samples are decoded against, and the clock its sample times are counted in.
#[derive(Debug, Clone)]
pub struct HevcTrack {
    /// The VISIBLE width the file states, in pixels.
    pub width: u16,
    /// The VISIBLE height the file states, in pixels.
    pub height: u16,
    /// How many units of time one second holds, which every sample's duration is counted
    /// in.
    pub timescale: u32,
    /// The record the written sample entry declares the decoder with.
    pub record: HevcRecord,
}

/// Write `samples` into an MP4 file carrying one HEVC video track.
///
/// `Err` carries what the writer refused, for the caller to report: a file that could not
/// be written is reported as a failure rather than as bytes that are not a container.
pub fn mux_hevc(track: &HevcTrack, samples: &[TimedSample]) -> Result<Vec<u8>, String> {
    if samples.is_empty() {
        return Err("the encoded stream carries no coded picture".to_string());
    }
    written_mp4(track, samples)
}

/// Write the INITIALIZATION of `track`: the same file [`mux_hevc`] writes, carrying the
/// track's declaration — the record a player's decoder is set up from — and NO media.
pub fn mux_hevc_init(track: &HevcTrack) -> Result<Vec<u8>, String> {
    written_mp4(track, &[])
}

/// One archived frame in the length-prefixed framing an MP4 track carries its samples in,
/// re-framed but never re-typed.
///
/// `length_size` is the width of the length field the track's own record states. A frame a
/// producer wrote as the Annex B byte stream (the start codes, which is what the NAL
/// adaptation flags adapt) is re-framed into length fields, and one already framed by
/// length fields of another width is re-framed to the width the written track states; a
/// frame whose length fields do not frame its own bytes is carried through as it is, which
/// is the one thing a caller holding bytes it cannot read can honestly write.
///
/// Nothing here reads a unit's TYPE: which units of an HEVC stream open a picture is the
/// codec's business, so `sync` is the caller's statement about the frame (a container's own
/// keyframe flag), not a guess made from its bytes.
#[must_use]
pub fn length_prefixed_sample(bytes: &[u8], length_size: usize, sync: bool) -> Sample {
    // The frame as it stands, which is what a frame already framed the way the written
    // track frames its samples reaches it as — and what one whose own length fields do
    // not frame its bytes is carried through as, since there is nothing to re-frame.
    let carried = || Sample {
        bytes: bytes.to_vec(),
        sync,
    };
    let mut stream = Vec::new();
    if crate::h264_mp4::is_annex_b(bytes) {
        stream.extend_from_slice(bytes);
    } else if length_size == WRITTEN_LENGTH_SIZE
        || !crate::h264_mp4::annex_b_from_avcc(bytes, length_size, &mut stream)
    {
        return carried();
    }
    let mut framed = Vec::new();
    for unit in crate::h264_mp4::annex_b_units(&stream) {
        let length = u32::try_from(unit.bytes.len()).unwrap_or(u32::MAX);
        framed.extend_from_slice(&length.to_be_bytes());
        framed.extend_from_slice(unit.bytes);
    }
    if framed.is_empty() {
        return carried();
    }
    Sample {
        bytes: framed,
        sync,
    }
}

/// The MP4 file carrying `track` and `samples`, written by the maintained writer and then
/// carrying the track's own decoder configuration record.
///
/// The writer states an HEVC sample entry from the geometry alone, so the record the
/// producer declared is written into that entry's `hvcC` box here
/// ([`with_decoder_configuration`]) — the box's payload IS the record (ISO/IEC 14496-15
/// §8.3.3.1), so nothing is composed for it. The result is read back through the same
/// maintained reader before it is returned: a file this write could not produce is
/// reported rather than served.
fn written_mp4(track: &HevcTrack, samples: &[TimedSample]) -> Result<Vec<u8>, String> {
    let config = ::mp4::Mp4Config {
        major_brand: ::mp4::FourCC::from(*b"isom"),
        minor_version: 512,
        compatible_brands: ::std::vec![
            ::mp4::FourCC::from(*b"isom"),
            ::mp4::FourCC::from(*b"iso2"),
            ::mp4::FourCC::from(*b"hvc1"),
            ::mp4::FourCC::from(*b"mp41"),
        ],
        timescale: track.timescale,
    };
    let mut writer = ::mp4::Mp4Writer::write_start(Cursor::new(Vec::new()), &config)
        .map_err(|error| format!("the MP4 writer could not be started: {error}"))?;
    let configured = ::mp4::TrackConfig {
        track_type: ::mp4::TrackType::Video,
        timescale: track.timescale,
        language: "und".to_string(),
        media_conf: ::mp4::MediaConfig::HevcConfig(::mp4::HevcConfig {
            width: track.width,
            height: track.height,
        }),
    };
    writer
        .add_track(&configured)
        .map_err(|error| format!("the MP4 writer refused the video track: {error}"))?;
    let mut start_time = 0u64;
    for timed in samples {
        writer
            .write_sample(
                1,
                &::mp4::Mp4Sample {
                    start_time,
                    duration: timed.duration,
                    rendering_offset: 0,
                    is_sync: timed.sample.sync,
                    bytes: ::bytes::Bytes::from(timed.sample.bytes.clone()),
                },
            )
            .map_err(|error| format!("a sample could not be written: {error}"))?;
        start_time = start_time.saturating_add(u64::from(timed.duration));
    }
    writer
        .write_end()
        .map_err(|error| format!("the MP4 file could not be finished: {error}"))?;
    let written = with_decoder_configuration(writer.into_writer().into_inner(), &track.record)
        .ok_or_else(|| "the written file declares no HEVC sample entry".to_string())?;
    let size = u64::try_from(written.len())
        .map_err(|_| "the written file is larger than a container may be".to_string())?;
    ::mp4::Mp4Reader::read_header(Cursor::new(written.as_slice()), size)
        .map_err(|error| format!("the written MP4 file does not read back: {error}"))?;
    Ok(written)
}

/// `file` with `record` written into the `hvcC` box of its HEVC sample entry, or `None`
/// when it carries no such entry.
///
/// The box's payload is the record itself, so the write is a SPLICE: the payload is
/// replaced by [`HevcRecord::as_written`] — the producer's record, stating the framing
/// width the written samples really carry — and every box that contains it grows by the
/// difference. Nothing else in the file moves: the sample entry lives in the `moov` atom,
/// which this writer writes after the media it indexes, so no chunk offset the file states
/// changes.
fn with_decoder_configuration(mut file: Vec<u8>, record: &HevcRecord) -> Option<Vec<u8>> {
    // The containers on the way down to the sample entry, each the sole child of this
    // writer's output that this read follows, with the bytes of its own that precede its
    // children: a sample-description box states a version, flags and an entry count, and
    // a visual sample entry states the geometry fields of ISO/IEC 14496-12 §12.1.3.
    let path: [(&[&[u8; 4]], usize); 8] = [
        (&[b"moov"], 0),
        (&[b"trak"], 0),
        (&[b"mdia"], 0),
        (&[b"minf"], 0),
        (&[b"stbl"], 0),
        (&[b"stsd"], SAMPLE_DESCRIPTION_HEADER_BYTES),
        (HEVC_SAMPLE_ENTRIES, VISUAL_SAMPLE_ENTRY_BYTES),
        (&[b"hvcC"], 0),
    ];
    let mut containers: Vec<usize> = Vec::with_capacity(path.len());
    let mut range = (0usize, file.len());
    for (kinds, header) in path {
        let (at, content, end) = kinds
            .iter()
            .find_map(|kind| child_box(&file, range, kind))?;
        containers.push(at);
        range = (content.checked_add(header)?, end);
    }
    // The last entry of the walk is the `hvcC` box itself; its payload is what the record
    // replaces.
    let payload = range;
    let declared = record.as_written();
    let carried = i64::try_from(declared.len()).ok()?;
    let grown = carried.checked_sub(i64::try_from(payload.1 - payload.0).ok()?)?;
    file.splice(payload.0..payload.1, declared);
    for at in containers {
        let stated = u32::from_be_bytes(file.get(at..at + 4)?.try_into().ok()?);
        let resized = u32::try_from(i64::from(stated).checked_add(grown)?).ok()?;
        file.get_mut(at..at + 4)?.copy_from_slice(&resized.to_be_bytes());
    }
    Some(file)
}

/// The sample-entry box types an HEVC track may be declared with (ISO/IEC 14496-15
/// §8.4.1): `hvc1`, whose parameter sets live in the record alone, and `hev1`, which also
/// admits them in the samples. Both carry the same `hvcC` box, so both are followed.
const HEVC_SAMPLE_ENTRIES: &[&[u8; 4]] = &[b"hvc1", b"hev1"];

/// How many bytes of a sample-description box precede its entries: a version, flags and
/// the entry count (ISO/IEC 14496-12 §8.5.2).
const SAMPLE_DESCRIPTION_HEADER_BYTES: usize = 8;

/// How many bytes of a visual sample entry precede its child boxes: the data-reference
/// fields, the geometry, the resolutions, the frame count, the compressor name and the
/// depth (ISO/IEC 14496-12 §12.1.3).
const VISUAL_SAMPLE_ENTRY_BYTES: usize = 78;

/// The child box of `kind` directly inside the span `range` of `file`, as
/// `(where the box starts, where its payload starts, where it ends)`.
///
/// A box states its own size in the four bytes that open it and its type in the four that
/// follow (ISO/IEC 14496-12 §4.2); the extended 64-bit size is not one this writer
/// produces, so a box stating it is not followed.
fn child_box(file: &[u8], range: (usize, usize), kind: &[u8; 4]) -> Option<(usize, usize, usize)> {
    let (mut at, end) = range;
    while at + 8 <= end {
        let size = usize::try_from(u32::from_be_bytes(
            file.get(at..at + 4)?.try_into().ok()?,
        ))
        .ok()?;
        if size < 8 || at + size > end {
            return None;
        }
        if file.get(at + 4..at + 8)? == kind {
            return Some((at, at + 8, at + size));
        }
        at += size;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One parameter set of `kind`, `length` bytes long: the two-byte unit header the type
    /// lives in, then a payload.
    fn parameter_set(kind: u8, length: usize) -> Vec<u8> {
        let mut unit = ::std::vec![kind << 1, 1];
        unit.extend(::std::iter::repeat_n(0x42, length));
        unit
    }

    /// An `HEVCDecoderConfigurationRecord` declaring `sets`, with `length_size` framing the
    /// units of a sample — the layout ISO/IEC 14496-15 §8.3.3.1 fixes.
    fn record_of(sets: &[(u8, Vec<u8>)], length_size: u8) -> Vec<u8> {
        let mut record = ::std::vec![CONFIGURATION_VERSION, 0x01];
        // `general_profile_compatibility_flags`, the constraint flags and the level.
        record.extend_from_slice(&[0x60, 0, 0, 0]);
        record.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        record.push(93);
        // The geometry and frame-rate fields, all stated as unknown.
        record.extend_from_slice(&[0xF0, 0, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0]);
        record.push(0xFC | (length_size - 1));
        record.push(u8::try_from(sets.len()).expect("a small array count"));
        for (kind, unit) in sets {
            record.push(0x80 | kind);
            record.extend_from_slice(&1u16.to_be_bytes());
            record.extend_from_slice(
                &u16::try_from(unit.len())
                    .expect("a small parameter set")
                    .to_be_bytes(),
            );
            record.extend_from_slice(unit);
        }
        record
    }

    /// The record of a track this module can write: a video, a sequence and a picture
    /// parameter set, with four-byte length fields.
    fn fixture_record() -> Vec<u8> {
        record_of(
            &[
                (VIDEO_PARAMETER_SET, parameter_set(VIDEO_PARAMETER_SET, 4)),
                (
                    SEQUENCE_PARAMETER_SET,
                    parameter_set(SEQUENCE_PARAMETER_SET, 6),
                ),
                (
                    PICTURE_PARAMETER_SET,
                    parameter_set(PICTURE_PARAMETER_SET, 3),
                ),
            ],
            4,
        )
    }

    /// RULE: a record reads into the three things a written track needs — the width of its
    /// length fields, the parameter sets it declares and the codec identifier its profile,
    /// tier and level spell — and bytes that are not one read as nothing.
    #[test]
    fn a_record_reads_into_what_a_written_track_declares() {
        let read = read_record(&fixture_record()).expect("the fixture record reads");
        assert_eq!(
            read.length_size, 4,
            "case \"four-byte length fields\": expected 4, got {}",
            read.length_size
        );
        assert_eq!(
            read.parameter_sets.len(),
            3,
            "case \"three parameter sets\": expected 3, got {:?}",
            read.parameter_sets
        );
        let identifier = read.codec_identifier();
        assert_eq!(
            identifier, "hvc1.1.6.L93",
            "case \"the codec identifier of the fixture's profile\": expected \
             \"hvc1.1.6.L93\", got {identifier:?}"
        );

        // (case, the bytes, why they are no record)
        let refused: [(&str, Vec<u8>); 5] = [
            ("no bytes at all", Vec::new()),
            ("a record shorter than its own header", fixture_record()[..12].to_vec()),
            (
                "another configuration version",
                {
                    let mut record = fixture_record();
                    record[0] = 2;
                    record
                },
            ),
            (
                "an array whose unit runs past the record",
                fixture_record()[..RECORD_HEADER_BYTES + 4].to_vec(),
            ),
            ("a record declaring no parameter set", record_of(&[], 4)),
        ];
        for (case, bytes) in refused {
            let read = read_record(&bytes);
            assert!(
                read.is_none(),
                "case {case:?}: expected no record, got {:?}",
                read.map(|record| record.length_size)
            );
        }
    }

    /// One row of the length-size table: the width a record states, and the width the
    /// samples of a written track are framed with.
    #[test]
    fn a_record_states_the_width_of_its_own_length_fields() {
        for stated in 1u8..=4 {
            let read = read_record(&record_of(
                &[(
                    SEQUENCE_PARAMETER_SET,
                    parameter_set(SEQUENCE_PARAMETER_SET, 5),
                )],
                stated,
            ))
            .expect("the record reads");
            assert_eq!(
                read.length_size,
                usize::from(stated),
                "case \"lengthSizeMinusOne of {}\": expected {stated}, got {}",
                stated - 1,
                read.length_size
            );
        }
    }

    /// RULE: a written file declares the track's OWN record in its sample entry, carries
    /// one sample per coded picture, and reads back through a maintained MP4 reader.
    #[test]
    fn a_written_file_carries_the_tracks_own_decoder_configuration() {
        let record = read_record(&fixture_record()).expect("the fixture record reads");
        let track = HevcTrack {
            width: 96,
            height: 64,
            timescale: 1_000,
            record: record.clone(),
        };
        let samples: Vec<TimedSample> = (0..3)
            .map(|index| TimedSample {
                sample: length_prefixed_sample(
                    &[0, 0, 0, 1, 0x26, 0x01, 0x40 + index],
                    4,
                    index == 0,
                ),
                duration: 33,
            })
            .collect();
        let written = mux_hevc(&track, &samples).expect("the file is written");
        let found = written
            .windows(record.bytes.len())
            .any(|window| window == record.bytes.as_slice());
        assert!(
            found,
            "case \"the written file's sample entry\": expected it to carry the track's \
             record, got {} bytes carrying none",
            written.len()
        );
        let size = u64::try_from(written.len()).expect("a small file");
        let read = ::mp4::Mp4Reader::read_header(Cursor::new(written.as_slice()), size)
            .expect("the written file reads back");
        let media_type = read
            .tracks()
            .values()
            .next()
            .expect("the written file carries one track")
            .media_type();
        assert!(
            matches!(media_type, Ok(::mp4::MediaType::H265)),
            "case \"the written track's media type\": expected H265, got {media_type:?}"
        );

        let initialization = mux_hevc_init(&track).expect("the initialization is written");
        let carried = initialization
            .windows(record.bytes.len())
            .any(|window| window == record.bytes.as_slice());
        assert!(
            carried,
            "case \"the initialization fragment\": expected it to carry the track's record, \
             got {} bytes carrying none",
            initialization.len()
        );
        assert!(
            initialization.len() < written.len(),
            "case \"the initialization fragment\": expected it to carry no media, got {} \
             bytes against the {} of the file with samples",
            initialization.len(),
            written.len()
        );
    }

    /// One row of the codec-identifier table: what the row is about, the record's
    /// profile/tier/space byte, its compatibility flags, its six constraint bytes, its
    /// level, and the identifier they spell.
    type IdentifierRow = (&'static str, u8, u32, [u8; 6], u8, &'static str);

    /// RULE: the codec identifier spells the fields the annex names, in the forms it
    /// fixes: the profile space as a letter, the compatibility flags with their bits
    /// reversed, the tier as `L` or `H`, the level in decimal, and the constraint bytes
    /// with the trailing zero run left out.
    ///
    /// The rows differ along what the rule generalises over: the profile space, the tier,
    /// the flags (including a field that states none), and how many constraint bytes are
    /// non-zero — none, the first, and the last of the six.
    #[test]
    fn the_codec_identifier_spells_the_fields_the_annex_states() {
        // (case, the profile/tier/space byte, the compatibility flags, the constraint
        // bytes, the level, the identifier)
        let rows: [IdentifierRow; 6] = [
            ("the fixture's main profile", 0x01, 0x6000_0000, [0; 6], 93, "hvc1.1.6.L93"),
            ("the high tier", 0x21, 0x6000_0000, [0; 6], 93, "hvc1.1.6.H93"),
            ("profile space A", 0x42, 0x6000_0000, [0; 6], 120, "hvc1.A2.6.L120"),
            ("flags stating nothing", 0x01, 0, [0; 6], 93, "hvc1.1.0.L93"),
            (
                "one constraint byte, the first",
                0x01,
                0x6000_0000,
                [0xB0, 0, 0, 0, 0, 0],
                93,
                "hvc1.1.6.L93.b0",
            ),
            (
                "one constraint byte, the last of the six",
                0x01,
                0x6000_0000,
                [0, 0, 0, 0, 0, 0x10],
                93,
                "hvc1.1.6.L93.0.0.0.0.0.10",
            ),
        ];
        for (case, profile, flags, constraints, level, expected) in rows {
            let mut bytes = fixture_record();
            bytes[PROFILE_BYTE] = profile;
            bytes[COMPATIBILITY_FLAGS_AT..COMPATIBILITY_FLAGS_AT + 4]
                .copy_from_slice(&flags.to_be_bytes());
            bytes[CONSTRAINT_FLAGS_AT..LEVEL_BYTE].copy_from_slice(&constraints);
            bytes[LEVEL_BYTE] = level;
            let identifier = read_record(&bytes)
                .expect("the record reads")
                .codec_identifier();
            assert_eq!(
                identifier, expected,
                "case {case:?}: expected {expected:?}, got {identifier:?}"
            );
        }
    }

    /// RULE: whatever width a producer's record states for its own length fields, the
    /// written file states the width its SAMPLES carry — the samples are re-framed on the
    /// way in, so a file declaring the other width could not be decoded — and carries
    /// every other byte of that record untouched.
    ///
    /// The rows span the four widths a record may state.
    #[test]
    fn a_written_file_states_the_framing_width_its_samples_carry() {
        let unit = [0x26u8, 0x01, 0x40, 0x41];
        for stated in 1u8..=4 {
            let case = format!("a record stating {stated}-byte length fields");
            let record = read_record(&record_of(
                &[(
                    SEQUENCE_PARAMETER_SET,
                    parameter_set(SEQUENCE_PARAMETER_SET, 5),
                )],
                stated,
            ))
            .expect("the record reads");
            let declared = record.as_written();
            assert_eq!(
                declared[LENGTH_SIZE_BYTE] & 0b11,
                0b11,
                "case {case:?}: the written record must state four-byte length fields, got {}",
                declared[LENGTH_SIZE_BYTE] & 0b11
            );
            assert_eq!(
                declared[..LENGTH_SIZE_BYTE],
                record.bytes[..LENGTH_SIZE_BYTE],
                "case {case:?}: every byte before the framing field is the producer's own"
            );
            assert_eq!(
                declared[LENGTH_SIZE_BYTE + 1..],
                record.bytes[LENGTH_SIZE_BYTE + 1..],
                "case {case:?}: every byte after it is the producer's own"
            );

            // One frame the producer framed with ITS width, written into a file: the
            // sample carries four-byte lengths, and so does the record the file states.
            let mut framed: Vec<u8> = Vec::new();
            let length = u32::try_from(unit.len()).expect("a short unit");
            framed.extend_from_slice(&length.to_be_bytes()[4 - usize::from(stated)..]);
            framed.extend_from_slice(&unit);
            let sample = length_prefixed_sample(&framed, usize::from(stated), true);
            let mut expected = 4u32.to_be_bytes().to_vec();
            expected.extend_from_slice(&unit);
            assert_eq!(
                sample.bytes, expected,
                "case {case:?}: expected a four-byte-framed sample {expected:?}, got {:?}",
                sample.bytes
            );
            let track = HevcTrack {
                width: 96,
                height: 64,
                timescale: 1_000,
                record,
            };
            let written = mux_hevc(
                &track,
                &[TimedSample {
                    sample,
                    duration: 33,
                }],
            )
            .expect("the file is written");
            let found = written
                .windows(declared.len())
                .any(|window| window == declared.as_slice());
            assert!(
                found,
                "case {case:?}: expected the written file to carry the record it declares, got \
                 {} bytes carrying none",
                written.len()
            );
        }
    }

    /// RULE: a frame reaches a written track as its units, each prefixed by its length,
    /// whichever framing the producer wrote it in.
    #[test]
    fn a_frame_is_re_framed_into_the_length_fields_a_track_carries() {
        let unit = [0x26u8, 0x01, 0x40, 0x41];
        let mut annex_b = ::std::vec![0, 0, 0, 1];
        annex_b.extend_from_slice(&unit);
        let mut two_byte = ::std::vec![0, 4];
        two_byte.extend_from_slice(&unit);
        let mut four_byte = ::std::vec![0, 0, 0, 4];
        four_byte.extend_from_slice(&unit);

        // (case, the frame's own bytes, the width its record states, the sample's bytes)
        let rows: [(&str, Vec<u8>, usize, Vec<u8>); 3] = [
            (
                "a frame delimited by start codes",
                annex_b,
                4,
                four_byte.clone(),
            ),
            (
                "a frame framed by two-byte lengths",
                two_byte,
                2,
                four_byte.clone(),
            ),
            (
                "a frame already framed the way the track carries it",
                four_byte.clone(),
                4,
                four_byte,
            ),
        ];
        for (case, bytes, length_size, expected) in rows {
            let sample = length_prefixed_sample(&bytes, length_size, true);
            assert_eq!(
                sample.bytes, expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                sample.bytes
            );
            assert!(sample.sync, "case {case:?}: the caller stated a sync frame");
        }
    }
}
