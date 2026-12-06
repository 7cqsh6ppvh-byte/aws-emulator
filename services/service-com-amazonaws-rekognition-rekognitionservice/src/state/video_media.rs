// SPDX-License-Identifier: CC0-1.0

//! What a STORED VIDEO is, measured off the media itself: the properties its container
//! declares, and the labels its own pictures carry.
//!
//! A stored-video analysis is documented as analysis OF the media — `GetLabelDetection`
//! "returns an array of detected labels (Labels) sorted by the time the labels were detected"
//! and every `Get…` of the family reports `VideoMetadata`, "information about a video that
//! Amazon Rekognition analyzed" — so what those operations answer has to be a MEASUREMENT of
//! the object the start was given or it is nothing. Nothing in this module is echoed from the
//! request, keyed to a key or a digest, randomised or taken from a recorded answer, and a
//! member no step below measured is left ABSENT rather than filled in.
//!
//! ## The pipeline
//!
//! 1. **Container** — the maintained ISO base media reader opens the object and finds its
//!    first VIDEO track. The codec, the geometry, the frame rate and the duration reported in
//!    `VideoMetadata` are the ones that track and the file's own brand declare
//!    ([`measured_metadata`]).
//! 2. **Pictures** — the track's samples are handed to the maintained H.264 decoder, in the
//!    Annex B framing a decoder reads (`service_common::h264_mp4`, this workspace's one
//!    framing seam between a stream and an MP4 track). A picture is decoded against the
//!    pictures before it, exactly as the media itself was coded.
//! 3. **What a frame carries** — the frames the analysis SAMPLES ([`FRAME_SAMPLE_INTERVAL`])
//!    are measured by the same detectors this service runs over a still image: the labels of
//!    the entities in them ([`super::label_detection::labels_in_decoded_frame`]) and the faces
//!    located in them ([`super::face_detection::measured_faces_in_decoded_image`]). A label or
//!    a face reported for a frame of a video is therefore the one that frame would be reported
//!    with as an image, and a measured face is kept with the appearance of its own pixels, so
//!    an analysis that resolves a face against an identity this service holds resolves the face
//!    that was measured. An analysis of the video's own SEGMENTS measures how each sampled frame is
//!    LIT instead ([`super::video_segments::appearance_of_decoded_frame`]), which is what the
//!    runs of frames continuing each other and the black stretches are read off. Each sampled
//!    frame keeps the moment of the media it was taken at, which is what a reported detection's
//!    `Timestamp` is.
//!
//! Each analysis asks for the measurement its own results ARE ([`Measurement`]): a label
//! analysis for the labels, a face analysis for the faces, a segment analysis for how the
//! frames are lit, and an analysis whose detections would be a trained classifier's judgement
//! for none of them, since no such classifier runs in this process — that one measures the
//! media's properties and reports no detection nothing measured.
//!
//! ## What one start may cost
//!
//! The media's size, geometry and length are a CALLER's, so every one of them is bounded
//! before any work starts: how many frames are measured ([`MAX_ANALYSED_FRAMES`]), how many
//! samples are decoded to reach them ([`MAX_DECODED_SAMPLES`]), how many pixels one frame and
//! one start may hold ([`MAX_FRAME_PIXELS`], [`MAX_ANALYSED_PIXELS`]), how many pixels of a
//! frame are MEASURED ([`MAX_MEASURED_FRAME_PIXELS`]) and how long the whole measurement may
//! run ([`MAX_ANALYSIS_TIME`]). The work is CPU-bound and is not the work of the request that
//! started it: [`super::video_analysis::start`] runs [`measured_bytes`] on tokio's blocking
//! pool and the job it was started for reports it once it has landed. Media past a ceiling,
//! media this process cannot decode and media that is not a container at all are all measured
//! as far as they can be and no further — a job starts either way, since the object exists and
//! the start only reports that the analysis began.

use std::io::Cursor;
use std::time::{Duration, Instant};

// The decoded picture's own geometry comes from the decoder's source trait, which has to be in
// scope to be asked for it.
use ::openh264::formats::YUVSource;
use ::service_common::h264_mp4;

use crate::ops::types::{GeneralLabelsSettings, Label, VideoMetadata};

