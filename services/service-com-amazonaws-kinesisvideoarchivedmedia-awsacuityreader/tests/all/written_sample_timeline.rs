// SPDX-License-Identifier: CC0-1.0

//! The ONE sample-timing rule every media this plane WRITES follows, driven
//! through an operation of each caller that writes samples.
//!
//! Two operations of this service write MP4 samples around the frames an archived
//! fragment carries — the clip `GetClip` muxes across the fragments a range
//! selects, and the MP4 media fragment a streaming session's playback plane serves
//! for one fragment — and both place their samples on a timeline and then let the
//! shared writer time them: each sample lasts until the next one is shown, the
//! last one until the media carrying it ends, and never less than one tick of the
//! written timescale, so no sample is written with a duration a player reads as
//! none.
//!
//! The durations are read back out of the written containers through the same
//! maintained ISO base media reader a player's demuxer uses, so what is asserted
//! is what a client sees — and asserted through BOTH operations over the very same
//! archived fragment, which is what keeps the two callers of that one rule from
//! drifting apart.

use crate::archived_media_read_path::{
    assert_is_mp4, body_json, fragment_number, register_stream, seeded, Harness, MkvFragment,
    T0_SECS,
};
use service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader::state::{
    from_epoch_millis, service_state, ArchivedStream, StoredFragment,
};

/// The region every stream this suite seeds is created in, matching the credential
/// scope the harness signs its requests for.
const REGION: &str = "us-east-1";

/// How many units of time one second of this plane's written media holds: the
/// millisecond, which is the precision the archive stamps its fragments and their
/// durations at. Asserted on every container below, so the tick the sample
/// durations are counted in is a millisecond and the expectations of each row read
/// as milliseconds.
const WRITTEN_TIMESCALE: u32 = 1_000;

/// One archived fragment to seed: where its fragment number comes from, when its
/// producer stamped it as an offset in seconds from [`T0_SECS`], the playback
/// duration the archive records for it, and the Matroska document it is.
struct SeedFragment {
    index: u64,
    offset_secs: i64,
    duration_millis: u64,
    media: Vec<u8>,
}

/// One archived fragment of `frames` of the fixture's coded video from `first`,
/// shown `spacing_ticks` milliseconds apart inside its own Cluster.
fn fragment_media(first: usize, frames: usize, spacing_ticks: i16) -> Vec<u8> {
    let mut fragment = MkvFragment::of(first, frames);
    fragment.spacing_ticks = spacing_ticks;
    fragment.bytes()
}

/// Register `stream` in both planes and append `fragments` to its archive, each
/// stamped with one instant on both clocks — this suite selects on producer
/// timestamps, and a fragment of its own instant is a fragment the selector's
/// deduplication keeps.
fn seed_stream(harness: &Harness, stream: &str, fragments: &[SeedFragment]) {
    let state = service_state(&*harness.engine).expect("the service store");
    let mut state = state.lock();
    let archived = ArchivedStream::new(stream, REGION, from_epoch_millis(T0_SECS * 1000), 24);
    register_stream(&harness.engine, &archived);
    state.put_stream(archived);
    for fragment in fragments {
        let at = from_epoch_millis((T0_SECS + fragment.offset_secs) * 1000);
        assert!(
            state.append_fragment(
                stream,
                StoredFragment::new(
                    fragment_number(fragment.index),
                    at,
                    at,
                    fragment.duration_millis,
                    fragment.media.clone(),
                ),
            ),
            "case seed {stream} fragment {}: the seeded stream must exist",
            fragment.index
        );
    }
}

/// What one written container states about its video track's timeline: the clock
/// its sample durations are counted in, and those durations in order.
struct WrittenTimeline {
    timescale: u32,
    durations: Vec<u32>,
}

