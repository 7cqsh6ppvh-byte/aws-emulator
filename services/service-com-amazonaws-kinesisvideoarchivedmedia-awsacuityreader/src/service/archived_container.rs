// SPDX-License-Identifier: CC0-1.0

//! Reading the container one archived fragment IS, and writing its frames into
//! the MP4 a reader of this service hands a media player.
//!
//! Kinesis Video Streams archives every fragment as a Matroska document of its
//! own (`GetMediaForFragmentList` serves those bytes back as `video/webm`), so
//! every operation of this plane that has to look INSIDE a fragment — the clip
//! `GetClip` muxes, the MP4 and MPEG TS fragments a streaming session's playback
//! plane serves ([`crate::service::playback_session`]), and the image
//! `GetImages` generates ([`archived_picture`]) — reads the same tree: the track
//! declarations of the fragment's header and the frames of its Cluster.
//!
//! That read lives HERE, beside neither of them, because two readers of one
//! container are two chances to disagree about what a producer ingested. The
//! container is read by the maintained Matroska reader and its codec private
//! data by the maintained reader of the format that track's codec id names (the
//! workspace's AVC and HEVC seams, [`::service_common::h264_mp4`] and
//! [`::service_common::hevc_mp4`]); what this module adds is the Kinesis
//! Video Streams SHAPE of a fragment and the bounds on the work reading one may
//! ask for.

use ::std::io::Cursor;

use ::service_common::h264_mp4::{self, Sample, TimedSample, VideoTrack};
use ::service_common::hevc_mp4::{HevcRecord, HevcTrack};
use ::webm_iterable::matroska_spec::{Master, MatroskaSpec};
use ::webm_iterable::WebmIterator;

/// The PICTURE one frame of that Cluster carries, decoded into the samples an
/// image is generated from — what `GetImages` has to read out of a fragment.
///
/// A CHILD of this module rather than a sibling of it, because the decode starts
/// from the tree this module reads: it takes the frames and the parameter sets read
/// here and hands them to the codec. Its own file is named beside this one, since
/// this module is a leaf file next to its siblings rather than a directory.
#[path = "archived_picture.rs"]
pub(crate) mod archived_picture;

/// The Matroska codec ids that name the H.264 video this plane reads.
///
/// `V_MPEG4/ISO/AVC` is the id the Matroska codec registry assigns to H.264 and
/// the one the Kinesis Video Streams producers write; `V_MPEG/ISO/AVC` is how
/// the archived-media documentation prints it ("the codec ID of track 1 should
/// be V_MPEG/ISO/AVC (for h.264)"), so both spellings name the same codec here.
pub(crate) const AVC_CODEC_IDS: &[&str] = &["V_MPEG4/ISO/AVC", "V_MPEG/ISO/AVC"];

/// The codec ids that name the H.265 video it reads, the producer's other
/// documented choice: "the codec ID of track 1 should be V_MPEG/ISO/AVC (for
/// H.264) or V_MPEG/ISO/HEVC (for H.265)" (`GetHLSStreamingSessionURL`), which
/// `GetClip` and `GetDASHStreamingSessionURL` print `V_MPEGH/ISO/HEVC` — the
/// registry's own spelling — so both name the same codec here.
pub(crate) const HEVC_CODEC_IDS: &[&str] = &["V_MPEGH/ISO/HEVC", "V_MPEG/ISO/HEVC"];

/// The codec ids a fragment's AUDIO track may name: "optionally, the codec ID of
/// track 2 should be A_AAC (for AAC) or A_MS/ACM (for G.711)" (`GetClip`;
/// `GetHLSStreamingSessionURL` and `GetDASHStreamingSessionURL` name the AAC
/// option of the same pair), so a further track naming anything else is media
/// whose type the requirements do not admit.
pub(crate) const AUDIO_CODEC_IDS: &[&str] = &["A_AAC", "A_MS/ACM"];