/// The most frames one analysis measures labels in.
///
/// NOT an AWS limit: an emulator-side bound, so a long video cannot be made to cost one start
/// an unbounded amount of detection.
pub const MAX_ANALYSED_FRAMES: usize = 6;

/// How much of the media's own timeline one sampled frame stands for: the analysis measures
/// the frame on display at each whole second of the media.
///
/// AWS publishes no sampling rate for a video label analysis, so the interval is this
/// emulator's own; it is the span the reported detections are spaced by, and the first frame of
/// the media is always one of them.
pub const FRAME_SAMPLE_INTERVAL: Duration = Duration::from_secs(1);

/// The most samples one analysis hands the decoder on its way to the frames it measures.
///
/// A picture is coded against the ones before it, so reaching a sampled frame means decoding
/// the samples that precede it; this bounds that walk however many pictures a container
/// declares. NOT an AWS limit.
pub const MAX_DECODED_SAMPLES: u32 = 600;

/// The most pixels one measured frame may hold, and the most one analysis may DECODE over all
/// of its frames. NOT AWS limits: every buffer below is sized from a geometry the caller's own
/// media states, so both are checked before one is allocated.
pub const MAX_FRAME_PIXELS: u64 = 4_000_000;
pub const MAX_ANALYSED_PIXELS: u64 = 16_000_000;

/// The most pixels of ONE frame the detectors are run over.
///
/// NOT an AWS limit, and not a refusal either: a decoded frame larger than this is RESAMPLED
/// down to the budget before it is measured, exactly as the still-image detector resamples an
/// image past its own analysis budget ([`super::face_detection::MAX_ANALYSIS_PIXELS`]). Every
/// member a detection of a frame reports is a fraction of that frame and every appearance it
/// measures is normalised, so the resolution a frame is measured at is not the scale an answer
/// is reported on — what the budget bounds is what one frame of a caller's media costs, and
/// with it how long an analysis of a video of any geometry takes. It is one standard-definition
/// frame's worth of pixels, which the detectors of this service read a face and a label off.
pub const MAX_MEASURED_FRAME_PIXELS: u64 = 640 * 480;

/// How long the whole measurement may run.
///
/// The ceilings above bound the work already; this is the backstop for a host far slower than
/// any this emulator is developed on, so an analysis finishes rather than waiting on a decode
/// that is still going. What was measured before the deadline is kept, and the FIRST frame is
/// never cut by it — the first picture of the media is always one of the measured ones.
///
/// It is generous because reaching it only delays the JOB, which is reported running until its
/// measurement has landed: what bounds the work of an ordinary analysis is the per-frame and
/// per-pixel ceilings above, not this.
pub const MAX_ANALYSIS_TIME: Duration = Duration::from_secs(20);

/// How wide the length field framing each unit of a sample is, in bytes, as every writer of
/// this format states it in its configuration record.
const AVCC_LENGTH_SIZE: usize = 4;

/// How many samples one pixel of a decoded frame is written as: the three colour channels the
/// detectors read a frame through.
const RGB_CHANNELS: usize = 3;

/// The confidence floor a stored-video label analysis applies when the request named none:
/// "if you don't specify MinConfidence, the operation returns labels and bounding boxes (if
/// detected) with confidence values greater than or equal to 50 percent"
/// (`smithy_query(query="doc",shape="StartLabelDetectionRequest",member="MinConfidence")`).
pub const DEFAULT_VIDEO_MIN_CONFIDENCE: f32 = 50.0;

