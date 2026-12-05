// SPDX-License-Identifier: CC0-1.0

//! Where one SHOT of a stored video ends and the next begins, and which stretches of it are
//! BLACK: the segments a stored-video segment analysis reports, measured off the media's own
//! pictures.
//!
//! `GetSegmentDetection` reports "an array of segments detected in a video. The array is sorted
//! by the segment types (TECHNICAL_CUE or SHOT) specified in the SegmentTypes input parameter of
//! StartSegmentDetection. Within each segment type the array is sorted by timestamp values", so
//! what that operation answers has to be a MEASUREMENT of the media its own start was given or
//! it is nothing. Both kinds of segment this module reports are measurements of the decoded
//! pictures rather than a judgement about the production:
//!
//! * a SHOT is one continuous take, so the boundary between two shots is the moment the picture
//!   stops continuing the one before it. Each frame the start sampled
//!   ([`super::video_media`]) is summarised by the distribution of its own luminance, and a
//!   boundary falls where two consecutive summaries differ by more than
//!   [`SHOT_BOUNDARY_DISTANCE`]. The media's own start and end are boundaries as well, so a
//!   video that never cuts is ONE shot covering it.
//! * the TECHNICAL_CUE this module measures is a BLACK stretch, which the API itself defines in
//!   pixels: "the maximum black pixel value is computed as follows: max_black_pixel_value =
//!   minimum_luminance + MaxPixelThreshold * luminance_range", and a frame is a black frame when
//!   at least `MinCoveragePercentage` of "the pixels in a frame … have a luminance below" it,
//!   "calculated using the BT.709 matrix"
//!   (`smithy_query(query="shape",shape="BlackFrame")`). A stretch of black frames is reported
//!   as the [`BLACK_FRAMES_CUE`] cue and the stretches beside them as [`CONTENT_CUE`]. The
//!   other `TechnicalCueType` values — colour bars, a slate, a studio logo, opening or end
//!   credits — are a trained classifier's judgement ABOUT the production, which nothing in this
//!   process makes, so no segment is ever reported under one of them.
//!
//! Every member of a reported segment is derived from that same measurement: the timestamps
//! from the moments of the media the sampled frames were taken at and the duration the
//! container declares, the duration from those two, the frame numbers and the SMPTE timecodes
//! from the frame rate the container declares, and the confidence from how strongly the
//! measurement itself separates the segment from its neighbours. A member nothing measured is
//! left ABSENT rather than filled in: media whose frame rate the container does not declare
//! reports no frame number and no timecode, and media whose pictures could not be decoded
//! reports no segment at all.
//!
//! What the measurement cannot see, this module does not report: the frames are SAMPLED
//! ([`super::video_media::FRAME_SAMPLE_INTERVAL`], [`super::video_media::MAX_ANALYSED_FRAMES`]),
//! so a boundary falls at a sampled moment, and nothing was measured after the last sampled
//! frame, which is why the last segment of each kind runs to the end of the media.
//!
//! What it COSTS is bounded by those same ceilings: measuring one frame is a single pass over
//! the pixels of a frame already held under [`super::video_media`]'s own pixel ceilings, and
//! what a job keeps per frame is the [`LUMA_BANDS`] shares below rather than the picture, so
//! neither the work nor the store grows with how large or how long the caller's media is.

use crate::ops::types::{SegmentDetection, ShotSegment, TechnicalCueSegment, VideoMetadata};

use super::video_media::{MeasuredFrame, MeasuredMedia};

/// The version of the segment detector that measured a reported segment, which
/// `SegmentTypeInfo.ModelVersion` carries: "the version of the model used to detect segments"
/// (`smithy_query(query="shape",shape="SegmentTypeInfo")`). It is an opaque string on the wire;
/// this detector is one generation, so one value is pinned for it.
pub const SEGMENT_MODEL_VERSION: &str = "1.0";

/// The two kinds of segment the model admits: "valid values are TECHNICAL_CUE and SHOT"
/// (`smithy_query(query="shape",shape="SegmentType")`).
pub const SHOT_SEGMENT_TYPE: &str = "SHOT";
pub const TECHNICAL_CUE_SEGMENT_TYPE: &str = "TECHNICAL_CUE";