/// Which coded video a fragment's video track declares — the producer's two
/// documented choices, which the written media declares differently and the
/// transport stream carries differently.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoCodec {
    /// H.264, declared by an AVC decoder configuration record.
    Avc,
    /// H.265, declared by an HEVC decoder configuration record.
    Hevc,
}

impl VideoCodec {
    /// The codec the Matroska codec id `codec_id` names, or `None` for an id that
    /// names neither of the two.
    pub(crate) fn of_codec_id(codec_id: &str) -> Option<Self> {
        if AVC_CODEC_IDS.contains(&codec_id) {
            return Some(Self::Avc);
        }
        HEVC_CODEC_IDS.contains(&codec_id).then_some(Self::Hevc)
    }

    /// The FORMAT this codec's codec private data is read as, as the refusal for
    /// a record that does not parse names it: "codec private data in the Advanced
    /// Video Coding (AVC) for H.264 format or HEVC for H.265 format".
    pub(crate) fn record_format(self) -> &'static str {
        match self {
            Self::Avc => "AVC (H.264)",
            Self::Hevc => "HEVC (H.265)",
        }
    }
}

/// One track's number and codec id, as a fragment's header declares them: what a
/// media-type refusal names, track by track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrackCodec {
    /// Its `TrackNumber`.
    pub(crate) number: u64,
    /// Its `CodecID`, as declared.
    pub(crate) codec_id: String,
}

/// How many nanoseconds one Matroska timecode tick is worth when a fragment's
/// container declares no `TimestampScale`: the Matroska default of one
/// millisecond.
const DEFAULT_TIMECODE_SCALE_NANOS: u64 = 1_000_000;

/// Nanoseconds in one millisecond, the unit this service records fragment
/// timestamps and durations in.
const NANOS_PER_MILLI: i128 = 1_000_000;

/// How many units of time one second of written media holds: the millisecond,
/// which is the precision the archive stamps its fragments and their durations
/// at, so a sample's time needs no rounding to be written.
pub(crate) const MEDIA_TIMESCALE: u32 = 1_000;

/// The shortest span one written sample is shown for: one tick of
/// [`MEDIA_TIMESCALE`], so no sample is written with a duration a player would
/// read as none.
pub(crate) const MINIMUM_SAMPLE_TICKS: u32 = 1;

/// The most EBML elements one archived fragment is read for: the step budget of
/// that read, so the work one request can ask for is bounded whatever shape the
/// stored tree has. One fragment is a header and one Cluster of frames, so no
/// media an ingest plane wrote reaches it.
const MAX_ELEMENTS_PER_FRAGMENT: usize = 100_000;

/// How many bytes of a sequence parameter set a sample description reads: the
/// set's own unit header, then the profile, the profile compatibility and the
/// level the coded video declares (ISO/IEC 14496-10).
pub(crate) const SEQUENCE_PARAMETER_SET_HEADER: usize = 4;

/// What archived media could not be read or written as, for the caller to
/// report in its own vocabulary — the modelled refusals of `GetClip`, a status
/// on the playback plane.
#[derive(Debug)]
pub(crate) enum ContainerFault {
    /// The archived bytes do not read as a Matroska document, so the frames
    /// cannot be found in them.
    Unreadable,
    /// The codec ids of the fragment's tracks name no video this plane reads, or
    /// name a codec the requirements do not admit on a track beside it. It
    /// carries every track the fragment declared, which is what the media-type
    /// refusal names.
    UnsupportedMedia(Vec<TrackCodec>),
    /// The video track declares no codec private data, so there is no sample
    /// description to carry. The track number is the offending track's.
    MissingCodecPrivateData(u64),
    /// Its codec private data is not a decoder configuration record of the format
    /// its codec id names, so no sample description can be written from it. It
    /// carries the codec whose record it was read as.
    InvalidCodecPrivateData(VideoCodec),
    /// The read fragments carry no frame to put in the written media.
    NoFrames,
    /// The writer refused the container, carrying what it refused.
    Unwritable(String),
}