/// What the start of one analysis measures off the media.
#[derive(Debug, Clone, Default)]
pub enum Measurement {
    /// The media's own properties and nothing found IN it: what an analysis whose detections
    /// would be a trained classifier's judgement measures, since no such classifier runs in
    /// this process.
    #[default]
    Properties,
    /// The media's properties and the LABELS its sampled frames carry, narrowed the way the
    /// start asked for them — "Amazon Rekognition Video doesn't return any labels with a
    /// confidence level lower than this specified value" (`MinConfidence`), and by the
    /// `Settings.GeneralLabels` filters the start carried.
    Labels {
        /// `MinConfidence`, when the start stated one.
        min_confidence: Option<f32>,
        /// `Settings.GeneralLabels`, when the start stated any filter.
        settings: Option<GeneralLabelsSettings>,
    },
    /// The media's properties and the FACES located in its sampled frames, as the geometric
    /// detector behind `DetectFaces` measures one: the members each face reports, and the
    /// appearance of its own pixels beside them. It is what every analysis OF THE FACES of a
    /// video measures — the one that reports the faces themselves, and the one that resolves
    /// each of them against an identity this service holds.
    Faces,
    /// The media's properties and how each of its sampled frames is LIT, which is what a
    /// segment analysis reads its shots and its black stretches off
    /// ([`super::video_segments`]).
    Segments {
        /// `Filters.TechnicalCueFilter.BlackFrame.MaxPixelThreshold`, when the start stated
        /// one: the share of the luminance range a pixel of this analysis is black below.
        max_pixel_threshold: Option<f32>,
    },
}

impl Measurement {
    /// Whether this measurement reads the media's PICTURES at all, which is what decides
    /// whether a frame of it is decoded.
    fn reads_frames(&self) -> bool {
        !matches!(self, Self::Properties)
    }

    /// What one decoded frame carries, as this measurement reads it, at the moment `at` of the
    /// media's own timeline.
    fn in_frame(&self, frame: &::image::DynamicImage, at: i64) -> MeasuredFrame {
        let mut measured = MeasuredFrame {
            timestamp_millis: at,
            labels: Vec::new(),
            faces: Vec::new(),
            appearance: None,
        };
        match self {
            // Nothing of a frame is read for this measurement, and no frame is decoded for it.
            Self::Properties => {}
            Self::Labels {
                min_confidence,
                settings,
            } => {
                measured.labels = super::label_detection::narrowed(
                    super::label_detection::labels_in_decoded_frame(frame),
                    settings.as_ref(),
                    Some(min_confidence.unwrap_or(DEFAULT_VIDEO_MIN_CONFIDENCE)),
                    None,
                );
            }
            Self::Faces => {
                measured.faces = super::face_detection::measured_faces_in_decoded_image(frame);
            }
            Self::Segments {
                max_pixel_threshold,
            } => {
                measured.appearance = Some(super::video_segments::appearance_of_decoded_frame(
                    frame,
                    super::video_segments::black_level(*max_pixel_threshold),
                ));
            }
        }
        measured
    }
}

/// Everything one start measured off the media its job runs on.
#[derive(Debug, Clone)]
pub struct MeasuredMedia {
    /// The media's own properties, as `VideoMetadata` reports them.
    pub metadata: VideoMetadata,
    /// The frames the analysis measured, in the order of the media's timeline. Empty for an
    /// analysis that measured no frame — one whose detections nothing in this process
    /// measures, or media whose pictures could not be decoded.
    pub frames: Vec<MeasuredFrame>,
}

/// One frame the analysis measured: when the media shows it, and what it carries.
#[derive(Debug, Clone)]
pub struct MeasuredFrame {
    /// "Time, in milliseconds from the start of the video, that the label was detected."
    pub timestamp_millis: i64,
    /// The labels of the entities measured in this frame, as `DetectLabels` reports them for
    /// a still image. Empty for an analysis that measures something else off a frame.
    pub labels: Vec<Label>,
    /// The faces located in this frame, as `DetectFaces` reports them for a still image, each
    /// beside the appearance of its own pixels — the one measurement two faces can be compared
    /// by, which is how a face of a frame is resolved against an identity this service holds.
    /// Empty for an analysis that measures something else off a frame.
    pub faces: Vec<super::face_detection::MeasuredFace>,
    /// How this frame is LIT, for the analysis that reads a video's segments off its pictures.
    /// `None` for an analysis that measures something else off a frame.
    pub appearance: Option<super::video_segments::FrameAppearance>,
}

