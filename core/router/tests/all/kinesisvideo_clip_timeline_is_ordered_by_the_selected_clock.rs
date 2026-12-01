// SPDX-License-Identifier: CC0-1.0

//! The TIMELINE a downloaded clip puts the archived frames on.
//!
//! The rule under test: **a clip's video track is written on a timeline that does not run
//! backwards** — its samples are ordered by the instant they are shown, read on the clock
//! the request's `ClipFragmentSelector` selected on, and each sample then lasts until the
//! next one is shown (the last until the media carrying it ends), never less than one tick
//! of the track's own timescale. A span the written timescale cannot state — a sample
//! duration is a 32-bit count of those ticks — is refused with the modelled
//! `InvalidMediaFrameException` rather than written as some other number.
//!
//! Neither the order nor the span comes for free: a stream's archive is held in
//! fragment-NUMBER order, and a fragment number says nothing about either of the two
//! timestamps a selector may read — a producer may stamp fragments in any order, and a
//! selection on server timestamps is not a selection on the numbering either — while the
//! offsets inside one fragment are whatever its container's own Cluster states.
//!
//! One clause of the selector's own documentation shapes WHICH fragments reach that
//! timeline: "Fragments that have duplicate producer timestamps are deduplicated… only the
//! oldest ingested collection of fragments are returned"
//! (`smithy_query(query="doc",shape="ClipFragmentSelector")`), so a producer timestamp
//! several fragments repeat is carried by the oldest INGESTED of them alone, while a
//! selection on server timestamps — the instant the service received the fragment, which
//! identifies it — carries them all.
//!
//! Two crates have to agree for such a call to be answered at all — the Kinesis Video
//! Streams control plane is where a stream EXISTS (`CreateStream`), and the archived-media
//! reader resolves the request's identifier in that registry and clips the archive held
//! under the ARN it hands back — so the suite lives here and creates its stream through the
//! control plane, exactly as a client does.
//!
//! The rows differ along what the rule generalises over: whether the stamps ascend with the
//! numbering, descend against it or repeat; which clock the selector reads; how far apart
//! two samples sit (one instant, seconds, hours, the largest span one sample can state, and
//! one millisecond past it); and whether the two samples belong to two fragments or to one
//! fragment's own Cluster.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader as archived_media;

use archived_media::state::{
    from_epoch_millis, service_state, ArchivedStream, StoredFragment, ARCHIVE_CONTENT_TYPE,
};

// The archived Matroska document one fragment IS, written by the suite that owns this
// family's container fixture: the clip is muxed from frames whose codec ids and codec
// private data the read plane can classify, and where each frame sits inside its Cluster
// is this suite's parameter.
use crate::kinesisvideo_clip_muxes_the_ingested_fragments::{archived_fragment_placed, frame};

/// The region every call here is signed for.
const REGION: &str = "us-west-2";

/// The address every call is addressed to: this emulator, on loopback.
const AUTHORITY: &str = "127.0.0.1:9297";

/// The one stream every row clips. Created once; each row re-seeds its archive, so the
/// control plane's own `CreateStream` transition is waited for once.
const STREAM: &str = "clip-timeline-stream";

/// How long the stream retains data: more than zero, which is what `GetClip` requires of a
/// stream at all.
const RETENTION_HOURS: i32 = 24;

/// The media type the stream declares.
const MEDIA_TYPE: &str = "video/h264";

/// The base instant of every seeded archive: an instant well in the past, so a range over
/// it meets the clause `ClipTimestampRange$EndTimestamp` carries for a selector reading
/// SERVER timestamps ("must be in the past").
const T0_SECS: i64 = 1_761_000_000;

/// How wide every row's requested range is, in seconds: inside the documented 24 hours and
/// wide enough to select every seeded fragment.
const RANGE_SPAN_SECS: i64 = 23 * 60 * 60;

/// The duration the archive records for each seeded fragment, in milliseconds.
const FRAGMENT_DURATION_MILLIS: u64 = 2_000;

/// The seeded stream's fragment-number base: a realistic Kinesis Video fragment number, a
/// long increasing decimal. The `index`-th seeded fragment takes `BASE + index`, so the
/// archive's own order is the order a row seeds its fragments in.
const FRAGMENT_BASE: u64 = 9_134_385_233_318_143_200;

