// SPDX-License-Identifier: CC0-1.0

//! Which track a submitted frame belongs to, in BOTH of the forms Matroska carries a
//! frame in: a `SimpleBlock`, and a `Block` inside a `BlockGroup`.
//!
//! The rule under test: a frame's own block header names the track it belongs to, and a
//! reader decodes that frame with the `TrackEntry` of that number — so a Cluster carrying
//! a frame on a track the container's `Tracks` element never declared is refused IN BAND,
//! inside the `200` the ingest plane answers, as `TRACK_NUMBER_MISMATCH` (`ErrorId` 4010)
//! with no `PERSISTED` acknowledgement for that fragment and nothing of it in the stream's
//! log, while the Clusters taken before it stay ingested. The header is the frame's own
//! whichever form carried it, so the rule holds of a `Block` in a `BlockGroup` exactly as
//! of a `SimpleBlock`, and a frame on a track the container DOES declare is taken in
//! either form and read back by `GetMedia`.
//!
//! The rows differ along what the rule generalises over: the form each frame is written in
//! (one form, the other, and both inside one Cluster), how many tracks the container
//! declares, which of them a frame names, the width of the track number's variable-size
//! integer, and whether the offending Cluster is the session's first or follows an
//! accepted one.
//!
//! The second test pins the other half of the ingest plane's per-fragment ordering: the
//! instant a fragment is compared AT is the absolute producer timestamp its own session
//! derives (the session's `x-amzn-producer-start-timestamp` plus the Cluster timecode
//! under `RELATIVE`, the Cluster timecode itself as epoch milliseconds under `ABSOLUTE`),
//! so sessions that MIX the two timecode types still append to the same stream, while a
//! Cluster behind one its OWN session submitted ahead of it is the
//! `FRAGMENT_TIMECODE_LESSER_THAN_PREVIOUS` (4004) fault.
//!
//! Every assertion goes over the wire through the router the production emulator mounts,
//! and the container bytes are written here rather than by the code under test.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use service_com_amazonaws_kinesisvideo_kinesisvideo_20170930 as control_plane;
use service_com_amazonaws_kinesisvideomedia_awsacuityinletservice as media;
use smithy_server_runtime::MultiServiceRouter;

use crate::put_media_ingest::ingest_headers;
use media::ops::get_media::push_ebml_element;

/// The signing region every request in this suite uses.
const REGION: &str = "us-east-1";

/// The address every request in this suite arrives on.
const HOST: &str = "kinesisvideo.us-east-1.amazonaws.com";

/// The epoch instant the sessions in this suite are laid out from: a whole second in the
/// past, as a producer's own capture instants are.
const BASE_MILLIS: u64 = 1_761_000_000_000;

/// The milliseconds between the Clusters of one session.
const CLUSTER_SPACING_MILLIS: u64 = 1_000;

// ---------------------------------------------------------------------------
// The Matroska container a producer submits.
// ---------------------------------------------------------------------------
//
// Element ids are the Matroska specification's and the sizes are EBML variable-size
// integers (RFC 8794 section 4), written through the service crate's own element writer so
// the bytes under test are not produced by the code that reads them.

/// Matroska `EBML` — the document's header (level 0).
const ID_EBML: &[u8] = &[0x1A, 0x45, 0xDF, 0xA3];
/// Matroska `DocType`.
const ID_DOC_TYPE: &[u8] = &[0x42, 0x82];
/// Matroska `Segment` (level 0), the master element the media sits in.
const ID_SEGMENT: &[u8] = &[0x18, 0x53, 0x80, 0x67];
/// Matroska `Info`.
const ID_INFO: &[u8] = &[0x15, 0x49, 0xA9, 0x66];
/// Matroska `TimestampScale` (nanoseconds per timecode tick).
const ID_TIMESTAMP_SCALE: &[u8] = &[0x2A, 0xD7, 0xB1];
/// Matroska `Tracks`.
const ID_TRACKS: &[u8] = &[0x16, 0x54, 0xAE, 0x6B];
/// Matroska `TrackEntry`.
const ID_TRACK_ENTRY: &[u8] = &[0xAE];
/// Matroska `TrackNumber`.
const ID_TRACK_NUMBER: &[u8] = &[0xD7];
/// Matroska `TrackType`.
const ID_TRACK_TYPE: &[u8] = &[0x83];
/// Matroska `CodecID`.
const ID_CODEC_ID: &[u8] = &[0x86];
/// Matroska `Cluster`.
const ID_CLUSTER: &[u8] = &[0x1F, 0x43, 0xB6, 0x75];
/// Matroska `Timestamp` (a Cluster's own timecode).
const ID_TIMESTAMP: &[u8] = &[0xE7];
/// Matroska `SimpleBlock` (one frame, carried on its own).
const ID_SIMPLE_BLOCK: &[u8] = &[0xA3];
/// Matroska `BlockGroup` (the master element a `Block` is carried in).
const ID_BLOCK_GROUP: &[u8] = &[0xA0];
/// Matroska `Block` (one frame inside a `BlockGroup`).
const ID_BLOCK: &[u8] = &[0xA1];
/// Matroska `BlockDuration` (how long the `BlockGroup`'s frame lasts, in ticks).
const ID_BLOCK_DURATION: &[u8] = &[0x9B];