/// What one video's bytes carry, inside a PANIC BARRIER, as every read of a caller's container
/// in this workspace is: a demuxer that trips an assertion on a file nobody wrote by the book
/// must leave the analysis with nothing measured rather than take the process down. The start
/// still mints its job, and a job that measured nothing is an answer this service already has.
///
/// `None` for bytes that are not a container this process reads, or that carry no video track:
/// there is nothing measured to report, which is a different thing from a measurement that
/// found nothing.
///
/// CPU-bound, and not a request's work: [`super::video_analysis::start`] runs it on tokio's
/// BLOCKING pool, off the request that started the analysis.
pub fn measured_bytes(media: &[u8], measurement: &Measurement) -> Option<MeasuredMedia> {
    match ::std::panic::catch_unwind(|| measured_container(media, measurement)) {
        Ok(measured) => measured,
        Err(_) => {
            ::tracing::warn!("reading a stored video's container did not complete");
            None
        }
    }
}

/// The read itself, inside the barrier [`measured_bytes`] puts around it.
fn measured_container(media: &[u8], measurement: &Measurement) -> Option<MeasuredMedia> {
    let size = u64::try_from(media.len()).ok()?;
    let mut reader = ::mp4::Mp4Reader::read_header(Cursor::new(media), size).ok()?;
    let track = video_track(&reader)?;
    let metadata = measured_metadata(&reader, &track);
    let frames = if measurement.reads_frames() {
        measured_frames(&mut reader, &track, measurement)
    } else {
        Vec::new()
    };
    Some(MeasuredMedia { metadata, frames })
}

/// The video track of a container, as everything measured off the media is taken from.
///
/// The FIRST video track: a container may carry audio and subtitle tracks beside it, and what
/// a video analysis is about is the pictures.
fn video_track(reader: &::mp4::Mp4Reader<Cursor<&[u8]>>) -> Option<VideoTrack> {
    reader.tracks().values().find_map(|track| {
        if track.track_type().ok()? != ::mp4::TrackType::Video {
            return None;
        }
        Some(VideoTrack {
            id: track.track_id(),
            codec: codec_name(track.media_type().ok()),
            timescale: track.timescale(),
            sample_count: track.sample_count(),
            duration: track.duration(),
            frame_rate: track.frame_rate(),
            width: u32::from(track.width()),
            height: u32::from(track.height()),
            // The parameter sets live in the track's own configuration record rather than in a
            // sample, and a track coded in something else states none: without them no picture
            // of it is decoded, which is media whose properties are measured and whose
            // pictures are not.
            seq_param_set: track.sequence_parameter_set().ok().map(<[u8]>::to_vec),
            pic_param_set: track.picture_parameter_set().ok().map(<[u8]>::to_vec),
        })
    })
}

/// The video track of a stored container, as everything this module needs off it.
#[derive(Debug, Clone)]
struct VideoTrack {
    /// Which track of the file it is.
    id: u32,
    /// The compression its pictures are coded in, as `VideoMetadata.Codec` names it.
    codec: Option<String>,
    /// How many units of time one second of its timeline holds.
    timescale: u32,
    /// How many coded pictures it carries.
    sample_count: u32,
    /// How long it runs.
    duration: Duration,
    /// How many pictures it shows per second.
    frame_rate: f64,
    /// The width the track states, in pixels.
    width: u32,
    /// The height it states.
    height: u32,
    /// The sequence parameter set its pictures are decoded against, where it states one.
    seq_param_set: Option<Vec<u8>>,
    /// Its picture parameter set, for the same reason.
    pic_param_set: Option<Vec<u8>>,
}

/// The media's own properties, as `VideoMetadata` reports them: every member measured off the
/// container, and `ColorRange` absent because the range of luminance values a picture uses is
/// not something read here.
fn measured_metadata(
    reader: &::mp4::Mp4Reader<Cursor<&[u8]>>,
    track: &VideoTrack,
) -> VideoMetadata {
    VideoMetadata {
        codec: track.codec.clone(),
        duration_millis: i64::try_from(track.duration.as_millis()).ok(),
        format: Some(container_format(reader)),
        // `FrameRate` is "number of frames per second in the video", which the track states as
        // its own picture count over its own span.
        frame_rate: Some(track.frame_rate as f32),
        frame_height: measured_side(track.height),
        frame_width: measured_side(track.width),
        color_range: None,
    }
}

/// One side of the measured geometry, as `VideoMetadata` carries it: `FrameWidth` and
/// `FrameHeight` are the measured "pixel dimension of the video", so a track that declares no
/// side reports none rather than a geometry of nothing.
fn measured_side(pixels: u32) -> Option<i64> {
    (pixels > 0).then(|| i64::from(pixels))
}