/// One track as a fragment's `Tracks` declares it.
#[derive(Debug, Default)]
pub(crate) struct TrackDeclaration {
    /// Its `TrackNumber` — the number a frame's block header names, and the one
    /// a codec-private-data refusal reports.
    pub(crate) number: u64,
    /// Its `CodecID`.
    pub(crate) codec_id: String,
    /// Its `CodecPrivate`, when the producer declared one.
    pub(crate) codec_private: Option<Vec<u8>>,
    /// Its `PixelWidth`, when the container declares the track's geometry.
    pub(crate) pixel_width: Option<u64>,
    /// Its `PixelHeight`.
    pub(crate) pixel_height: Option<u64>,
}

impl TrackDeclaration {
    /// The coded video this track's codec id names, or `None` for a track that
    /// names neither of the two codecs a producer may ingest.
    pub(crate) fn video_codec(&self) -> Option<VideoCodec> {
        VideoCodec::of_codec_id(&self.codec_id)
    }

    /// This track's number and codec id, as a media-type refusal names it.
    pub(crate) fn codec(&self) -> TrackCodec {
        TrackCodec {
            number: self.number,
            codec_id: self.codec_id.clone(),
        }
    }
}

/// One frame a fragment carries on its video track.
#[derive(Debug)]
pub(crate) struct ArchivedFrame {
    /// When the frame is shown, in milliseconds from the start of its own
    /// fragment.
    pub(crate) offset_millis: i64,
    /// The frame's own bytes, as the block carried them.
    pub(crate) bytes: Vec<u8>,
    /// Whether a player may start decoding at this frame, as the block's header
    /// says.
    pub(crate) sync: bool,
}

/// What one archived fragment carries: the video track it declares, the codec
/// that track names, every track declaration the media type was read from, and
/// the video track's frames.
#[derive(Debug)]
pub(crate) struct ArchivedFragment {
    pub(crate) track: TrackDeclaration,
    /// The coded video [`Self::track`] declares.
    pub(crate) codec: VideoCodec,
    /// Every track the fragment's header declares, in declaration order: the
    /// codec ids a media-type refusal names.
    pub(crate) tracks: Vec<TrackCodec>,
    pub(crate) frames: Vec<ArchivedFrame>,
}

/// The video track written media declares, from the track a fragment declared
/// and the record it carries.
///
/// The geometry is the coded video's own, read from the sequence parameter set of
/// that record; a record whose parameter set does not read falls back to the
/// geometry the CONTAINER declares for the track (`PixelWidth`/`PixelHeight`),
/// and codec private data that states neither is not data media can be written
/// from.
pub(crate) fn video_track(
    declared: &TrackDeclaration,
    record: &AvcRecord,
) -> Result<VideoTrack, ContainerFault> {
    let dimensions = coded_dimensions(&record.seq_param_set).or(declared_dimensions(declared));
    let Some((width, height)) = dimensions else {
        return Err(ContainerFault::InvalidCodecPrivateData(VideoCodec::Avc));
    };
    Ok(VideoTrack {
        width: u16::try_from(width).unwrap_or(u16::MAX),
        height: u16::try_from(height).unwrap_or(u16::MAX),
        timescale: MEDIA_TIMESCALE,
        seq_param_set: record.seq_param_set.clone(),
        pic_param_set: record.pic_param_set.clone(),
    })
}

/// The geometry the CONTAINER declares for `declared`, or `None` when it declares
/// none usable — which is what a track whose record does not state its own
/// geometry is written at.
fn declared_dimensions(declared: &TrackDeclaration) -> Option<(u64, u64)> {
    match (declared.pixel_width, declared.pixel_height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => Some((width, height)),
        _ => None,
    }
}

/// The decoder configuration record one track's codec private data IS, read as
/// the format its own codec id names.
#[derive(Debug)]
pub(crate) enum DecoderConfiguration {
    /// An AVC decoder configuration record (ISO/IEC 14496-15 §5.3.3.1).
    Avc(AvcRecord),
    /// An HEVC decoder configuration record (ISO/IEC 14496-15 §8.3.3.1), read by
    /// the workspace's one reader of one.
    Hevc(HevcRecord),
}

