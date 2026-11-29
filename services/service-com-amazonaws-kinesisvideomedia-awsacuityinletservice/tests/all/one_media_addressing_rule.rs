// SPDX-License-Identifier: CC0-1.0

//! The ONE addressing rule both routes of this media endpoint are scoped by, driven
//! through each of them.
//!
//! This crate serves two routes of one endpoint — the modelled `POST /getMedia` and the
//! recorded `POST /putMedia` ingest beside it — and both settle the same three questions
//! about a request before they read or write a stream's media:
//!
//! 1. WHICH plane of this emulator the address it arrived on is: a media API is bound on
//!    the address `GetDataEndpoint` announces for the media endpoint that serves it, so at
//!    any other address of this emulator the path is bound to no route at all;
//! 2. WHOSE stream that address serves: an endpoint is discovered per stream ("Gets an
//!    endpoint for a specified stream"), so a call there naming another stream of the
//!    account used an endpoint that is not that stream's;
//! 3. WHICH of the two stream identifiers names the stream: the two name one resource, so
//!    a request carrying both names no single stream and one carrying neither names none at
//!    all.
//!
//! Every test here asks the same question of BOTH routes in one table, so the rows differ
//! along the route as well as along the address, the stream named and the identifier form —
//! which is what pins that the two routes answer one rule rather than two. What each route
//! answers with still differs, and each row states its own route's vocabulary.

use std::time::{Duration, SystemTime};

use bytes::Bytes;

use crate::control_plane_stream_reads::error_code;
use crate::ingest_plane_addressing::{status, text, Harness};
use crate::media_endpoint_grouping::carries;
use crate::put_media_ingest::{cluster, ingest_headers, Cluster, Container, IngestHeaders};
use crate::refusal_message_fidelity::message;

/// The address the control-plane calls in this suite are made at: a client on the machine
/// this emulator runs on reaches its front door at a loopback address.
const CONTROL: &str = "127.0.0.1:9297";

/// The one sentence this family states for a stream that is not there to serve, written out
/// as the wire carries it rather than read off the code under test.
const STREAM_NOT_FOUND: &str = "The requested stream is not found or not active.";

/// The sentence Kinesis Video Media states for a caller that used the wrong endpoint,
/// written out as the wire carries it rather than read off the code under test: the
/// documented text of `InvalidEndpointException`
/// (`smithy_query(query="doc", shape="InvalidEndpointException",
/// model_path="services/service-com-amazonaws-kinesisvideomedia-awsacuityinletservice/smithy-model/com-amazonaws-kinesisvideomedia-awsacuityinletservice.json")`).
const WRONG_ENDPOINT: &str = "Caller used wrong endpoint to write data to a stream. On \
                              receiving such an exception, the user must call \
                              GetDataEndpoint with AccessMode set to \"READ\" and use the \
                              endpoint Kinesis Video returns in the next GetMedia call.";

/// The header a producer names the stream to ingest into by name in.
const STREAM_NAME_HEADER: &str = "x-amzn-stream-name";

/// The header a producer names it by ARN in.
const STREAM_ARN_HEADER: &str = "x-amzn-stream-arn";

/// The producer clock every session in this suite is stamped from: a whole second well
/// behind this machine's clock, so no fragment is refused for an instant that has not
/// happened.
fn producer_start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_millis(1_761_000_000_000)
}

/// Which of this endpoint's two routes a row drove.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Route {
    /// The modelled read, `POST /getMedia`.
    Read,
    /// The recorded ingest, `POST /putMedia`.
    Ingest,
}

/// Which stream a row named, and in which identifier form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    /// The stream the addressed endpoint was discovered for, by name.
    OwnByName,
    /// That same stream, by ARN — the other identifier form of one resource.
    OwnByArn,
    /// Another active stream of this account, by name.
    OtherByName,
    /// That same other stream, by ARN.
    OtherByArn,
    /// A name no stream of this account answers to.
    AbsentName,
    /// A well-formed ARN no stream of this account answers to.
    AbsentArn,
}

/// What the addressed endpoint answers a row's call with, in that row's own route's
/// vocabulary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    /// The call is served: the read carries the stream's media, the ingest takes the
    /// session's.
    Served,
    /// The stream resolved, but this address was announced for another one. The modelled
    /// read states the class declared for a caller that used the wrong endpoint; the
    /// recorded ingest front end states the stream it was handed as the one that does not
    /// resolve here.
    NotThisEndpointsStream,
    /// The registry holds no such stream at all.
    NotFound,
}