/// The two `TechnicalCueType` values this detector measures: a stretch of black frames, and the
/// stretch of picture beside it (`smithy_query(query="shape",shape="TechnicalCueType")` models
/// five more, each a judgement about the production rather than a measurement of the pixels).
pub const BLACK_FRAMES_CUE: &str = "BlackFrames";
pub const CONTENT_CUE: &str = "Content";

/// The bounds a reported confidence lies between: `SegmentConfidence` is "range 50..100"
/// (`smithy_query(query="shape",shape="SegmentConfidence")`), which is also the floor a start
/// that named no `MinSegmentConfidence` leaves its segments at — "if you don't specify
/// MinSegmentConfidence, the GetSegmentDetection returns segments with confidence values greater
/// than or equal to 50 percent" (the member's own documentation).
pub const MIN_SEGMENT_CONFIDENCE: f32 = 50.0;
pub const MAX_SEGMENT_CONFIDENCE: f32 = 100.0;

/// The share of the luminance range a pixel is black below when the start named no
/// `MaxPixelThreshold`: "the default value of MaxPixelThreshold is 0.2, which maps to a
/// max_black_pixel_value of 51 for a full range video"
/// (`smithy_query(query="doc",shape="BlackFrame",member="MaxPixelThreshold")`).
pub const DEFAULT_MAX_PIXEL_THRESHOLD: f32 = 0.2;

/// How much of a frame has to be black for the frame to be one when the start named no
/// `MinCoveragePercentage`: "the default value is 99, which means at least 99% of all pixels in
/// the frame are black pixels as per the MaxPixelThreshold set" (the member's own
/// documentation).
pub const DEFAULT_MIN_COVERAGE_PERCENTAGE: f32 = 99.0;

/// The luminance values a pixel of a full-range video takes, which the black level is a share
/// of: "in a full color range video, luminance values range from 0-255"
/// (`smithy_query(query="doc",shape="BlackFrame",member="MaxPixelThreshold")`). The range a
/// particular clip uses is not something measured off the media — `VideoMetadata.ColorRange`
/// stays absent for that reason — so the full range the member's own worked example uses is the
/// one applied here.
const FULL_RANGE_MIN_LUMINANCE: f32 = 0.0;
const FULL_RANGE_LUMINANCE: f32 = 255.0;

/// How many bands one frame's luminance is summarised in, and how wide each band is on the
/// 0..255 scale a decoded pixel's luminance is measured on.
///
/// NOT an AWS value: it is how coarsely this detector compares two pictures. Coarse enough that
/// the grain and the drift within one take do not read as a boundary, fine enough that two
/// different takes do.
const LUMA_BANDS: usize = 16;
const LUMA_BAND_WIDTH: usize = 256 / LUMA_BANDS;

/// How differently two consecutive sampled frames have to be lit before the picture has stopped
/// continuing the one before it, on the 0..1 scale [`FrameAppearance::distance`] measures.
///
/// NOT an AWS value: AWS publishes no boundary criterion, so this is this detector's own.
const SHOT_BOUNDARY_DISTANCE: f32 = 0.4;

/// How much of a second one frame of the timecode is, as the SMPTE timecodes are computed over.
const MILLIS_PER_SECOND: i64 = 1_000;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;

/// How far a frame rate may be off a whole number of frames per second and still be counted one.
///
/// A drop-frame timecode is the one the broadcast rates that are NOT a whole number of frames
/// per second are counted in, and `StartTimecodeSMPTE` is "in HH:MM:SS:fr format (and ;fr for
/// drop frame-rates)" (`smithy_query(query="shape",shape="SegmentDetection")`), so the
/// separator follows the rate the container declares.
const WHOLE_FRAME_RATE_TOLERANCE: f32 = 0.01;

/// What one sampled frame LOOKS like, as this detector compares two pictures and tells a black
/// frame from a picture: the share of its pixels that are black, and how its luminance is
/// distributed.
///
/// It is a summary and not the picture: a frame's pixels are not kept, so a job remembers a
/// bounded amount per frame however large the media is.
#[derive(Debug, Clone)]
pub struct FrameAppearance {
    /// The share of this frame's pixels whose luminance is at or below the black level the
    /// start's own `BlackFrame.MaxPixelThreshold` puts it at, between 0 and 1.
    pub black_coverage: f32,
    /// The share of this frame's pixels falling in each luminance band, which is what two
    /// consecutive frames are compared by.
    pub luma_profile: [f32; LUMA_BANDS],
}