/// The shortest span one sample is shown for: one tick of the track's timescale, which is
/// what a sample the timeline gives no span of its own lasts.
const MINIMUM_SAMPLE_TICKS: u32 = 1;

/// Nanoseconds in one millisecond — the unit a Matroska `TimestampScale` is stated in
/// ("the number of nanoseconds per tick").
const NANOS_PER_MILLI: u64 = 1_000_000;

/// The sentence the modelled `InvalidMediaFrameException` carries: "One or more frames in
/// the requested clip could not be parsed based on the specified codec."
const INVALID_MEDIA_FRAME_MESSAGE: &str =
    "One or more frames in the requested clip could not be parsed based on the specified codec.";

/// The emulator with the two services a clip call needs, mounted on ONE engine as the
/// router mounts them, with request authentication off so each call carries a credential
/// scope (which names the Region and the service) without a computed signature.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_kinesisvideo_kinesisvideo_20170930::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(archived_media::EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// What one call answered: its status, its `content-type` and the bytes it served.
#[derive(Debug)]
struct Answer {
    status: u16,
    content_type: String,
    bytes: Vec<u8>,
}

impl Answer {
    /// The body as JSON, or `Null` for a body that is not.
    fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes).unwrap_or(Value::Null)
    }

    /// The error code the envelope names, or `""` for a body that names none.
    fn code(&self) -> String {
        self.json()
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /// The refusal's own sentence, or `""` for a body that carries none.
    fn message(&self) -> String {
        let body = self.json();
        body.get("Message")
            .or_else(|| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// POST one restJson1 call to [`AUTHORITY`], signed for `kinesisvideo` in [`REGION`].
async fn call(router: &MultiServiceRouter, path: &str, body: &Value) -> Answer {
    let request = ::http::Request::builder()
        .method("POST")
        .uri(format!("https://{AUTHORITY}{path}"))
        .header("host", AUTHORITY)
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/{REGION}/kinesisvideo/aws4_request, \
                 SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    Answer {
        status,
        content_type,
        bytes: response.into_body().to_vec(),
    }
}

/// Create [`STREAM`] through the control plane, wait until it reports `ACTIVE` — the one
/// status a read of it is served for ("CreateStream is an asynchronous operation") — and
/// answer the `StreamARN` the registry minted for it.
///
/// Waits for the CONDITION, not for a span: it looks again until the status holds, under a
/// deadline far longer than the transition needs.
async fn given_active_stream(router: &MultiServiceRouter) -> String {
    let created = call(
        router,
        "/createStream",
        &json!({
            "StreamName": STREAM,
            "MediaType": MEDIA_TYPE,
            "DataRetentionInHours": RETENTION_HOURS,
        }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case create {STREAM}: CreateStream expected HTTP 200, got {created:?}"
    );
    let arn = created
        .json()
        .get("StreamARN")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case create {STREAM}: no StreamARN in {created:?}"))
        .to_string();

    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let mut last = String::new();
    while std::time::Instant::now() < deadline {
        let described = call(router, "/describeStream", &json!({ "StreamName": STREAM })).await;
        last = described.json()["StreamInfo"]["Status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if last == "ACTIVE" {
            return arn;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("case await {STREAM}: expected Status ACTIVE before the deadline, got {last:?}");
}

/// One seeded fragment: where each of the two clocks stamps it, and the container it
/// archives.
#[derive(Debug, Clone)]
struct Seed {
    /// Its producer timestamp, in milliseconds from [`T0_SECS`].
    producer_offset_millis: i64,
    /// Its server timestamp, in the same offsets.
    server_offset_millis: i64,
    /// The nanoseconds per timecode tick its container declares.
    scale_nanos: u64,
    /// Its frames: (the offset from the Cluster timecode, in those ticks; the marker that
    /// makes the frame's bytes distinct).
    placed: Vec<(i16, u8)>,
}

impl Seed {
    /// A fragment carrying ONE frame, marked `marker`, stamped at `offset_millis` on BOTH
    /// clocks — the shape of a row that is about the order of fragments rather than about
    /// the two clocks disagreeing.
    fn at(offset_millis: i64, marker: u8) -> Self {
        Self {
            producer_offset_millis: offset_millis,
            server_offset_millis: offset_millis,
            scale_nanos: NANOS_PER_MILLI,
            placed: vec![(0, marker)],
        }
    }

    /// A fragment stamped at [`T0_SECS`] whose Cluster places two frames `ticks` apart, in
    /// ticks of `scale_nanos` nanoseconds each — the shape of a row about a span inside ONE
    /// fragment.
    fn frames_apart(scale_nanos: u64, ticks: i16) -> Self {
        Self {
            producer_offset_millis: 0,
            server_offset_millis: 0,
            scale_nanos,
            placed: vec![(0, 1), (ticks, 2)],
        }
    }
}

/// Replace the archive of [`STREAM`] with `seeds`, held under `arn` — the identity an
/// ingest writes an archive under, which is the ARN the registry minted.
///
/// The `index`-th seed takes the `index`-th fragment number, so the order a row lists its
/// seeds in is the order the archive holds them in, whatever their timestamps are.
fn seed_archive(engine: &engine::InMemoryEngine, arn: &str, seeds: &[Seed]) {
    let state = service_state(engine).expect("the archived-media store");
    let mut state = state.lock();
    state.put_stream(ArchivedStream {
        name: STREAM.to_string(),
        arn: arn.to_string(),
        data_retention_in_hours: u32::try_from(RETENTION_HOURS).unwrap_or_default(),
        media_type: MEDIA_TYPE.to_string(),
        archive_content_type: ARCHIVE_CONTENT_TYPE.to_string(),
        codec_private_data: None,
        fragments: Vec::new(),
    });
    for (index, seed) in seeds.iter().enumerate() {
        let number = FRAGMENT_BASE + u64::try_from(index).expect("a small seed count");
        assert!(
            state.append_fragment(
                STREAM,
                StoredFragment::new(
                    number.to_string(),
                    from_epoch_millis(T0_SECS * 1_000 + seed.producer_offset_millis),
                    from_epoch_millis(T0_SECS * 1_000 + seed.server_offset_millis),
                    FRAGMENT_DURATION_MILLIS,
                    archived_fragment_placed(seed.scale_nanos, &seed.placed),
                ),
            ),
            "case seed fragment {index}: the seeded stream must exist"
        );
    }
}

/// Clip the whole of the seeded archive, selecting on `origin`.
async fn get_clip(router: &MultiServiceRouter, origin: &str) -> Answer {
    call(
        router,
        "/getClip",
        &json!({
            "StreamName": STREAM,
            "ClipFragmentSelector": {
                "FragmentSelectorType": origin,
                "TimestampRange": {
                    "StartTimestamp": T0_SECS,
                    "EndTimestamp": T0_SECS + RANGE_SPAN_SECS,
                },
            },
        }),
    )
    .await
}

// ---------------------------------------------------------------------------
// The clip, read as a client's demuxer reads it: ISO base media boxes.
// ---------------------------------------------------------------------------

/// The payload of the box `path` names — each entry a box type nested in the one before
/// it — inside `boxes`, a run of ISO base media boxes.
///
/// A box is a 32-bit big-endian size, a four-byte type, then its payload; a size of 1 is
/// followed by a 64-bit size and a size of 0 runs to the end of the run (ISO/IEC 14496-12
/// section 4.2).
fn box_payload<'a>(boxes: &'a [u8], path: &[&str]) -> Option<&'a [u8]> {
    let (wanted, rest) = path.split_first()?;
    let mut at = 0usize;
    while at + 8 <= boxes.len() {
        let declared = usize::try_from(u32_at(boxes, at)?).ok()?;
        let kind = boxes.get(at + 4..at + 8)?;
        let (header, size) = match declared {
            1 => (16usize, usize::try_from(u64_at(boxes, at + 8)?).ok()?),
            0 => (8usize, boxes.len() - at),
            _ => (8usize, declared),
        };
        if size < header || at + size > boxes.len() {
            return None;
        }
        let payload = boxes.get(at + header..at + size)?;
        if kind == wanted.as_bytes() {
            return if rest.is_empty() {
                Some(payload)
            } else {
                box_payload(payload, rest)
            };
        }
        at += size;
    }
    None
}

/// The 32-bit big-endian integer at `at`, or `None` when the bytes do not reach it.
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let field: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(field))
}

/// The 64-bit big-endian integer at `at`, or `None` when the bytes do not reach it.
fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    let field: [u8; 8] = bytes.get(at..at + 8)?.try_into().ok()?;
    Some(u64::from_be_bytes(field))
}

/// How many ticks of the clip's video track one second holds, from the Media Header box of
/// that track (ISO/IEC 14496-12 section 8.4.2): the clock every sample duration below is
/// counted in.
fn track_timescale(case: &str, clip: &[u8]) -> u32 {
    let mdhd = box_payload(clip, &["moov", "trak", "mdia", "mdhd"])
        .unwrap_or_else(|| panic!("case {case}: the clip must carry a media header box"));
    // The creation and modification times are 32 bits wide in version 0 and 64 in version
    // 1, so the timescale that follows them sits at one of two offsets.
    let at = if mdhd.first() == Some(&1) { 20 } else { 12 };
    u32_at(mdhd, at)
        .unwrap_or_else(|| panic!("case {case}: the media header box must state a timescale"))
}

/// The duration the clip shows each of its samples for, in the track's own timescale, in
/// the order the track carries them.
///
/// Read from the Decoding Time to Sample box (ISO/IEC 14496-12 section 8.6.1.2), whose
/// entries are runs: `sample_count` samples of one `sample_delta` each, which is expanded
/// here to one duration per sample.
fn sample_durations(case: &str, clip: &[u8]) -> Vec<u32> {
    let stts = box_payload(clip, &["moov", "trak", "mdia", "minf", "stbl", "stts"])
        .unwrap_or_else(|| panic!("case {case}: the clip must carry a time-to-sample box"));
    // A version and three flag bytes, then the entry count.
    let entries = u32_at(stts, 4)
        .unwrap_or_else(|| panic!("case {case}: the time-to-sample box must state an entry count"));
    let mut durations: Vec<u32> = Vec::new();
    for entry in 0..entries {
        let at = 8 + usize::try_from(entry).expect("a small entry count") * 8;
        let (count, delta) = (
            u32_at(stts, at).unwrap_or_else(|| {
                panic!("case {case}: time-to-sample entry {entry} must state a sample count")
            }),
            u32_at(stts, at + 4).unwrap_or_else(|| {
                panic!("case {case}: time-to-sample entry {entry} must state a sample delta")
            }),
        );
        durations.extend(std::iter::repeat_n(
            delta,
            usize::try_from(count).expect("a small sample count"),
        ));
    }
    durations
}

/// The markers of the seeded frames, in the order their bytes appear in the clip.
///
/// A sample's bytes are written into the media data where that sample sits, so the order
/// the fixture's distinct frames appear in is the order the clip shows them in.
fn shown_order(case: &str, clip: &[u8], markers: &[u8]) -> Vec<u8> {
    let mut found: Vec<(usize, u8)> = markers
        .iter()
        .map(|marker| {
            let needle = frame(*marker);
            let at = clip
                .windows(needle.len())
                .position(|window| window == needle)
                .unwrap_or_else(|| {
                    panic!(
                        "case {case}: the clip must carry the frame marked {marker}, got {} bytes \
                         carrying none of it",
                        clip.len()
                    )
                });
            (at, *marker)
        })
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, marker)| marker).collect()
}