/// The timeline `media` states for its one video track, read through the
/// maintained ISO base media reader.
fn written_timeline(case: &str, media: &[u8]) -> WrittenTimeline {
    let size = media.len() as u64;
    let mut reader = ::mp4::Mp4Reader::read_header(std::io::Cursor::new(media), size)
        .unwrap_or_else(|error| {
            panic!("case {case}: the media must read as an MP4 file, got {error}")
        });
    let (id, timescale, count) = {
        let track = reader
            .tracks()
            .values()
            .find(|track| track.track_type().ok() == Some(::mp4::TrackType::Video))
            .unwrap_or_else(|| panic!("case {case}: the media must carry a video track"));
        (track.track_id(), track.timescale(), track.sample_count())
    };
    let durations: Vec<u32> = (1..=count)
        .map(|sample_id| {
            reader
                .read_sample(id, sample_id)
                .ok()
                .flatten()
                .unwrap_or_else(|| panic!("case {case}: sample {sample_id} must be readable"))
                .duration
        })
        .collect();
    WrittenTimeline {
        timescale,
        durations,
    }
}

/// The sample durations `media` carries, in milliseconds, failing `case` when the
/// container does not state a millisecond tick.
fn written_durations(case: &str, media: &[u8]) -> Vec<u32> {
    let timeline = written_timeline(case, media);
    assert_eq!(
        timeline.timescale, WRITTEN_TIMESCALE,
        "case {case}: expected a {WRITTEN_TIMESCALE}-tick timescale, got {}",
        timeline.timescale
    );
    timeline.durations
}

/// A clip of `stream` over the producer-timestamp range `window`, as offsets in
/// seconds from [`T0_SECS`].
async fn clipped(harness: &Harness, case: &str, stream: &str, window: (i64, i64)) -> Vec<u8> {
    let body = serde_json::json!({
        "StreamName": stream,
        "ClipFragmentSelector": {
            "FragmentSelectorType": "PRODUCER_TIMESTAMP",
            "TimestampRange": {
                "StartTimestamp": T0_SECS + window.0,
                "EndTimestamp": T0_SECS + window.1,
            },
        },
    });
    let response = harness.post("/getClip", &body).await;
    assert_eq!(
        response.status().as_u16(),
        200,
        "case {case}: expected HTTP 200 from /getClip, got {} with body {:?}",
        response.status(),
        String::from_utf8_lossy(response.body())
    );
    assert_is_mp4(case, response.body());
    response.body().to_vec()
}

/// The body of a response as text — a playlist, as a player reads one.
fn playlist_text(response: &http::Response<bytes::Bytes>) -> String {
    String::from_utf8_lossy(response.body()).into_owned()
}

/// The resource `relative` names, resolved against the playback URL `base` the way
/// a player resolves a reference inside a playlist.
///
/// Composed here rather than reused: the sibling suite's resolver is private to it.
fn sibling_url(base: &str, relative: &str) -> String {
    let (prefix, _) = base
        .rsplit_once('/')
        .unwrap_or_else(|| panic!("the playback URL {base:?} carries a path"));
    format!("{prefix}/{relative}")
}