impl FrameAppearance {
    /// How differently `self` and `other` are lit, between 0 (the same distribution) and 1 (no
    /// band in common): half the total absolute difference between the two distributions, which
    /// is the share of the picture that changed band.
    pub fn distance(&self, other: &Self) -> f32 {
        let total: f32 = self
            .luma_profile
            .iter()
            .zip(other.luma_profile.iter())
            .map(|(mine, theirs)| (mine - theirs).abs())
            .sum();
        (total / 2.0).clamp(0.0, 1.0)
    }

    /// Whether this frame is a BLACK frame when at least `min_coverage_percentage` of a frame's
    /// pixels have to be black for it to be one.
    fn is_black(&self, min_coverage_percentage: f32) -> bool {
        self.black_coverage * 100.0 >= min_coverage_percentage
    }
}

/// The largest luminance a pixel may carry and still be black, for a start that stated
/// `max_pixel_threshold`: "max_black_pixel_value = minimum_luminance + MaxPixelThreshold *
/// luminance_range".
pub fn black_level(max_pixel_threshold: Option<f32>) -> u8 {
    let share = max_pixel_threshold
        .unwrap_or(DEFAULT_MAX_PIXEL_THRESHOLD)
        .clamp(0.0, 1.0);
    let level = FULL_RANGE_MIN_LUMINANCE + share * FULL_RANGE_LUMINANCE;
    level.round().clamp(0.0, FULL_RANGE_LUMINANCE) as u8
}

/// What one decoded frame looks like, measured off its own pixels.
///
/// The luminance is the one AWS states the black-frame rule in — "luminance is calculated using
/// the BT.709 matrix" — which is the conversion the image crate's own grey-scale reading applies.
pub fn appearance_of_decoded_frame(
    frame: &::image::DynamicImage,
    black_level: u8,
) -> FrameAppearance {
    let luma = frame.to_luma8();
    let mut counted = [0u64; LUMA_BANDS];
    let mut black = 0u64;
    let mut pixels = 0u64;
    for pixel in luma.pixels() {
        let value = pixel.0[0];
        let band = (usize::from(value) / LUMA_BAND_WIDTH).min(LUMA_BANDS - 1);
        if let Some(count) = counted.get_mut(band) {
            *count = count.saturating_add(1);
        }
        if value <= black_level {
            black = black.saturating_add(1);
        }
        pixels = pixels.saturating_add(1);
    }
    if pixels == 0 {
        return FrameAppearance {
            black_coverage: 0.0,
            luma_profile: [0.0; LUMA_BANDS],
        };
    }
    let mut luma_profile = [0.0f32; LUMA_BANDS];
    for (share, count) in luma_profile.iter_mut().zip(counted.iter()) {
        *share = *count as f32 / pixels as f32;
    }
    FrameAppearance {
        black_coverage: black as f32 / pixels as f32,
        luma_profile,
    }
}

/// The narrowing the start of an analysis asked its segments to be reported under: "Amazon
/// Rekognition Video doesn't return any segments with a confidence level lower than this
/// specified value" (`MinSegmentConfidence`, one per kind), and how much of a frame has to be
/// black for it to be a black frame (`BlackFrame.MinCoveragePercentage`).
#[derive(Debug, Clone, Copy)]
pub struct SegmentFilters {
    /// `Filters.ShotFilter.MinSegmentConfidence`.
    pub shot_min_confidence: f32,
    /// `Filters.TechnicalCueFilter.MinSegmentConfidence`.
    pub technical_cue_min_confidence: f32,
    /// `Filters.TechnicalCueFilter.BlackFrame.MinCoveragePercentage`.
    pub black_frame_min_coverage: f32,
}

impl Default for SegmentFilters {
    /// The narrowing a start that stated no filter asked for: the documented floor of each
    /// kind, and the documented black-frame coverage.
    fn default() -> Self {
        Self {
            shot_min_confidence: MIN_SEGMENT_CONFIDENCE,
            technical_cue_min_confidence: MIN_SEGMENT_CONFIDENCE,
            black_frame_min_coverage: DEFAULT_MIN_COVERAGE_PERCENTAGE,
        }
    }
}