impl Answer {
    /// The status, error code and sentence this answer is stated with on `route`, or `None`
    /// for the answer that is not a refusal.
    fn refusal(self, route: Route) -> Option<(u16, &'static str, &'static str)> {
        match (self, route) {
            (Self::Served, _) => None,
            (Self::NotThisEndpointsStream, Route::Read) => {
                Some((400, "InvalidEndpointException", WRONG_ENDPOINT))
            }
            (Self::NotThisEndpointsStream, Route::Ingest) | (Self::NotFound, _) => {
                Some((404, "ResourceNotFoundException", STREAM_NOT_FOUND))
            }
        }
    }
}

/// One row: the route driven, the stream it named, and the answer the rule gives it at the
/// endpoint announced for another stream's media.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    route: Route,
    named: Named,
    answer: Answer,
}

/// The rows, differing along the route driven, the stream named and the identifier form it
/// was named in.
const ROWS: &[Row] = &[
    Row {
        case: "the read route, the endpoint's own stream by name",
        route: Route::Read,
        named: Named::OwnByName,
        answer: Answer::Served,
    },
    Row {
        case: "the ingest route, the endpoint's own stream by name",
        route: Route::Ingest,
        named: Named::OwnByName,
        answer: Answer::Served,
    },
    Row {
        case: "the read route, the endpoint's own stream by ARN",
        route: Route::Read,
        named: Named::OwnByArn,
        answer: Answer::Served,
    },
    Row {
        case: "the ingest route, the endpoint's own stream by ARN",
        route: Route::Ingest,
        named: Named::OwnByArn,
        answer: Answer::Served,
    },
    Row {
        case: "the read route, another active stream by name",
        route: Route::Read,
        named: Named::OtherByName,
        answer: Answer::NotThisEndpointsStream,
    },
    Row {
        case: "the ingest route, another active stream by name",
        route: Route::Ingest,
        named: Named::OtherByName,
        answer: Answer::NotThisEndpointsStream,
    },
    Row {
        case: "the read route, another active stream by ARN",
        route: Route::Read,
        named: Named::OtherByArn,
        answer: Answer::NotThisEndpointsStream,
    },
    Row {
        case: "the ingest route, another active stream by ARN",
        route: Route::Ingest,
        named: Named::OtherByArn,
        answer: Answer::NotThisEndpointsStream,
    },
    Row {
        case: "the read route, a name that exists nowhere",
        route: Route::Read,
        named: Named::AbsentName,
        answer: Answer::NotFound,
    },
    Row {
        case: "the ingest route, a name that exists nowhere",
        route: Route::Ingest,
        named: Named::AbsentName,
        answer: Answer::NotFound,
    },
    Row {
        case: "the read route, a well-formed ARN that exists nowhere",
        route: Route::Read,
        named: Named::AbsentArn,
        answer: Answer::NotFound,
    },
    Row {
        case: "the ingest route, a well-formed ARN that exists nowhere",
        route: Route::Ingest,
        named: Named::AbsentArn,
        answer: Answer::NotFound,
    },
];

/// The two streams of this suite: the one whose media endpoint every row addresses, and
/// another active stream of the same account.
struct Streams {
    harness: Harness,
    own: String,
    own_arn: String,
    other: String,
    other_arn: String,
    absent_name: String,
    absent_arn: String,
    /// The address announced for the own stream's media endpoint — the one address both of
    /// this endpoint's routes are served at.
    endpoint: String,
    /// The address announced for the own stream's ARCHIVED-media endpoint, which is another
    /// endpoint of this emulator entirely.
    archive_endpoint: String,
}

impl Streams {
    /// Create both streams and discover the own stream's media and archived-media
    /// endpoints.
    async fn seed(prefix: &str) -> Self {
        let harness = Harness::new();
        let own = format!("{prefix}-own");
        let other = format!("{prefix}-other");
        let own_arn = harness.create_stream(CONTROL, &own).await;
        let other_arn = harness.create_stream(CONTROL, &other).await;
        let endpoint = harness.announced_authority(CONTROL, &own, "GET_MEDIA").await;
        let ingest_endpoint = harness.announced_authority(CONTROL, &own, "PUT_MEDIA").await;
        assert_eq!(
            endpoint, ingest_endpoint,
            "setup: the read and the ingest are two routes of ONE endpoint, so one address \
             serves both; got {endpoint:?} against {ingest_endpoint:?}"
        );
        let archive_endpoint = harness
            .announced_authority(CONTROL, &own, "LIST_FRAGMENTS")
            .await;
        assert_ne!(
            endpoint, archive_endpoint,
            "setup: the archived-media endpoint must be announced at its own address, got \
             {endpoint:?} for both"
        );
        Self {
            absent_name: format!("{prefix}-never-created"),
            absent_arn: own_arn.replace(&own, &format!("{prefix}-never-created")),
            harness,
            own,
            own_arn,
            other,
            other_arn,
            endpoint,
            archive_endpoint,
        }
    }