impl DecoderConfiguration {
    /// `frame` in the framing the written track carries its samples in: the one
    /// re-framing of a block for this record's codec.
    pub(crate) fn sample_of(&self, frame: &ArchivedFrame) -> Sample {
        match self {
            Self::Avc(record) => avcc_sample(frame, record.length_size),
            Self::Hevc(record) => ::service_common::hevc_mp4::length_prefixed_sample(
                &frame.bytes,
                record.length_size,
                frame.sync,
            ),
        }
    }
}

/// The video track WRITTEN media declares, as the codec of the archived track
/// declares it.
#[derive(Debug)]
pub(crate) enum PlayableTrack {
    /// An H.264 track, declared by its parameter sets.
    Avc(VideoTrack),
    /// An H.265 track, declared by its own configuration record.
    Hevc(HevcTrack),
}

impl PlayableTrack {
    /// The visible width the written media states, in pixels.
    pub(crate) fn width(&self) -> u16 {
        match self {
            Self::Avc(track) => track.width,
            Self::Hevc(track) => track.width,
        }
    }

    /// Its visible height.
    pub(crate) fn height(&self) -> u16 {
        match self {
            Self::Avc(track) => track.height,
            Self::Hevc(track) => track.height,
        }
    }

    /// The codec identifier a playlist or manifest names this track by, as
    /// RFC 6381 spells one for its codec: `avc1` and the profile, profile
    /// compatibility and level of the coded video — the three bytes that follow
    /// the sequence parameter set's own unit header — or `hvc1` and the profile,
    /// tier and level the HEVC record states.
    pub(crate) fn codec_identifier(&self) -> String {
        match self {
            Self::Avc(track) => {
                let profile = track.seq_param_set.get(1..4).unwrap_or_default();
                let mut codec = String::from("avc1");
                for byte in profile {
                    codec.push_str(&format!("{byte:02x}"));
                }
                codec
            }
            Self::Hevc(track) => track.record.codec_identifier(),
        }
    }

    /// The INITIALIZATION of this track: the atoms a player sets its decoder up
    /// from, carrying no media.
    pub(crate) fn initialization(&self) -> Result<Vec<u8>, ContainerFault> {
        match self {
            Self::Avc(track) => h264_mp4::mux_avc_init(track),
            Self::Hevc(track) => ::service_common::hevc_mp4::mux_hevc_init(track),
        }
        .map_err(ContainerFault::Unwritable)
    }

    /// The MP4 file carrying `samples` on this track.
    pub(crate) fn muxed(&self, samples: &[TimedSample]) -> Result<Vec<u8>, ContainerFault> {
        match self {
            Self::Avc(track) => h264_mp4::mux_avc(track, samples),
            Self::Hevc(track) => ::service_common::hevc_mp4::mux_hevc(track, samples),
        }
        .map_err(ContainerFault::Unwritable)
    }
}

/// The track written media declares for `declared`, read as the codec that
/// track's id names.
///
/// An H.264 track states its geometry in the sequence parameter set of its own
/// record; an H.265 track's geometry is the one the CONTAINER declares for it
/// (`PixelWidth`/`PixelHeight`), since the HEVC record states none and nothing
/// here reads inside its parameter sets. A track that states no geometry either
/// way is not one media can be written for.
pub(crate) fn written_track(
    declared: &TrackDeclaration,
    configuration: &DecoderConfiguration,
) -> Result<PlayableTrack, ContainerFault> {
    match configuration {
        DecoderConfiguration::Avc(record) => {
            video_track(declared, record).map(PlayableTrack::Avc)
        }
        DecoderConfiguration::Hevc(record) => {
            let Some((width, height)) = declared_dimensions(declared) else {
                return Err(ContainerFault::InvalidCodecPrivateData(VideoCodec::Hevc));
            };
            Ok(PlayableTrack::Hevc(HevcTrack {
                width: u16::try_from(width).unwrap_or(u16::MAX),
                height: u16::try_from(height).unwrap_or(u16::MAX),
                timescale: MEDIA_TIMESCALE,
                record: record.clone(),
            }))
        }
    }
}