/// The segments of `media` a finished analysis reports, for the kinds `segment_types` was asked
/// for and under the narrowing `filters` states.
///
/// "The array is sorted by the segment types … specified in the SegmentTypes input parameter …
/// Within each segment type the array is sorted by timestamp values", so the kinds come in the
/// order the start named them and each kind's own segments in the order of the media's timeline.
/// Media whose pictures were not decoded measured no appearance at all, so it reports no
/// segment rather than one nothing measured.
pub fn detected_segments(
    media: &MeasuredMedia,
    segment_types: &[&str],
    filters: SegmentFilters,
) -> Vec<SegmentDetection> {
    let measured: Vec<(i64, &FrameAppearance)> = media
        .frames
        .iter()
        .filter_map(|frame: &MeasuredFrame| {
            frame
                .appearance
                .as_ref()
                .map(|appearance| (frame.timestamp_millis, appearance))
        })
        .collect();
    if measured.is_empty() {
        return Vec::new();
    }
    let span = MeasuredSpan {
        ends_at: media_ends_at(&measured, &media.metadata),
        frame_rate: measured_frame_rate(&media.metadata),
    };

    let mut detected = Vec::new();
    for segment_type in segment_types {
        match *segment_type {
            SHOT_SEGMENT_TYPE => detected.extend(shots(&measured, span, filters)),
            TECHNICAL_CUE_SEGMENT_TYPE => {
                detected.extend(technical_cues(&measured, span, filters));
            }
            // A kind the model does not admit asks for nothing this detector measures; the
            // modelled enum is enforced before a start records one at all.
            _ => {}
        }
    }
    detected
}

/// What the measured media is measured AGAINST: where it ends, and how many frames a second of
/// it shows.
#[derive(Debug, Clone, Copy)]
struct MeasuredSpan {
    /// The moment the media ends, which is where the last segment of each kind runs to.
    ends_at: i64,
    /// The frame rate the container declares, when it declares one above zero.
    frame_rate: Option<f32>,
}

/// The shots of the measured frames: one segment per run of frames that continue each other,
/// indexed in the order of the media's timeline.
fn shots(
    measured: &[(i64, &FrameAppearance)],
    span: MeasuredSpan,
    filters: SegmentFilters,
) -> Vec<SegmentDetection> {
    // How strongly a boundary falls before each measured frame. The media's own start is a
    // boundary of its own: the picture before the first frame is no picture at all.
    let mut boundaries: Vec<f32> = Vec::with_capacity(measured.len());
    boundaries.extend(measured.first().map(|_| 1.0));
    for pair in measured.windows(2) {
        let strength = match (pair.first(), pair.last()) {
            (Some((_, before)), Some((_, after))) => before.distance(after),
            // A window of two holds two frames; a pair that does not continues the run.
            _ => 0.0,
        };
        boundaries.push(strength);
    }

    // Where each run of frames continuing each other opens, and how strongly the picture
    // changed there.
    let mut opens: Vec<(usize, f32)> = Vec::new();
    for (index, strength) in boundaries.iter().copied().enumerate() {
        if opens.is_empty() || strength >= SHOT_BOUNDARY_DISTANCE {
            opens.push((index, strength));
        }
    }

    opens
        .iter()
        .enumerate()
        .map(|(shot, (first, opens_with))| {
            let next = opens.get(shot.saturating_add(1)).copied();
            // The shot runs to the next boundary, and the last one to the end of the media:
            // nothing after the last sampled frame was measured, so no boundary was measured
            // there either.
            let start = moment_of(measured, *first).unwrap_or_default();
            let end = next
                .and_then(|(next, _)| moment_of(measured, next))
                .unwrap_or(span.ends_at);
            // How certain the run is to be one shot: how strongly the picture changed at the
            // two boundaries it lies between. The media's own end closes the last shot as
            // surely as its start opens the first.
            let closes_with = next.map_or(1.0, |(_, strength)| strength);
            let confidence = measured_confidence((opens_with + closes_with) / 2.0);
            let mut segment = measured_segment(SHOT_SEGMENT_TYPE, start, end, span);
            segment.shot_segment = Some(ShotSegment {
                index: Some(i64::try_from(shot).unwrap_or(i64::MAX)),
                confidence: Some(confidence),
            });
            segment
        })
        // "Amazon Rekognition Video doesn't return any segments with a confidence level lower
        // than this specified value": a shot measured below the floor the start asked for is
        // not reported, and the shots beside it keep the index they were detected under.
        .filter(|segment| reported_above(segment_confidence(segment), filters.shot_min_confidence))
        .collect()
}

