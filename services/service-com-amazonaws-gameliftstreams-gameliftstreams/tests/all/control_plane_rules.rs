// SPDX-License-Identifier: CC0-1.0

//! Five control-plane rules of this service, each pinned over the CLASS of requests
//! it covers rather than over one recorded call:
//!
//! * a minted resource id carries the width its `Identifier` member documents — a
//!   prefix plus nine characters for an application, a stream group and a stream URL,
//!   and thirteen prefixless characters for a stream session;
//! * a `Locations` entry the addressed stream group does not hold is refused by
//!   `CreateStreamUrl` and by `StartStreamSession` alike, naming the group by the ARN
//!   the request's `Identifier` resolves to;
//! * a stream group that has not settled refuses `DeleteStreamGroup` and
//!   `UpdateStreamGroup` with one client-input refusal naming its current status, and
//!   survives it;
//! * a `NextToken` an operation never issued is refused by every paginated read,
//!   while the token that read DID issue keeps working;
//! * a capacity value is only storable when it is a multiple of the number of streams
//!   the group's stream class runs per GPU.
//!
//! Every wait polls for the CONDITION it needs under one generous deadline; nothing
//! here waits a fixed span, so no outcome depends on how fast the host runs.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::application_read_projection::{
    application_in_ready_status, poll_until, stream_group_fully_active,
};
use super::stream_workflow::{application_body, as_label, call, emulator, text, REGION};

/// A second and third Region the tables below ask for, so a `Locations` list can
/// carry one unheld name, several, or a mix of held and unheld ones.
const UNHELD_LOCATION: &str = "eu-west-1";
const OTHER_UNHELD_LOCATION: &str = "ap-south-1";

/// The error code a restJson1 error body carries.
pub(crate) fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .or_else(|| body["Code"].as_str())
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The sentence of an error body, with the per-request correlation id this service
/// appends stripped off, so an assertion compares the wording rather than one call's
/// id.
pub(crate) fn refusal_sentence(body: &Value) -> String {
    let message = body["Message"]
        .as_str()
        .or_else(|| body["message"].as_str())
        .unwrap_or_default();
    message
        .split_once(" (Internal ID: ")
        .map_or_else(|| message.to_string(), |(head, _)| head.to_string())
}

/// Create an application and wait until the clock has made it `READY`, answering its
/// id and ARN.
///
/// The poll-based twin of the harness's own `stream_workflow::ready_application`: it
/// waits for the application to REPORT `READY` rather than for a span of time, so no
/// assertion below depends on how fast the host runs.
pub(crate) async fn application_ready_to_stream(
    router: &MultiServiceRouter,
    description: &str,
) -> (String, String) {
    let (status, created) = call(
        router,
        "POST",
        "/applications",
        Some(application_body(description)),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {description:?}: expected CreateApplication 201, got {status} {created}"
    );
    let id = text(&created, "/Id", description);
    application_in_ready_status(router, &id, description).await;
    (id, text(&created, "/Arn", description))
}

/// A `CreateStreamGroup` body of `stream_class` whose single location in [`REGION`]
/// is configured through `capacity_member` = `capacity`.
fn stream_group_body(
    description: &str,
    stream_class: &str,
    default_application: &str,
    capacity_member: &str,
    capacity: i64,
) -> Value {
    let mut body = json!({
        "Description": description,
        "StreamClass": stream_class,
        "LocationConfigurations": [{"LocationName": REGION, capacity_member: capacity}],
    });
    if !default_application.is_empty() {
        body["DefaultApplicationIdentifier"] = json!(default_application);
    }
    body
}

/// `POST /streamgroups`.
async fn create_stream_group(router: &MultiServiceRouter, body: Value) -> (u16, Value) {
    call(router, "POST", "/streamgroups", Some(body)).await
}

/// A stream group of `stream_class` whose location in [`REGION`] holds
/// `always_on_capacity`, once the clock has made the group and that location
/// `ACTIVE`. Answers the group's id and ARN.
pub(crate) async fn active_stream_group(
    router: &MultiServiceRouter,
    description: &str,
    stream_class: &str,
    application: &str,
    always_on_capacity: i64,
) -> (String, String) {
    let (status, created) = create_stream_group(
        router,
        stream_group_body(
            description,
            stream_class,
            application,
            "AlwaysOnCapacity",
            always_on_capacity,
        ),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {description:?}: expected CreateStreamGroup 201, got {status} {created}"
    );
    let id = text(&created, "/Id", description);
    stream_group_fully_active(router, &id, description).await;
    (id, text(&created, "/Arn", description))
}

