// SPDX-License-Identifier: CC0-1.0

//! A stream that retains no data holds no archived media, on every read of the
//! archive.
//!
//! THE RULE UNDER TEST: **a Kinesis Video stream persists archived media only
//! while the Kinesis Video Streams registry holds its `DataRetentionInHours`
//! above zero** — "GetImages was requested for a stream that does not retain
//! data (that is, has a `DataRetentionInHours` of 0)" is the condition the
//! archived-media plane states for having nothing archived. So a stream at zero
//! retention archives nothing when a producer ingests into it, and its archive
//! is empty for EVERY read of that plane: the reads that model
//! `NoDataRetentionException` (`GetClip`, `GetImages`, the two streaming-session
//! calls) refuse it on that retention value, and the reads that do not model it
//! (`ListFragments`, `GetMediaForFragmentList`) answer exactly as they do for an
//! empty archive — an empty page, and the invalid-fragment-number refusal. The
//! live view is untouched: the fragment is still a chunk of the stream's media
//! for `GetMedia`, which is what a stream with no retention is for.
//!
//! Three crates have to agree for that to hold, so the suite lives here: the
//! Kinesis Video Streams control plane holds the stream's retention and moves it
//! (`CreateStream`, `UpdateDataRetention`), Kinesis Video Media's one ingest
//! write is what records a produced fragment on the archive, and Kinesis Video
//! Archived Media is the plane whose six reads have to agree about what that
//! archive holds.
//!
//! The rows differ along what the rule generalises over: the retention the
//! stream carries (zero, the smallest retaining value, a day), how many
//! fragments were produced to it, which read is made, and how the request
//! addresses its stream (`StreamName`, `StreamARN`). The retention is also MOVED
//! under a stream that already holds an archive, in both directions, because the
//! rule is about the retention the registry holds now rather than the one the
//! stream was created with.
//!
//! The ingest goes through the media plane's own one write (`ingest_fragment`,
//! which records the fragment on both read planes) rather than over the
//! `/putMedia` wire: what this suite is about is what RETENTION does to the
//! archive, and the wire ingest — a Matroska container and its acknowledgements
//! — is covered by that crate's own suite and by
//! `kinesisvideo_ingested_fragments_are_read_back_by_number`.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as kvs;
use service_com_amazonaws_kinesisvideomedia_awsacuityinletservice as kv_media;

// The archived Matroska document one fragment IS, and the frame inside it, written
// by the suite that owns this family's container fixture: a producer ingests a
// container, and the reads of the media look inside it.
use crate::kinesisvideo_clip_muxes_the_ingested_fragments::{archived_fragment, frame};

/// The region every call here is signed for.
const REGION: &str = "us-west-2";

/// The address every call arrives on: the loopback form a client on this machine
/// reaches the emulator at.
const AUTHORITY: &str = "127.0.0.1:9297";

/// The instant the first produced fragment of a stream is stamped at, in epoch
/// seconds: well in the past, so no selector in this suite depends on the wall
/// clock.
const T0_SECS: i64 = 1_761_000_000;

/// How far apart the produced fragments of one stream are stamped, in seconds.
const SPACING_SECS: i64 = 10;

/// How long each produced fragment plays, in milliseconds.
const FRAGMENT_DURATION_MILLIS: u64 = 2_000;

/// The sentence the archived-media plane refuses a stream that retains no data
/// with: the condition is the retention value alone, so the message names no
/// stream.
const NO_RETENTION_MESSAGE: &str = "The stream data retention is set to 0 hours.";

/// How long the suite keeps looking for a condition the clock owes — far longer
/// than any span this emulator uses, so a loaded host still passes.
const DEADLINE: Duration = Duration::from_secs(30);

/// How long it waits between two looks.
const LOOK_AGAIN: Duration = Duration::from_millis(10);

/// The emulator the suite drives: the Kinesis Video Streams control plane, the
/// ingest plane and the archived-media read plane, mounted on ONE engine exactly
/// as the router mounts them, with request authentication off so each call
/// carries the credential scope that names its Region and service without a
/// computed signature.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(kvs::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(kv_media::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// What one call answered.
#[derive(Debug)]
struct Answer {
    status: u16,
    /// The body as served.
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