/// The technical cues of the measured frames: one segment per run of frames that are black, and
/// one per run of frames that are not.
fn technical_cues(
    measured: &[(i64, &FrameAppearance)],
    span: MeasuredSpan,
    filters: SegmentFilters,
) -> Vec<SegmentDetection> {
    let black: Vec<bool> = measured
        .iter()
        .map(|(_, appearance)| appearance.is_black(filters.black_frame_min_coverage))
        .collect();
    // Where each run of frames that are all black, or all not, opens.
    let mut opens: Vec<(usize, bool)> = Vec::new();
    for (index, is_black) in black.iter().copied().enumerate() {
        if opens
            .last()
            .is_none_or(|(_, previous)| *previous != is_black)
        {
            opens.push((index, is_black));
        }
    }

    opens
        .iter()
        .enumerate()
        .map(|(cue, (first, is_black))| {
            let next = opens.get(cue.saturating_add(1)).map(|(next, _)| *next);
            let start = moment_of(measured, *first).unwrap_or_default();
            let end = next
                .and_then(|next| moment_of(measured, next))
                .unwrap_or(span.ends_at);
            // How much of this run's own pictures was black: the measurement the cue IS, and
            // what the confidence in it is read off — a run of black frames is the more
            // certainly black the more of it was black, and a run of picture the more certainly
            // picture the less of it was.
            let coverage = mean_black_coverage(
                measured
                    .get(*first..next.unwrap_or(measured.len()))
                    .unwrap_or_default(),
            );
            let (cue_type, measure) = if *is_black {
                (BLACK_FRAMES_CUE, coverage)
            } else {
                (CONTENT_CUE, 1.0 - coverage)
            };
            let mut segment = measured_segment(TECHNICAL_CUE_SEGMENT_TYPE, start, end, span);
            segment.technical_cue_segment = Some(TechnicalCueSegment {
                r#type: Some(cue_type.to_string()),
                confidence: Some(measured_confidence(measure)),
            });
            segment
        })
        .filter(|segment| {
            reported_above(
                segment_confidence(segment),
                filters.technical_cue_min_confidence,
            )
        })
        .collect()
}

/// The share of the pixels of `run`'s own frames that were black.
fn mean_black_coverage(run: &[(i64, &FrameAppearance)]) -> f32 {
    if run.is_empty() {
        return 0.0;
    }
    let total: f32 = run
        .iter()
        .map(|(_, appearance)| appearance.black_coverage)
        .sum();
    (total / run.len() as f32).clamp(0.0, 1.0)
}

/// The moment of the media the measured frame at `index` was taken at.
fn moment_of(measured: &[(i64, &FrameAppearance)], index: usize) -> Option<i64> {
    measured.get(index).map(|(at, _)| *at)
}

/// The members every reported segment carries, whichever kind it is: where it starts and ends in
/// the media's own timeline, how long it runs, and the frame numbers and SMPTE timecodes of
/// those moments.
fn measured_segment(
    segment_type: &str,
    start: i64,
    end: i64,
    span: MeasuredSpan,
) -> SegmentDetection {
    let end = end.max(start);
    // "The duration of the detected segment in milliseconds", which is what the two moments it
    // lies between make it.
    let duration = end.saturating_sub(start);
    // "The frame number of the start of a video segment, using a frame index that starts with
    // 0" — which the rate the container declares is what turns a moment into. Media that
    // declares no rate has no frame numbering and no timecode measured off it, so a segment of
    // it carries neither rather than one counted at a rate nothing stated.
    let frames = span.frame_rate.map(|rate| frame_span(start, end, rate));
    SegmentDetection {
        r#type: Some(segment_type.to_string()),
        start_timestamp_millis: start,
        end_timestamp_millis: end,
        duration_millis: Some(duration),
        start_timecode_smpte: span.frame_rate.map(|rate| smpte_timecode(start, rate)),
        end_timecode_smpte: span.frame_rate.map(|rate| smpte_timecode(end, rate)),
        duration_smpte: span.frame_rate.map(|rate| smpte_timecode(duration, rate)),
        technical_cue_segment: None,
        shot_segment: None,
        start_frame_number: frames.map(|frames| frames.start),
        end_frame_number: frames.map(|frames| frames.end),
        duration_frames: frames.map(|frames| frames.count),
    }
}