/// The lines of a playlist that NAME a resource: everything that is neither blank
/// nor a tag, which in a master playlist is its variants and in a media playlist is
/// its segments.
fn named_resources(document: &str) -> Vec<String> {
    document
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// The MP4 media fragments an ON_DEMAND streaming session over `stream` serves, in
/// playlist order — followed the way a media player follows them: the session URL
/// to its master playlist, that to its media playlist, and that to each segment.
async fn session_media_fragments(
    harness: &Harness,
    case: &str,
    stream: &str,
    window: (i64, i64),
) -> Vec<Vec<u8>> {
    let body = serde_json::json!({
        "StreamName": stream,
        "PlaybackMode": "ON_DEMAND",
        "HLSFragmentSelector": {
            "FragmentSelectorType": "PRODUCER_TIMESTAMP",
            "TimestampRange": {
                "StartTimestamp": T0_SECS + window.0,
                "EndTimestamp": T0_SECS + window.1,
            },
        },
    });
    let response = harness.post("/getHLSStreamingSessionURL", &body).await;
    assert_eq!(
        response.status().as_u16(),
        200,
        "case {case}: expected HTTP 200 from /getHLSStreamingSessionURL, got {} with body {:?}",
        response.status(),
        String::from_utf8_lossy(response.body())
    );
    let url = body_json(&response)["HLSStreamingSessionURL"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        !url.is_empty(),
        "case {case}: the session must report an HLSStreamingSessionURL, got {:?}",
        String::from_utf8_lossy(response.body())
    );

    let master = playlist_text(&harness.fetch(&url).await);
    let variant = named_resources(&master)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case}: the master playlist must name a media playlist"));
    let playlist = playlist_text(&harness.fetch(&sibling_url(&url, &variant)).await);
    let segments = named_resources(&playlist);
    assert!(
        !segments.is_empty(),
        "case {case}: the media playlist must name its segments, got {playlist:?}"
    );
    let mut served = Vec::with_capacity(segments.len());
    for segment in &segments {
        let response = harness.fetch(&sibling_url(&url, segment)).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {case}: expected HTTP 200 for the media fragment {segment:?}, got {}",
            response.status()
        );
        let bytes = response.body().to_vec();
        assert_is_mp4(case, &bytes);
        served.push(bytes);
    }
    served
}

/// One fragment whose written timeline both operations must state the same way:
/// how many frames its Cluster carries, how far apart they are shown, the playback
/// duration the archive records for it, and the sample durations the written media
/// must carry, in milliseconds.
struct TimelineRow {
    case: &'static str,
    frames: usize,
    spacing_ticks: i16,
    duration_millis: u64,
    expected: &'static [u32],
}

