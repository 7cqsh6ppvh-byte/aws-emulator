// SPDX-License-Identifier: CC0-1.0

//! `GetDASHStreamingSessionURL`, end to end over HTTP.
//!
//! The harness and the seeded archive are `archived_media_read_path`'s — the
//! real `MultiServiceRouter` with this one service registered — so every
//! assertion below is about what the handler computes FROM that archive and
//! records in the service's own state.

use std::time::{Duration, SystemTime};

use service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader as archived_media;

use archived_media::state::{
    from_epoch_millis, service_state, ArchivedStream, SessionProtocol, SessionWindow,
    StoredFragment, StreamingSession, TimestampOrigin,
};

use crate::archived_media_read_path::{
    body_json, fixture_record, fragment_number, listed_fragment_numbers, listing_document, media,
    recorded_sessions, register_stream, seeded, with_members, Harness, MkvFragment,
    EMULATOR_ENDPOINT, LIVE_FRAGMENTS, LIVE_STREAM, NO_RETENTION_STREAM, STREAM, T0_SECS,
    UNPARSEABLE_AVC_RECORD, UNPARSEABLE_HEVC_RECORD,
};

/// The route this suite drives.
const PATH: &str = "/getDASHStreamingSessionURL";

/// The sentence a session with nothing to serve is refused with, as
/// `ResourceNotFoundException`'s own documentation describes the two cases that
/// raise it.
const NO_FRAGMENTS: &str = "No fragments found in the stream for the streaming request.";

/// The `Expires` bounds the model publishes for this operation
/// (`smithy_query(query="operation",operation="GetDASHStreamingSessionURL")`:
/// `Expires` range 300..43200).
const EXPIRES_MIN: i64 = 300;
/// The upper `Expires` bound of that same range.
const EXPIRES_MAX: i64 = 43200;

/// The session the URL in `response_body` names, read back out of the service's
/// own state, with the token the URL carries.
fn recorded_session(harness: &Harness, url: &str) -> StreamingSession {
    let token = url
        .rsplit("SessionToken=")
        .next()
        .expect("the URL carries a session token")
        .to_string();
    let state = service_state(&*harness.engine).expect("the service store");
    let state = state.lock();
    state
        .sessions
        .get(&token)
        .cloned()
        .unwrap_or_else(|| panic!("no session recorded for token {token:?}"))
}

/// The `DASHStreamingSessionURL` of a successful response.
fn session_url(response: &http::Response<bytes::Bytes>) -> String {
    body_json(response)["DASHStreamingSessionURL"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The error code a refusal carries.
fn error_code(response: &http::Response<bytes::Bytes>) -> String {
    body_json(response)["__type"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The error message a refusal carries.
fn error_message(response: &http::Response<bytes::Bytes>) -> String {
    let reported = body_json(response);
    reported["message"]
        .as_str()
        .or_else(|| reported["Message"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// RULE: a session is minted over the fragments the playback mode and selector
/// select — those of the requested range for ON_DEMAND and LIVE_REPLAY, the
/// most recently ingested for LIVE — capped by `MaxManifestFragmentResults`
/// (default 5 for LIVE / LIVE_REPLAY, 1,000 for ON_DEMAND), which at the MINT
/// is filled from the start of the range for either range mode and from the
/// stream head for LIVE. The URL returned resolves to that recorded session.
///
/// The rows differ along what the rule generalises over: the playback mode, the
/// timestamp the selector reads, whether the range is closed or open-ended, and
/// the cap on the snapshot.
#[tokio::test]
async fn a_minted_session_serves_the_fragments_its_mode_and_selector_select() {
    // (case, request body, the seeded fragment indices the session must serve)
    let rows: Vec<(&str, serde_json::Value, Vec<u64>)> = vec![
        (
            "ON_DEMAND over producer timestamps, uncapped",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "ON_DEMAND",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": { "StartTimestamp": T0_SECS, "EndTimestamp": T0_SECS + 1000 },
                },
            }),
            vec![0, 1, 2, 3, 4],
        ),
        (
            "ON_DEMAND over server timestamps, capped at two",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "ON_DEMAND",
                "MaxManifestFragmentResults": 2,
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "SERVER_TIMESTAMP",
                    "TimestampRange": { "StartTimestamp": T0_SECS, "EndTimestamp": T0_SECS + 1000 },
                },
            }),
            vec![0, 1],
        ),
        (
            "ON_DEMAND over a range that starts inside the archive",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "ON_DEMAND",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": {
                        "StartTimestamp": T0_SECS + 20,
                        "EndTimestamp": T0_SECS + 30,
                    },
                },
            }),
            vec![2, 3],
        ),
        (
            "LIVE_REPLAY with an open-ended range, at the LIVE default of five",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "LIVE_REPLAY",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": { "StartTimestamp": T0_SECS },
                },
            }),
            vec![0, 1, 2, 3, 4],
        ),
        (
            // A LIVE_REPLAY playlist "starts by including fragments from a
            // given start time", so its maximum is filled from the front of
            // the range at the mint.
            "LIVE_REPLAY capped at three",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "LIVE_REPLAY",
                "MaxManifestFragmentResults": 3,
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "SERVER_TIMESTAMP",
                    "TimestampRange": { "StartTimestamp": T0_SECS, "EndTimestamp": T0_SECS + 1000 },
                },
            }),
            vec![0, 1, 2],
        ),
        (
            "LIVE over a freshly ingested archive, at the LIVE default of five",
            serde_json::json!({ "StreamName": LIVE_STREAM, "PlaybackMode": "LIVE" }),
            ((LIVE_FRAGMENTS - 5)..LIVE_FRAGMENTS).collect(),
        ),
        (
            "LIVE capped at two",
            serde_json::json!({
                "StreamName": LIVE_STREAM,
                "PlaybackMode": "LIVE",
                "MaxManifestFragmentResults": 2,
            }),
            ((LIVE_FRAGMENTS - 2)..LIVE_FRAGMENTS).collect(),
        ),
    ];

    for (case, body, snapshot) in rows {
        let harness = seeded();
        let response = harness.post(PATH, &body).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {case}: expected HTTP 200, got {} with body {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );

        // The URL comes back to THIS emulator — the endpoint the request was
        // addressed to — and names the MPEG-DASH manifest resource.
        let url = session_url(&response);
        let prefix =
            format!("https://{EMULATOR_ENDPOINT}/dash/v1/getDASHManifest.mpd?SessionToken=");
        assert!(
            url.starts_with(&prefix),
            "case {case}: expected a URL starting {prefix:?}, got {url:?}"
        );
        assert!(
            url.len() > prefix.len(),
            "case {case}: the URL must carry a session token, got {url:?}"
        );

        let session = recorded_session(&harness, &url);
        assert_eq!(
            session.protocol,
            SessionProtocol::Dash,
            "case {case}: the session must be an MPEG-DASH one, got {session:?}"
        );
        assert_eq!(
            Some(session.stream_name.as_str()),
            body["StreamName"].as_str(),
            "case {case}: the session must name the requested stream, got {session:?}"
        );
        assert_eq!(
            session.fragment_numbers,
            snapshot
                .iter()
                .copied()
                .map(fragment_number)
                .collect::<Vec<_>>(),
            "case {case}: wrong manifest snapshot, got {session:?}"
        );
    }
}