/// The coded geometry a sequence parameter set states, read by the maintained
/// H.264 bitstream reader, or `None` when those bytes are not one.
fn coded_dimensions(seq_param_set: &[u8]) -> Option<(u64, u64)> {
    use ::h264_reader::nal::{sps::SeqParameterSet, Nal, RefNal};

    let nal = RefNal::new(seq_param_set, &[], true);
    let sps = SeqParameterSet::from_bits(nal.rbsp_bits()).ok()?;
    let (width, height) = sps.pixel_dimensions().ok()?;
    (width > 0 && height > 0).then_some((u64::from(width), u64::from(height)))
}

/// The decoder configuration record a track's codec private data is, read as the
/// format its codec id names, or the fault that stands in its way.
pub(crate) fn read_codec_private(
    declared: &TrackDeclaration,
    codec: VideoCodec,
) -> Result<DecoderConfiguration, ContainerFault> {
    // "The video track of each fragment must contain codec private data in the
    // Advanced Video Coding (AVC) for H.264 format or HEVC for H.265 format": a
    // track that declares none is the modelled missing-record refusal.
    let private = declared
        .codec_private
        .as_deref()
        .filter(|bytes| !bytes.is_empty())
        .ok_or(ContainerFault::MissingCodecPrivateData(declared.number))?;
    let invalid = ContainerFault::InvalidCodecPrivateData(codec);
    match codec {
        VideoCodec::Avc => AvcRecord::read(private)
            .map(DecoderConfiguration::Avc)
            .ok_or(invalid),
        VideoCodec::Hevc => ::service_common::hevc_mp4::read_record(private)
            .map(DecoderConfiguration::Hevc)
            .ok_or(invalid),
    }
}

/// The AVC decoder configuration record (ISO/IEC 14496-15) a written sample
/// description comes from.
#[derive(Debug)]
pub(crate) struct AvcRecord {
    /// The record's first sequence parameter set.
    pub(crate) seq_param_set: Vec<u8>,
    /// Its first picture parameter set.
    pub(crate) pic_param_set: Vec<u8>,
    /// How wide the length field framing one unit of a sample is, in bytes:
    /// `lengthSizeMinusOne` plus one.
    pub(crate) length_size: usize,
}

impl AvcRecord {
    /// `bytes` read as the record, or `None` when they are not one.
    ///
    /// The record is read by the maintained H.264 reader, which owns the layout
    /// ISO/IEC 14496-15 fixes — the configuration version, the profile, the
    /// length framing of a sample's units and the length-prefixed parameter sets.
    /// Codec private data it cannot read, or that carries neither kind of
    /// parameter set, is not data a sample description can be written from.
    fn read(bytes: &[u8]) -> Option<Self> {
        use ::h264_reader::avcc::AvcDecoderConfigurationRecord;

        let record = AvcDecoderConfigurationRecord::try_from(bytes).ok()?;
        let seq_param_set = parameter_set_bytes(record.sequence_parameter_sets().next()?.ok()?)?;
        let pic_param_set = parameter_set_bytes(record.picture_parameter_sets().next()?.ok()?)?;
        Some(Self {
            seq_param_set,
            pic_param_set,
            length_size: usize::from(record.length_size_minus_one()) + 1,
        })
    }
}

/// One parameter set of the record as the bytes a sample description carries, or
/// `None` when it states no profile for the written media to declare.
///
/// A sequence parameter set shorter than [`SEQUENCE_PARAMETER_SET_HEADER`] is not
/// one a sample description can be written from: the description states the
/// profile, the profile compatibility and the level of the coded video, and those
/// are the three bytes that follow the set's own unit header (ISO/IEC 14496-10).
fn parameter_set_bytes(set: &[u8]) -> Option<Vec<u8>> {
    (set.len() >= SEQUENCE_PARAMETER_SET_HEADER).then(|| set.to_vec())
}