/// The container the media is, as `VideoMetadata.Format` names it: "possible values are MP4,
/// MOV and AVI" (the member's own documentation), told apart by the brand the file itself
/// declares in its `ftyp` box — the QuickTime brand is a MOV and every other brand this reader
/// opens is an MP4.
fn container_format(reader: &::mp4::Mp4Reader<Cursor<&[u8]>>) -> String {
    let brand = reader.major_brand().to_string();
    if brand.trim_end().eq_ignore_ascii_case("qt") {
        "MOV".to_string()
    } else {
        "MP4".to_string()
    }
}

/// The codec a track's media type names, as `VideoMetadata.Codec` carries it, or `None` for a
/// media type this reader does not name — the codec is a property of the media, so one nothing
/// identified is not reported.
fn codec_name(media_type: Option<::mp4::MediaType>) -> Option<String> {
    match media_type? {
        ::mp4::MediaType::H264 => Some("h264".to_string()),
        ::mp4::MediaType::H265 => Some("hevc".to_string()),
        ::mp4::MediaType::VP9 => Some("vp9".to_string()),
        _ => None,
    }
}

/// The frames of `track` the analysis measures, each with the labels its own pixels carry.
///
/// ONE decoder for the whole track, so a picture is decoded against the pictures before it as
/// the media itself was coded; the samples are walked in order and the frame on display at
/// each sampled moment is the one measured. Every ceiling of this module is applied as the
/// walk goes, so what a long, large or slow-to-decode video costs one start is bounded.
fn measured_frames(
    reader: &mut ::mp4::Mp4Reader<Cursor<&[u8]>>,
    track: &VideoTrack,
    measurement: &Measurement,
) -> Vec<MeasuredFrame> {
    let (Some(seq_param_set), Some(pic_param_set)) =
        (track.seq_param_set.clone(), track.pic_param_set.clone())
    else {
        // A track coded in something this process does not decode: its properties were
        // measured, and no picture of it was.
        return Vec::new();
    };
    if frame_pixels(track.width, track.height) > MAX_FRAME_PIXELS {
        return Vec::new();
    }
    let api = ::openh264::OpenH264API::from_source();
    let Ok(mut decoder) =
        ::openh264::decoder::Decoder::with_api_config(api, ::openh264::decoder::DecoderConfig::new())
    else {
        ::tracing::error!("the H.264 decoder could not be started for a stored video");
        return Vec::new();
    };
    // The parameter sets the track states, in the framing a decoder reads: they are in the
    // container's configuration record rather than in a sample, so every picture handed to the
    // decoder carries them.
    let parameter_sets = h264_mp4::annex_b_parameter_sets(&[seq_param_set, pic_param_set]);
    let deadline = Instant::now().checked_add(MAX_ANALYSIS_TIME);

    let mut measured: Vec<MeasuredFrame> = Vec::new();
    let mut pixels_measured = 0u64;
    // The next moment of the media a frame is measured at: the first picture of the media is
    // always measured, and then one picture per sampling interval.
    let mut next_sample_at = Duration::ZERO;
    let samples = track.sample_count.min(MAX_DECODED_SAMPLES);
    for sample_id in 1..=samples {
        // The deadline never cuts the FIRST measured frame: the first picture of the media is
        // always one of the measured ones ([`FRAME_SAMPLE_INTERVAL`]), and one frame costs a
        // bounded amount ([`MAX_MEASURED_FRAME_PIXELS`]), so there is always a measurement to
        // keep.
        if measured.len() >= MAX_ANALYSED_FRAMES
            || (!measured.is_empty() && past_deadline(deadline))
        {
            break;
        }
        let Ok(Some(sample)) = reader.read_sample(track.id, sample_id) else {
            continue;
        };
        // When this picture stops being the one on display, which is what decides whether it
        // is the picture a sampled moment shows.
        let shown_until = media_moment(
            sample.start_time.saturating_add(u64::from(sample.duration)),
            track.timescale,
        );
        let mut packet = parameter_sets.clone();
        if !h264_mp4::annex_b_from_avcc(&sample.bytes, AVCC_LENGTH_SIZE, &mut packet) {
            // A sample whose length fields do not frame its own bytes: media this process
            // could not read, so nothing is measured off it.
            break;
        }
        let Ok(Some(picture)) = decoder.decode(&packet) else {
            // A sample that yielded no picture leaves the previous one on display: the moments
            // it covers are measured on the next picture that decodes.
            continue;
        };
        if next_sample_at >= shown_until {
            continue;
        }
        let Some(frame) = decoded_frame(&picture) else {
            break;
        };
        pixels_measured =
            pixels_measured.saturating_add(frame_pixels(frame.width(), frame.height()));
        if pixels_measured > MAX_ANALYSED_PIXELS {
            break;
        }
        measured.push(measurement.in_frame(
            // The detectors are run over the frame at the resolution one frame is measured at,
            // which a larger picture is resampled down to.
            &super::face_detection::within_pixel_budget(frame, MAX_MEASURED_FRAME_PIXELS),
            i64::try_from(next_sample_at.as_millis()).unwrap_or_default(),
        ));
        // Every sampled moment this picture is the one on display at is the same measurement,
        // so the next frame measured is the one at the next sampled moment past the span this
        // picture covered. It is COMPUTED and never stepped to: the span comes out of the
        // caller's own container, so stepping one interval at a time would let a single
        // declared duration drive the walk for as long as it liked.
        next_sample_at = next_sampled_moment(shown_until);
    }
    measured
}