/// RULE: the documented parameter defaults are what an unspecified member means
/// — `Expires` 300 seconds, `DisplayFragmentTimestamp` NEVER and
/// `DisplayFragmentNumber` NEVER — and a member the request does name is the
/// one recorded on the session.
///
/// The rows differ along which of the three members the request carries and
/// which value it asks for.
#[tokio::test]
async fn the_documented_defaults_apply_and_a_stated_parameter_is_recorded() {
    // (case, the members added to the request, expected Expires, expected
    // DisplayFragmentTimestamp, expected DisplayFragmentNumber)
    let rows: Vec<(&str, serde_json::Value, u32, &str, &str)> = vec![
        (
            "every optional member unspecified",
            serde_json::json!({}),
            300,
            "NEVER",
            "NEVER",
        ),
        (
            "fragment timestamps displayed",
            serde_json::json!({ "DisplayFragmentTimestamp": "ALWAYS" }),
            300,
            "ALWAYS",
            "NEVER",
        ),
        (
            "fragment numbers displayed",
            serde_json::json!({ "DisplayFragmentNumber": "ALWAYS" }),
            300,
            "NEVER",
            "ALWAYS",
        ),
        (
            "both displayed, at the Expires minimum",
            serde_json::json!({
                "DisplayFragmentTimestamp": "ALWAYS",
                "DisplayFragmentNumber": "ALWAYS",
                "Expires": EXPIRES_MIN,
            }),
            300,
            "ALWAYS",
            "ALWAYS",
        ),
        (
            "at the Expires maximum",
            serde_json::json!({ "Expires": EXPIRES_MAX }),
            43200,
            "NEVER",
            "NEVER",
        ),
        (
            "an Expires between the bounds",
            serde_json::json!({ "Expires": 3600 }),
            3600,
            "NEVER",
            "NEVER",
        ),
    ];

    for (case, extra, expires, timestamp, number) in rows {
        let harness = seeded();
        let mut body = serde_json::json!({
            "StreamName": STREAM,
            "PlaybackMode": "ON_DEMAND",
            "DASHFragmentSelector": {
                "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                "TimestampRange": { "StartTimestamp": T0_SECS, "EndTimestamp": T0_SECS + 1000 },
            },
        });
        for (key, value) in extra.as_object().expect("an object of members") {
            body[key.clone()] = value.clone();
        }

        let response = harness.post(PATH, &body).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {case}: expected HTTP 200, got {} with body {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        let session = recorded_session(&harness, &session_url(&response));
        assert_eq!(
            session.expires_in_secs, expires,
            "case {case}: expected Expires {expires}, got {session:?}"
        );
        assert_eq!(
            session.display_fragment_timestamp, timestamp,
            "case {case}: expected DisplayFragmentTimestamp {timestamp}, got {session:?}"
        );
        assert_eq!(
            session.display_fragment_number.as_deref(),
            Some(number),
            "case {case}: expected DisplayFragmentNumber {number}, got {session:?}"
        );
        // MPEG-DASH models no `ContainerFormat` and no `DiscontinuityMode`: the
        // manifest serves MP4 fragments, and the HLS-only member is unset.
        assert_eq!(
            session.container_format, "FRAGMENTED_MP4",
            "case {case}: an MPEG-DASH session serves fragmented MP4, got {session:?}"
        );
        assert_eq!(
            session.discontinuity_mode, None,
            "case {case}: MPEG-DASH carries no DiscontinuityMode, got {session:?}"
        );
        assert!(
            session.expires_at() > SystemTime::now(),
            "case {case}: a freshly minted session must still be inside its window, got {session:?}"
        );
    }
}

/// RULE: `Expires` is bounded at 300 and 43,200 seconds by the model, so a
/// value outside that range is refused 400 `ValidationException` before the
/// handler runs — and nothing is recorded for a refused request.
///
/// The rows are each published bound and one past it, on both ends.
#[tokio::test]
async fn an_expires_outside_the_published_bounds_is_refused() {
    // (case, the Expires the request carries, the status expected)
    let rows: [(&str, i64, u16); 6] = [
        ("one second under the minimum", EXPIRES_MIN - 1, 400),
        ("exactly at the minimum", EXPIRES_MIN, 200),
        ("one second over the minimum", EXPIRES_MIN + 1, 200),
        ("one second under the maximum", EXPIRES_MAX - 1, 200),
        ("exactly at the maximum", EXPIRES_MAX, 200),
        ("one second over the maximum", EXPIRES_MAX + 1, 400),
    ];

    for (case, expires, status) in rows {
        let harness = seeded();
        let body = serde_json::json!({
            "StreamName": STREAM,
            "PlaybackMode": "ON_DEMAND",
            "Expires": expires,
            "DASHFragmentSelector": {
                "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                "TimestampRange": { "StartTimestamp": T0_SECS, "EndTimestamp": T0_SECS + 1000 },
            },
        });
        let response = harness.post(PATH, &body).await;
        assert_eq!(
            response.status().as_u16(),
            status,
            "case {case}: expected HTTP {status}, got {} with body {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        if status == 400 {
            let code = error_code(&response);
            assert_eq!(
                code, "ValidationException",
                "case {case}: expected ValidationException, got {code:?}"
            );
            let state = service_state(&*harness.engine).expect("the service store");
            let state = state.lock();
            assert!(
                state.sessions.is_empty(),
                "case {case}: a refused request must record no session, held {:?}",
                state.sessions.keys().collect::<Vec<_>>()
            );
        }
    }
}

/// RULE: the playback mode decides which selector a session may carry —
/// `DASHFragmentSelector` with a `TimestampRange` is required for ON_DEMAND and
/// LIVE_REPLAY, `EndTimestamp` is required for ON_DEMAND and optional for
/// LIVE_REPLAY, the end must be later than the start, and a LIVE session must
/// carry no `TimestampRange`.
#[tokio::test]
async fn the_selector_rules_of_each_mode_are_enforced() {
    let harness = seeded();
    // (case, request body, the status expected)
    let rows: Vec<(&str, serde_json::Value, u16)> = vec![
        (
            "ON_DEMAND with no selector",
            serde_json::json!({ "StreamName": STREAM, "PlaybackMode": "ON_DEMAND" }),
            400,
        ),
        (
            "LIVE_REPLAY with no selector",
            serde_json::json!({ "StreamName": STREAM, "PlaybackMode": "LIVE_REPLAY" }),
            400,
        ),
        (
            "ON_DEMAND with a selector carrying no range",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "ON_DEMAND",
                "DASHFragmentSelector": { "FragmentSelectorType": "SERVER_TIMESTAMP" },
            }),
            400,
        ),
        (
            "ON_DEMAND with no EndTimestamp",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "ON_DEMAND",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": { "StartTimestamp": T0_SECS },
                },
            }),
            400,
        ),
        (
            "ON_DEMAND with an end that precedes the start",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "ON_DEMAND",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": {
                        "StartTimestamp": T0_SECS + 10,
                        "EndTimestamp": T0_SECS,
                    },
                },
            }),
            400,
        ),
        (
            "LIVE_REPLAY with an end equal to the start",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "LIVE_REPLAY",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": {
                        "StartTimestamp": T0_SECS,
                        "EndTimestamp": T0_SECS,
                    },
                },
            }),
            400,
        ),
        (
            "LIVE with a TimestampRange",
            serde_json::json!({
                "StreamName": LIVE_STREAM,
                "PlaybackMode": "LIVE",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "SERVER_TIMESTAMP",
                    "TimestampRange": {
                        "StartTimestamp": T0_SECS,
                        "EndTimestamp": T0_SECS + 1000,
                    },
                },
            }),
            400,
        ),
        (
            "LIVE with a selector carrying only a selector type",
            serde_json::json!({
                "StreamName": LIVE_STREAM,
                "PlaybackMode": "LIVE",
                "DASHFragmentSelector": { "FragmentSelectorType": "PRODUCER_TIMESTAMP" },
            }),
            200,
        ),
        (
            "LIVE_REPLAY with an open-ended range",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "LIVE_REPLAY",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": { "StartTimestamp": T0_SECS },
                },
            }),
            200,
        ),
    ];

    for (case, body, status) in rows {
        let response = harness.post(PATH, &body).await;
        assert_eq!(
            response.status().as_u16(),
            status,
            "case {case}: expected HTTP {status}, got {} with body {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        if status == 400 {
            let code = error_code(&response);
            assert_eq!(
                code, "InvalidArgumentException",
                "case {case}: expected InvalidArgumentException, got {code:?}"
            );
        }
    }
}

/// RULE: a session that would serve nothing does not exist —
/// `ResourceNotFoundException` (404) with one fixed sentence for ON_DEMAND /
/// LIVE_REPLAY with no fragment in the requested range, and for LIVE with no
/// fragment in the last 30 seconds — while the same stream in a mode that does
/// select fragments is served.
#[tokio::test]
async fn a_session_with_no_fragments_to_serve_is_not_found() {
    // (case, request body, the status expected)
    let rows: Vec<(&str, serde_json::Value, u16)> = vec![
        (
            "LIVE over an archive older than the live window",
            serde_json::json!({ "StreamName": STREAM, "PlaybackMode": "LIVE" }),
            404,
        ),
        (
            "LIVE over a freshly ingested archive",
            serde_json::json!({ "StreamName": LIVE_STREAM, "PlaybackMode": "LIVE" }),
            200,
        ),
        (
            "ON_DEMAND over a range before the archive",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "ON_DEMAND",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": {
                        "StartTimestamp": T0_SECS - 1000,
                        "EndTimestamp": T0_SECS - 1,
                    },
                },
            }),
            404,
        ),
        (
            "ON_DEMAND over a range after the archive",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "ON_DEMAND",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": {
                        // Inside the 24 hours the range's own `EndTimestamp`
                        // admits, so this row is answered by the archive rather
                        // than refused for its span.
                        "StartTimestamp": T0_SECS + 100_000,
                        "EndTimestamp": T0_SECS + 150_000,
                    },
                },
            }),
            404,
        ),
        (
            "LIVE_REPLAY over a range the server timestamps miss",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "LIVE_REPLAY",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "SERVER_TIMESTAMP",
                    "TimestampRange": {
                        "StartTimestamp": T0_SECS - 1000,
                        "EndTimestamp": T0_SECS - 1,
                    },
                },
            }),
            404,
        ),
        (
            "LIVE_REPLAY over the same range the producer timestamps hit",
            serde_json::json!({
                "StreamName": STREAM,
                "PlaybackMode": "LIVE_REPLAY",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": {
                        "StartTimestamp": T0_SECS,
                        "EndTimestamp": T0_SECS + 1000,
                    },
                },
            }),
            200,
        ),
    ];

    for (case, body, status) in rows {
        let harness = seeded();
        let response = harness.post(PATH, &body).await;
        assert_eq!(
            response.status().as_u16(),
            status,
            "case {case}: expected HTTP {status}, got {} with body {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        if status == 404 {
            let code = error_code(&response);
            assert_eq!(
                code, "ResourceNotFoundException",
                "case {case}: expected ResourceNotFoundException, got {code:?}"
            );
            let message = error_message(&response);
            assert_eq!(
                message, NO_FRAGMENTS,
                "case {case}: expected {NO_FRAGMENTS:?}, got {message:?}"
            );
            let state = service_state(&*harness.engine).expect("the service store");
            let state = state.lock();
            assert!(
                state.sessions.is_empty(),
                "case {case}: a session that serves nothing must not be recorded, held {:?}",
                state.sessions.keys().collect::<Vec<_>>()
            );
        }
    }
}