    /// The `Message` the envelope carries, or `""` for a body that carries none.
    fn message(&self) -> String {
        let body = self.json();
        body.get("Message")
            .or_else(|| body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// The `FragmentNumber` of every entry of a `ListFragments` page, in the order
    /// the page carries them.
    fn listed_numbers(&self) -> Vec<String> {
        self.json()["Fragments"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|fragment| {
                fragment["FragmentNumber"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }

    /// Whether the served bytes carry `needle` — how a consumer checks that the
    /// media it is handed is the media that was produced.
    fn carries(&self, needle: &[u8]) -> bool {
        self.bytes.windows(needle.len()).any(|window| window == needle)
    }
}

/// POST one restJson1 call to the emulator's front door, where the control plane
/// and the archived-media read plane are reached.
async fn call(router: &MultiServiceRouter, path: &str, body: &Value) -> Answer {
    call_at(router, AUTHORITY, path, body).await
}

/// POST one restJson1 call to `authority`, through the router.
async fn call_at(
    router: &MultiServiceRouter,
    authority: &str,
    path: &str,
    body: &Value,
) -> Answer {
    let request = ::http::Request::builder()
        .method("POST")
        .uri(format!("https://{authority}{path}"))
        .header("host", authority)
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261124/{REGION}/kinesisvideo/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    Answer {
        status: response.status().as_u16(),
        bytes: response.into_body().to_vec(),
    }
}

/// Create `stream` with `retention` hours of retention, wait until the control
/// plane reports it `ACTIVE` ("CreateStream is an asynchronous operation") and
/// answer the `StreamARN` the registry minted for it.
///
/// Waits for the CONDITION, not for a span: it looks again until the status
/// holds, under a deadline far longer than the transition needs.
async fn given_active_stream(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    retention: i64,
) -> String {
    let created = call(
        router,
        "/createStream",
        &json!({
            "StreamName": stream,
            "MediaType": "video/h264",
            "DataRetentionInHours": retention,
        }),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateStream expected HTTP 200, got {created:?}"
    );
    let arn = created.json()["StreamARN"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no StreamARN in {created:?}"))
        .to_string();

    let deadline = Instant::now() + DEADLINE;
    let mut last = Value::Null;
    while Instant::now() < deadline {
        let described = describe_stream(router, case, stream).await;
        if described["Status"].as_str() == Some("ACTIVE") {
            return arn;
        }
        last = described;
        tokio::time::sleep(LOOK_AGAIN).await;
    }
    panic!("case {case:?}: {stream} never reached ACTIVE, last read {last:?}");
}

/// The `StreamInfo` the control plane reports for `stream`.
async fn describe_stream(router: &MultiServiceRouter, case: &str, stream: &str) -> Value {
    let described = call(router, "/describeStream", &json!({ "StreamName": stream })).await;
    assert_eq!(
        described.status, 200,
        "case {case:?}: DescribeStream expected HTTP 200, got {described:?}"
    );
    described.json()["StreamInfo"].clone()
}

/// Move `stream`'s retention by `change` hours in the direction `operation`
/// names, quoting the version the control plane reports right now, and answer the
/// retention it holds afterwards.
async fn move_retention(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    operation: &str,
    change: i64,
) -> i64 {
    let version = describe_stream(router, case, stream).await["Version"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a described stream states its Version"))
        .to_string();
    let updated = call(
        router,
        "/updateDataRetention",
        &json!({
            "StreamName": stream,
            "CurrentVersion": version,
            "Operation": operation,
            "DataRetentionChangeInHours": change,
        }),
    )
    .await;
    assert_eq!(
        updated.status, 200,
        "case {case:?}: UpdateDataRetention {operation} by {change} expected HTTP 200, got \
         {updated:?}"
    );
    describe_stream(router, case, stream).await["DataRetentionInHours"]
        .as_i64()
        .unwrap_or_else(|| panic!("case {case:?}: a described stream states its retention"))
}

/// Ingest one fragment for `stream` through the media plane's one ingest write —
/// the write that records a produced fragment on both of the stream's read planes
/// — stamped `index` fragments after [`T0_SECS`], and answer the fragment number
/// it minted.
fn ingest(
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    stream: &str,
    index: u64,
    marker: u8,
) -> String {
    let state = kv_media::state::service_state(&**engine).expect("the media store");
    let mut store = state.lock();
    let offset = SPACING_SECS * i64::try_from(index).expect("a small index");
    let at = SystemTime::UNIX_EPOCH
        + Duration::from_secs(u64::try_from(T0_SECS + offset).expect("an instant after the epoch"));
    store
        .ingest_fragment(
            &**engine,
            Some(stream),
            None,
            kv_media::state::ProducedFragment {
                chunk: archived_fragment(marker),
                producer_timestamp: at,
                server_timestamp: at,
                duration_millis: FRAGMENT_DURATION_MILLIS,
            },
        )
        .unwrap_or_else(|| panic!("case {case:?}: a registered stream must take fragment {index}"))
}

/// The timestamp range every selector in this suite asks for: wide enough to
/// cover every fragment any row produces.
fn window() -> Value {
    json!({
        "StartTimestamp": T0_SECS - SPACING_SECS,
        "EndTimestamp": T0_SECS + SPACING_SECS * 1_000,
    })
}

/// `ListFragments` over the whole window, addressed the way `addressing` names.
async fn list_fragments(router: &MultiServiceRouter, addressing: &Value) -> Answer {
    let mut body = addressing.as_object().cloned().unwrap_or_default();
    body.insert(
        "FragmentSelector".to_string(),
        json!({
            "FragmentSelectorType": "PRODUCER_TIMESTAMP",
            "TimestampRange": window(),
        }),
    );
    call(router, "/listFragments", &Value::Object(body)).await
}

/// `GetMediaForFragmentList` for `fragments`, addressed the way `addressing`
/// names.
async fn get_media_for_fragment_list(
    router: &MultiServiceRouter,
    addressing: &Value,
    fragments: &[String],
) -> Answer {
    let mut body = addressing.as_object().cloned().unwrap_or_default();
    body.insert("Fragments".to_string(), json!(fragments));
    call(router, "/getMediaForFragmentList", &Value::Object(body)).await
}

/// `GetClip` over the whole window — one of the four reads that model
/// `NoDataRetentionException` — addressed the way `addressing` names.
async fn get_clip(router: &MultiServiceRouter, addressing: &Value) -> Answer {
    let mut body = addressing.as_object().cloned().unwrap_or_default();
    body.insert(
        "ClipFragmentSelector".to_string(),
        json!({
            "FragmentSelectorType": "PRODUCER_TIMESTAMP",
            "TimestampRange": window(),
        }),
    );
    call(router, "/getClip", &Value::Object(body)).await
}

/// `GetMedia` from the start of the stream's live media log, which is the read a
/// stream with no retention exists for.
///
/// Dialled at the origin the control plane announces for that stream's `GET_MEDIA`
/// API, which is the only documented way to find a media plane ("You must first
/// call the GetDataEndpoint API to get an endpoint").
async fn get_media(router: &MultiServiceRouter, case: &str, stream: &str) -> Answer {
    let authority = data_authority(router, case, stream, "GET_MEDIA").await;
    call_at(
        router,
        &authority,
        "/getMedia",
        &json!({
            "StreamName": stream,
            "StartSelector": { "StartSelectorType": "EARLIEST" },
        }),
    )
    .await
}

/// The authority the control plane announces for `api_name` on `stream`.
async fn data_authority(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    api_name: &str,
) -> String {
    let announced = call(
        router,
        "/getDataEndpoint",
        &json!({ "StreamName": stream, "APIName": api_name }),
    )
    .await;
    assert_eq!(
        announced.status, 200,
        "case {case:?}: GetDataEndpoint for {api_name} expected HTTP 200, got {announced:?}"
    );
    let endpoint = announced.json()["DataEndpoint"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no DataEndpoint in {announced:?}"))
        .to_string();
    endpoint
        .split_once("://")
        .map(|(_, authority)| authority.to_string())
        .unwrap_or_else(|| panic!("case {case:?}: expected an origin with a scheme, got {endpoint:?}"))
}

/// Both forms a request may address one stream by, so the rule is pinned on each
/// of them rather than on the one a single client happens to use.
fn addressings(stream: &str, arn: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("StreamName", json!({ "StreamName": stream })),
        ("StreamARN", json!({ "StreamARN": arn })),
    ]
}

/// Assert that the archive of `stream` holds NOTHING for any read of the
/// archived-media plane: the listing is an empty page, the media fetch of the
/// numbers an ingest minted finds none of them, and the retention-gated read
/// refuses on the retention value itself.
async fn assert_archive_is_empty(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    arn: &str,
    minted: &[String],
) {
    for (form, addressing) in addressings(stream, arn) {
        let listed = list_fragments(router, &addressing).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?} / {form}: ListFragments expected HTTP 200, got {listed:?}"
        );
        let numbers = listed.listed_numbers();
        assert!(
            numbers.is_empty(),
            "case {case:?} / {form}: a stream that retains no data lists no fragment, got \
             {numbers:?}"
        );

        let fetched = get_media_for_fragment_list(router, &addressing, minted).await;
        assert_eq!(
            fetched.status, 400,
            "case {case:?} / {form}: GetMediaForFragmentList expected HTTP 400 for fragment \
             numbers no archive holds, got {fetched:?}"
        );
        assert_eq!(
            fetched.code(),
            "InvalidArgumentException",
            "case {case:?} / {form}: expected InvalidArgumentException, got {fetched:?}"
        );
        for number in minted {
            assert!(
                fetched.message().contains(number),
                "case {case:?} / {form}: the refusal lists every number it cannot find, so it \
                 names {number}, got {:?}",
                fetched.message()
            );
        }

        let clipped = get_clip(router, &addressing).await;
        assert_eq!(
            clipped.status, 400,
            "case {case:?} / {form}: GetClip expected HTTP 400 for a stream that retains no \
             data, got {clipped:?}"
        );
        assert_eq!(
            clipped.code(),
            "NoDataRetentionException",
            "case {case:?} / {form}: expected NoDataRetentionException, got {clipped:?}"
        );
        assert_eq!(
            clipped.message(),
            NO_RETENTION_MESSAGE,
            "case {case:?} / {form}: expected {NO_RETENTION_MESSAGE:?}, got {:?}",
            clipped.message()
        );
    }
}

/// Assert that the archive of `stream` holds exactly `minted`, in the order the
/// ingest minted those numbers, and serves the media of each of them.
async fn assert_archive_holds(
    router: &MultiServiceRouter,
    case: &str,
    stream: &str,
    arn: &str,
    minted: &[String],
    markers: &[u8],
) {
    for (form, addressing) in addressings(stream, arn) {
        let listed = list_fragments(router, &addressing).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?} / {form}: ListFragments expected HTTP 200, got {listed:?}"
        );
        assert_eq!(
            listed.listed_numbers(),
            minted,
            "case {case:?} / {form}: a retaining stream lists exactly the fragments produced to \
             it, got {:?}",
            listed.listed_numbers()
        );

        let fetched = get_media_for_fragment_list(router, &addressing, minted).await;
        assert_eq!(
            fetched.status, 200,
            "case {case:?} / {form}: GetMediaForFragmentList expected HTTP 200, got {fetched:?}"
        );
        for marker in markers {
            assert!(
                fetched.carries(&frame(*marker)),
                "case {case:?} / {form}: the served media carries the frame of fragment \
                 {marker} as produced, got {} byte(s) carrying none of it",
                fetched.bytes.len()
            );
        }

        // The retention-gated reads are past their gate for a retaining stream:
        // whatever else GetClip answers about this window, it is not the
        // no-retention refusal.
        let clipped = get_clip(router, &addressing).await;
        assert_ne!(
            clipped.code(),
            "NoDataRetentionException",
            "case {case:?} / {form}: a retaining stream is not refused for retaining nothing, \
             got {clipped:?}"
        );
    }
}

/// One row of the retention table: the stream it creates, the retention it is
/// created with, and how many fragments a producer writes to it.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    stream: &'static str,
    /// The `DataRetentionInHours` the stream is created with.
    retention: i64,
    /// How many fragments are produced to it.
    produced: u64,
    /// The marker the first of those fragments carries, so no two fragments of
    /// the suite share one frame.
    first_marker: u8,
}

/// The rows, differing along the retention (zero, the smallest retaining value,
/// a day) and along how many fragments were produced.
const ROWS: &[Row] = &[
    Row {
        case: "no retention, one fragment produced",
        stream: "unretained-one",
        retention: 0,
        produced: 1,
        first_marker: 0x11,
    },
    Row {
        case: "no retention, three fragments produced",
        stream: "unretained-three",
        retention: 0,
        produced: 3,
        first_marker: 0x21,
    },
    Row {
        case: "an hour of retention, one fragment produced",
        stream: "retained-hour-one",
        retention: 1,
        produced: 1,
        first_marker: 0x31,
    },
    Row {
        case: "a day of retention, three fragments produced",
        stream: "retained-day-three",
        retention: 24,
        produced: 3,
        first_marker: 0x41,
    },
];

/// THE RULE: a stream archives media only while its registered retention is
/// above zero. A producer's fragments reach the live media log either way, and
/// the archive takes them only for a retaining stream — so the archived-media
/// plane reports, for one and the same stream, exactly one story about what it
/// holds.
#[tokio::test(flavor = "multi_thread")]
async fn an_unretained_stream_archives_nothing_a_producer_writes_to_it() {
    let (router, engine) = emulator();

    for row in ROWS {
        let Row {
            case,
            stream,
            retention,
            produced,
            first_marker,
        } = *row;
        let arn = given_active_stream(&router, case, stream, retention).await;

        let markers: Vec<u8> = (0..produced)
            .map(|index| first_marker + u8::try_from(index).expect("a small index"))
            .collect();
        let minted: Vec<String> = markers
            .iter()
            .enumerate()
            .map(|(index, marker)| {
                ingest(
                    &engine,
                    case,
                    stream,
                    u64::try_from(index).expect("a small index"),
                    *marker,
                )
            })
            .collect();

        // The LIVE view takes every produced fragment whatever the retention is:
        // a stream with no retention is the stream a consumer reads in real time.
        let live = get_media(&router, case, stream).await;
        assert_eq!(
            live.status, 200,
            "case {case:?}: GetMedia expected HTTP 200, got {live:?}"
        );
        for marker in &markers {
            assert!(
                live.carries(&frame(*marker)),
                "case {case:?}: the live media carries the frame of fragment {marker} as \
                 produced, got {} byte(s) carrying none of it",
                live.bytes.len()
            );
        }

        if retention == 0 {
            assert_archive_is_empty(&router, case, stream, &arn, &minted).await;
        } else {
            assert_archive_holds(&router, case, stream, &arn, &minted, &markers).await;
        }
    }
}

/// THE RULE, as the retention MOVES: the archive a read serves is decided by the
/// retention the control plane holds at the time of that read, so a stream whose
/// retention is taken to zero serves no archive from then on — and a fragment
/// produced while it retained nothing is in no archive once it retains again.
#[tokio::test(flavor = "multi_thread")]
async fn the_archive_follows_the_retention_the_control_plane_holds_now() {
    let (router, engine) = emulator();
    let case = "retention moved under a stream that already holds an archive";
    let stream = "retention-moved";
    let arn = given_active_stream(&router, case, stream, 24).await;

    // Produced while the stream retains a day: archived, and served.
    let retained_markers = [0x51u8, 0x52];
    let retained: Vec<String> = retained_markers
        .iter()
        .enumerate()
        .map(|(index, marker)| {
            ingest(
                &engine,
                case,
                stream,
                u64::try_from(index).expect("a small index"),
                *marker,
            )
        })
        .collect();
    assert_archive_holds(
        &router,
        case,
        stream,
        &arn,
        &retained,
        &retained_markers,
    )
    .await;

    // Taken to zero: the same engine state, and now no archive at all.
    let at_zero = move_retention(&router, case, stream, "DECREASE_DATA_RETENTION", 24).await;
    assert_eq!(
        at_zero, 0,
        "case {case:?}: expected the retention to be 0 after the decrease, got {at_zero}"
    );
    assert_archive_is_empty(&router, case, stream, &arn, &retained).await;

    // Produced while the stream retains nothing: the live log takes it, the
    // archive does not — and raising the retention again cannot bring back media
    // that was never archived.
    let unretained_marker = 0x61u8;
    let unretained = ingest(&engine, case, stream, 2, unretained_marker);
    let live = get_media(&router, case, stream).await;
    assert_eq!(
        live.status, 200,
        "case {case:?}: GetMedia expected HTTP 200, got {live:?}"
    );
    assert!(
        live.carries(&frame(unretained_marker)),
        "case {case:?}: the live media carries a fragment produced while the stream retained \
         nothing, got {} byte(s) carrying none of it",
        live.bytes.len()
    );

    let back_up = move_retention(&router, case, stream, "INCREASE_DATA_RETENTION", 1).await;
    assert_eq!(
        back_up, 1,
        "case {case:?}: expected the retention to be 1 after the increase, got {back_up}"
    );
    assert_archive_holds(
        &router,
        case,
        stream,
        &arn,
        &retained,
        &retained_markers,
    )
    .await;
    for (form, addressing) in addressings(stream, &arn) {
        let fetched = get_media_for_fragment_list(
            &router,
            &addressing,
            std::slice::from_ref(&unretained),
        )
        .await;
        assert_eq!(
            fetched.status, 400,
            "case {case:?} / {form}: a fragment produced while the stream retained nothing is in \
             no archive, so GetMediaForFragmentList expected HTTP 400, got {fetched:?}"
        );
        assert_eq!(
            fetched.code(),
            "InvalidArgumentException",
            "case {case:?} / {form}: expected InvalidArgumentException, got {fetched:?}"
        );
    }
}