/// Whether a frame's bytes are already the DELIMITED byte stream a decoder reads
/// — the Annex B start codes, which is what the NAL adaptation flags adapt — rather
/// than the length-prefixed units of its track's record.
///
/// The ONE test of a block's framing, so the two readers of a frame (the sample a
/// track carries, [`avcc_sample`], and the stream a decoder is handed,
/// [`archived_picture`]) cannot disagree about what a producer wrote.
pub(crate) fn is_delimited(bytes: &[u8]) -> bool {
    h264_mp4::is_annex_b(bytes)
}

/// One archived frame in the framing an MP4 track carries its samples in.
///
/// The frames a Kinesis Video Streams producer writes are already the
/// length-prefixed units of the track's record, so they are carried through as
/// they are. A producer that wrote its units DELIMITED instead (the Annex B byte
/// stream, which is what the NAL adaptation flags adapt) is re-framed, and so is
/// one whose record states a length field of another width, so that what the
/// written media declares and what its samples carry agree.
pub(crate) fn avcc_sample(frame: &ArchivedFrame, length_size: usize) -> Sample {
    let delimited = is_delimited(&frame.bytes);
    let mut stream = Vec::new();
    let reframed = if delimited {
        stream.extend_from_slice(&frame.bytes);
        true
    } else if length_size == 4 {
        false
    } else {
        h264_mp4::annex_b_from_avcc(&frame.bytes, length_size, &mut stream)
    };
    if !reframed {
        return Sample {
            bytes: frame.bytes.clone(),
            sync: frame.sync,
        };
    }
    let units = h264_mp4::annex_b_units(&stream);
    let framed = h264_mp4::avcc_samples(&units);
    if framed.is_empty() {
        return Sample {
            bytes: frame.bytes.clone(),
            sync: frame.sync,
        };
    }
    // One block carries one coded picture, so what the re-framing read out of it
    // stays one sample.
    Sample {
        sync: frame.sync || framed.iter().any(|sample| sample.sync),
        bytes: framed
            .into_iter()
            .flat_map(|sample| sample.bytes)
            .collect::<Vec<u8>>(),
    }
}

/// The samples of ONE written track, from the instants the archive shows them at.
///
/// `placed` pairs the instant a sample is shown at, in milliseconds on whatever
/// clock the caller placed it on, with the sample itself; `ends_at_millis` is
/// where the media carrying the LAST of them ends, on that same clock.
///
/// The timeline of a written track does not run backwards, so the samples are
/// ORDERED by the instant they are shown — samples sharing one instant keeping
/// the order they were placed in — and each one then lasts until the next is
/// shown, the last until the media ends, never less than
/// [`MINIMUM_SAMPLE_TICKS`]. The ordering is this function's business because
/// nothing an archive holds comes ordered by instant: a stream's fragments are
/// held in fragment-NUMBER order, and a Cluster's blocks carry whatever offsets
/// their own headers state.
///
/// A span no duration of the written timescale can state is REFUSED: a sample's
/// duration is a 32-bit count of [`MEDIA_TIMESCALE`] ticks, so a timeline that
/// puts two samples further apart than that has no duration to write for the
/// first of them, and media whose timeline cannot be written is media this plane
/// reports rather than media it writes an invented span for.
pub(crate) fn timeline_samples(
    mut placed: Vec<(i64, Sample)>,
    ends_at_millis: i64,
) -> Result<Vec<TimedSample>, ContainerFault> {
    // STABLE (`sort_by_key`), so the order the caller placed two samples of one
    // instant in is the order they are written in.
    placed.sort_by_key(|(at_millis, _)| *at_millis);
    let instants: Vec<i64> = placed.iter().map(|(at_millis, _)| *at_millis).collect();
    let mut samples: Vec<TimedSample> = Vec::with_capacity(placed.len());
    for (position, (at_millis, sample)) in placed.into_iter().enumerate() {
        let until = instants.get(position + 1).copied().unwrap_or(ends_at_millis);
        // Never negative: the samples ascend, so only the LAST one can be shown
        // past the end of its own media, and that one lasts the minimum above.
        let span = until.saturating_sub(at_millis).max(0);
        let ticks = u32::try_from(span).map_err(|_| {
            ContainerFault::Unwritable(format!(
                "a sample would be shown for {span} ms, over the {} ms one sample of a \
                 {MEDIA_TIMESCALE}-tick timescale can state",
                u64::from(u32::MAX)
            ))
        })?;
        samples.push(TimedSample {
            sample,
            duration: ticks.max(MINIMUM_SAMPLE_TICKS),
        });
    }
    Ok(samples)
}