/// RULE: "Data retention must be greater than 0" — a stream whose
/// `DataRetentionInHours` is 0 cannot have a streaming session, in any playback
/// mode, and the refusal is `NoDataRetentionException` (400).
#[tokio::test]
async fn a_stream_that_retains_no_data_has_no_session() {
    let harness = seeded();
    // (case, the mode-specific members the request carries)
    let rows: Vec<(&str, serde_json::Value)> = vec![
        ("LIVE", serde_json::json!({ "PlaybackMode": "LIVE" })),
        (
            "ON_DEMAND",
            serde_json::json!({
                "PlaybackMode": "ON_DEMAND",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": { "StartTimestamp": T0_SECS, "EndTimestamp": T0_SECS + 1000 },
                },
            }),
        ),
        (
            "LIVE_REPLAY",
            serde_json::json!({
                "PlaybackMode": "LIVE_REPLAY",
                "DASHFragmentSelector": {
                    "FragmentSelectorType": "SERVER_TIMESTAMP",
                    "TimestampRange": { "StartTimestamp": T0_SECS },
                },
            }),
        ),
    ];

    for (case, extra) in rows {
        let mut body = serde_json::json!({ "StreamName": NO_RETENTION_STREAM });
        for (key, value) in extra.as_object().expect("an object of members") {
            body[key.clone()] = value.clone();
        }
        let response = harness.post(PATH, &body).await;
        assert_eq!(
            response.status().as_u16(),
            400,
            "case {case}: expected HTTP 400, got {} with body {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        let code = error_code(&response);
        assert_eq!(
            code, "NoDataRetentionException",
            "case {case}: expected NoDataRetentionException, got {code:?}"
        );
    }
}