/// A segment's span counted in frames rather than milliseconds.
#[derive(Debug, Clone, Copy)]
struct FrameSpan {
    /// `StartFrameNumber`: the frame the segment starts on, on a frame index starting at 0.
    start: i64,
    /// `EndFrameNumber`: the last frame the segment covers, which is the frame before the one
    /// the segment after it starts on.
    end: i64,
    /// `DurationFrames`: "the duration of a video segment, expressed in frames" — the frames
    /// from the first to the last, both of them covered by this segment.
    count: i64,
}

/// The frames of a segment running from `start` to `end` on media showing `rate` frames a
/// second.
fn frame_span(start: i64, end: i64, rate: f32) -> FrameSpan {
    let first = frame_at(start, rate);
    let last = frame_at(end, rate).saturating_sub(1).max(first);
    FrameSpan {
        start: first,
        end: last,
        count: last.saturating_sub(first).saturating_add(1),
    }
}

/// The frame of media showing `rate` frames a second that is on display at `millis`, on a frame
/// index starting at 0.
fn frame_at(millis: i64, rate: f32) -> i64 {
    let frames = millis as f64 * f64::from(rate) / MILLIS_PER_SECOND as f64;
    if !frames.is_finite() || frames <= 0.0 {
        return 0;
    }
    frames.floor() as i64
}

/// `millis` of the media as the SMPTE timecode a segment reports it in: "HH:MM:SS:fr format (and
/// ;fr for drop frame-rates)", the frame part being the frame of the second the moment falls in.
fn smpte_timecode(millis: i64, rate: f32) -> String {
    let millis = millis.max(0);
    let seconds = millis / MILLIS_PER_SECOND;
    let frame = frame_at(millis % MILLIS_PER_SECOND, rate);
    let separator = if drop_frame_rate(rate) { ';' } else { ':' };
    format!(
        "{:02}:{:02}:{:02}{separator}{:02}",
        seconds / SECONDS_PER_HOUR,
        (seconds / SECONDS_PER_MINUTE) % SECONDS_PER_MINUTE,
        seconds % SECONDS_PER_MINUTE,
        frame
    )
}

/// Whether media showing `rate` frames a second is counted in drop-frame timecode: the rates
/// that are not a whole number of frames per second are.
fn drop_frame_rate(rate: f32) -> bool {
    (rate - rate.round()).abs() > WHOLE_FRAME_RATE_TOLERANCE
}

/// The confidence a measurement of strength `measure` (between 0 and 1) is reported with, over
/// the range the model admits for one.
fn measured_confidence(measure: f32) -> f32 {
    let measure = if measure.is_finite() {
        measure.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (MIN_SEGMENT_CONFIDENCE + measure * (MAX_SEGMENT_CONFIDENCE - MIN_SEGMENT_CONFIDENCE))
        .clamp(MIN_SEGMENT_CONFIDENCE, MAX_SEGMENT_CONFIDENCE)
}

/// The confidence a built segment carries, whichever kind it is.
fn segment_confidence(segment: &SegmentDetection) -> Option<f32> {
    segment
        .shot_segment
        .as_ref()
        .and_then(|shot| shot.confidence)
        .or_else(|| {
            segment
                .technical_cue_segment
                .as_ref()
                .and_then(|cue| cue.confidence)
        })
}

/// Whether a segment measured at `confidence` is above the floor the start asked for.
fn reported_above(confidence: Option<f32>, floor: f32) -> bool {
    confidence.is_none_or(|confidence| confidence >= floor)
}

/// The moment the measured media ends, which the last segment of each kind runs to: the duration
/// the container declares, or the last moment a frame was measured at for media that declares
/// none or declares one before that moment.
fn media_ends_at(measured: &[(i64, &FrameAppearance)], metadata: &VideoMetadata) -> i64 {
    let last_measured = measured.last().map_or(0, |(at, _)| *at);
    metadata
        .duration_millis
        .filter(|duration| *duration >= last_measured)
        .unwrap_or(last_measured)
}

/// The frame rate the container declares, when it declares one a frame can be counted at.
fn measured_frame_rate(metadata: &VideoMetadata) -> Option<f32> {
    metadata
        .frame_rate
        .filter(|rate| rate.is_finite() && *rate > 0.0)
}