/// RULE: a sample of the media this plane writes lasts until the next sample is
/// shown, the last sample lasts until the media carrying it ends, and no sample
/// lasts less than one tick of the written timescale — the same rule whichever
/// operation writes the samples, so one archived fragment is timed identically by
/// the clip `GetClip` muxes and by the MP4 media fragment a session serves.
///
/// The rows differ along what the rule generalises over: how many samples the
/// media carries (one, two, three, four, five), how far apart they are shown
/// (nothing, tens of milliseconds, a whole second), and where the recorded end of
/// the media falls relative to the last sample (past it, exactly on it, before
/// it) — the last two being the cases the one-tick floor is there for.
#[tokio::test]
async fn a_written_sample_lasts_until_the_next_one_or_the_end_of_its_media() {
    let rows: &[TimelineRow] = &[
        TimelineRow {
            case: "two frames and a duration running past the last of them",
            frames: 2,
            spacing_ticks: 33,
            duration_millis: 2_000,
            expected: &[33, 1_967],
        },
        TimelineRow {
            case: "one frame, which lasts the whole recorded duration",
            frames: 1,
            spacing_ticks: 33,
            duration_millis: 1_500,
            expected: &[1_500],
        },
        TimelineRow {
            case: "a duration ending exactly at the last frame",
            frames: 3,
            spacing_ticks: 40,
            duration_millis: 80,
            expected: &[40, 40, 1],
        },
        TimelineRow {
            case: "a duration ending before the last frame is shown",
            frames: 4,
            spacing_ticks: 50,
            duration_millis: 100,
            expected: &[50, 50, 50, 1],
        },
        TimelineRow {
            case: "frames the container shows at one instant",
            frames: 3,
            spacing_ticks: 0,
            duration_millis: 500,
            expected: &[1, 1, 500],
        },
        TimelineRow {
            case: "frames a whole second apart",
            frames: 5,
            spacing_ticks: 1_000,
            duration_millis: 6_000,
            expected: &[1_000, 1_000, 1_000, 1_000, 2_000],
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let harness = seeded();
        let stream = format!("written-timeline-stream-{index}");
        seed_stream(
            &harness,
            &stream,
            &[SeedFragment {
                index: index as u64,
                offset_secs: 0,
                duration_millis: row.duration_millis,
                media: fragment_media(index, row.frames, row.spacing_ticks),
            }],
        );

        // The clip: the one selected fragment, placed on the clip's timeline by the
        // timestamp it was selected on, so the clip's media ends where that
        // fragment's recorded duration does.
        let clip_case = format!("{}, as the clip GetClip muxes", row.case);
        let clip = clipped(&harness, &clip_case, &stream, (-1, 60)).await;
        let clip_durations = written_durations(&clip_case, &clip);
        assert_eq!(
            clip_durations,
            row.expected.to_vec(),
            "case {clip_case}: expected the sample durations {:?} in milliseconds, got {:?}",
            row.expected,
            clip_durations
        );

        // The session's media fragment: the same frames and the same recorded
        // duration, reached through the playback plane instead.
        let served_case = format!("{}, as a session's MP4 media fragment", row.case);
        let served = session_media_fragments(&harness, &served_case, &stream, (-1, 60)).await;
        assert_eq!(
            served.len(),
            1,
            "case {served_case}: expected one media fragment per archived fragment, got {}",
            served.len()
        );
        let served_durations = written_durations(&served_case, &served[0]);
        assert_eq!(
            served_durations,
            row.expected.to_vec(),
            "case {served_case}: expected the sample durations {:?} in milliseconds, got {:?}",
            row.expected,
            served_durations
        );
        assert_eq!(
            served_durations, clip_durations,
            "case {}: both operations must time one archived fragment the same way, got {:?} \
             from the clip and {:?} from the session's media fragment",
            row.case, clip_durations, served_durations
        );
    }
}

/// One clip over SEVERAL fragments: each fragment's placement in seconds from
/// [`T0_SECS`], how many frames it carries, how far apart they are shown and the
/// duration the archive records for it, with the sample durations the clip must
/// carry.
struct ClipRow {
    case: &'static str,
    /// (placement in seconds, frames, spacing in milliseconds, recorded duration)
    fragments: &'static [(i64, usize, i16, u64)],
    expected: &'static [u32],
}

/// RULE: across the fragments one clip carries, a sample still lasts until the
/// next sample of the clip's timeline is shown — the next fragment's first frame
/// included — and the last sample lasts until the end of the media the clip
/// carries, which is the latest end any fragment that put a sample in it records.
///
/// The rows differ along which fragment's recorded end is the clip's own: the last
/// one placed, or an earlier one whose duration runs past it.
#[tokio::test]
async fn a_clip_times_its_last_sample_against_the_end_of_the_media_it_carries() {
    let rows: &[ClipRow] = &[
        ClipRow {
            case: "the last fragment placed is the one that ends last",
            fragments: &[(0, 2, 33, 1_000), (2, 2, 50, 3_000)],
            // 0 ms and 33 ms from the first fragment, 2_000 ms and 2_050 ms from
            // the second, with the media ending at 2_000 + 3_000.
            expected: &[33, 1_967, 50, 2_950],
        },
        ClipRow {
            case: "an earlier fragment's duration runs past the last one placed",
            fragments: &[(0, 2, 33, 9_000), (2, 2, 50, 100)],
            // The same four instants, with the media ending at 0 + 9_000.
            expected: &[33, 1_967, 50, 6_950],
        },
    ];

    for (row_index, row) in rows.iter().enumerate() {
        let harness = seeded();
        let stream = format!("clip-timeline-stream-{row_index}");
        let seeded_fragments: Vec<SeedFragment> = row
            .fragments
            .iter()
            .copied()
            .enumerate()
            .map(
                |(position, (offset_secs, frames, spacing_ticks, duration_millis))| SeedFragment {
                    index: position as u64,
                    offset_secs,
                    duration_millis,
                    media: fragment_media(position * 4, frames, spacing_ticks),
                },
            )
            .collect();
        seed_stream(&harness, &stream, &seeded_fragments);

        let clip = clipped(&harness, row.case, &stream, (-1, 60)).await;
        let durations = written_durations(row.case, &clip);
        assert_eq!(
            durations,
            row.expected.to_vec(),
            "case {}: expected the sample durations {:?} in milliseconds, got {:?}",
            row.case,
            row.expected,
            durations
        );
    }
}