/// RULE: every call MINTS a session — the operation's own documentation says
/// "Kinesis Video Streams creates an MPEG-DASH streaming session" — so two
/// calls with the same parameters answer two different URLs and both sessions
/// are recorded, each with its own token and its own snapshot.
#[tokio::test]
async fn each_call_mints_a_distinct_session() {
    let harness = seeded();
    let body = serde_json::json!({
        "StreamName": STREAM,
        "PlaybackMode": "ON_DEMAND",
        "DASHFragmentSelector": {
            "FragmentSelectorType": "PRODUCER_TIMESTAMP",
            "TimestampRange": { "StartTimestamp": T0_SECS, "EndTimestamp": T0_SECS + 1000 },
        },
    });

    let mut urls = Vec::new();
    for call in 0..3 {
        let response = harness.post(PATH, &body).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case call {call}: expected HTTP 200, got {} with body {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        urls.push(session_url(&response));
    }

    for (call, url) in urls.iter().enumerate() {
        let session = recorded_session(&harness, url);
        assert_eq!(
            session.protocol,
            SessionProtocol::Dash,
            "case call {call}: expected an MPEG-DASH session, got {session:?}"
        );
    }
    let distinct: std::collections::BTreeSet<&String> = urls.iter().collect();
    assert_eq!(
        distinct.len(),
        urls.len(),
        "case three calls: each call must mint its own session, got {urls:?}"
    );

    let state = service_state(&*harness.engine).expect("the service store");
    let state = state.lock();
    assert_eq!(
        state.sessions.len(),
        urls.len(),
        "case three calls: every minted session must be recorded, held {:?}",
        state.sessions.keys().collect::<Vec<_>>()
    );
}

/// RULE: a stream the control plane does not hold has no session —
/// `ResourceNotFoundException` (404) — and a request that names neither or both
/// identifiers is `InvalidArgumentException` (400). The LIVE mode reaches the
/// same stream-resolution rule as the modes that carry a selector.
#[tokio::test]
async fn the_stream_is_resolved_by_the_same_rule_in_every_mode() {
    let harness = seeded();
    // (case, the stream-addressing members, the status expected, the error code)
    let rows: Vec<(&str, serde_json::Value, u16, &str)> = vec![
        (
            "neither identifier",
            serde_json::json!({}),
            400,
            "InvalidArgumentException",
        ),
        (
            "both identifiers",
            serde_json::json!({ "StreamName": STREAM, "StreamARN": harness.arn.clone() }),
            400,
            "InvalidArgumentException",
        ),
        (
            "a name no stream answers to",
            serde_json::json!({ "StreamName": "absent-stream" }),
            404,
            "ResourceNotFoundException",
        ),
        (
            "an ARN no stream answers to",
            serde_json::json!({
                "StreamARN": "arn:aws:kinesisvideo:us-east-1:000000000000:stream/absent/1761000000",
            }),
            404,
            "ResourceNotFoundException",
        ),
    ];

    for (case, stream, status, code) in rows {
        for mode in ["LIVE", "ON_DEMAND"] {
            let mut body = serde_json::json!({ "PlaybackMode": mode });
            if mode == "ON_DEMAND" {
                body["DASHFragmentSelector"] = serde_json::json!({
                    "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                    "TimestampRange": { "StartTimestamp": T0_SECS, "EndTimestamp": T0_SECS + 1000 },
                });
            }
            for (key, value) in stream.as_object().expect("an object of members") {
                body[key.clone()] = value.clone();
            }
            let response = harness.post(PATH, &body).await;
            assert_eq!(
                response.status().as_u16(),
                status,
                "case {case} in {mode}: expected HTTP {status}, got {} with body {:?}",
                response.status(),
                String::from_utf8_lossy(response.body())
            );
            let reported = error_code(&response);
            assert_eq!(
                reported, code,
                "case {case} in {mode}: expected {code}, got {reported:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Fragments that share one producer start timestamp.
// ---------------------------------------------------------------------------
//
// The selection rule below is stated for the manifest this operation mints a
// session over AND, in the same words, for the HLS media playlist of
// `GetHLSStreamingSessionURL`, which reaches the same selection. The rows
// therefore drive BOTH operations, so neither can drift from the other.

/// The region the streams this suite seeds itself are created in: the one the
/// harness signs its requests for.
const REGION: &str = "us-east-1";

/// The stream the archived collapse rows select from.
const SHARED_TIMESTAMP_STREAM: &str = "shared-timestamp-stream";

/// The stream the LIVE collapse rows select from: fragments ingested just now,
/// so a LIVE session over it exists.
const LIVE_SHARED_TIMESTAMP_STREAM: &str = "live-shared-timestamp-stream";

/// The two streaming-session operations that share this selection rule: the
/// path, the input's fragment-selector member, its maximum-fragment member, the
/// output member carrying the session URL, and the protocol the recorded
/// session names.
const SESSION_OPERATIONS: &[(&str, &str, &str, &str, SessionProtocol)] = &[
    (
        "/getDASHStreamingSessionURL",
        "DASHFragmentSelector",
        "MaxManifestFragmentResults",
        "DASHStreamingSessionURL",
        SessionProtocol::Dash,
    ),
    (
        "/getHLSStreamingSessionURL",
        "HLSFragmentSelector",
        "MaxMediaPlaylistFragmentResults",
        "HLSStreamingSessionURL",
        SessionProtocol::Hls,
    ),
];

/// The archive the collapse rows select from: the fragment's index (its number
/// is `fragment_number(index)`, which rises with it), its producer start
/// timestamp and its server timestamp as offsets in SECONDS from [`T0_SECS`],
/// and its duration in milliseconds.
///
/// Two groups share a producer start timestamp (a pair and a trio), one
/// fragment stands alone, one pair shares a SERVER timestamp while carrying
/// distinct producer ones, and one pair carries producer timestamps a second
/// apart with five-second durations — fragments "that have different timestamps
/// but have overlapping durations".
const SHARED_TIMESTAMP_ARCHIVE: &[(u64, i64, i64, u64)] = &[
    (10, 500, 900, 2000),
    (11, 500, 901, 2000),
    (20, 510, 910, 2000),
    (21, 510, 911, 2000),
    (22, 510, 912, 2000),
    (30, 520, 920, 2000),
    (40, 530, 930, 2000),
    (41, 540, 930, 2000),
    (50, 550, 950, 5000),
    (51, 551, 951, 5000),
];

/// One row of the collapse table.
struct CollapseRow {
    /// What this row is about, named in every assertion.
    case: &'static str,
    /// The `PlaybackMode` the session is asked for.
    mode: &'static str,
    /// The `FragmentSelectorType` the selector reads.
    selector_type: &'static str,
    /// The range the selector asks for, as offsets in seconds from [`T0_SECS`],
    /// with the end left open when the row gives none.
    range: (i64, Option<i64>),
    /// The maximum-fragment member's value, when the row names one.
    max: Option<i64>,
    /// The indices of the fragments the session must serve, in order.
    expected: &'static [u64],
}

/// Register `stream` in both planes and append one fragment per row of
/// `fragments`: (the index its fragment number comes from, its producer start
/// timestamp, its server timestamp, its duration in milliseconds).
pub(crate) fn seed_fragments(
    harness: &Harness,
    stream: &str,
    fragments: &[(u64, SystemTime, SystemTime, u64)],
) {
    let state = service_state(&*harness.engine).expect("the service store");
    let mut state = state.lock();
    let archived = ArchivedStream::new(stream, REGION, from_epoch_millis(T0_SECS * 1000), 24);
    register_stream(&harness.engine, &archived);
    state.put_stream(archived);
    for (index, producer, server, duration_millis) in fragments.iter().copied() {
        assert!(
            state.append_fragment(
                stream,
                StoredFragment::new(
                    fragment_number(index),
                    producer,
                    server,
                    duration_millis,
                    media(index),
                ),
            ),
            "case seed {stream} fragment {index}: the seeded stream must exist"
        );
    }
}

/// [`SHARED_TIMESTAMP_ARCHIVE`] seeded into [`SHARED_TIMESTAMP_STREAM`].
fn seed_shared_timestamp_archive(harness: &Harness) {
    let fragments: Vec<(u64, SystemTime, SystemTime, u64)> = SHARED_TIMESTAMP_ARCHIVE
        .iter()
        .copied()
        .map(|(index, producer_secs, server_secs, duration_millis)| {
            (
                index,
                from_epoch_millis((T0_SECS + producer_secs) * 1000),
                from_epoch_millis((T0_SECS + server_secs) * 1000),
                duration_millis,
            )
        })
        .collect();
    seed_fragments(harness, SHARED_TIMESTAMP_STREAM, &fragments);
}

/// One streaming-session request over `stream`, as this row asks for it.
fn collapse_request(
    stream: &str,
    row: &CollapseRow,
    selector_member: &str,
    max_member: &str,
) -> serde_json::Value {
    let (start, end) = row.range;
    let mut range = serde_json::json!({ "StartTimestamp": T0_SECS + start });
    if let Some(end) = end {
        range["EndTimestamp"] = serde_json::json!(T0_SECS + end);
    }
    let mut body = serde_json::json!({
        "StreamName": stream,
        "PlaybackMode": row.mode,
    });
    body[selector_member] = serde_json::json!({
        "FragmentSelectorType": row.selector_type,
        "TimestampRange": range,
    });
    if let Some(max) = row.max {
        body[max_member] = serde_json::json!(max);
    }
    body
}

/// The session URL `member` of a successful response, failing `case` when the
/// call did not succeed.
fn minted_url(case: &str, response: &http::Response<bytes::Bytes>, member: &str) -> String {
    assert_eq!(
        response.status().as_u16(),
        200,
        "case {case}: expected HTTP 200, got {} with body {:?}",
        response.status(),
        String::from_utf8_lossy(response.body())
    );
    body_json(response)[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: the response carries no {member}"))
        .to_string()
}

/// RULE: when a streaming session's fragment selector reads PRODUCER
/// timestamps, fragments of the stream that carry the SAME start timestamp are
/// deduplicated to the OLDEST INGESTED of them — the one with the smallest
/// fragment number — before the snapshot is capped, since "only the oldest
/// ingested collection of fragments are returned", while fragments with
/// different start timestamps are all kept, overlapping durations and all, and
/// a selector reading server timestamps collapses nothing.
///
/// The rows differ along what the rule generalises over: how many fragments
/// share a timestamp (two, three, none), which timestamp the selector reads,
/// the playback mode, whether the range is closed or open-ended, and whether
/// the snapshot is capped below the size of the group.
#[tokio::test]
async fn fragments_sharing_one_producer_start_timestamp_collapse_to_the_oldest_ingested() {
    let rows: &[CollapseRow] = &[
        CollapseRow {
            case: "a pair sharing one producer start timestamp, uncapped",
            mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            range: (499, Some(501)),
            max: None,
            expected: &[10],
        },
        CollapseRow {
            case: "that pair with the snapshot capped at one fragment",
            mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            range: (499, Some(501)),
            max: Some(1),
            expected: &[10],
        },
        CollapseRow {
            case: "a trio sharing one producer start timestamp",
            mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            range: (509, Some(511)),
            max: None,
            expected: &[20],
        },
        CollapseRow {
            case: "every group of the archive by producer timestamp",
            mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            range: (499, Some(560)),
            max: None,
            expected: &[10, 20, 30, 40, 41, 50, 51],
        },
        CollapseRow {
            case: "fragments whose durations overlap but whose timestamps differ",
            mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            range: (549, Some(553)),
            max: None,
            expected: &[50, 51],
        },
        CollapseRow {
            case: "a pair sharing one server timestamp, selected by server timestamp",
            mode: "ON_DEMAND",
            selector_type: "SERVER_TIMESTAMP",
            range: (929, Some(931)),
            max: None,
            expected: &[40, 41],
        },
        CollapseRow {
            case: "the whole archive by server timestamp",
            mode: "ON_DEMAND",
            selector_type: "SERVER_TIMESTAMP",
            range: (899, Some(960)),
            max: None,
            expected: &[10, 11, 20, 21, 22, 30, 40, 41, 50, 51],
        },
        CollapseRow {
            case: "LIVE_REPLAY from an open-ended start, at the default of five",
            mode: "LIVE_REPLAY",
            selector_type: "PRODUCER_TIMESTAMP",
            range: (499, None),
            max: None,
            expected: &[10, 20, 30, 40, 41],
        },
        CollapseRow {
            case: "LIVE_REPLAY capped at two fragments",
            mode: "LIVE_REPLAY",
            selector_type: "PRODUCER_TIMESTAMP",
            range: (499, Some(560)),
            max: Some(2),
            expected: &[10, 20],
        },
    ];

    for (path, selector_member, max_member, url_member, protocol) in SESSION_OPERATIONS {
        for row in rows {
            let case = format!("{} over {path}", row.case);
            let harness = seeded();
            seed_shared_timestamp_archive(&harness);
            let body = collapse_request(
                SHARED_TIMESTAMP_STREAM,
                row,
                selector_member,
                max_member,
            );
            let response = harness.post(path, &body).await;
            let url = minted_url(&case, &response, url_member);
            let session = recorded_session(&harness, &url);
            assert_eq!(
                session.protocol, *protocol,
                "case {case}: wrong session protocol, got {session:?}"
            );
            let expected: Vec<String> = row
                .expected
                .iter()
                .copied()
                .map(fragment_number)
                .collect();
            assert_eq!(
                session.fragment_numbers, expected,
                "case {case}: expected the snapshot {expected:?}, got {:?}",
                session.fragment_numbers
            );
        }
    }
}

/// RULE (the same one, in the mode that selects by ingestion): a LIVE session
/// whose selector reads producer timestamps also deduplicates the fragments
/// that share one start timestamp to the oldest ingested of them — the smallest
/// fragment number — and it does so before the snapshot is capped; a LIVE
/// session selecting by server timestamp collapses nothing.
///
/// The two rows differ along which timestamp the selector reads, over one
/// freshly ingested archive in which one PAIR shares a producer start timestamp
/// while every server timestamp is distinct, and a third row puts the newer of
/// a sharing pair at the HEAD of the stream and the oldest ingested twin at the
/// far end of the ingestion order, where the fragment that is kept must still be
/// ordered and capped by its own ingestion — so the one at the head is dropped
/// with the duplicate and the playlist is filled from the rest.
#[tokio::test]
async fn a_live_session_collapses_a_shared_producer_start_timestamp_too() {
    // The archive one row ingests: (the index its fragment number comes from,
    // how long before the row's one instant its producer start timestamp is, in
    // milliseconds, and how long before it was ingested).
    type LiveArchive = &'static [(u64, u64, u64)];
    // A pair sharing one producer start timestamp, ingested next to each other.
    let adjacent: LiveArchive = &[
        (60, 5_000, 5_000),
        (61, 3_000, 3_000),
        (62, 3_000, 2_000),
    ];
    // A pair sharing one producer start timestamp at the two ENDS of the
    // ingestion order: the duplicate that is dropped is the stream head and the
    // one that is kept is the oldest ingested.
    let far_apart: LiveArchive = &[
        (70, 4_000, 9_000),
        (71, 7_000, 7_000),
        (72, 6_000, 5_000),
        (73, 4_000, 1_000),
    ];
    // (case, FragmentSelectorType, the archive, the fragment indices a playlist
    // of two fragments must carry)
    let rows: &[(&str, &str, LiveArchive, &[u64])] = &[
        (
            "a producer-timestamp selector collapses the pair",
            "PRODUCER_TIMESTAMP",
            adjacent,
            &[60, 61],
        ),
        (
            "a server-timestamp selector collapses nothing",
            "SERVER_TIMESTAMP",
            adjacent,
            &[61, 62],
        ),
        (
            "the fragment that is kept is the oldest ingested",
            "PRODUCER_TIMESTAMP",
            far_apart,
            &[71, 72],
        ),
    ];

    for (path, selector_member, max_member, url_member, _protocol) in SESSION_OPERATIONS {
        for (case, selector_type, archive, expected) in rows {
            let case = format!("{case} over {path}");
            let harness = seeded();
            // Ingested just now, so the stream head is inside the LIVE window,
            // and spaced from ONE instant rather than from the wall clock
            // between statements.
            let now = SystemTime::now();
            let at = |millis_ago: u64| now - Duration::from_millis(millis_ago);
            let fragments: Vec<(u64, SystemTime, SystemTime, u64)> = archive
                .iter()
                .copied()
                .map(|(index, producer_ago, server_ago)| {
                    (index, at(producer_ago), at(server_ago), 1000)
                })
                .collect();
            seed_fragments(&harness, LIVE_SHARED_TIMESTAMP_STREAM, &fragments);

            let mut body = serde_json::json!({
                "StreamName": LIVE_SHARED_TIMESTAMP_STREAM,
                "PlaybackMode": "LIVE",
            });
            body[*selector_member] =
                serde_json::json!({ "FragmentSelectorType": selector_type });
            body[*max_member] = serde_json::json!(2);

            let response = harness.post(path, &body).await;
            let url = minted_url(&case, &response, url_member);
            let session = recorded_session(&harness, &url);
            let expected: Vec<String> = expected.iter().copied().map(fragment_number).collect();
            assert_eq!(
                session.fragment_numbers, expected,
                "case {case}: expected the snapshot {expected:?}, got {:?}",
                session.fragment_numbers
            );
        }
    }
}

/// RULE (the same one, as a PLAYER sees it): the manifest the session serves
/// names the fragment with the smaller fragment number — the oldest ingested of
/// the group — and does not name the duplicate ingested after it, since "only
/// the oldest ingested collection of fragments are returned".
#[tokio::test]
async fn the_served_manifest_names_only_the_oldest_ingested_of_two_shared_timestamp_fragments() {
    let harness = seeded();
    seed_shared_timestamp_archive(&harness);
    let case = "a pair sharing one producer start timestamp";
    let body = serde_json::json!({
        "StreamName": SHARED_TIMESTAMP_STREAM,
        "PlaybackMode": "ON_DEMAND",
        "DisplayFragmentNumber": "ALWAYS",
        "DASHFragmentSelector": {
            "FragmentSelectorType": "PRODUCER_TIMESTAMP",
            "TimestampRange": {
                "StartTimestamp": T0_SECS + 499,
                "EndTimestamp": T0_SECS + 501,
            },
        },
    });
    let response = harness.post(PATH, &body).await;
    let url = minted_url(case, &response, "DASHStreamingSessionURL");

    let manifest = harness.fetch(&url).await;
    assert_eq!(
        manifest.status().as_u16(),
        200,
        "case {case}: the manifest must be served, got {} with body {:?}",
        manifest.status(),
        String::from_utf8_lossy(manifest.body())
    );
    let manifest = String::from_utf8_lossy(manifest.body()).to_string();
    let kept = fragment_number(10);
    let duplicate = fragment_number(11);
    assert!(
        manifest.contains(&kept),
        "case {case}: the manifest must name the oldest ingested fragment {kept}, got {manifest:?}"
    );
    assert!(
        !manifest.contains(&duplicate),
        "case {case}: the manifest must not name the deduplicated fragment {duplicate}, \
         got {manifest:?}"
    );
}

// ---------------------------------------------------------------------------
// The same rule as the HLS media playlist a player fetches media by.
// ---------------------------------------------------------------------------

/// One archive a deduplication row ingests, in INGESTION order: the fragment's
/// index (its number is `fragment_number(index)`, which rises with it), its
/// producer start timestamp and its server timestamp, both as offsets in
/// SECONDS from [`T0_SECS`].
type DedupArchive = &'static [(u64, i64, i64)];

/// One row of [`the_hls_media_playlist_lists_the_oldest_ingested_of_each_producer_timestamp`]:
/// an archive to ingest and the `FragmentSelectorType` the session's selector
/// reads over it.
struct DedupRow {
    case: &'static str,
    archive: DedupArchive,
    selector_type: &'static str,
}

/// The fragments the deduplication rule leaves, COMPUTED from `archive` rather
/// than listed row by row: a selector reading producer timestamps keeps, for
/// each distinct producer timestamp, the oldest INGESTED fragment carrying it —
/// the smallest fragment number, since a fragment number rises with ingestion
/// order — placed where its group first appears in the ingestion order; a
/// selector reading server timestamps keeps every fragment.
fn kept_by_the_rule(archive: DedupArchive, selector_type: &str) -> Vec<String> {
    let mut kept: Vec<(i64, u64)> = Vec::new();
    for (index, producer_secs, _) in archive.iter().copied() {
        if selector_type != "PRODUCER_TIMESTAMP" {
            kept.push((producer_secs, index));
            continue;
        }
        match kept.iter_mut().find(|(at, _)| *at == producer_secs) {
            Some(held) => held.1 = held.1.min(index),
            None => kept.push((producer_secs, index)),
        }
    }
    kept.into_iter()
        .map(|(_, index)| fragment_number(index))
        .collect()
}

/// The inclusive range that covers every timestamp of `archive` the selector
/// reads, as offsets in seconds from [`T0_SECS`], so a row's range follows the
/// archive it ingests instead of being written out beside it.
fn covering_range(archive: DedupArchive, selector_type: &str) -> (i64, i64) {
    let at = |(_, producer_secs, server_secs): (u64, i64, i64)| {
        if selector_type == "PRODUCER_TIMESTAMP" {
            producer_secs
        } else {
            server_secs
        }
    };
    let offsets: Vec<i64> = archive.iter().copied().map(at).collect();
    let lowest = offsets.iter().copied().min().unwrap_or_default();
    let highest = offsets.iter().copied().max().unwrap_or_default();
    (lowest - 1, highest + 1)
}

/// The fragment numbers the HLS media playlist of the session at `url` lists, in
/// order: the suite's own playlist walk ([`listing_document`]) followed to the
/// media playlist, read for the fragment each segment URI addresses
/// ([`listed_fragment_numbers`]) — which is the address a player fetches that
/// segment's media by.
async fn played_fragment_numbers(harness: &Harness, case: &str, url: &str) -> Vec<String> {
    listed_fragment_numbers(&listing_document(harness, case, url).await)
}

/// RULE: a streaming session whose fragment selector reads PRODUCER timestamps
/// deduplicates the fragments sharing one producer timestamp down to the OLDEST
/// INGESTED of them — "only the oldest ingested collection of fragments are
/// returned" — so the media playlist a player fetches segments through lists
/// that fragment's number and none of the duplicates ingested after it; a
/// selector reading SERVER timestamps deduplicates nothing.
///
/// The rows differ along what the rule generalises over: how many fragments
/// share one producer timestamp (two, three, four, none), where the duplicates
/// sit in the ingestion order, how far apart they were ingested, how many
/// groups one archive holds, and which timestamp the selector reads. The
/// expected playlist of every row is COMPUTED from its archive by
/// [`kept_by_the_rule`], so no row can pin a direction of its own.
#[tokio::test]
async fn the_hls_media_playlist_lists_the_oldest_ingested_of_each_producer_timestamp() {
    // A pair, ingested next to each other.
    let pair: DedupArchive = &[(10, 100, 700), (11, 100, 710), (12, 101, 720)];
    // A trio sharing one producer timestamp, with a lone fragment after it.
    let trio: DedupArchive = &[
        (20, 200, 800),
        (21, 200, 801),
        (22, 200, 802),
        (23, 201, 803),
    ];
    // Four fragments on one producer timestamp, ingested far apart, with the
    // group's oldest ingestion first and a lone fragment interleaved.
    let far_apart: DedupArchive = &[
        (30, 300, 900),
        (31, 301, 901),
        (32, 300, 1500),
        (33, 300, 2100),
        (34, 300, 2700),
    ];
    // No two fragments share a producer timestamp.
    let distinct: DedupArchive = &[(40, 400, 1000), (41, 401, 1001), (42, 402, 1002)];
    // Two groups interleaved across the whole ingestion order.
    let two_groups: DedupArchive = &[
        (50, 500, 1100),
        (51, 510, 1101),
        (52, 500, 1102),
        (53, 510, 1103),
    ];

    let rows: &[DedupRow] = &[
        DedupRow {
            case: "a pair sharing one producer timestamp",
            archive: pair,
            selector_type: "PRODUCER_TIMESTAMP",
        },
        DedupRow {
            case: "a trio sharing one producer timestamp",
            archive: trio,
            selector_type: "PRODUCER_TIMESTAMP",
        },
        DedupRow {
            case: "four fragments on one producer timestamp, ingested far apart",
            archive: far_apart,
            selector_type: "PRODUCER_TIMESTAMP",
        },
        DedupRow {
            case: "an archive with no duplicate producer timestamp",
            archive: distinct,
            selector_type: "PRODUCER_TIMESTAMP",
        },
        DedupRow {
            case: "two groups interleaved across the ingestion order",
            archive: two_groups,
            selector_type: "PRODUCER_TIMESTAMP",
        },
        DedupRow {
            case: "the same pair read on server timestamps",
            archive: pair,
            selector_type: "SERVER_TIMESTAMP",
        },
        DedupRow {
            case: "the far-apart group read on server timestamps",
            archive: far_apart,
            selector_type: "SERVER_TIMESTAMP",
        },
    ];

    for row in rows {
        let harness = seeded();
        let fragments: Vec<(u64, SystemTime, SystemTime, u64)> = row
            .archive
            .iter()
            .copied()
            .map(|(index, producer_secs, server_secs)| {
                (
                    index,
                    from_epoch_millis((T0_SECS + producer_secs) * 1000),
                    from_epoch_millis((T0_SECS + server_secs) * 1000),
                    1000,
                )
            })
            .collect();
        seed_fragments(&harness, SHARED_TIMESTAMP_STREAM, &fragments);

        let (start, end) = covering_range(row.archive, row.selector_type);
        let body = serde_json::json!({
            "StreamName": SHARED_TIMESTAMP_STREAM,
            "PlaybackMode": "ON_DEMAND",
            "HLSFragmentSelector": {
                "FragmentSelectorType": row.selector_type,
                "TimestampRange": {
                    "StartTimestamp": T0_SECS + start,
                    "EndTimestamp": T0_SECS + end,
                },
            },
        });
        let response = harness.post("/getHLSStreamingSessionURL", &body).await;
        let url = minted_url(row.case, &response, "HLSStreamingSessionURL");
        let played = played_fragment_numbers(&harness, row.case, &url).await;
        let expected = kept_by_the_rule(row.archive, row.selector_type);
        assert_eq!(
            played, expected,
            "case {}: expected the media playlist to list {expected:?}, got {played:?}",
            row.case
        );
    }
}

// ---------------------------------------------------------------------------
// The span the selector's own `EndTimestamp` bounds.
// ---------------------------------------------------------------------------

/// How far past its `StartTimestamp` a stated `EndTimestamp` may sit, in seconds.
///
/// `smithy_query(query="doc",shape="DASHTimestampRange",member="EndTimestamp")`:
/// the value "must be within 24 hours of the specified StartTimestamp, and it must
/// be later than the StartTimestamp value".
const MAX_RANGE_SPAN_SECS: i64 = 24 * 60 * 60;

/// The sentence a range reaching further than [`MAX_RANGE_SPAN_SECS`] is refused
/// with, worded with the documented bound it exceeds.
const RANGE_TOO_WIDE: &str = "EndTimestamp must be within 24 hours of StartTimestamp.";

/// The sentence the OTHER clause of that same documented sentence is refused with.
const RANGE_OUT_OF_ORDER: &str = "StartTimestamp must be before EndTimestamp.";

/// What one request over a given range is expected to be answered with.
#[derive(Debug, Clone, Copy)]
enum SpanOutcome {
    /// The span is one the documented bound admits, so a session over it exists
    /// and is recorded with the window it asked for.
    Minted,
    /// The span is admitted and the addressed archive simply holds no fragment in
    /// it: `ResourceNotFoundException` (404), not a refusal on the arguments.
    NoFragments,
    /// The span is admitted and the range reaches back past the start of the
    /// stream's retention period: `InvalidArgumentException` (400) naming the end
    /// the period does not cover, and nothing minted.
    OutsideRetention,
    /// HTTP 400 `InvalidArgumentException` with exactly this sentence, and nothing
    /// minted.
    Refused(&'static str),
}

/// One row of [`the_documented_end_timestamp_span_bounds_every_dash_session_range`]:
/// a playback mode, a timestamp field, and a range given as offsets in seconds
/// from [`T0_SECS`] whose end the row may leave unstated.
#[derive(Debug, Clone, Copy)]
struct SpanRow {
    case: &'static str,
    playback_mode: &'static str,
    selector_type: &'static str,
    start_secs: i64,
    end_secs: Option<i64>,
    expect: SpanOutcome,
}

/// RULE: a stated `EndTimestamp` of an MPEG-DASH session's timestamp range must
/// sit no further than the documented 24 hours past its `StartTimestamp` — the
/// bound is on the SPAN, inclusive of exactly that width, wherever on the time
/// line the range sits and whichever timestamp field the selector reads — and a
/// wider range is `InvalidArgumentException` (400) with one fixed sentence, with
/// no session minted; an `EndTimestamp` the request leaves unstated states no span
/// to bound.
///
/// The bound is on the span ALONE: a range the span clause admits that reaches
/// back past the start of the stream's retention period is then refused for that
/// instead, which is the other refusal a row may expect here.
///
/// The rows differ along what the rule generalises over: the playback mode that
/// carries a range, the timestamp field selected on, the width (the narrowest, each
/// side of the published bound, and hours to a year past it), where the range sits
/// relative to the archive, whether the end is stated at all, and which clause of
/// the documented sentence is broken.
#[tokio::test]
async fn the_documented_end_timestamp_span_bounds_every_dash_session_range() {
    let rows: &[SpanRow] = &[
        SpanRow {
            case: "the narrowest range, ON_DEMAND on producer timestamps",
            playback_mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: -1,
            end_secs: Some(0),
            expect: SpanOutcome::Minted,
        },
        SpanRow {
            case: "exactly the published bound, ON_DEMAND on producer timestamps",
            playback_mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: 0,
            end_secs: Some(MAX_RANGE_SPAN_SECS),
            expect: SpanOutcome::Minted,
        },
        SpanRow {
            // The seeded archive's server timestamps sit a minute past its
            // producer ones, so a range read on that field starts there.
            case: "exactly the published bound, ON_DEMAND on server timestamps",
            playback_mode: "ON_DEMAND",
            selector_type: "SERVER_TIMESTAMP",
            start_secs: 60,
            end_secs: Some(60 + MAX_RANGE_SPAN_SECS),
            expect: SpanOutcome::Minted,
        },
        SpanRow {
            case: "one second inside the published bound, LIVE_REPLAY",
            playback_mode: "LIVE_REPLAY",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: 0,
            end_secs: Some(MAX_RANGE_SPAN_SECS - 1),
            expect: SpanOutcome::Minted,
        },
        SpanRow {
            case: "exactly the published bound, LIVE_REPLAY on producer timestamps",
            playback_mode: "LIVE_REPLAY",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: 0,
            end_secs: Some(MAX_RANGE_SPAN_SECS),
            expect: SpanOutcome::Minted,
        },
        SpanRow {
            case: "exactly the published bound, LIVE_REPLAY on server timestamps",
            playback_mode: "LIVE_REPLAY",
            selector_type: "SERVER_TIMESTAMP",
            start_secs: 60,
            end_secs: Some(60 + MAX_RANGE_SPAN_SECS),
            expect: SpanOutcome::Minted,
        },
        SpanRow {
            case: "one second past the published bound, ON_DEMAND",
            playback_mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: 0,
            end_secs: Some(MAX_RANGE_SPAN_SECS + 1),
            expect: SpanOutcome::Refused(RANGE_TOO_WIDE),
        },
        SpanRow {
            case: "one second past the published bound, LIVE_REPLAY",
            playback_mode: "LIVE_REPLAY",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: 0,
            end_secs: Some(MAX_RANGE_SPAN_SECS + 1),
            expect: SpanOutcome::Refused(RANGE_TOO_WIDE),
        },
        SpanRow {
            case: "one second past the published bound, LIVE_REPLAY on server timestamps",
            playback_mode: "LIVE_REPLAY",
            selector_type: "SERVER_TIMESTAMP",
            start_secs: 60,
            end_secs: Some(60 + MAX_RANGE_SPAN_SECS + 1),
            expect: SpanOutcome::Refused(RANGE_TOO_WIDE),
        },
        SpanRow {
            case: "an hour past the published bound, ON_DEMAND",
            playback_mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: 0,
            end_secs: Some(MAX_RANGE_SPAN_SECS + 3_600),
            expect: SpanOutcome::Refused(RANGE_TOO_WIDE),
        },
        SpanRow {
            case: "thirty days, ON_DEMAND on server timestamps",
            playback_mode: "ON_DEMAND",
            selector_type: "SERVER_TIMESTAMP",
            start_secs: 60,
            end_secs: Some(60 + 30 * MAX_RANGE_SPAN_SECS),
            expect: SpanOutcome::Refused(RANGE_TOO_WIDE),
        },
        SpanRow {
            case: "a hundred days, LIVE_REPLAY",
            playback_mode: "LIVE_REPLAY",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: 0,
            end_secs: Some(100 * MAX_RANGE_SPAN_SECS),
            expect: SpanOutcome::Refused(RANGE_TOO_WIDE),
        },
        SpanRow {
            case: "a year, ON_DEMAND",
            playback_mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: 0,
            end_secs: Some(365 * MAX_RANGE_SPAN_SECS),
            expect: SpanOutcome::Refused(RANGE_TOO_WIDE),
        },
        SpanRow {
            // A range of exactly the published width that the retention period
            // DOES cover, holding no fragment: the archive answers it.
            case: "exactly the published bound, starting after the stream head",
            playback_mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: 2 * MAX_RANGE_SPAN_SECS,
            end_secs: Some(3 * MAX_RANGE_SPAN_SECS),
            expect: SpanOutcome::NoFragments,
        },
        SpanRow {
            // Where the range sits decides nothing about its span: a range of
            // exactly the published width a hundred days before the archive is
            // inside the bound this row is about, and is then refused for
            // reaching back past the stream's retention period.
            case: "exactly the published bound, a hundred days before the archive",
            playback_mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: -100 * MAX_RANGE_SPAN_SECS,
            end_secs: Some(-100 * MAX_RANGE_SPAN_SECS + MAX_RANGE_SPAN_SECS),
            expect: SpanOutcome::OutsideRetention,
        },
        SpanRow {
            case: "one second past the published bound, a hundred days before the archive",
            playback_mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: -100 * MAX_RANGE_SPAN_SECS,
            end_secs: Some(-100 * MAX_RANGE_SPAN_SECS + MAX_RANGE_SPAN_SECS + 1),
            expect: SpanOutcome::Refused(RANGE_TOO_WIDE),
        },
        SpanRow {
            // "The EndTimestamp value is required for ON_DEMAND mode, but
            // optional for LIVE_REPLAY mode": an end the request does not state
            // states no span, so however far back the start sits the clause
            // bounds nothing.
            case: "no end at all, a year before the archive, LIVE_REPLAY",
            playback_mode: "LIVE_REPLAY",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: -365 * MAX_RANGE_SPAN_SECS,
            end_secs: None,
            expect: SpanOutcome::Minted,
        },
        SpanRow {
            case: "no end at all, thirty days before the archive, on server timestamps",
            playback_mode: "LIVE_REPLAY",
            selector_type: "SERVER_TIMESTAMP",
            start_secs: -30 * MAX_RANGE_SPAN_SECS,
            end_secs: None,
            expect: SpanOutcome::Minted,
        },
        SpanRow {
            // The other clause of the same documented sentence keeps its own
            // sentence, inside the span and outside it alike.
            case: "an end at the start, ON_DEMAND",
            playback_mode: "ON_DEMAND",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: 0,
            end_secs: Some(0),
            expect: SpanOutcome::Refused(RANGE_OUT_OF_ORDER),
        },
        SpanRow {
            case: "an end a day before the start, LIVE_REPLAY",
            playback_mode: "LIVE_REPLAY",
            selector_type: "PRODUCER_TIMESTAMP",
            start_secs: 0,
            end_secs: Some(-MAX_RANGE_SPAN_SECS),
            expect: SpanOutcome::Refused(RANGE_OUT_OF_ORDER),
        },
    ];

    for row in rows {
        let case = row.case;
        // One archive per row, so what the row asserts about the sessions the
        // service holds is about its own call alone.
        let harness = seeded();
        let mut range = serde_json::json!({ "StartTimestamp": T0_SECS + row.start_secs });
        if let Some(end_secs) = row.end_secs {
            range["EndTimestamp"] = serde_json::json!(T0_SECS + end_secs);
        }
        let body = serde_json::json!({
            "StreamName": STREAM,
            "PlaybackMode": row.playback_mode,
            "DASHFragmentSelector": {
                "FragmentSelectorType": row.selector_type,
                "TimestampRange": range,
            },
        });

        let response = harness.post(PATH, &body).await;
        match row.expect {
            SpanOutcome::Minted => {
                let url = minted_url(case, &response, "DASHStreamingSessionURL");
                assert!(
                    url.starts_with(&format!("https://{EMULATOR_ENDPOINT}")),
                    "case {case}: expected a session URL on this emulator, got {url:?}"
                );
                // The session is recorded over the very window the request
                // asked for: an unstated end leaves that end of the range open.
                let session = recorded_session(&harness, &url);
                let expected = SessionWindow::Range {
                    start_millis: (T0_SECS + row.start_secs) * 1_000,
                    end_millis: row
                        .end_secs
                        .map_or(i64::MAX, |end_secs| (T0_SECS + end_secs) * 1_000),
                };
                assert_eq!(
                    session.window, expected,
                    "case {case}: expected the window {expected:?}, got {:?}",
                    session.window
                );
                assert_eq!(
                    session.playback_mode, row.playback_mode,
                    "case {case}: expected the mode {:?}, got {:?}",
                    row.playback_mode, session.playback_mode
                );
                let origin = if row.selector_type == "SERVER_TIMESTAMP" {
                    TimestampOrigin::Server
                } else {
                    TimestampOrigin::Producer
                };
                assert_eq!(
                    session.origin, origin,
                    "case {case}: expected the timestamp field {origin:?}, got {:?}",
                    session.origin
                );
            }
            SpanOutcome::NoFragments => {
                assert_eq!(
                    response.status().as_u16(),
                    404,
                    "case {case}: expected HTTP 404, got {} with body {:?}",
                    response.status(),
                    String::from_utf8_lossy(response.body())
                );
                let code = error_code(&response);
                let message = error_message(&response);
                assert_eq!(
                    (code.as_str(), message.as_str()),
                    ("ResourceNotFoundException", NO_FRAGMENTS),
                    "case {case}: expected (\"ResourceNotFoundException\", {NO_FRAGMENTS:?}), \
                     got ({code:?}, {message:?})"
                );
            }
            SpanOutcome::OutsideRetention => {
                assert_eq!(
                    response.status().as_u16(),
                    400,
                    "case {case}: expected HTTP 400, got {} with body {:?}",
                    response.status(),
                    String::from_utf8_lossy(response.body())
                );
                // The sentence names the END the retention period does not
                // cover, in epoch milliseconds.
                let expected = format!(
                    "End timestamp {} is outside of the stream retention period.",
                    (T0_SECS + row.end_secs.expect("a stated end")) * 1_000
                );
                let code = error_code(&response);
                let message = error_message(&response);
                assert_eq!(
                    (code.as_str(), message.as_str()),
                    ("InvalidArgumentException", expected.as_str()),
                    "case {case}: expected (\"InvalidArgumentException\", {expected:?}), got \
                     ({code:?}, {message:?})"
                );
            }
            SpanOutcome::Refused(expected) => {
                assert_eq!(
                    response.status().as_u16(),
                    400,
                    "case {case}: expected HTTP 400, got {} with body {:?}",
                    response.status(),
                    String::from_utf8_lossy(response.body())
                );
                let code = error_code(&response);
                let message = error_message(&response);
                assert_eq!(
                    (code.as_str(), message.as_str()),
                    ("InvalidArgumentException", expected),
                    "case {case}: expected (\"InvalidArgumentException\", {expected:?}), got \
                     ({code:?}, {message:?})"
                );
            }
        }

        // A refused request mints nothing: the refusal is decided before a
        // session over the range could exist, and an admitted one records
        // exactly the session its URL names.
        let state = service_state(&*harness.engine).expect("the service store");
        let state = state.lock();
        let expected_sessions = usize::from(matches!(row.expect, SpanOutcome::Minted));
        assert_eq!(
            state.sessions.len(),
            expected_sessions,
            "case {case}: expected {expected_sessions} recorded session(s), held {:?}",
            state.sessions.keys().collect::<Vec<_>>()
        );
    }
}

// ---------------------------------------------------------------------------
// The media requirements the session is minted over.
// ---------------------------------------------------------------------------

/// The codec id the documentation offers a producer as the OTHER codec its video
/// may be encoded with — "the codec ID of track 1 should be V_MPEG/ISO/AVC (for
/// h.264) or V_MPEGH/ISO/HEVC (for H.265)"
/// (`smithy_query(query="doc",shape="GetDASHStreamingSessionURL")`) — which an
/// MPEG-DASH session serves, since it packages its media as fragmented MP4. Media
/// declaring it carries an HEVC record, so a fragment declaring it over an AVC
/// record is a record that does not parse as the format its codec id names.
const HEVC_CODEC_ID: &str = "V_MPEGH/ISO/HEVC";

/// A fragment of the fixture's coded video, which meets both requirements.
fn playable_media(first: usize) -> Vec<u8> {
    MkvFragment::of(first, 2).bytes()
}

/// A fragment whose video track is `track` and declares no codec private data.
fn media_without_codec_private(track: u64) -> Vec<u8> {
    MkvFragment {
        track,
        codec_private: None,
        ..MkvFragment::of(0, 2)
    }
    .bytes()
}

/// A fragment whose codec private data is not a decoder configuration record at
/// all.
fn media_with_unreadable_codec_private() -> Vec<u8> {
    MkvFragment {
        codec_private: Some(b"not-a-decoder-configuration-record".to_vec()),
        ..MkvFragment::of(0, 2)
    }
    .bytes()
}

/// A fragment whose record states a parameter set that runs past its own bytes.
fn media_with_truncated_record() -> Vec<u8> {
    MkvFragment {
        codec_private: Some(fixture_record()[..8].to_vec()),
        ..MkvFragment::of(0, 2)
    }
    .bytes()
}

/// A fragment whose track declares `codec_id` rather than the H.264 one.
fn media_declaring_codec_id(codec_id: &str) -> Vec<u8> {
    MkvFragment {
        codec_id: codec_id.to_string(),
        ..MkvFragment::of(0, 2)
    }
    .bytes()
}

/// What a session request over the row's archive must be answered with.
#[derive(Debug)]
enum MediaOutcome {
    /// The modelled refusal (HTTP 400) the broken requirement raises, with the
    /// sentence it carries.
    Refused {
        /// The modelled error code.
        code: &'static str,
        /// Its message.
        message: String,
    },
    /// A session, whose recorded selection starts at the seeded fragment of
    /// this index.
    Minted {
        /// The index of the fragment the session's manifest starts from.
        first_index: u64,
    },
}

/// How a row builds its request body from the epoch seconds its fragments are
/// stamped with.
type SessionRequestBuilder = Box<dyn Fn(&[i64]) -> serde_json::Value>;

/// One row of the media-requirement table.
struct MediaRow {
    /// What this row is about, named in every assertion.
    case: &'static str,
    /// The media each archived fragment carries, oldest first.
    fragments: Vec<Vec<u8>>,
    /// The request members that decide WHICH of those fragments the session
    /// starts from, built from the epoch seconds the fragments are stamped
    /// with.
    request: SessionRequestBuilder,
    /// The answer the rule gives for this archive and request.
    outcome: MediaOutcome,
}

/// Seed `stream` with one fragment per entry of `fragments`, stamped on whole
/// seconds ending a second before now — recent enough for a LIVE session over
/// the stream to exist — and answer the epoch second each one carries as both of
/// its timestamps.
fn seed_recent_media(harness: &Harness, stream: &str, fragments: &[Vec<u8>]) -> Vec<i64> {
    let now_secs = i64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("an instant after the epoch")
            .as_secs(),
    )
    .expect("an epoch second that fits");
    let count = i64::try_from(fragments.len()).expect("a small fragment count");
    let stamps: Vec<i64> = (0..count).map(|offset| now_secs - count + offset).collect();

    let state = service_state(&*harness.engine).expect("the service store");
    let mut state = state.lock();
    let archived = ArchivedStream::new(stream, REGION, from_epoch_millis(T0_SECS * 1000), 24);
    register_stream(&harness.engine, &archived);
    state.put_stream(archived);
    for ((index, bytes), stamp) in fragments.iter().enumerate().zip(stamps.iter().copied()) {
        let at = from_epoch_millis(stamp * 1000);
        let number = fragment_number(u64::try_from(index).expect("a small fragment count"));
        assert!(
            state.append_fragment(stream, StoredFragment::new(number, at, at, 1000, bytes.clone())),
            "case seed {stream} fragment {index}: the seeded stream must exist"
        );
    }
    stamps
}

/// RULE: a streaming session exists only over media that meets the requirements
/// its operation documents — the codec ids of the fragment the session STARTS
/// from must name one of the two video codecs this plane serves, and that track
/// must carry codec private data that reads as the decoder configuration record
/// of the format its codec id names —
/// so media breaking one of them is the modelled refusal for that requirement
/// (HTTP 400) and mints nothing, whatever the playback mode, the fragment
/// maximum and the selector made the first fragment of the session, and media
/// meeting them is minted however a LATER fragment of the same selection is
/// encoded.
///
/// The rows differ along what the rule generalises over: the playback mode and
/// with it which fragment of the archive the session starts from (the stream
/// head for LIVE, the start of the range for LIVE_REPLAY and ON_DEMAND), the
/// fragment maximum that moves that head, the timestamp the selector reads, the
/// requirement the media breaks, the track it breaks it on, and the position in
/// the archive of the fragment that breaks it.
#[tokio::test]
async fn a_dash_session_is_minted_only_over_media_meeting_the_codec_requirements() {
    let missing_private = |track: u64| MediaOutcome::Refused {
        code: "MissingCodecPrivateDataException",
        message: crate::archived_media_read_path::missing_codec_private_data(track),
    };
    let invalid_private = || MediaOutcome::Refused {
        code: "InvalidCodecPrivateDataException",
        message: UNPARSEABLE_AVC_RECORD.to_string(),
    };
    let invalid_hevc_private = || MediaOutcome::Refused {
        code: "InvalidCodecPrivateDataException",
        message: UNPARSEABLE_HEVC_RECORD.to_string(),
    };

    let rows: Vec<MediaRow> = vec![
        MediaRow {
            case: "LIVE, whose default maximum of five starts the playlist at the third of \
                   seven fragments, and that one declares no codec private data",
            fragments: vec![
                playable_media(0),
                playable_media(2),
                media_without_codec_private(3),
                playable_media(4),
                playable_media(6),
                playable_media(8),
                playable_media(10),
            ],
            request: Box::new(|_| serde_json::json!({ "PlaybackMode": "LIVE" })),
            outcome: missing_private(3),
        },
        MediaRow {
            case: "LIVE over an archive whose unreadable fragments have slid out in front of \
                   the playlist",
            fragments: vec![
                media_declaring_codec_id(HEVC_CODEC_ID),
                media_with_unreadable_codec_private(),
                playable_media(0),
                playable_media(2),
                playable_media(4),
                playable_media(6),
                playable_media(8),
            ],
            request: Box::new(|_| serde_json::json!({ "PlaybackMode": "LIVE" })),
            outcome: MediaOutcome::Minted { first_index: 2 },
        },
        MediaRow {
            case: "LIVE capped at one fragment, so the playlist is the stream head alone and \
                   its codec private data is not a record",
            fragments: vec![
                playable_media(0),
                playable_media(2),
                media_with_unreadable_codec_private(),
            ],
            request: Box::new(|_| {
                serde_json::json!({ "PlaybackMode": "LIVE", "MaxManifestFragmentResults": 1 })
            }),
            outcome: invalid_private(),
        },
        MediaRow {
            case: "LIVE_REPLAY from the start of an open-ended range, where the media declares \
                   the H.265 codec id over a record of the other format",
            fragments: vec![
                media_declaring_codec_id(HEVC_CODEC_ID),
                playable_media(2),
                playable_media(4),
                playable_media(6),
            ],
            request: Box::new(|stamps: &[i64]| {
                serde_json::json!({
                    "PlaybackMode": "LIVE_REPLAY",
                    "DASHFragmentSelector": {
                        "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                        "TimestampRange": { "StartTimestamp": stamps[0] },
                    },
                })
            }),
            outcome: invalid_hevc_private(),
        },
        MediaRow {
            case: "LIVE_REPLAY over a range that starts PAST the fragment declaring that codec \
                   id",
            fragments: vec![
                media_declaring_codec_id(HEVC_CODEC_ID),
                playable_media(2),
                playable_media(4),
                playable_media(6),
            ],
            request: Box::new(|stamps: &[i64]| {
                serde_json::json!({
                    "PlaybackMode": "LIVE_REPLAY",
                    "DASHFragmentSelector": {
                        "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                        "TimestampRange": { "StartTimestamp": stamps[1] },
                    },
                })
            }),
            outcome: MediaOutcome::Minted { first_index: 1 },
        },
        MediaRow {
            case: "ON_DEMAND over producer timestamps, from a fragment whose record states a \
                   parameter set running past its own bytes",
            fragments: vec![
                playable_media(0),
                media_with_truncated_record(),
                playable_media(4),
            ],
            request: Box::new(|stamps: &[i64]| {
                serde_json::json!({
                    "PlaybackMode": "ON_DEMAND",
                    "DASHFragmentSelector": {
                        "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                        "TimestampRange": {
                            "StartTimestamp": stamps[1],
                            "EndTimestamp": stamps[2],
                        },
                    },
                })
            }),
            outcome: invalid_private(),
        },
        MediaRow {
            case: "ON_DEMAND over server timestamps, over a range whose first fragment is \
                   playable and whose second is not",
            fragments: vec![
                playable_media(0),
                playable_media(2),
                media_without_codec_private(1),
            ],
            request: Box::new(|stamps: &[i64]| {
                serde_json::json!({
                    "PlaybackMode": "ON_DEMAND",
                    "DASHFragmentSelector": {
                        "FragmentSelectorType": "SERVER_TIMESTAMP",
                        "TimestampRange": {
                            "StartTimestamp": stamps[0],
                            "EndTimestamp": stamps[2],
                        },
                    },
                })
            }),
            outcome: MediaOutcome::Minted { first_index: 0 },
        },
        MediaRow {
            case: "ON_DEMAND over a range starting at a fragment whose fourth track declares \
                   no codec private data",
            fragments: vec![
                playable_media(0),
                media_without_codec_private(4),
                playable_media(4),
            ],
            request: Box::new(|stamps: &[i64]| {
                serde_json::json!({
                    "PlaybackMode": "ON_DEMAND",
                    "DASHFragmentSelector": {
                        "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                        "TimestampRange": {
                            "StartTimestamp": stamps[1],
                            "EndTimestamp": stamps[2],
                        },
                    },
                })
            }),
            outcome: missing_private(4),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        // A harness of its own per row, so the session count below is this
        // row's alone.
        let harness = seeded();
        let stream = format!("dash-media-probe-{index}");
        let stamps = seed_recent_media(&harness, &stream, &row.fragments);
        let body = with_members(
            &(row.request)(&stamps),
            &serde_json::json!({ "StreamName": stream }),
        );
        let case = row.case;
        let response = harness.post(PATH, &body).await;

        match &row.outcome {
            MediaOutcome::Refused {
                code: expected_code,
                message: expected_message,
            } => {
                assert_eq!(
                    response.status().as_u16(),
                    400,
                    "case {case}: expected HTTP 400, got {} with body {:?}",
                    response.status(),
                    String::from_utf8_lossy(response.body())
                );
                let code = error_code(&response);
                let message = error_message(&response);
                assert_eq!(
                    (code.as_str(), message.as_str()),
                    (*expected_code, expected_message.as_str()),
                    "case {case}: expected ({expected_code:?}, {expected_message:?}), got \
                     ({code:?}, {message:?})"
                );
                assert_eq!(
                    recorded_sessions(&harness),
                    0,
                    "case {case}: media the session cannot be played over mints no session"
                );
            }
            MediaOutcome::Minted { first_index } => {
                let url = minted_url(case, &response, "DASHStreamingSessionURL");
                let session = recorded_session(&harness, &url);
                let expected = fragment_number(*first_index);
                assert_eq!(
                    session.fragment_numbers.first().map(String::as_str),
                    Some(expected.as_str()),
                    "case {case}: expected the session to start from {expected:?}, got {:?}",
                    session.fragment_numbers
                );
                assert_eq!(
                    recorded_sessions(&harness),
                    1,
                    "case {case}: exactly the one session its URL names is recorded"
                );
            }
        }
    }
}