/// Does `id` carry `prefix` followed by exactly `width` alphanumeric characters?
fn has_id_shape(id: &str, prefix: &str, width: usize) -> bool {
    id.strip_prefix(prefix).is_some_and(|body| {
        body.len() == width && body.chars().all(|character| character.is_ascii_alphanumeric())
    })
}

/// One row of the id table: what to create, and the form the resource's own
/// `Identifier` member documents for its id.
struct IdRow {
    case: &'static str,
    /// The documented prefix of this resource's id, empty where it carries none.
    prefix: &'static str,
    /// How many characters follow that prefix.
    width: usize,
}

/// Every id this service mints carries the width its `Identifier` member documents.
///
/// The forms are the model's own examples, one per resource:
/// "Example ID: a-9ZY8X7Wv6" (`GetApplication::Identifier`), "Example ID:
/// sg-1AB2C3De4" (`DeleteStreamGroup::Identifier`), "Example ID: su-1AB2C3De4"
/// (`GetStreamUrl::StreamUrlIdentifier`) and "Example ID: ABC123def4567"
/// (`GetStreamSession::StreamSessionIdentifier`) — read with
/// `smithy_query(query="doc", shape=<that input>, member=<that member>)`. Several of
/// each is minted, so a row also pins that two ids of one store differ.
#[tokio::test]
async fn every_minted_id_carries_the_width_its_identifier_documents() {
    let router = emulator();
    let rows = [
        IdRow {
            case: "application",
            prefix: "a-",
            width: 9,
        },
        IdRow {
            case: "stream group",
            prefix: "sg-",
            width: 9,
        },
        IdRow {
            case: "stream URL",
            prefix: "su-",
            width: 9,
        },
        IdRow {
            case: "stream session",
            prefix: "",
            width: 13,
        },
    ];

    // Three of each resource, so the table reads minted ids rather than one mint.
    let mut applications: Vec<String> = Vec::new();
    let mut application_arn = String::new();
    for index in 0..3 {
        let (id, arn) = application_ready_to_stream(&router, &format!("id-app-{index}")).await;
        applications.push(id);
        application_arn = arn;
    }
    let mut groups: Vec<String> = Vec::new();
    for index in 0..3 {
        let (id, _) = active_stream_group(
            &router,
            &format!("id-group-{index}"),
            "gen5n_ultra",
            &application_arn,
            1,
        )
        .await;
        groups.push(id);
    }
    let group = groups[0].clone();
    let mut urls: Vec<String> = Vec::new();
    let mut sessions: Vec<String> = Vec::new();
    for index in 0..3 {
        let case = format!("id-url-{index}");
        let (status, created) = call(
            &router,
            "POST",
            &format!("/streamgroups/{group}/streamurls"),
            Some(json!({
                "ApplicationIdentifier": application_arn,
                "Protocol": "WebRTC",
                "Locations": [REGION],
                "UrlExpiresAfterMinutes": 60,
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected CreateStreamUrl 201, got {status} {created}"
        );
        urls.push(text(&created, "/StreamUrlId", &case));

        let case = format!("id-session-{index}");
        let (status, started) = call(
            &router,
            "POST",
            &format!("/streamgroups/{group}/streamsessions"),
            Some(json!({
                "Protocol": "WebRTC",
                "SignalRequest": "{\"type\":\"offer\",\"sdp\":\"v=0\"}",
                "ApplicationIdentifier": application_arn,
                "Description": case,
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected StartStreamSession 201, got {status} {started}"
        );
        // The stream session's id travels in its ARN's resource path,
        // `streamsession/<group>/<session>`.
        let arn = text(&started, "/Arn", &case);
        let id = arn
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_string();
        sessions.push(id);
    }

    let minted = [
        applications.clone(),
        groups.clone(),
        urls.clone(),
        sessions.clone(),
    ];
    for (row, ids) in rows.iter().zip(minted) {
        for id in &ids {
            assert!(
                has_id_shape(id, row.prefix, row.width),
                "case {:?}: expected the id {:?}{} characters wide, got {id:?}",
                row.case,
                row.prefix,
                row.width
            );
        }
        let mut distinct = ids.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(
            distinct.len(),
            ids.len(),
            "case {:?}: two mints of one store must differ, got {ids:?}",
            row.case
        );
    }

    // And the ARN of each resource ends in the id its own read reports.
    let (status, read) = call(&router, "GET", &format!("/streamgroups/{group}"), None).await;
    assert_eq!(status, 200, "GetStreamGroup: got {status} {read}");
    assert!(
        text(&read, "/Arn", "the stream group").ends_with(&format!("streamgroup/{group}")),
        "the stream group ARN must end in its id, got {read}"
    );
}

/// One row of the unheld-location table: the `Locations` the request asks for, and
/// the names the refusal lists back.
struct LocationRow {
    case: &'static str,
    requested: Vec<&'static str>,
    /// The offending names, in the order the request sent them.
    reported: &'static str,
}

/// A `Locations` entry the addressed stream group does not hold is refused by both
/// operations that place a stream, with one sentence naming the group's ARN.
///
/// A stream "runs on a compute resource that a stream group has allocated", and
/// `Locations` is "a list of locations, in order of preference, where Amazon GameLift
/// Streams can place the stream session" — in THAT group — so a location it does not
/// hold names no place the stream could run, whatever stands beside it in the list.
#[tokio::test]
async fn a_location_the_stream_group_does_not_hold_is_refused_by_both_placements() {
    let router = emulator();
    let (_, application) = application_ready_to_stream(&router, "unheld-location-app").await;
    let (group_id, group_arn) = active_stream_group(
        &router,
        "unheld-location-group",
        "gen5n_ultra",
        &application,
        1,
    )
    .await;

    let rows = [
        LocationRow {
            case: "one location outside the group",
            requested: vec![UNHELD_LOCATION],
            reported: UNHELD_LOCATION,
        },
        LocationRow {
            case: "two locations outside the group",
            requested: vec![UNHELD_LOCATION, OTHER_UNHELD_LOCATION],
            reported: "eu-west-1, ap-south-1",
        },
        LocationRow {
            case: "a held location beside one outside the group",
            requested: vec![REGION, UNHELD_LOCATION],
            reported: UNHELD_LOCATION,
        },
    ];

    for row in &rows {
        let expected = format!(
            "Locations do not exist in stream group '{group_arn}': {}",
            row.reported
        );
        let (status, refused) = call(
            &router,
            "POST",
            &format!("/streamgroups/{group_id}/streamurls"),
            Some(json!({
                "ApplicationIdentifier": application,
                "Protocol": "WebRTC",
                "Locations": row.requested,
                "UrlExpiresAfterMinutes": 60,
            })),
        )
        .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {:?}: expected CreateStreamUrl to refuse, got {status} {refused}",
            row.case
        );
        assert_eq!(
            refusal_sentence(&refused),
            expected,
            "case {:?}: CreateStreamUrl worded the refusal differently, got {refused}",
            row.case
        );

        let (status, refused) = call(
            &router,
            "POST",
            &format!("/streamgroups/{group_id}/streamsessions"),
            Some(json!({
                "Protocol": "WebRTC",
                "SignalRequest": "{\"type\":\"offer\",\"sdp\":\"v=0\"}",
                "ApplicationIdentifier": application,
                "Locations": row.requested,
            })),
        )
        .await;
        assert_eq!(
            (status, error_code(&refused).as_str()),
            (400, "ValidationException"),
            "case {:?}: expected StartStreamSession to refuse, got {status} {refused}",
            row.case
        );
        assert_eq!(
            refusal_sentence(&refused),
            expected,
            "case {:?}: StartStreamSession worded the refusal differently, got {refused}",
            row.case
        );
    }

    // The same two calls naming only a location the group DOES hold are served, so
    // the refusal is about the unheld name and nothing else.
    let case = "only a location the group holds";
    let (status, created) = call(
        &router,
        "POST",
        &format!("/streamgroups/{group_id}/streamurls"),
        Some(json!({
            "ApplicationIdentifier": application,
            "Protocol": "WebRTC",
            "Locations": [REGION],
            "UrlExpiresAfterMinutes": 60,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected CreateStreamUrl 201, got {status} {created}"
    );
    let (status, started) = call(
        &router,
        "POST",
        &format!("/streamgroups/{group_id}/streamsessions"),
        Some(json!({
            "Protocol": "WebRTC",
            "SignalRequest": "{\"type\":\"offer\",\"sdp\":\"v=0\"}",
            "ApplicationIdentifier": application,
            "Locations": [REGION],
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected StartStreamSession 201, got {status} {started}"
    );
}

/// The two statuses a stream group has not settled into yet: "ACTIVATING: Amazon
/// GameLift Streams is setting up the stream group" and "UPDATING_LOCATIONS: One or
/// more locations in the stream group are in the process of updating (either
/// activating or deleting)" (`StreamGroupStatus`).
const UNSETTLED_STATUSES: [&str; 2] = ["ACTIVATING", "UPDATING_LOCATIONS"];

/// `GET /streamgroups/<id>`, asserting the 200.
async fn read_stream_group(router: &MultiServiceRouter, group: &str, case: &str) -> Value {
    let (status, body) = call(router, "GET", &format!("/streamgroups/{group}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetStreamGroup 200, got {status} {body}"
    );
    body
}

/// A stream group that has not settled refuses the delete and the update with one
/// sentence naming its status, and survives the refusal; once it settles, the very
/// same calls are served.
///
/// Two rows, one per unsettled status: a group that is still `ACTIVATING` after the
/// create, and an `ACTIVE` group a location was just added to, which puts it in
/// `UPDATING_LOCATIONS`. Each row reads the group's status FIRST and judges the
/// answer against that reading, so a host slow enough to let the clock settle the
/// group in between asserts the settled rule instead of failing.
#[tokio::test]
async fn an_unsettled_stream_group_refuses_the_delete_and_the_update() {
    for unsettled in UNSETTLED_STATUSES {
        let router = emulator();
        let (_, application) = application_ready_to_stream(&router, "unsettled-app").await;
        let case = unsettled;

        let group = if unsettled == "ACTIVATING" {
            let (status, created) = create_stream_group(
                &router,
                stream_group_body(
                    "unsettled-group",
                    "gen5n_ultra",
                    &application,
                    "AlwaysOnCapacity",
                    1,
                ),
            )
            .await;
            assert_eq!(
                status, 201,
                "case {case:?}: expected CreateStreamGroup 201, got {status} {created}"
            );
            text(&created, "/Id", case)
        } else {
            let (group, _) = active_stream_group(
                &router,
                "settling-group",
                "gen5n_ultra",
                &application,
                1,
            )
            .await;
            let (status, added) = call(
                &router,
                "POST",
                &format!("/streamgroups/{group}/locations"),
                Some(json!({
                    "LocationConfigurations": [{"LocationName": "us-east-1", "AlwaysOnCapacity": 1}],
                })),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected AddStreamGroupLocations 200, got {status} {added}"
            );
            group
        };

        let before = read_stream_group(&router, &group, case).await;
        let status_before = text(&before, "/Status", case);
        let group_arn = text(&before, "/Arn", case);
        let description_before = text(&before, "/Description", case);
        let expected = format!("Stream group '{group_arn}' is in {status_before} status");
        let unsettled_now = UNSETTLED_STATUSES.contains(&status_before.as_str());

        let (status, refused) = call(
            &router,
            "PATCH",
            &format!("/streamgroups/{group}"),
            Some(json!({"Description": "renamed-while-unsettled"})),
        )
        .await;
        if unsettled_now {
            assert_eq!(
                (status, error_code(&refused).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected UpdateStreamGroup to refuse a {status_before} group, \
                 got {status} {refused}"
            );
            assert_eq!(
                refusal_sentence(&refused),
                expected,
                "case {case:?}: UpdateStreamGroup worded the refusal differently, got {refused}"
            );
            let unchanged = read_stream_group(&router, &group, case).await;
            assert_eq!(
                text(&unchanged, "/Description", case),
                description_before,
                "case {case:?}: the refused update must change nothing, got {unchanged}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: a settled group accepts the update, got {status} {refused}"
            );
        }

        let (status, refused) = call(
            &router,
            "DELETE",
            &format!("/streamgroups/{group}"),
            None,
        )
        .await;
        if unsettled_now {
            assert_eq!(
                (status, error_code(&refused).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected DeleteStreamGroup to refuse a {status_before} group, \
                 got {status} {refused}"
            );
            assert_eq!(
                refusal_sentence(&refused),
                expected,
                "case {case:?}: DeleteStreamGroup worded the refusal differently, got {refused}"
            );
            // The group survived both refusals.
            let survived = read_stream_group(&router, &group, case).await;
            assert_eq!(
                text(&survived, "/Arn", case),
                group_arn,
                "case {case:?}: the refused delete must leave the group, got {survived}"
            );
        } else {
            assert_eq!(
                status, 204,
                "case {case:?}: a settled group accepts the delete, got {status} {refused}"
            );
            continue;
        }

        // Once the clock has settled the group, the identical update and delete are
        // served.
        stream_group_fully_active(&router, &group, case).await;
        let (status, updated) = call(
            &router,
            "PATCH",
            &format!("/streamgroups/{group}"),
            Some(json!({"Description": "renamed-when-settled"})),
        )
        .await;
        assert_eq!(
            (status, updated["Description"].as_str()),
            (200, Some("renamed-when-settled")),
            "case {case:?}: expected the settled group to take the update, got {status} {updated}"
        );
        let (status, deleted) = call(
            &router,
            "DELETE",
            &format!("/streamgroups/{group}"),
            None,
        )
        .await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected the settled group to take the delete, got {status} {deleted}"
        );
    }
}

/// One row of the pagination table: a paginated read, and how to read one page of it.
struct PageRow {
    case: &'static str,
    /// The path of the listing, without a query string.
    path: String,
}

/// A `NextToken` the operation never issued is refused by every paginated read, and
/// the token it DID issue keeps working afterwards.
///
/// `NextToken` is modelled as a plain string with no form at all, so it is opaque:
/// the only values a paginated read resumes from are the ones it handed out itself. A
/// forged value, a resource id, and a token another listing issued are all refused
/// with the one sentence this service words that refusal with.
#[tokio::test]
async fn an_unissued_pagination_token_is_refused_by_every_paginated_read() {
    let router = emulator();
    let (_, application) = application_ready_to_stream(&router, "paging-app-1").await;
    let (_, second_application) = application_ready_to_stream(&router, "paging-app-2").await;
    let (group_id, _) =
        active_stream_group(&router, "paging-group-1", "gen5n_ultra", &application, 1).await;
    let (_, _second_group) = active_stream_group(
        &router,
        "paging-group-2",
        "gen5n_ultra",
        &second_application,
        1,
    )
    .await;
    // Two stream URLs and two stream sessions, so every listing below has a second
    // page to continue to.
    for index in 0..2 {
        let case = format!("paging-url-{index}");
        let (status, created) = call(
            &router,
            "POST",
            &format!("/streamgroups/{group_id}/streamurls"),
            Some(json!({
                "ApplicationIdentifier": application,
                "Protocol": "WebRTC",
                "Locations": [REGION],
                "UrlExpiresAfterMinutes": 60,
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected CreateStreamUrl 201, got {status} {created}"
        );
        let case = format!("paging-session-{index}");
        let (status, started) = call(
            &router,
            "POST",
            &format!("/streamgroups/{group_id}/streamsessions"),
            Some(json!({
                "Protocol": "WebRTC",
                "SignalRequest": "{\"type\":\"offer\",\"sdp\":\"v=0\"}",
                "ApplicationIdentifier": application,
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected StartStreamSession 201, got {status} {started}"
        );
    }

    let rows = [
        PageRow {
            case: "ListApplications",
            path: "/applications".to_string(),
        },
        PageRow {
            case: "ListStreamGroups",
            path: "/streamgroups".to_string(),
        },
        PageRow {
            case: "ListStreamUrls",
            path: "/streamurls".to_string(),
        },
        PageRow {
            case: "ListStreamSessions",
            path: format!("/streamgroups/{group_id}/streamsessions"),
        },
    ];

    // The genuine token of each listing, which is also what the rows below cross
    // between operations.
    let mut issued: Vec<(&str, String)> = Vec::new();
    for row in &rows {
        let (status, page) = call(&router, "GET", &format!("{}?MaxResults=1", row.path), None).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the first page, got {status} {page}",
            row.case
        );
        let token = page["NextToken"].as_str().unwrap_or_else(|| {
            panic!(
                "case {:?}: expected a NextToken on a page of 1 of 2, got {page}",
                row.case
            )
        });
        // An opaque token names no resource: the id of the item it stopped after is
        // not the token.
        let first = page["Items"][0].clone();
        for member in ["Id", "StreamUrlId", "StreamSessionId", "Arn"] {
            if let Some(value) = first[member].as_str() {
                assert_ne!(
                    token, value,
                    "case {:?}: the token must not BE the {member} of the last item, got {page}",
                    row.case
                );
            }
        }
        issued.push((row.case, token.to_string()));
    }

    let expected = "'NextToken' pagination value does not match a previously returned value \
                    from the same operation";
    for row in &rows {
        // Rows: a forged opaque-looking value, a value naming a resource, and the
        // genuine token of every OTHER paginated read.
        let mut refused: Vec<(String, String)> = vec![
            (
                "a forged token".to_string(),
                "c2ltMnJlYWwtbmV2ZXItaXNzdWVkLWNvbnRpbnVhdGlvbg==".to_string(),
            ),
            ("a resource id".to_string(), group_id.clone()),
            ("an empty-looking hex value".to_string(), "00".to_string()),
        ];
        for (other, token) in &issued {
            if *other != row.case {
                refused.push((format!("the token {other} issued"), token.clone()));
            }
        }
        for (case, token) in refused {
            let (status, body) = call(
                &router,
                "GET",
                &format!("{}?MaxResults=1&NextToken={token}", row.path),
                None,
            )
            .await;
            assert_eq!(
                (status, error_code(&body).as_str()),
                (400, "ValidationException"),
                "case {:?} with {case}: expected the token to be refused, got {status} {body}",
                row.case
            );
            assert_eq!(
                refusal_sentence(&body),
                expected,
                "case {:?} with {case}: the refusal is worded differently, got {body}",
                row.case
            );
        }

        // And the token this listing issued still continues it.
        let token = issued
            .iter()
            .find(|(case, _)| *case == row.case)
            .map(|(_, token)| token.clone())
            .expect("every row issued a token above");
        let (status, page) = call(
            &router,
            "GET",
            &format!("{}?MaxResults=1&NextToken={token}", row.path),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: the genuine token must keep working after the refusals, got {status} \
             {page}",
            row.case
        );
        assert_eq!(
            page["Items"].as_array().map(Vec::len),
            Some(1),
            "case {:?}: expected the second page to carry one item, got {page}",
            row.case
        );
    }
}

/// One row of the tenancy table: a stream class and how many concurrent stream
/// sessions the model says it runs per GPU.
struct TenancyRow {
    stream_class: &'static str,
    tenancy: i64,
}

/// Every capacity value a location is configured with has to be a multiple of the
/// number of streams its group's stream class runs per GPU.
///
/// The tenancy of each class is the model's own: "Tenancy: Supports up to 2
/// concurrent stream sessions" (`gen4n_high`), "up to 4" (`gen6n_medium`), "up to 12"
/// (`gen6n_small`) and "Supports 1 concurrent stream session" (`gen5n_ultra`), from
/// the `StreamClass` member's documentation
/// (`smithy_query(query="doc", shape="CreateStreamGroupInput", member="StreamClass")`).
/// The rows span a class the issue never cited, every capacity member, and all three
/// operations that configure a location.
#[tokio::test]
async fn a_capacity_must_be_a_multiple_of_the_stream_classes_tenancy() {
    let rows = [
        TenancyRow {
            stream_class: "gen5n_ultra",
            tenancy: 1,
        },
        TenancyRow {
            stream_class: "gen4n_high",
            tenancy: 2,
        },
        TenancyRow {
            stream_class: "gen6n_medium",
            tenancy: 4,
        },
        TenancyRow {
            stream_class: "gen6n_small",
            tenancy: 12,
        },
    ];
    // Every capacity member of `LocationConfiguration` carries the rule, so each one
    // is sent on its own. `OnDemandCapacity` is left out of the pairs it cannot be
    // used with by sending it alone too.
    let members = [
        "AlwaysOnCapacity",
        "MaximumCapacity",
        "TargetIdleCapacity",
        "OnDemandCapacity",
    ];

    for row in &rows {
        let TenancyRow {
            stream_class,
            tenancy,
        } = *row;
        let router = emulator();
        let (_, application) = application_ready_to_stream(&router, "tenancy-app").await;

        for member in members {
            // A multiple of the tenancy is storable, and so is zero — "Default is 0
            // when creating a stream group or adding a location" — which is a
            // multiple of every tenancy.
            for capacity in [0, tenancy, tenancy * 3] {
                let case = format!("{stream_class} {member}={capacity}");
                // A `Description` is modelled `pattern
                // ^[a-zA-Z0-9-_.!+@/][a-zA-Z0-9-_.!+@/ ]*$`, which the case label's
                // `=` is not in.
                let description = format!("{stream_class}-{member}-{capacity}");
                let (status, created) = create_stream_group(
                    &router,
                    stream_group_body(&description, stream_class, "", member, capacity),
                )
                .await;
                assert_eq!(
                    status, 201,
                    "case {case:?}: a multiple of {tenancy} is storable, got {status} {created}"
                );
            }

            // One past a multiple is refused exactly when the class runs more than
            // one stream per GPU.
            let capacity = tenancy + 1;
            let case = format!("{stream_class} {member}={capacity}");
            let description = format!("{stream_class}-{member}-{capacity}");
            let (status, answer) = create_stream_group(
                &router,
                stream_group_body(&description, stream_class, "", member, capacity),
            )
            .await;
            if tenancy > 1 {
                assert_eq!(
                    (status, error_code(&answer).as_str()),
                    (400, "ValidationException"),
                    "case {case:?}: expected CreateStreamGroup to refuse, got {status} {answer}"
                );
                assert_eq!(
                    refusal_sentence(&answer),
                    format!("Capacity values for location '{REGION}' must be multiples of {tenancy}"),
                    "case {case:?}: the refusal is worded differently, got {answer}"
                );
            } else {
                assert_eq!(
                    status, 201,
                    "case {case:?}: every value is a multiple of 1, got {status} {answer}"
                );
            }
        }

        // The same rule on the two operations that configure a location of a group
        // that already exists, read off the STORED stream class.
        let (group, _) = active_stream_group(
            &router,
            "tenancy-group",
            stream_class,
            &application,
            tenancy,
        )
        .await;
        let odd = tenancy + 1;
        let refusal = format!("Capacity values for location '{REGION}' must be multiples of {tenancy}");

        let case = format!("{stream_class} UpdateStreamGroup AlwaysOnCapacity={odd}");
        let (status, answer) = call(
            &router,
            "PATCH",
            &format!("/streamgroups/{group}"),
            Some(json!({
                "LocationConfigurations": [{"LocationName": REGION, "AlwaysOnCapacity": odd}],
            })),
        )
        .await;
        if tenancy > 1 {
            assert_eq!(
                (status, error_code(&answer).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected UpdateStreamGroup to refuse, got {status} {answer}"
            );
            assert_eq!(
                refusal_sentence(&answer),
                refusal,
                "case {case:?}: the refusal is worded differently, got {answer}"
            );
            // The location kept the capacity it was created with.
            let read = read_stream_group(&router, &group, &case).await;
            let state = read["LocationStates"][0].clone();
            assert_eq!(
                state["AlwaysOnCapacity"].as_i64(),
                Some(tenancy),
                "case {case:?}: the refused update must not scale the location, got {read}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: every value is a multiple of 1, got {status} {answer}"
            );
        }

        // A multiple is taken and reads back.
        let scaled = tenancy * 2;
        let case = format!("{stream_class} UpdateStreamGroup AlwaysOnCapacity={scaled}");
        let (status, updated) = call(
            &router,
            "PATCH",
            &format!("/streamgroups/{group}"),
            Some(json!({
                "LocationConfigurations": [{"LocationName": REGION, "AlwaysOnCapacity": scaled}],
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected UpdateStreamGroup 200, got {status} {updated}"
        );
        let read = poll_until(
            &router,
            &format!("/streamgroups/{}", as_label(&group)),
            &case,
            |body| body["LocationStates"][0]["AlwaysOnCapacity"] == json!(scaled),
        )
        .await;
        assert_eq!(
            read["LocationStates"][0]["AlwaysOnCapacity"].as_i64(),
            Some(scaled),
            "case {case:?}: expected the scaled capacity back, got {read}"
        );

        let case = format!("{stream_class} AddStreamGroupLocations AlwaysOnCapacity={odd}");
        let (status, answer) = call(
            &router,
            "POST",
            &format!("/streamgroups/{group}/locations"),
            Some(json!({
                "LocationConfigurations": [{"LocationName": "us-east-1", "AlwaysOnCapacity": odd}],
            })),
        )
        .await;
        if tenancy > 1 {
            assert_eq!(
                (status, error_code(&answer).as_str()),
                (400, "ValidationException"),
                "case {case:?}: expected AddStreamGroupLocations to refuse, got {status} {answer}"
            );
            assert_eq!(
                refusal_sentence(&answer),
                format!("Capacity values for location 'us-east-1' must be multiples of {tenancy}"),
                "case {case:?}: the refusal is worded differently, got {answer}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: every value is a multiple of 1, got {status} {answer}"
            );
        }
    }
}