/// The default Matroska timecode scale: one millisecond per tick, in nanoseconds.
const MILLISECOND_SCALE_NANOS: u64 = 1_000_000;

/// The codec every declared track of this suite carries — the one the Kinesis Video
/// Streams producers send for H.264.
const CODEC_ID: &str = "V_MPEG4/ISO/AVC";

/// How one frame is written: Matroska's two forms for carrying a frame in a Cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockForm {
    /// A `SimpleBlock`, the form a live producer writes a key frame in.
    Simple,
    /// A `Block` inside a `BlockGroup`, the form a frame with its own duration or
    /// references is written in.
    Group,
}

/// `value` as a Matroska unsigned-integer element body: big-endian, shortest form.
fn uint_body(value: u64) -> Vec<u8> {
    let bytes = value.to_be_bytes();
    let first = bytes.iter().position(|byte| *byte != 0).unwrap_or(7);
    bytes[first..].to_vec()
}

/// `value` as an EBML variable-size integer (RFC 8794 section 4): the leading one bit
/// marks the width, the bits after it carry the value.
fn vint(value: u64) -> Vec<u8> {
    for width in 1..=8usize {
        let bits = 7 * width;
        // The all-ones value of a width is EBML's "unknown", so it names no number.
        let ceiling = (1u64 << bits) - 1;
        if value < ceiling {
            let bytes = value.to_be_bytes();
            let mut encoded = bytes[8 - width..].to_vec();
            encoded[0] |= 1u8 << (8 - width);
            return encoded;
        }
    }
    panic!("a track number must fit an eight-byte variable-size integer, got {value}");
}

/// One frame of a submitted Cluster: the form it is written in, the track its block header
/// names, its offset from the Cluster timecode, and its bytes.
#[derive(Debug, Clone)]
struct Frame {
    form: BlockForm,
    track: u64,
    offset: i16,
    bytes: Vec<u8>,
}

/// One submitted Cluster: one fragment.
#[derive(Debug, Clone)]
struct Cluster {
    /// The Cluster's `Timestamp`, in the container's timecode scale.
    timecode: u64,
    frames: Vec<Frame>,
}

/// One submitted container: the tracks it declares and the Clusters it carries.
#[derive(Debug, Clone)]
struct Container {
    /// The track numbers the `Tracks` element declares, one `TrackEntry` each.
    declared: Vec<u64>,
    clusters: Vec<Cluster>,
}

