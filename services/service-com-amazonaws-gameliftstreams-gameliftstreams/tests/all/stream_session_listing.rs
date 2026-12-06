// SPDX-License-Identifier: CC0-1.0

//! `ListStreamSessions`: the stream sessions ONE stream group hosts, paged.
//!
//! The rules under test, from the operation's documentation and this service's Smithy
//! model (`smithy_query(query="operation", operation="ListStreamSessions")`):
//!
//! * the answer carries the sessions the named stream group hosts, each exactly once,
//!   in pages of at most `MaxResults` (`@range 1..100`, "Default value is 25")
//!   continued by the `NextToken` the operation itself issues, and the last page
//!   carries no token;
//! * `Status` and `ExportFilesStatus` each narrow the set to the sessions currently in
//!   that status ("You can specify one status in each request to retrieve only
//!   sessions that are currently in that status"), so a session that moves between
//!   statuses moves between the filters that select it;
//! * a `NextToken` names a position inside ONE operation's ordered set, so a value
//!   this operation never issued — a made-up string, a bare resource id, a token
//!   another paginated read issued — is refused with the modelled
//!   `ValidationException` (HTTP 400) instead of being resumed from, and a genuine
//!   token keeps working after that refusal;
//! * an `Identifier` that resolves to no stream group ARN is a bad VALUE (400), while
//!   one that resolves to an ARN the store holds no stream group for is the modelled
//!   `ResourceNotFoundException` (404).
//!
//! Every request goes through the same front door a client uses, and every expected set
//! is the set of sessions this suite STARTED through `StartStreamSession` and read back
//! through `GetStreamSession` — so a handler that answered 200 without reading the store
//! fails here. Nothing waits a fixed time: every wait polls for the CONDITION it needs.
//!
//! The session helpers below (`ready_application`, `active_group`, `session_in_status`,
//! `terminated_session`) and the tables they are driven with are `pub(crate)`, so the
//! account-wide listing suite beside this one reuses them instead of growing a second
//! copy.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::application_read_projection::{
    application_in_ready_status, emulator_with_staged_content, poll_until, s3, staged_source_uri,
    stream_group_fully_active,
};
use super::stream_workflow::{as_label, call, call_with_headers, emulator, text, ACCOUNT, REGION};

/// The content location an application is created from when no object store stands
/// beside this service, as the rest of this target spells it.
pub(crate) const UNSTAGED_SOURCE_URI: &str = "s3://my-bucket/build/";

/// A `SignalRequest` carrying a WebRTC offer, so the session it starts is placed and
/// reaches `ACTIVE`.
pub(crate) const OFFER: &str = "{\"type\":\"offer\",\"sdp\":\"v=0\"}";

/// A `SignalRequest` carrying no offer at all, so the placement of the session it starts
/// fails and the session settles in `ERROR`.
pub(crate) const NOT_AN_OFFER: &str = "no-offer";

/// Every value the model's `StreamSessionStatus` declares
/// (`smithy_query(query="shape", shape="StreamSessionStatus")`), which is the whole set
/// the `Status` filter accepts.
pub(crate) const SESSION_STATUSES: [&str; 8] = [
    "ACTIVATING",
    "ACTIVE",
    "CONNECTED",
    "ERROR",
    "PENDING_CLIENT_RECONNECTION",
    "RECONNECTING",
    "TERMINATED",
    "TERMINATING",
];

/// Every value the model's `ExportFilesStatus` declares
/// (`smithy_query(query="shape", shape="ExportFilesStatus")`), which is the whole set
/// the `ExportFilesStatus` filter accepts.
pub(crate) const EXPORT_FILES_STATUSES: [&str; 3] = ["SUCCEEDED", "FAILED", "PENDING"];

/// The refusal a `NextToken` this operation did not issue carries — a fixed text with no
/// variable part, so nothing about the rejected token is echoed back.
pub(crate) const UNISSUED_TOKEN: &str =
    "'NextToken' pagination value does not match a previously returned value from the same \
     operation";