/// The video track and frames one archived fragment carries.
///
/// The container is read by the maintained Matroska reader: the element tree, its
/// variable-size integers and a block's own header are that crate's business. What
/// this reads out of the tree is the Kinesis Video Streams shape of a fragment —
/// the track declarations of its header and the frames of its Cluster.
pub(crate) fn read_fragment(media: &[u8]) -> Result<ArchivedFragment, ContainerFault> {
    let mut scale_nanos = DEFAULT_TIMECODE_SCALE_NANOS;
    let mut declared: Vec<TrackDeclaration> = Vec::new();
    let mut open: Option<TrackDeclaration> = None;
    let mut cluster_millis = 0i64;
    // (the track the block is on, when it is shown in milliseconds from the start
    // of the fragment, its bytes, whether it is a sync frame)
    let mut blocks: Vec<(u64, i64, Vec<u8>, bool)> = Vec::new();
    let mut elements = 0usize;

    for read in WebmIterator::new(Cursor::new(media), &[]) {
        elements = elements.saturating_add(1);
        if elements > MAX_ELEMENTS_PER_FRAGMENT {
            break;
        }
        let tag = read.map_err(|_| ContainerFault::Unreadable)?;
        match &tag {
            MatroskaSpec::TimestampScale(nanos) => scale_nanos = (*nanos).max(1),
            MatroskaSpec::TrackEntry(Master::Start) => open = Some(TrackDeclaration::default()),
            MatroskaSpec::TrackEntry(Master::End) => {
                if let Some(track) = open.take() {
                    declared.push(track);
                }
            }
            MatroskaSpec::TrackNumber(number) => {
                if let Some(track) = open.as_mut() {
                    track.number = *number;
                }
            }
            MatroskaSpec::CodecID(codec_id) => {
                if let Some(track) = open.as_mut() {
                    track.codec_id = codec_id.clone();
                }
            }
            MatroskaSpec::CodecPrivate(private) => {
                if let Some(track) = open.as_mut() {
                    track.codec_private = Some(private.clone());
                }
            }
            MatroskaSpec::PixelWidth(width) => {
                if let Some(track) = open.as_mut() {
                    track.pixel_width = Some(*width);
                }
            }
            MatroskaSpec::PixelHeight(height) => {
                if let Some(track) = open.as_mut() {
                    track.pixel_height = Some(*height);
                }
            }
            MatroskaSpec::Timestamp(ticks) => {
                cluster_millis = ticks_as_millis(i128::from(*ticks), scale_nanos);
            }
            MatroskaSpec::SimpleBlock(_) => {
                let block = ::webm_iterable::matroska_spec::SimpleBlock::try_from(&tag)
                    .map_err(|_| ContainerFault::Unreadable)?;
                blocks.push((
                    block.track,
                    cluster_millis
                        .saturating_add(ticks_as_millis(i128::from(block.timestamp), scale_nanos)),
                    block.raw_frame_data().to_vec(),
                    block.keyframe,
                ));
            }
            MatroskaSpec::Block(_) => {
                let block = ::webm_iterable::matroska_spec::Block::try_from(&tag)
                    .map_err(|_| ContainerFault::Unreadable)?;
                blocks.push((
                    block.track,
                    cluster_millis
                        .saturating_add(ticks_as_millis(i128::from(block.timestamp), scale_nanos)),
                    block.raw_frame_data().to_vec(),
                    false,
                ));
            }
            _ => {}
        }
    }

    // "the codec ID of track 1 should be V_MPEG/ISO/AVC (for h.264) or
    // V_MPEG/ISO/HEVC (for H.265)": the media is read from the track whose codec
    // id names one of those two codecs, and media whose declarations name no such
    // track is media whose type this plane cannot determine — reported with every
    // codec id the fragment declared, which is what the refusal names.
    let tracks: Vec<TrackCodec> = declared.iter().map(TrackDeclaration::codec).collect();
    let Some((track, codec)) = declared
        .into_iter()
        .find_map(|track| track.video_codec().map(|codec| (track, codec)))
    else {
        return Err(ContainerFault::UnsupportedMedia(tracks));
    };
    // A fragment's frames are shown from the fragment's own start, so the offsets
    // are measured from its first frame rather than from the producer's clock
    // origin — two fragments ingested from one session then sit on the written
    // timeline where the archive's own timestamps put them.
    let first_millis = blocks
        .iter()
        .filter(|(on, _, _, _)| *on == track.number)
        .map(|(_, at, _, _)| *at)
        .min()
        .unwrap_or(0);
    let frames = blocks
        .into_iter()
        .filter(|(on, _, _, _)| *on == track.number)
        .map(|(_, at, bytes, sync)| ArchivedFrame {
            offset_millis: at.saturating_sub(first_millis),
            bytes,
            sync,
        })
        .collect();
    Ok(ArchivedFragment {
        track,
        codec,
        tracks,
        frames,
    })
}