impl Container {
    /// The container's bytes.
    fn bytes(&self) -> Vec<u8> {
        let mut document = Vec::new();
        let mut ebml = Vec::new();
        push_ebml_element(&mut ebml, ID_DOC_TYPE, b"matroska");
        push_ebml_element(&mut document, ID_EBML, &ebml);

        let mut segment = Vec::new();
        let mut info = Vec::new();
        push_ebml_element(&mut info, ID_TIMESTAMP_SCALE, &uint_body(MILLISECOND_SCALE_NANOS));
        push_ebml_element(&mut segment, ID_INFO, &info);

        let mut tracks = Vec::new();
        for number in &self.declared {
            let mut entry = Vec::new();
            push_ebml_element(&mut entry, ID_TRACK_NUMBER, &uint_body(*number));
            // `TrackType` 1 is video (Matroska `TrackType` value set).
            push_ebml_element(&mut entry, ID_TRACK_TYPE, &uint_body(1));
            push_ebml_element(&mut entry, ID_CODEC_ID, CODEC_ID.as_bytes());
            push_ebml_element(&mut tracks, ID_TRACK_ENTRY, &entry);
        }
        push_ebml_element(&mut segment, ID_TRACKS, &tracks);

        for cluster in &self.clusters {
            let mut body = Vec::new();
            push_ebml_element(&mut body, ID_TIMESTAMP, &uint_body(cluster.timecode));
            for frame in &cluster.frames {
                match frame.form {
                    // A `SimpleBlock` body is the track number as a variable-size
                    // integer, the frame's signed 16-bit offset from the Cluster
                    // timecode, one flags byte (here the key-frame flag), then the frame.
                    BlockForm::Simple => {
                        push_ebml_element(&mut body, ID_SIMPLE_BLOCK, &block_body(frame, 0x80));
                    }
                    // A `Block` carries the same header with no key-frame flag of its own,
                    // inside a `BlockGroup` that states the frame's duration.
                    BlockForm::Group => {
                        let mut group = Vec::new();
                        push_ebml_element(&mut group, ID_BLOCK, &block_body(frame, 0x00));
                        push_ebml_element(&mut group, ID_BLOCK_DURATION, &uint_body(1));
                        push_ebml_element(&mut body, ID_BLOCK_GROUP, &group);
                    }
                }
            }
            push_ebml_element(&mut segment, ID_CLUSTER, &body);
        }

        push_ebml_element(&mut document, ID_SEGMENT, &segment);
        document
    }

    /// Every frame's bytes, in submission order.
    fn frame_bytes(&self) -> Vec<Vec<u8>> {
        self.clusters
            .iter()
            .flat_map(|cluster| cluster.frames.iter().map(|frame| frame.bytes.clone()))
            .collect()
    }
}

/// One block header and its frame: the track as a variable-size integer, the signed
/// 16-bit offset from the Cluster timecode, the flags byte, then the frame bytes.
fn block_body(frame: &Frame, flags: u8) -> Vec<u8> {
    let mut body = vint(frame.track);
    body.extend_from_slice(&frame.offset.to_be_bytes());
    body.push(flags);
    body.extend_from_slice(&frame.bytes);
    body
}

/// A container declaring `declared` and carrying one Cluster per entry of `clusters`, whose
/// frames are the `(form, track)` pairs that entry names. The frame bytes carry the
/// Cluster's index and the frame's, so no two frames of a case are the same bytes.
fn container(declared: &[u64], clusters: &[Vec<(BlockForm, u64)>], marker: u8) -> Container {
    Container {
        declared: declared.to_vec(),
        clusters: clusters
            .iter()
            .enumerate()
            .map(|(index, frames)| Cluster {
                timecode: index as u64 * CLUSTER_SPACING_MILLIS,
                frames: frames
                    .iter()
                    .enumerate()
                    .map(|(at, (form, track))| Frame {
                        form: *form,
                        track: *track,
                        offset: 10 * at as i16,
                        bytes: vec![marker, index as u8, at as u8, 0xFF, marker ^ 0x5A],
                    })
                    .collect(),
            })
            .collect(),
    }
}

// ---------------------------------------------------------------------------
// The harness.
// ---------------------------------------------------------------------------