/// How many pixels a frame of this geometry holds.
fn frame_pixels(width: u32, height: u32) -> u64 {
    u64::from(width).saturating_mul(u64::from(height))
}

/// Whether the instant the measurement stops at has passed.
///
/// `None` is a deadline this platform's clock could not express, which is no reason to abandon
/// work the ceilings already bound.
fn past_deadline(deadline: Option<Instant>) -> bool {
    deadline.is_some_and(|deadline| Instant::now() >= deadline)
}

/// One decoded picture as the frame a detector of this service measures, or `None` for a
/// picture past [`MAX_FRAME_PIXELS`] or one whose samples do not make an image.
///
/// The geometry is the CODEC's and not the container's, so the frame ceiling is applied to it
/// here as well as to what the container declared: every buffer sized from a geometry is
/// bounded before it is allocated, and the one allocation below is a saturating product of a
/// geometry already held under that ceiling.
fn decoded_frame(picture: &::openh264::decoder::DecodedYUV<'_>) -> Option<::image::DynamicImage> {
    let (width, height) = picture.dimensions();
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return None;
    };
    if frame_pixels(width, height) > MAX_FRAME_PIXELS {
        return None;
    }
    let samples = usize::try_from(frame_pixels(width, height))
        .ok()?
        .saturating_mul(RGB_CHANNELS);
    let mut rgb = ::std::vec![0u8; samples];
    picture.write_rgb8(&mut rgb);
    Some(::image::DynamicImage::ImageRgb8(
        ::image::RgbImage::from_raw(width, height, rgb)?,
    ))
}

/// The moment of the media `units` of a timeline of `timescale` units per second is.
///
/// Both come out of the caller's own container, so the conversion is the NON-PANICKING one: a
/// timeline that states a span no duration can express is read as no span at all rather than
/// taking the thread down.
fn media_moment(units: u64, timescale: u32) -> Duration {
    if timescale == 0 {
        return Duration::ZERO;
    }
    Duration::try_from_secs_f64(units as f64 / f64::from(timescale)).unwrap_or(Duration::ZERO)
}

/// The first sampled moment at or past `shown_until`: the next multiple of
/// [`FRAME_SAMPLE_INTERVAL`] the analysis measures a frame at.
///
/// Computed in ONE step from the span the last measured picture covered, which is a value the
/// caller's own container states: advancing an interval at a time would make the work of
/// passing one sample proportional to the duration that sample declares.
fn next_sampled_moment(shown_until: Duration) -> Duration {
    let interval = FRAME_SAMPLE_INTERVAL.as_millis().max(1);
    let intervals = shown_until.as_millis().div_ceil(interval).max(1);
    let millis = intervals.saturating_mul(interval);
    Duration::from_millis(u64::try_from(millis).unwrap_or(u64::MAX))
}