    /// The identifier value a row names its stream with, with the `(member, header)` pair
    /// each route spells it in.
    fn addressed(&self, named: Named) -> (&'static str, &'static str, String) {
        match named {
            Named::OwnByName => ("StreamName", STREAM_NAME_HEADER, self.own.clone()),
            Named::OwnByArn => ("StreamARN", STREAM_ARN_HEADER, self.own_arn.clone()),
            Named::OtherByName => ("StreamName", STREAM_NAME_HEADER, self.other.clone()),
            Named::OtherByArn => ("StreamARN", STREAM_ARN_HEADER, self.other_arn.clone()),
            Named::AbsentName => ("StreamName", STREAM_NAME_HEADER, self.absent_name.clone()),
            Named::AbsentArn => ("StreamARN", STREAM_ARN_HEADER, self.absent_arn.clone()),
        }
    }

    /// One `GetMedia` at `authority`, naming the stream `named` from the oldest chunk the
    /// stream holds.
    async fn read_at(&self, authority: &str, named: Named) -> http::Response<Bytes> {
        let (member, _, value) = self.addressed(named);
        self.harness
            .call_at(
                authority,
                "/getMedia",
                &serde_json::json!({
                    member: value,
                    "StartSelector": { "StartSelectorType": "EARLIEST" },
                }),
            )
            .await
    }

    /// One `POST /putMedia` at `authority`, naming the stream `named` and submitting
    /// `media`.
    async fn ingest_at(
        &self,
        authority: &str,
        named: Named,
        media: &Cluster,
    ) -> http::Response<Bytes> {
        let (_, header, value) = self.addressed(named);
        let headers = ingest_headers((header, value), "RELATIVE", producer_start());
        self.harness
            .put_media_at(authority, &headers, Container::of(vec![media.clone()]).bytes())
            .await
    }
}

/// RULE: both routes of this one media endpoint read whose stream their address serves from
/// the same record of which stream an address was announced for — so at the endpoint
/// announced for one stream, each route serves that stream in either identifier form, each
/// refuses another active stream of the account in its own vocabulary (the modelled read
/// with 400 `InvalidEndpointException`, the recorded ingest with the unresolvable-stream
/// 404), and each refuses an identifier the registry holds nothing for as the absent stream
/// it is — with no value from the request in any refusal.
#[tokio::test]
async fn both_routes_of_this_endpoint_serve_only_the_stream_their_address_was_announced_for() {
    let streams = Streams::seed("one-rule").await;
    // One Cluster per served ingest row, each captured after the one before it: a stream's
    // fragment log is ordered by capture time, so successive sessions submit successive
    // instants.
    let mut taken = 0usize;
    let mut own_frames: Vec<Vec<u8>> = Vec::new();

    for (index, row) in ROWS.iter().enumerate() {
        let Row {
            case,
            route,
            named,
            answer,
        } = *row;
        let (_, _, identifier) = streams.addressed(named);
        let media = cluster(taken as u64 * 4_000, 2, 20, 0x30 + index as u8);
        // The identical question, asked of one route and then the other at the one address
        // both are served at.
        let response = match route {
            Route::Read => streams.read_at(&streams.endpoint, named).await,
            Route::Ingest => streams.ingest_at(&streams.endpoint, named, &media).await,
        };

        match answer.refusal(route) {
            None => {
                assert_eq!(
                    status(&response),
                    200,
                    "case {case:?}: the endpoint must serve its own stream, got {} {}",
                    status(&response),
                    text(&response)
                );
                if route == Route::Ingest {
                    taken += 1;
                    own_frames.extend(media.frames());
                } else {
                    // A read of the endpoint's own stream carries the media produced to it
                    // through that same endpoint's ingest route, which is what makes the two
                    // routes one endpoint's.
                    for frame in &own_frames {
                        assert!(
                            carries(response.body(), frame),
                            "case {case:?}: the payload must carry this stream's own frame \
                             {frame:?}, got {} byte(s)",
                            response.body().len()
                        );
                    }
                }
            }
            Some((expected_status, expected_code, expected_message)) => {
                assert_eq!(
                    status(&response),
                    expected_status,
                    "case {case:?}: expected HTTP {expected_status}, got {} {}",
                    status(&response),
                    text(&response)
                );
                assert_eq!(
                    error_code(&response),
                    expected_code,
                    "case {case:?}: expected {expected_code}, got {:?} {}",
                    error_code(&response),
                    text(&response)
                );
                assert_eq!(
                    message(&response),
                    expected_message,
                    "case {case:?}: expected that class's own sentence, got {:?}",
                    message(&response)
                );
                assert!(
                    !text(&response).contains(identifier.as_str()),
                    "case {case:?}: the refusal must state no identifier from the request, \
                     but {:?} carries {identifier:?}",
                    text(&response)
                );
                for frame in &own_frames {
                    assert!(
                        !carries(response.body(), frame),
                        "case {case:?}: a refused call serves no media, but the answer \
                         carries {frame:?}"
                    );
                }
            }
        }
    }

    // Nothing any refused row submitted reached either stream: the endpoint's own stream
    // holds exactly the sessions it accepted, and the stream the refused rows named holds
    // nothing at all.
    let own_archived = streams.harness.archived_fragments(CONTROL, &streams.own).await;
    assert_eq!(
        own_archived, taken,
        "case \"what was persisted\": the endpoint's own stream must hold only what it \
         accepted, got {own_archived} fragment(s) for {taken} accepted session(s)"
    );
    let other_archived = streams
        .harness
        .archived_fragments(CONTROL, &streams.other)
        .await;
    assert_eq!(
        other_archived, 0,
        "case \"what was persisted\": a call refused on another stream's endpoint persists \
         nothing to the stream it named, got {other_archived} fragment(s)"
    );
}