// ---------------------------------------------------------------------------
// The rule.
// ---------------------------------------------------------------------------

/// One row: an archive, the clock the clip selects on, and the timeline the clip of it has
/// to carry.
struct Row {
    case: &'static str,
    /// The archive, in the order the fragment numbers hold it.
    seeds: Vec<Seed>,
    /// The `ClipFragmentSelectorType` the request names.
    origin: &'static str,
    /// The markers of the clip's samples, in the order it must show them.
    order: Vec<u8>,
    /// The duration each of those samples must be shown for, in milliseconds — the unit
    /// one tick of the clip's timescale is worth, which the test asserts of the track.
    durations: Vec<u32>,
}

/// THE RULE: the clip's samples ascend on the clock the selector named, each lasting until
/// the next is shown and the last until its media ends, never less than one tick.
#[tokio::test(flavor = "multi_thread")]
async fn a_clip_shows_its_samples_in_the_order_the_selected_clock_puts_them_in() {
    let (router, engine) = emulator();
    let arn = given_active_stream(&router).await;

    let rows: Vec<Row> = vec![
        Row {
            case: "producer stamps ascending with the numbering",
            seeds: vec![Seed::at(0, 1), Seed::at(10_000, 2), Seed::at(20_000, 3)],
            origin: "PRODUCER_TIMESTAMP",
            order: vec![1, 2, 3],
            // The last sample lasts until the media of the fragment carrying it ends: its
            // own instant plus the duration the archive records for that fragment.
            durations: vec![10_000, 10_000, 2_000],
        },
        Row {
            case: "producer stamps descending against the numbering",
            seeds: vec![Seed::at(20_000, 1), Seed::at(10_000, 2), Seed::at(0, 3)],
            origin: "PRODUCER_TIMESTAMP",
            order: vec![3, 2, 1],
            durations: vec![10_000, 10_000, 2_000],
        },
        Row {
            case: "two fragments stamped at one instant on the server clock",
            seeds: vec![
                Seed {
                    producer_offset_millis: 1_000,
                    ..Seed::at(0, 1)
                },
                Seed {
                    producer_offset_millis: 2_000,
                    ..Seed::at(0, 2)
                },
                Seed::at(5_000, 3),
            ],
            origin: "SERVER_TIMESTAMP",
            // A tie keeps the archive's own order, and the sample the next one is shown at
            // the same instant as lasts the shortest span there is. The clock read here is
            // the server one, which identifies the fragment, so both of the tied fragments
            // are carried.
            order: vec![1, 2, 3],
            durations: vec![MINIMUM_SAMPLE_TICKS, 5_000, 2_000],
        },
        Row {
            case: "two fragments stamped at one instant on the producer clock",
            seeds: vec![Seed::at(0, 1), Seed::at(0, 2), Seed::at(5_000, 3)],
            origin: "PRODUCER_TIMESTAMP",
            // The selector's deduplication clause: of the two fragments repeating one
            // producer timestamp "only the oldest ingested collection" is returned, which
            // is the one holding the lower fragment number, so the clip carries two samples
            // and the first lasts until the fragment stamped 5,000 ms later is shown.
            order: vec![1, 3],
            durations: vec![5_000, 2_000],
        },
        Row {
            case: "selected on the server clock, which disagrees with the producer order",
            seeds: vec![
                Seed {
                    producer_offset_millis: 60_000,
                    server_offset_millis: 100_000,
                    ..Seed::at(0, 1)
                },
                Seed {
                    producer_offset_millis: 50_000,
                    server_offset_millis: 50_000,
                    ..Seed::at(0, 2)
                },
                Seed {
                    producer_offset_millis: 0,
                    server_offset_millis: 10_000,
                    ..Seed::at(0, 3)
                },
            ],
            origin: "SERVER_TIMESTAMP",
            order: vec![3, 2, 1],
            durations: vec![40_000, 50_000, 2_000],
        },
        Row {
            case: "fragments hours apart inside the requested range",
            seeds: vec![Seed::at(0, 1), Seed::at(6 * 3_600_000, 2)],
            origin: "PRODUCER_TIMESTAMP",
            order: vec![1, 2],
            durations: vec![6 * 3_600_000, 2_000],
        },
        Row {
            case: "two frames of one fragment seconds apart",
            // Ten-millisecond ticks: a container may state any tick, and the offsets are
            // read in it.
            seeds: vec![Seed::frames_apart(10 * NANOS_PER_MILLI, 700)],
            origin: "PRODUCER_TIMESTAMP",
            order: vec![1, 2],
            // The fragment's recorded duration ends before its second frame is shown, so
            // that frame lasts the shortest span there is.
            durations: vec![7_000, MINIMUM_SAMPLE_TICKS],
        },
    ];

    for row in rows {
        let case = row.case;
        seed_archive(&engine, &arn, &row.seeds);
        let clip = get_clip(&router, row.origin).await;
        assert_eq!(
            clip.status, 200,
            "case {case}: expected HTTP 200, got {clip:?}"
        );
        assert_eq!(
            clip.content_type, "video/mp4",
            "case {case}: GetClip downloads an MP4 clip, got {:?}",
            clip.content_type
        );
        assert_eq!(
            track_timescale(case, &clip.bytes),
            1_000,
            "case {case}: expected a millisecond timescale, got {}",
            track_timescale(case, &clip.bytes)
        );
        assert_eq!(
            shown_order(case, &clip.bytes, &row.order),
            row.order,
            "case {case}: expected the samples shown in the order {:?}, got {:?}",
            row.order,
            shown_order(case, &clip.bytes, &row.order)
        );
        let durations = sample_durations(case, &clip.bytes);
        assert_eq!(
            durations, row.durations,
            "case {case}: expected the sample durations {:?} ms, got {durations:?}",
            row.durations
        );
        assert!(
            durations.iter().all(|ticks| *ticks >= MINIMUM_SAMPLE_TICKS),
            "case {case}: no sample may be shown for less than {MINIMUM_SAMPLE_TICKS} tick, got \
             {durations:?}"
        );
    }
}