/// How many pages a walk follows before it gives up: one per stream session a stream
/// group may host, plus the page that ends the walk.
pub(crate) const PAGE_LIMIT: usize = 101;

/// The bucket the exports below are delivered into.
const EXPORTS: &str = "gameliftstreams-listing-exports";

/// A bucket this emulator's object store does not hold, so nothing can be uploaded to it.
const NO_SUCH_BUCKET: &str = "gameliftstreams-listing-absent";

/// Create an application from `source_uri` and wait until the clock has made it `READY`,
/// which is what a stream group requires of its default application.
pub(crate) async fn ready_application(
    router: &MultiServiceRouter,
    description: &str,
    source_uri: &str,
) -> String {
    let (status, created) = call(
        router,
        "POST",
        "/applications",
        Some(json!({
            "Description": description,
            "RuntimeEnvironment": {"Type": "PROTON", "Version": "20250516"},
            "ExecutablePath": "game.exe",
            "ApplicationSourceUri": source_uri,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {description:?}: expected CreateApplication 201, got {status} {created}"
    );
    let id = text(&created, "/Id", description);
    application_in_ready_status(router, &id, description).await;
    id
}

/// Create a stream group holding `capacity` streams in this Region and wait until it and
/// its location are `ACTIVE`, answering its id.
pub(crate) async fn active_group(
    router: &MultiServiceRouter,
    description: &str,
    application: &str,
    capacity: i64,
) -> String {
    let (status, created) = call(
        router,
        "POST",
        "/streamgroups",
        Some(json!({
            "Description": description,
            "StreamClass": "gen5n_ultra",
            "DefaultApplicationIdentifier": application,
            "LocationConfigurations": [
                {"LocationName": REGION, "AlwaysOnCapacity": capacity}
            ],
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {description:?}: expected CreateStreamGroup 201, got {status} {created}"
    );
    let id = text(&created, "/Id", description);
    stream_group_fully_active(router, &id, description).await;
    id
}

/// Start one stream session in `group` with `signal_request` and wait until the clock has
/// settled it in `expected_status`, answering its id and ARN.
pub(crate) async fn session_in_status(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    application: &str,
    signal_request: &str,
    expected_status: &str,
) -> (String, String) {
    let (status, session) = call(
        router,
        "POST",
        &format!("/streamgroups/{group}/streamsessions"),
        Some(json!({
            "Protocol": "WebRTC",
            "SignalRequest": signal_request,
            "ApplicationIdentifier": application,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected StartStreamSession 201, got {status} {session}"
    );
    let arn = text(&session, "/Arn", case);
    let id = arn
        .rsplit('/')
        .next()
        .expect("a stream session ARN ends in the session id")
        .to_string();
    poll_until(
        router,
        &format!("/streamgroups/{group}/streamsessions/{id}"),
        case,
        |body| body["Status"] == json!(expected_status),
    )
    .await;
    (id, arn)
}

/// Terminate `session` and wait until the clock has made it `TERMINATED`.
pub(crate) async fn terminated_session(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    session: &str,
) {
    let (status, body) = call(
        router,
        "DELETE",
        &format!("/streamgroups/{group}/streamsessions/{session}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "case {case:?}: expected TerminateStreamSession 204, got {status} {body}"
    );
    poll_until(
        router,
        &format!("/streamgroups/{group}/streamsessions/{session}"),
        case,
        |body| body["Status"] == json!("TERMINATED"),
    )
    .await;
}

/// `GET /streamgroups/<group>/streamsessions` with `parameters` as its query string,
/// answering the status, the wire error code and the parsed body.
async fn list(
    router: &MultiServiceRouter,
    group: &str,
    parameters: &[String],
) -> (u16, String, Value) {
    let query = match parameters.is_empty() {
        true => String::new(),
        false => format!("?{}", parameters.join("&")),
    };
    let (status, headers, body) = call_with_headers(
        router,
        "GET",
        &format!("/streamgroups/{}/streamsessions{query}", as_label(group)),
        None,
    )
    .await;
    let code = headers.get("x-amzn-errortype").cloned().unwrap_or_default();
    (status, code, body)
}

/// Follow `NextToken` from the first page to the last and answer the ARNs of every
/// session listed along the way, sorted — so a session served twice is visible as a
/// duplicate rather than hidden by a set.
///
/// Asserts on the way that no page holds more than the `MaxResults` the walk asked for.
async fn walk(
    router: &MultiServiceRouter,
    group: &str,
    page_size: Option<i64>,
    filter: &[String],
    case: &str,
) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..PAGE_LIMIT {
        let mut parameters: Vec<String> = filter.to_vec();
        if let Some(size) = page_size {
            parameters.push(format!("MaxResults={size}"));
        }
        if let Some(carried) = &token {
            parameters.push(format!("NextToken={carried}"));
        }
        let (status, code, body) = list(router, group, &parameters).await;
        assert_eq!(
            (status, code.as_str()),
            (200, ""),
            "case {case:?}: expected page {page} of the walk to be served, got {status} \
             {code:?} {body}"
        );
        let items = body["Items"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: Items is not a list in {body}"));
        if let Some(size) = page_size {
            assert!(
                i64::try_from(items.len()).unwrap_or(i64::MAX) <= size,
                "case {case:?}: a page holds at most MaxResults={size} sessions, got {} in \
                 {body}",
                items.len()
            );
        }
        seen.extend(items.iter().map(|item| text(item, "/Arn", case)));
        match body["NextToken"].as_str() {
            Some(next) => token = Some(next.to_string()),
            None => {
                seen.sort();
                return seen;
            }
        }
    }
    panic!("case {case:?}: the walk did not reach a last page within {PAGE_LIMIT} pages")
}

/// RULE: every stream session the group hosts is listed exactly once, whatever page size
/// the walk asks for, and the last page carries no token.
#[tokio::test]
async fn every_hosted_stream_session_is_paged_exactly_once() {
    let router = emulator();
    let application = ready_application(&router, "listing-pages", UNSTAGED_SOURCE_URI).await;
    let hosted = 3_i64;
    let group = active_group(&router, "listing-pages-group", &application, hosted).await;

    let mut started: Vec<String> = Vec::new();
    for ordinal in 0..hosted {
        let case = format!("session {ordinal}");
        let (_, arn) =
            session_in_status(&router, &case, &group, &application, OFFER, "ACTIVE").await;
        started.push(arn);
    }
    started.sort();

    // The rows differ along the page size: one session per page, a page that splits the
    // set unevenly, exactly as many as are hosted, the modelled maximum, and no
    // `MaxResults` at all — which asks for the documented default of 25.
    let rows: [(&str, Option<i64>); 5] = [
        ("one session per page", Some(1)),
        ("two sessions per page", Some(2)),
        ("as many per page as are hosted", Some(3)),
        ("the modelled maximum page", Some(100)),
        ("no MaxResults at all", None),
    ];
    for (case, page_size) in rows {
        let walked = walk(&router, &group, page_size, &[], case).await;
        assert_eq!(
            walked, started,
            "case {case:?}: expected every hosted session exactly once ({started:?}), got \
             {walked:?}"
        );
    }

    // A single page over the whole set ends the walk itself: no token is owed while
    // nothing is left to serve.
    let (status, code, body) = list(&router, &group, &[]).await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "case \"the whole set in one page\": expected 200, got {status} {code:?} {body}"
    );
    assert!(
        body["NextToken"].is_null(),
        "case \"the whole set in one page\": the last page carries no NextToken, got {body}"
    );

    // The summary of a listed session is the record `GetStreamSession` reports, so a
    // listing and a read never disagree.
    let case = "a listed summary against the session read";
    let session_id = started[0]
        .rsplit('/')
        .next()
        .expect("a stream session ARN ends in the session id")
        .to_string();
    let (status, read) = call(
        &router,
        "GET",
        &format!("/streamgroups/{group}/streamsessions/{session_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetStreamSession 200, got {status} {read}"
    );
    let listed = body["Items"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item["Arn"] == json!(started[0]))
                .cloned()
        })
        .unwrap_or_else(|| panic!("case {case:?}: {} is not listed in {body}", started[0]));
    for member in [
        "Arn",
        "Status",
        "Protocol",
        "Location",
        "ApplicationArn",
        "CreatedAt",
        "LastUpdatedAt",
    ] {
        assert_eq!(
            listed[member], read[member],
            "case {case:?}: expected {member} to match the session read ({}), got {}",
            read[member], listed[member]
        );
    }
    assert_eq!(
        listed["Location"],
        json!(REGION),
        "case {case:?}: a session is listed with the location that hosts it, got {listed}"
    );
    assert_eq!(
        listed["ApplicationArn"],
        json!(format!(
            "arn:aws:gameliftstreams:{REGION}:{ACCOUNT}:application/{application}"
        )),
        "case {case:?}: a session is listed with the ARN of the application it streams, got \
         {listed}"
    );
    assert!(
        listed["ExportFilesMetadata"].is_null(),
        "case {case:?}: a session whose files nobody exported carries no \
         ExportFilesMetadata, got {listed}"
    );
}

/// RULE: `Status` selects exactly the sessions currently in that status, so a session
/// that moves status moves between the filters that select it.
#[tokio::test]
async fn the_status_filter_selects_the_sessions_in_that_status() {
    let router = emulator();
    let application = ready_application(&router, "listing-status", UNSTAGED_SOURCE_URI).await;
    let group = active_group(&router, "listing-status-group", &application, 3).await;

    let (_, active) =
        session_in_status(&router, "an active session", &group, &application, OFFER, "ACTIVE").await;
    let (_, errored) = session_in_status(
        &router,
        "a session whose placement failed",
        &group,
        &application,
        NOT_AN_OFFER,
        "ERROR",
    )
    .await;
    let (terminated_id, terminated) = session_in_status(
        &router,
        "a session to terminate",
        &group,
        &application,
        OFFER,
        "ACTIVE",
    )
    .await;

    // Before the termination, the session that is about to stop is selected by the
    // ACTIVE filter and by no other.
    let mut placed = vec![active.clone(), terminated.clone()];
    placed.sort();
    let walked = walk(&router, &group, Some(1), &["Status=ACTIVE".to_string()], "two active sessions")
        .await;
    assert_eq!(
        walked, placed,
        "case \"two active sessions\": expected both placed sessions ({placed:?}), got {walked:?}"
    );

    terminated_session(&router, "the terminated session", &group, &terminated_id).await;

    // One row per value the model's `StreamSessionStatus` declares, each naming the
    // sessions that hold it: the two statuses the clock has settled these sessions in,
    // the status the stopped one moved to, and every other value — including the two
    // transient ones, which no settled session holds.
    for status in SESSION_STATUSES {
        let expected: Vec<String> = match status {
            "ACTIVE" => vec![active.clone()],
            "ERROR" => vec![errored.clone()],
            "TERMINATED" => vec![terminated.clone()],
            _ => Vec::new(),
        };
        let case = format!("Status={status}");
        let walked = walk(
            &router,
            &group,
            Some(1),
            &[format!("Status={status}")],
            &case,
        )
        .await;
        assert_eq!(
            walked, expected,
            "case {case:?}: expected {expected:?}, got {walked:?}"
        );
    }

    // Unfiltered, the group still hosts all three: a filter narrows the answer, it does
    // not change the store.
    let mut all = vec![active, errored, terminated];
    all.sort();
    let walked = walk(&router, &group, Some(2), &[], "no Status filter").await;
    assert_eq!(
        walked, all,
        "case \"no Status filter\": expected every hosted session ({all:?}), got {walked:?}"
    );
}

/// RULE: a `NextToken` is a position inside ONE operation's ordered set, so a value this
/// operation never issued is refused and a genuine one keeps working.
#[tokio::test]
async fn a_next_token_this_operation_did_not_issue_is_refused() {
    let router = emulator();
    let application = ready_application(&router, "listing-tokens", UNSTAGED_SOURCE_URI).await;
    // A second application, so another paginated read of this service issues a token of
    // its own for the foreign-token row below.
    let _second = ready_application(&router, "listing-tokens-other", UNSTAGED_SOURCE_URI).await;
    let group = active_group(&router, "listing-tokens-group", &application, 2).await;
    let (first_id, _) =
        session_in_status(&router, "the first session", &group, &application, OFFER, "ACTIVE").await;
    session_in_status(&router, "the second session", &group, &application, OFFER, "ACTIVE").await;

    // The token the operation itself issued for a page that left something to serve.
    let (status, code, page) = list(&router, &group, &["MaxResults=1".to_string()]).await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "the first page of two sessions must be served, got {status} {code:?} {page}"
    );
    let issued = page["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a page that leaves a session to serve carries a NextToken: {page}"))
        .to_string();

    // A token from another paginated read of the same service, which resumes a
    // different ordered set.
    let (status, applications) = call(&router, "GET", "/applications?MaxResults=1", None).await;
    assert_eq!(
        status, 200,
        "ListApplications must serve a first page of two applications, got {status} \
         {applications}"
    );
    let foreign = applications["NextToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("a first page of two applications carries a NextToken: {applications}")
        })
        .to_string();
    assert_ne!(
        foreign, issued,
        "two paginated reads must not issue one token: {foreign} and {issued}"
    );

    // The rows differ along the FORM of the value a client might send: a made-up word, a
    // bare resource id of each kind this service mints, an opaque-looking string, and a
    // token another paginated read issued and still honours. One row is hex, the form the
    // issued token itself takes, so the refusal is about what the envelope SAYS and not
    // about the characters it is made of.
    let rows: [(&str, String); 6] = [
        ("a made-up word", "not-a-token".to_string()),
        ("the id of a session in this very page", first_id.clone()),
        ("the id of the stream group itself", group.clone()),
        (
            "an opaque-looking value nobody issued",
            "bm90LWEtdG9rZW4tdGhpcy1zZXJ2aWNlLWlzc3VlZA==".to_string(),
        ),
        (
            "a hex value nobody issued",
            "6e6f742d612d746f6b656e2d656974686572".to_string(),
        ),
        ("a token of another paginated read", foreign),
    ];
    for (case, token) in rows {
        let (status, code, refusal) = list(
            &router,
            &group,
            &["MaxResults=1".to_string(), format!("NextToken={token}")],
        )
        .await;
        assert_eq!(
            (status, code.as_str()),
            (400, "ValidationException"),
            "case {case:?} ({token:?}): expected a 400 ValidationException, got {status} \
             {code:?} {refusal}"
        );
        let message = text(&refusal, "/Message", case);
        assert!(
            message.starts_with(UNISSUED_TOKEN),
            "case {case:?}: expected a message opening {UNISSUED_TOKEN:?}, got {message:?}"
        );
        assert!(
            refusal["Items"].is_null() && refusal["NextToken"].is_null(),
            "case {case:?}: a refusal serves no page, got {refusal}"
        );
    }

    // The genuine token still resumes the walk after those refusals.
    let (status, code, resumed) = list(
        &router,
        &group,
        &["MaxResults=1".to_string(), format!("NextToken={issued}")],
    )
    .await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "the token this operation issued must still resume the walk, got {status} {code:?} \
         {resumed}"
    );
    let served = resumed["Items"]
        .as_array()
        .map(|items| items.len())
        .unwrap_or_default();
    assert_eq!(
        served, 1,
        "the second page of two sessions holds the remaining session, got {resumed}"
    );
    assert!(
        resumed["NextToken"].is_null(),
        "the second page of two sessions ends the walk, got {resumed}"
    );
}

/// RULE: the stream group is the resource this read addresses — an identifier naming no
/// stream group ARN is a bad value (400), and one naming an ARN the store holds no stream
/// group for is a miss (404).
#[tokio::test]
async fn a_listing_of_a_stream_group_the_store_does_not_hold_is_refused() {
    let router = emulator();
    let application = ready_application(&router, "listing-misses", UNSTAGED_SOURCE_URI).await;
    let group = active_group(&router, "listing-misses-group", &application, 1).await;

    // The rows differ along WHY the identifier names no stream group of this store: a
    // well-formed id nothing was created under, the same as an ARN, and an ARN of
    // another resource type this service does hold a resource of.
    let absent_arn = format!("arn:aws:gameliftstreams:{REGION}:{ACCOUNT}:streamgroup/sg-9ZZ9ZZ9ZZ");
    let application_arn =
        format!("arn:aws:gameliftstreams:{REGION}:{ACCOUNT}:application/{application}");
    let rows: [(&str, String, u16, &str); 3] = [
        (
            "a stream group id nothing was created under",
            "sg-9ZZ9ZZ9ZZ".to_string(),
            404,
            "ResourceNotFoundException",
        ),
        (
            "that same stream group, by ARN",
            absent_arn.clone(),
            404,
            "ResourceNotFoundException",
        ),
        (
            "an application ARN where a stream group belongs",
            application_arn,
            400,
            "ValidationException",
        ),
    ];
    for (case, identifier, expected_status, expected_code) in rows {
        let (status, code, refusal) = list(&router, &identifier, &[]).await;
        assert_eq!(
            (status, code.as_str()),
            (expected_status, expected_code),
            "case {case:?} ({identifier}): expected {expected_status} {expected_code}, got \
             {status} {code:?} {refusal}"
        );
        assert!(
            refusal["Items"].is_null(),
            "case {case:?}: a refusal serves no page, got {refusal}"
        );
    }

    // The miss names the ARN the identifier resolves to, whichever form the request sent.
    for (case, identifier) in [
        ("a bare id", "sg-9ZZ9ZZ9ZZ".to_string()),
        ("an ARN", absent_arn.clone()),
    ] {
        let (_, _, refusal) = list(&router, &identifier, &[]).await;
        let message = text(&refusal, "/Message", case);
        assert!(
            message.contains(&absent_arn),
            "case {case:?}: expected a message naming {absent_arn}, got {message:?}"
        );
    }

    // The group that IS held still serves its own (empty) listing, so the refusals above
    // are about the identifier and not about the operation.
    let (status, code, body) = list(&router, &group, &[]).await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "a stream group hosting nothing must serve an empty page, got {status} {code:?} {body}"
    );
    assert_eq!(
        body["Items"],
        json!([]),
        "a stream group hosting nothing lists no session, got {body}"
    );
}

/// RULE: `ExportFilesStatus` selects exactly the sessions whose exported files are in
/// that status, and a session whose files nobody exported is selected by none of them.
#[tokio::test]
async fn the_export_files_status_filter_selects_the_sessions_whose_export_is_in_that_status() {
    let router = emulator_with_staged_content().await;
    let created = s3(&router)
        .create_bucket()
        .bucket(EXPORTS)
        .create_bucket_configuration(
            ::aws_sdk_s3::types::CreateBucketConfiguration::builder()
                .location_constraint(::aws_sdk_s3::types::BucketLocationConstraint::from(REGION))
                .build(),
        )
        .send()
        .await;
    assert!(
        created.is_ok(),
        "Amazon S3 must create the export bucket {EXPORTS}, got {created:?}"
    );
    let application = ready_application(&router, "listing-exports", &staged_source_uri()).await;
    let group = active_group(&router, "listing-exports-group", &application, 3).await;

    let (stored_id, stored) = session_in_status(
        &router,
        "a session whose files are stored",
        &group,
        &application,
        OFFER,
        "ACTIVE",
    )
    .await;
    let (refused_id, refused) = session_in_status(
        &router,
        "a session whose export the store refuses",
        &group,
        &application,
        OFFER,
        "ACTIVE",
    )
    .await;
    let (_, never) = session_in_status(
        &router,
        "a session nobody exported",
        &group,
        &application,
        OFFER,
        "ACTIVE",
    )
    .await;

    // One export the object store takes, and one it will not: the two statuses an export
    // settles in.
    for (case, session, output_uri) in [
        (
            "an export the store takes",
            &stored_id,
            format!("s3://{EXPORTS}/stored.zip"),
        ),
        (
            "an export the store refuses",
            &refused_id,
            format!("s3://{NO_SUCH_BUCKET}/refused.zip"),
        ),
    ] {
        let (status, headers, body) = call_with_headers(
            &router,
            "PUT",
            &format!("/streamgroups/{group}/streamsessions/{session}/exportfiles"),
            Some(json!({"OutputUri": output_uri})),
        )
        .await;
        let code = headers.get("x-amzn-errortype").cloned().unwrap_or_default();
        assert_eq!(
            (status, code.as_str()),
            (200, ""),
            "case {case:?}: expected ExportStreamSessionFiles 200, got {status} {code:?} {body}"
        );
    }

    // Wait for the CONDITION each export settles in, read through the session itself.
    for (case, session, settled) in [
        ("an export the store takes", &stored_id, "SUCCEEDED"),
        ("an export the store refuses", &refused_id, "FAILED"),
    ] {
        poll_until(
            &router,
            &format!("/streamgroups/{group}/streamsessions/{session}"),
            case,
            |body| body["ExportFilesMetadata"]["Status"] == json!(settled),
        )
        .await;
    }

    // One row per value the model's `ExportFilesStatus` declares. `PENDING` is the
    // status an upload holds only until the clock makes its completion due, so no
    // settled export holds it and its row is the empty set.
    for status in EXPORT_FILES_STATUSES {
        let expected: Vec<String> = match status {
            "SUCCEEDED" => vec![stored.clone()],
            "FAILED" => vec![refused.clone()],
            _ => Vec::new(),
        };
        let case = format!("ExportFilesStatus={status}");
        let walked = walk(
            &router,
            &group,
            Some(1),
            &[format!("ExportFilesStatus={status}")],
            &case,
        )
        .await;
        assert_eq!(
            walked, expected,
            "case {case:?}: expected {expected:?}, got {walked:?}"
        );
    }

    // Unfiltered, the session nobody exported is listed beside the two that were: the
    // filter selects on the export, and an absent export matches no value of it.
    let mut all = vec![stored.clone(), refused.clone(), never.clone()];
    all.sort();
    let walked = walk(&router, &group, Some(2), &[], "no ExportFilesStatus filter").await;
    assert_eq!(
        walked, all,
        "case \"no ExportFilesStatus filter\": expected every hosted session ({all:?}), got \
         {walked:?}"
    );

    // The two filters narrow TOGETHER: the stored export's session is also ACTIVE, and
    // the one that is not in that status is selected by neither pair.
    let case = "Status and ExportFilesStatus together";
    let walked = walk(
        &router,
        &group,
        Some(1),
        &[
            "Status=ACTIVE".to_string(),
            "ExportFilesStatus=SUCCEEDED".to_string(),
        ],
        case,
    )
    .await;
    assert_eq!(
        walked,
        vec![stored.clone()],
        "case {case:?}: expected only the stored export's active session, got {walked:?}"
    );
    let walked = walk(
        &router,
        &group,
        Some(1),
        &[
            "Status=TERMINATED".to_string(),
            "ExportFilesStatus=SUCCEEDED".to_string(),
        ],
        "a status no exported session holds",
    )
    .await;
    assert!(
        walked.is_empty(),
        "case \"a status no exported session holds\": expected no session, got {walked:?}"
    );
}