/// RULE: both routes of this one media endpoint read WHICH plane an address is from the same
/// record of the addresses this emulator announced — so at an address announced for another
/// endpoint of this emulator, and at this emulator's own front door, neither route is bound
/// at all and neither resolves a stream, reads a byte or ingests one; at the address
/// announced for this media endpoint both are served.
#[tokio::test]
async fn neither_route_of_this_endpoint_is_bound_at_another_endpoints_address() {
    let streams = Streams::seed("one-plane").await;

    // (case, the address the identical calls are sent to, whether this endpoint's routes
    // are bound there) — spanning the addresses of this emulator a caller can reach: the
    // address announced for this media endpoint, the one announced for the archived-media
    // endpoint, and the front door the discovery call itself was made at.
    let cases: Vec<(&str, String, bool)> = vec![
        ("the announced media endpoint", streams.endpoint.clone(), true),
        (
            "the announced archived-media endpoint",
            streams.archive_endpoint.clone(),
            false,
        ),
        ("this emulator's own front door", CONTROL.to_string(), false),
    ];

    for (case, authority, bound) in &cases {
        let media = cluster(0, 2, 20, 0x90);
        let read = streams.read_at(authority, Named::OwnByName).await;
        let ingested = streams
            .ingest_at(authority, Named::OwnByName, &media)
            .await;

        if *bound {
            assert_eq!(
                status(&ingested),
                200,
                "case {case:?}: the address announced for this endpoint must serve its \
                 ingest route, got {} {}",
                status(&ingested),
                text(&ingested)
            );
            assert_eq!(
                status(&read),
                200,
                "case {case:?}: the address announced for this endpoint must serve its read \
                 route, got {} {}",
                status(&read),
                text(&read)
            );
            continue;
        }

        // The read route: an endpoint of this family that binds no operation for a request
        // answers it from its front door, in that family's unknown-operation envelope.
        assert_eq!(
            status(&read),
            400,
            "case {case:?}: the read route is bound at no other address, so the front door \
             answers it; got {} {}",
            status(&read),
            text(&read)
        );
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(read.body()).ok(),
            Some(crate::read_plane_addressing::unknown_operation_envelope()),
            "case {case:?}: expected the unknown-operation envelope as the whole body, got \
             {:?}",
            text(&read)
        );
        // The ingest route: a path an endpoint binds no route for at all is the 404 such a
        // path earns, whose whole body is the bare unknown-operation element.
        assert_eq!(
            status(&ingested),
            404,
            "case {case:?}: the ingest route is bound at no other address, so that path has \
             no route there; got {} {}",
            status(&ingested),
            text(&ingested)
        );
        assert_eq!(
            text(&ingested).trim(),
            "<UnknownOperationException/>",
            "case {case:?}: expected the bare unknown-operation element as the whole body, \
             got {:?}",
            text(&ingested)
        );
    }

    // Only the session sent to the announced media endpoint was taken.
    let archived = streams.harness.archived_fragments(CONTROL, &streams.own).await;
    assert_eq!(
        archived, 1,
        "case \"what was persisted\": only the session the announced endpoint served may be \
         archived, got {archived} fragment(s)"
    );
}