/// What one archived fragment carries for an operation that has to WRITE its
/// media: the fragment as read, the record its video track declares, and the
/// track written media declares from the two.
#[derive(Debug)]
pub(crate) struct PlayableFragment {
    /// The fragment as the container reader read it.
    pub(crate) fragment: ArchivedFragment,
    /// Its video track's decoder configuration record.
    pub(crate) configuration: DecoderConfiguration,
    /// The track the written media declares.
    pub(crate) track: PlayableTrack,
}

/// One archived fragment read as media this plane can WRITE, or the requirement
/// it breaks.
///
/// The ONE reading every operation that answers with written media performs — the
/// clip `GetClip` muxes and the fragments a streaming session's playback plane
/// serves — so the requirements the documentation states are checked in one
/// place: the codec ids name a video this plane reads and admitted audio beside
/// it, that video track carries codec private data, and the record reads as the
/// format its codec id names.
pub(crate) fn read_playable(media: &[u8]) -> Result<PlayableFragment, ContainerFault> {
    let fragment = read_fragment(media)?;
    // "optionally, the codec ID of track 2 should be A_AAC (for AAC) or A_MS/ACM
    // (for G.711)": a track BESIDE the video one may only name one of those, so
    // media carrying any other codec id on it is media whose type the
    // requirements do not admit — reported with every track of the fragment.
    let admitted = fragment.tracks.iter().all(|track| {
        track.number == fragment.track.number
            || AUDIO_CODEC_IDS.contains(&track.codec_id.as_str())
    });
    if !admitted {
        return Err(ContainerFault::UnsupportedMedia(fragment.tracks));
    }
    let configuration = read_codec_private(&fragment.track, fragment.codec)?;
    let track = written_track(&fragment.track, &configuration)?;
    Ok(PlayableFragment {
        fragment,
        configuration,
        track,
    })
}

/// `ticks` of a container's timecode scale, in milliseconds.
///
/// `TimestampScale` is "the number of nanoseconds per tick" (Matroska), so a tick
/// is worth `scale_nanos` nanoseconds and the conversion is exact at the
/// millisecond precision this service records.
fn ticks_as_millis(ticks: i128, scale_nanos: u64) -> i64 {
    let nanos = ticks.saturating_mul(i128::from(scale_nanos));
    i64::try_from(nanos / NANOS_PER_MILLI).unwrap_or(i64::MAX)
}