/// One router over one engine carrying the control plane that creates the stream and the
/// ingest/media service that takes its media and reads it back.
struct Harness {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.register_service(control_plane::EmulatedService::new(Arc::clone(&engine)));
        router.register_service(media::EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// The SigV4 credential scope every request carries: its service field is the routing
    /// key the Kinesis Video services share.
    fn authorization() -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261124/{REGION}/kinesisvideo/\
             aws4_request, SignedHeaders=host, Signature=0000"
        )
    }

    async fn call(&self, path: &str, body: &serde_json::Value) -> http::Response<Bytes> {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{HOST}{path}"))
            .header("host", HOST)
            .header("content-type", "application/json")
            .header("authorization", Self::authorization())
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        self.router.dispatch(request).await
    }

    /// POST one ingest session: the headers a producer sends and the container as its body.
    async fn put_media(
        &self,
        headers: &[(&'static str, String)],
        body: Vec<u8>,
    ) -> http::Response<Bytes> {
        let mut request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{HOST}/putMedia"))
            .header("host", HOST)
            .header("authorization", Self::authorization());
        for (name, value) in headers {
            request = request.header(*name, value.clone());
        }
        self.router
            .dispatch(
                request
                    .body(Bytes::from(body))
                    .expect("a well-formed request"),
            )
            .await
    }

    /// Create `name` through the control plane and wait until it is reported `ACTIVE`, as a
    /// producer does before writing to a stream it just created.
    async fn create_stream(&self, name: &str) -> String {
        let response = self
            .call(
                "/createStream",
                &serde_json::json!({ "StreamName": name, "DataRetentionInHours": 1 }),
            )
            .await;
        assert_eq!(
            status(&response),
            200,
            "case \"create {name}\": expected HTTP 200, got {} {}",
            status(&response),
            text(&response)
        );
        let arn = json(&response)
            .get("StreamARN")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case \"create {name}\": no StreamARN in the answer"))
            .to_string();
        // Waits for the CONDITION, not for a span: it looks again until the status holds,
        // under a deadline far longer than the transition needs.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let mut last = String::new();
        while std::time::Instant::now() < deadline {
            let described = self
                .call("/describeStream", &serde_json::json!({ "StreamName": name }))
                .await;
            last = json(&described)["StreamInfo"]["Status"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if last == "ACTIVE" {
                return arn;
            }
            tokio::task::yield_now().await;
        }
        panic!("case \"create {name}\": expected Status ACTIVE before the deadline, got {last:?}");
    }

    /// The producer instants the media log holds for the stream `arn` names, in log order,
    /// in epoch milliseconds.
    fn stored_instants(&self, arn: &str) -> Vec<u64> {
        let state = media::state::service_state(&*self.engine).expect("the media store");
        let store = state.lock();
        store
            .log_by_arn(arn)
            .map(|log| {
                log.fragments
                    .iter()
                    .map(|fragment| {
                        fragment
                            .producer_timestamp
                            .duration_since(SystemTime::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis() as u64
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The `GetMedia` payload of the stream `name` names, read from its earliest chunk.
    async fn media_from_earliest(&self, name: &str) -> Bytes {
        let response = self
            .call(
                "/getMedia",
                &serde_json::json!({
                    "StreamName": name,
                    "StartSelector": { "StartSelectorType": "EARLIEST" },
                }),
            )
            .await;
        assert_eq!(
            status(&response),
            200,
            "case \"getMedia {name}\": expected HTTP 200, got {} {}",
            status(&response),
            text(&response)
        );
        response.body().clone()
    }
}

fn status(response: &http::Response<Bytes>) -> u16 {
    response.status().as_u16()
}

fn json(response: &http::Response<Bytes>) -> serde_json::Value {
    serde_json::from_slice(response.body()).unwrap_or(serde_json::Value::Null)
}

fn text(response: &http::Response<Bytes>) -> String {
    String::from_utf8_lossy(response.body()).to_string()
}

/// The acknowledgements an ingest answer carries, in order: one JSON object per line,
/// which is what a producer reads off this wire.
fn acknowledgements(case: &str, response: &http::Response<Bytes>) -> Vec<serde_json::Value> {
    text(response)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line).unwrap_or_else(|error| {
                panic!("case {case:?}: an acknowledgement is not JSON ({error}): {line:?}")
            })
        })
        .collect()
}

/// The `EventType` of one acknowledgement.
fn event_type(acknowledgement: &serde_json::Value) -> String {
    acknowledgement
        .get("EventType")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The fragment numbers the `PERSISTED` acknowledgements carry, in order.
fn persisted_numbers(acknowledgements: &[serde_json::Value]) -> Vec<String> {
    acknowledgements
        .iter()
        .filter(|acknowledgement| event_type(acknowledgement) == "PERSISTED")
        .map(|acknowledgement| {
            acknowledgement
                .get("FragmentNumber")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// Every `ERROR` acknowledgement, as `(ErrorCode, ErrorId)`.
fn faults(acknowledgements: &[serde_json::Value]) -> Vec<(String, u64)> {
    acknowledgements
        .iter()
        .filter(|acknowledgement| event_type(acknowledgement) == "ERROR")
        .map(|acknowledgement| {
            (
                acknowledgement
                    .get("ErrorCode")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                acknowledgement
                    .get("ErrorId")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// Whether `payload` carries `frame` verbatim: a `GetMedia` payload is the stored chunks
/// as they were taken, so a frame that was ingested is in it byte for byte.
fn carries(payload: &[u8], frame: &[u8]) -> bool {
    !frame.is_empty() && payload.windows(frame.len()).any(|window| window == frame)
}

/// One container, and what the ingest plane must do with it.
struct Case {
    name: &'static str,
    /// The track numbers the container's `Tracks` element declares.
    declared: &'static [u64],
    /// The frames of each Cluster, in Cluster order: `(form, track)` per frame.
    clusters: Vec<Vec<(BlockForm, u64)>>,
    /// How many of the Clusters are persisted: every Cluster before the one carrying a
    /// frame on an undeclared track, or all of them when none does.
    persisted: usize,
    /// Whether the session carries the undeclared-track fault.
    refused: bool,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            name: "simple blocks on the only declared track",
            declared: &[1],
            clusters: vec![
                vec![(BlockForm::Simple, 1), (BlockForm::Simple, 1)],
                vec![(BlockForm::Simple, 1)],
            ],
            persisted: 2,
            refused: false,
        },
        Case {
            name: "block groups on the only declared track",
            declared: &[1],
            clusters: vec![
                vec![(BlockForm::Group, 1), (BlockForm::Group, 1)],
                vec![(BlockForm::Group, 1)],
            ],
            persisted: 2,
            refused: false,
        },
        Case {
            name: "both block forms inside one Cluster on the declared track",
            declared: &[1],
            clusters: vec![vec![(BlockForm::Simple, 1), (BlockForm::Group, 1)]],
            persisted: 1,
            refused: false,
        },
        Case {
            name: "a simple block on a track Tracks never declared",
            declared: &[1],
            clusters: vec![vec![(BlockForm::Simple, 2)]],
            persisted: 0,
            refused: true,
        },
        Case {
            name: "a block group on a track Tracks never declared",
            declared: &[1],
            clusters: vec![vec![(BlockForm::Group, 2)]],
            persisted: 0,
            refused: true,
        },
        Case {
            name: "a block group on an undeclared track behind an accepted Cluster",
            declared: &[1],
            clusters: vec![vec![(BlockForm::Simple, 1)], vec![(BlockForm::Group, 3)]],
            persisted: 1,
            refused: true,
        },
        Case {
            name: "a container declaring three tracks, one frame on each",
            declared: &[1, 3, 7],
            clusters: vec![vec![
                (BlockForm::Simple, 1),
                (BlockForm::Group, 3),
                (BlockForm::Simple, 7),
            ]],
            persisted: 1,
            refused: false,
        },
        Case {
            name: "a container declaring three tracks and a frame outside the set",
            declared: &[1, 3, 7],
            clusters: vec![vec![(BlockForm::Group, 1)], vec![(BlockForm::Simple, 4)]],
            persisted: 1,
            refused: true,
        },
        Case {
            name: "a two-byte track number the container declares",
            declared: &[130],
            clusters: vec![vec![(BlockForm::Group, 130), (BlockForm::Simple, 130)]],
            persisted: 1,
            refused: false,
        },
        Case {
            name: "a two-byte track number the container does not declare",
            declared: &[1],
            clusters: vec![vec![(BlockForm::Simple, 130)]],
            persisted: 0,
            refused: true,
        },
    ]
}

#[tokio::test]
async fn a_frame_on_an_undeclared_track_is_refused_in_either_block_form() {
    for (index, case) in cases().into_iter().enumerate() {
        let name = case.name;
        let harness = Harness::new();
        let stream = format!("block-forms-{index}");
        let arn = harness.create_stream(&stream).await;
        let submitted = container(case.declared, &case.clusters, 0x40 + index as u8);

        let response = harness
            .put_media(
                &ingest_headers(
                    ("x-amzn-stream-name", stream.clone()),
                    "RELATIVE",
                    SystemTime::UNIX_EPOCH + Duration::from_millis(BASE_MILLIS),
                ),
                submitted.bytes(),
            )
            .await;
        // A fault in the CONTAINER is reported in band: the request itself was well formed.
        assert_eq!(
            status(&response),
            200,
            "case {name:?}: expected HTTP 200 from the ingest plane, got {} {}",
            status(&response),
            text(&response)
        );
        let acks = acknowledgements(name, &response);
        let expected_faults = if case.refused {
            vec![("TRACK_NUMBER_MISMATCH".to_string(), 4010)]
        } else {
            Vec::new()
        };
        assert_eq!(
            faults(&acks),
            expected_faults,
            "case {name:?}: expected the fault acknowledgements {expected_faults:?}, got {}",
            text(&response)
        );
        // A session a fault ended reports no PERSISTED acknowledgement at all; one that
        // took its whole container reports one per Cluster.
        let expected_numbers = if case.refused { 0 } else { case.persisted };
        assert_eq!(
            persisted_numbers(&acks).len(),
            expected_numbers,
            "case {name:?}: expected {expected_numbers} PERSISTED acknowledgements, got {}",
            text(&response)
        );

        // What the stream HOLDS: the Clusters taken before the fault, and nothing of the
        // Cluster that carried it.
        let expected_log: Vec<u64> = (0..case.persisted)
            .map(|at| BASE_MILLIS + at as u64 * CLUSTER_SPACING_MILLIS)
            .collect();
        let held = harness.stored_instants(&arn);
        assert_eq!(
            held, expected_log,
            "case {name:?}: expected the log to hold the producer instants {expected_log:?}, \
             got {held:?}"
        );

        // Read back through GetMedia: every frame of an accepted Cluster is served, and no
        // frame of a refused one is.
        let payload = harness.media_from_earliest(&stream).await;
        let frames_per_cluster: Vec<usize> =
            case.clusters.iter().map(|frames| frames.len()).collect();
        let taken_frames: usize = frames_per_cluster.iter().take(case.persisted).sum();
        for (at, frame) in submitted.frame_bytes().into_iter().enumerate() {
            let expected = at < taken_frames;
            assert_eq!(
                carries(&payload, &frame),
                expected,
                "case {name:?}: frame {at} ({frame:?}) must{} be in the GetMedia payload",
                if expected { "" } else { " not" }
            );
        }
    }
}

/// One session a producer opens: how its Cluster timecodes are to be read, the start
/// timestamp it declares, and the timecodes it carries.
struct Session {
    timecode_type: &'static str,
    producer_start_millis: u64,
    timecodes: Vec<u64>,
}

/// One producer's run of sessions, and what its stream ends up holding.
struct Run {
    name: &'static str,
    sessions: Vec<Session>,
    /// The producer instants the log holds once every session is over, in log order.
    expected_log_millis: Vec<u64>,
    /// The `(ErrorCode, ErrorId)` pairs each session's acknowledgement stream carries.
    expected_faults: Vec<Vec<(&'static str, u64)>>,
}

fn runs() -> Vec<Run> {
    vec![
        Run {
            // A producer that reconnects and switches to naming its instants itself: the
            // ABSOLUTE session names instants inside the span the RELATIVE one already
            // covered, which is a run of its own and not a regression of the stream's.
            name: "a RELATIVE session then an ABSOLUTE one inside its span",
            sessions: vec![
                Session {
                    timecode_type: "RELATIVE",
                    producer_start_millis: BASE_MILLIS,
                    timecodes: vec![0, 2_000],
                },
                Session {
                    timecode_type: "ABSOLUTE",
                    producer_start_millis: BASE_MILLIS,
                    timecodes: vec![BASE_MILLIS + 500, BASE_MILLIS + 1_000],
                },
            ],
            expected_log_millis: vec![
                BASE_MILLIS,
                BASE_MILLIS + 500,
                BASE_MILLIS + 1_000,
                BASE_MILLIS + 2_000,
            ],
            expected_faults: vec![Vec::new(), Vec::new()],
        },
        Run {
            // The other way round: an ABSOLUTE session, then a RELATIVE one whose offsets
            // restart at 0 against a producer start before every instant already held.
            name: "an ABSOLUTE session then a RELATIVE one restarting at 0",
            sessions: vec![
                Session {
                    timecode_type: "ABSOLUTE",
                    producer_start_millis: BASE_MILLIS,
                    timecodes: vec![BASE_MILLIS + 10_000],
                },
                Session {
                    timecode_type: "RELATIVE",
                    producer_start_millis: BASE_MILLIS,
                    timecodes: vec![0, 1_000],
                },
            ],
            expected_log_millis: vec![
                BASE_MILLIS,
                BASE_MILLIS + 1_000,
                BASE_MILLIS + 10_000,
            ],
            expected_faults: vec![Vec::new(), Vec::new()],
        },
        Run {
            // The fault the rule DOES describe: a Cluster behind one its own session
            // submitted ahead of it. The Clusters taken before it stay ingested, and the
            // session ends there, so the Cluster behind it and the one after are not
            // taken.
            name: "one session whose own timecodes move backwards",
            sessions: vec![Session {
                timecode_type: "RELATIVE",
                producer_start_millis: BASE_MILLIS,
                timecodes: vec![0, 2_000, 1_000, 3_000],
            }],
            expected_log_millis: vec![BASE_MILLIS, BASE_MILLIS + 2_000],
            expected_faults: vec![vec![("FRAGMENT_TIMECODE_LESSER_THAN_PREVIOUS", 4004)]],
        },
    ]
}

#[tokio::test]
async fn a_fragments_order_is_judged_on_the_instant_its_own_session_derives() {
    for (index, run) in runs().into_iter().enumerate() {
        let name = run.name;
        let harness = Harness::new();
        let stream = format!("derived-order-{index}");
        let arn = harness.create_stream(&stream).await;

        let mut minted: Vec<u64> = Vec::new();
        for (at, session) in run.sessions.iter().enumerate() {
            let case = format!("{name} / session {}", at + 1);
            // Every frame of these sessions is written as a `Block` in a `BlockGroup`, so
            // the ordering rule is exercised on the form a frame with its own duration
            // takes as well.
            let mut submitted = container(
                &[1],
                &session
                    .timecodes
                    .iter()
                    .map(|_| vec![(BlockForm::Group, 1u64)])
                    .collect::<Vec<_>>(),
                0x70 + at as u8,
            );
            // The timecodes are the session's own, which is the whole point of the case.
            for (cluster, timecode) in submitted.clusters.iter_mut().zip(&session.timecodes) {
                cluster.timecode = *timecode;
            }

            let response = harness
                .put_media(
                    &ingest_headers(
                        ("x-amzn-stream-name", stream.clone()),
                        session.timecode_type,
                        SystemTime::UNIX_EPOCH
                            + Duration::from_millis(session.producer_start_millis),
                    ),
                    submitted.bytes(),
                )
                .await;
            assert_eq!(
                status(&response),
                200,
                "case {case:?}: expected HTTP 200 from the ingest plane, got {} {}",
                status(&response),
                text(&response)
            );
            let acks = acknowledgements(&case, &response);
            let expected: Vec<(String, u64)> = run
                .expected_faults
                .get(at)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|(code, id)| (code.to_string(), id))
                .collect();
            assert_eq!(
                faults(&acks),
                expected,
                "case {case:?}: expected the fault acknowledgements {expected:?}, got {}",
                text(&response)
            );
            // Every number a session mints is above every number the stream already
            // minted: the fragments of a later session extend the stream.
            for number in persisted_numbers(&acks) {
                let value = number.parse::<u64>().unwrap_or_else(|_| {
                    panic!("case {case:?}: a fragment number must be numeric, got {number:?}")
                });
                let highest = minted.iter().copied().max();
                assert!(
                    highest.is_none_or(|held| value > held),
                    "case {case:?}: expected a fragment number above every number already \
                     minted ({highest:?}), got {value}"
                );
                minted.push(value);
            }
        }

        let held = harness.stored_instants(&arn);
        assert_eq!(
            held, run.expected_log_millis,
            "case {name:?}: expected the log to hold the producer instants {:?}, got {held:?}",
            run.expected_log_millis
        );
        assert!(
            held.windows(2).all(|pair| pair[0] <= pair[1]),
            "case {name:?}: the log must stay in capture order, got {held:?}"
        );
    }
}