/// How a row of the identifier table named its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Identifiers {
    /// Both identifiers, which name one resource and so say nothing about which to believe.
    Both,
    /// Neither, which names no stream at all.
    Neither,
}

/// RULE: a request to either route of this endpoint names its stream by EXACTLY one of the
/// two identifiers — so a call carrying both and a call carrying neither are each refused
/// 400 `InvalidArgumentException`, with the sentence for that way of missing it naming the
/// pair as the route that read it spells it (the two input members on the modelled read, the
/// two headers on the recorded ingest) and nothing else of the request.
#[tokio::test]
async fn both_routes_of_this_endpoint_name_their_stream_by_exactly_one_identifier() {
    let streams = Streams::seed("one-identifier").await;

    for route in [Route::Read, Route::Ingest] {
        // How the route spells the pair it read, which is what its sentences name.
        let (name_identifier, arn_identifier) = match route {
            Route::Read => ("StreamName", "StreamARN"),
            Route::Ingest => (STREAM_NAME_HEADER, STREAM_ARN_HEADER),
        };
        for stated in [Identifiers::Both, Identifiers::Neither] {
            let case = format!("{route:?} naming {stated:?}");
            let expected = match stated {
                Identifiers::Both => format!(
                    "Only one of {name_identifier} and {arn_identifier} may be specified."
                ),
                Identifiers::Neither => {
                    format!("Either {name_identifier} or {arn_identifier} must be specified.")
                }
            };
            let response = match route {
                Route::Read => {
                    let mut body = serde_json::Map::new();
                    if stated == Identifiers::Both {
                        body.insert(
                            name_identifier.to_string(),
                            serde_json::Value::String(streams.own.clone()),
                        );
                        body.insert(
                            arn_identifier.to_string(),
                            serde_json::Value::String(streams.own_arn.clone()),
                        );
                    }
                    body.insert(
                        "StartSelector".to_string(),
                        serde_json::json!({ "StartSelectorType": "EARLIEST" }),
                    );
                    streams
                        .harness
                        .call_at(
                            &streams.endpoint,
                            "/getMedia",
                            &serde_json::Value::Object(body),
                        )
                        .await
                }
                Route::Ingest => {
                    let mut headers: IngestHeaders = ingest_headers(
                        (STREAM_NAME_HEADER, streams.own.clone()),
                        "RELATIVE",
                        producer_start(),
                    )
                    .into_iter()
                    .filter(|(header, _)| *header != STREAM_NAME_HEADER)
                    .collect();
                    if stated == Identifiers::Both {
                        headers.push((STREAM_NAME_HEADER, streams.own.clone()));
                        headers.push((STREAM_ARN_HEADER, streams.own_arn.clone()));
                    }
                    streams
                        .harness
                        .put_media_at(
                            &streams.endpoint,
                            &headers,
                            Container::of(vec![cluster(0, 2, 20, 0xA0)]).bytes(),
                        )
                        .await
                }
            };

            assert_eq!(
                status(&response),
                400,
                "case {case:?}: a call naming no single stream is refused 400, got {} {}",
                status(&response),
                text(&response)
            );
            assert_eq!(
                error_code(&response),
                "InvalidArgumentException",
                "case {case:?}: expected InvalidArgumentException, got {:?} {}",
                error_code(&response),
                text(&response)
            );
            assert_eq!(
                message(&response),
                expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                message(&response)
            );
            assert!(
                !text(&response).contains(streams.own_arn.as_str()),
                "case {case:?}: the refusal states no value from the request, got {}",
                text(&response)
            );
        }
    }

    // Nothing any of the refused calls submitted was taken.
    let archived = streams.harness.archived_fragments(CONTROL, &streams.own).await;
    assert_eq!(
        archived, 0,
        "case \"what was persisted\": a call naming no single stream persists nothing, got \
         {archived} fragment(s)"
    );
}