/// THE BOUND: a sample's duration is a 32-bit count of the track's ticks, so a timeline
/// that would show one sample for longer than that is media this plane cannot write — the
/// modelled `InvalidMediaFrameException`, not a clip carrying some other number.
///
/// The rows sit either side of that bound, built from the same fragment shape: two frames
/// of one Cluster, placed by the tick the container declares.
#[tokio::test(flavor = "multi_thread")]
async fn a_span_the_written_timescale_cannot_state_is_refused() {
    /// The largest span one sample can be shown for, in milliseconds — the widest value
    /// the 32-bit duration of a 1,000-tick timescale states.
    const LARGEST_SPAN_MILLIS: u64 = u32::MAX as u64;

    let (router, engine) = emulator();
    let arn = given_active_stream(&router).await;

    // (case, the nanoseconds one timecode tick is worth, how many ticks apart the two
    // frames sit, the span that makes, the status expected)
    let rows: [(&str, u64, i16, u64, u16); 3] = [
        (
            "two frames a span the timescale states comfortably apart",
            NANOS_PER_MILLI * 1_000_000,
            1_000,
            1_000_000_000,
            200,
        ),
        (
            "two frames the largest span one sample can state apart",
            // 196,611 ms a tick, 21,845 ticks: exactly the largest span.
            NANOS_PER_MILLI * 196_611,
            21_845,
            LARGEST_SPAN_MILLIS,
            200,
        ),
        (
            "two frames one millisecond further apart than it can state",
            NANOS_PER_MILLI * 2_147_483_648,
            2,
            LARGEST_SPAN_MILLIS + 1,
            400,
        ),
    ];

    for (case, scale_nanos, ticks, span_millis, status) in rows {
        seed_archive(&engine, &arn, &[Seed::frames_apart(scale_nanos, ticks)]);
        let clip = get_clip(&router, "PRODUCER_TIMESTAMP").await;
        assert_eq!(
            clip.status, status,
            "case {case}: expected HTTP {status} for a span of {span_millis} ms, got {clip:?}"
        );
        if status == 200 {
            let durations = sample_durations(case, &clip.bytes);
            assert_eq!(
                durations,
                vec![
                    u32::try_from(span_millis).expect("a span the bound admits"),
                    MINIMUM_SAMPLE_TICKS
                ],
                "case {case}: expected the first sample shown for the whole {span_millis} ms \
                 span, got {durations:?}"
            );
            continue;
        }
        assert_eq!(
            clip.code(),
            "InvalidMediaFrameException",
            "case {case}: expected InvalidMediaFrameException, got {clip:?}"
        );
        assert_eq!(
            clip.message(),
            INVALID_MEDIA_FRAME_MESSAGE,
            "case {case}: expected {INVALID_MEDIA_FRAME_MESSAGE:?}, got {:?}",
            clip.message()
        );
    }
}
