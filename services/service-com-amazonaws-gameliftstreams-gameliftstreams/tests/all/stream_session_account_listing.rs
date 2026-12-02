// SPDX-License-Identifier: CC0-1.0

//! `ListStreamSessionsByAccount`: every stream session the ACCOUNT holds, paged.
//!
//! The rules under test, from the operation's documentation and this service's Smithy
//! model (`smithy_query(query="operation", operation="ListStreamSessionsByAccount")`):
//!
//! * the answer carries the stream sessions of EVERY stream group the account holds —
//!   "stream sessions that this user account has access to", not the sessions of one
//!   named group — each exactly once, in pages of at most `MaxResults` (`@range 1..100`,
//!   "Default value is 25") continued by the `NextToken` this operation itself issues,
//!   and the last page carries no token;
//! * `Status` and `ExportFilesStatus` each narrow the set to the sessions currently in
//!   that status ("You can specify one status in each request to retrieve only sessions
//!   that are currently in that status"), across every group alike;
//! * "In the returned list of stream sessions, the ExportFilesMetadata property only
//!   shows the Status value. To get the OutpurUri and StatusReason values, use
//!   GetStreamSession" — so a listed export carries its status and neither of those two
//!   members, which the full read of the same session does carry;
//! * a `NextToken` names a position inside ONE operation's ordered set, so a value this
//!   operation never issued — a made-up string, a bare resource id, a token another
//!   paginated read issued — is refused with the modelled `ValidationException`
//!   (HTTP 400) instead of being resumed from, and a genuine token keeps working after
//!   that refusal.
//!
//! Every request goes through the same front door a client uses, and every expected set
//! is the set of sessions this suite STARTED through `StartStreamSession` and read back
//! through `GetStreamSession` — so a handler that answered 200 without reading the store
//! fails here. Nothing waits a fixed time: every wait polls for the CONDITION it needs.
//!
//! The resources are staged through the session helpers of the sibling
//! `stream_session_listing` suite, and the status tables are its tables: one copy of each,
//! shared.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::application_read_projection::{
    emulator_with_staged_content, poll_until, s3, staged_source_uri,
};
use super::stream_session_listing::{
    active_group, ready_application, session_in_status, terminated_session, EXPORT_FILES_STATUSES,
    NOT_AN_OFFER, OFFER, PAGE_LIMIT, SESSION_STATUSES, UNISSUED_TOKEN, UNSTAGED_SOURCE_URI,
};
use super::stream_workflow::{call, call_with_headers, emulator, text, REGION};

/// The bucket the exports below are delivered into.
const EXPORTS: &str = "gameliftstreams-account-listing-exports";

/// A bucket this emulator's object store does not hold, so nothing can be uploaded to it.
const NO_SUCH_BUCKET: &str = "gameliftstreams-account-listing-absent";

/// `GET /streamsessions` with `parameters` as its query string, answering the status, the
/// wire error code and the parsed body.
async fn account_list(router: &MultiServiceRouter, parameters: &[String]) -> (u16, String, Value) {
    let query = match parameters.is_empty() {
        true => String::new(),
        false => format!("?{}", parameters.join("&")),
    };
    let (status, headers, body) =
        call_with_headers(router, "GET", &format!("/streamsessions{query}"), None).await;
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
        let (status, code, body) = account_list(router, &parameters).await;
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

/// The ARNs one stream group's own listing reports, sorted.
async fn sessions_of_group(router: &MultiServiceRouter, group: &str, case: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        "GET",
        &format!("/streamgroups/{group}/streamsessions"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ListStreamSessions 200, got {status} {body}"
    );
    let mut arns: Vec<String> = body["Items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: Items is not a list in {body}"))
        .iter()
        .map(|item| text(item, "/Arn", case))
        .collect();
    arns.sort();
    arns
}

/// RULE: every stream session the account holds is listed exactly once, whichever stream
/// group hosts it and whatever page size the walk asks for, and the last page carries no
/// token.
#[tokio::test]
async fn every_stream_session_of_the_account_is_paged_exactly_once() {
    let router = emulator();
    let application = ready_application(&router, "account-pages", UNSTAGED_SOURCE_URI).await;
    // Two stream groups, so a listing that reads one group's sessions only cannot pass:
    // the expected set is the UNION of what the two groups host.
    let first = active_group(&router, "account-pages-first", &application, 2).await;
    let second = active_group(&router, "account-pages-second", &application, 1).await;

    let mut started: Vec<String> = Vec::new();
    for (case, group) in [
        ("the first session of the first group", &first),
        ("the second session of the first group", &first),
        ("the only session of the second group", &second),
    ] {
        let (_, arn) =
            session_in_status(&router, case, group, &application, OFFER, "ACTIVE").await;
        started.push(arn);
    }
    started.sort();

    // The rows differ along the page size: one session per page, a page that splits the
    // set unevenly, exactly as many as the account holds, the modelled maximum, and no
    // `MaxResults` at all — which asks for the documented default of 25.
    let rows: [(&str, Option<i64>); 5] = [
        ("one session per page", Some(1)),
        ("two sessions per page", Some(2)),
        ("as many per page as the account holds", Some(3)),
        ("the modelled maximum page", Some(100)),
        ("no MaxResults at all", None),
    ];
    for (case, page_size) in rows {
        let walked = walk(&router, page_size, &[], case).await;
        assert_eq!(
            walked, started,
            "case {case:?}: expected every session of the account exactly once \
             ({started:?}), got {walked:?}"
        );
    }

    // The account-wide answer is the union of the two groups' own listings, and each
    // group's listing is a strict part of it: this read is scoped to the account.
    let of_first = sessions_of_group(&router, &first, "the first group's own listing").await;
    let of_second = sessions_of_group(&router, &second, "the second group's own listing").await;
    assert_eq!(
        (of_first.len(), of_second.len()),
        (2, 1),
        "the two groups must host the sessions this suite started, got {of_first:?} and \
         {of_second:?}"
    );
    let mut union = of_first.clone();
    union.extend(of_second);
    union.sort();
    assert_eq!(
        union, started,
        "the account-wide listing must be the union of the groups' listings ({started:?}), \
         got {union:?}"
    );

    // A single page over the whole set ends the walk itself: no token is owed while
    // nothing is left to serve.
    let (status, code, body) = account_list(&router, &[]).await;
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
    let hosting = match of_first.contains(&started[0]) {
        true => &first,
        false => &second,
    };
    let (status, read) = call(
        &router,
        "GET",
        &format!("/streamgroups/{hosting}/streamsessions/{session_id}"),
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
    assert!(
        listed["ExportFilesMetadata"].is_null(),
        "case {case:?}: a session whose files nobody exported carries no \
         ExportFilesMetadata, got {listed}"
    );
}

/// RULE: `Status` selects exactly the sessions currently in that status, wherever they are
/// hosted, so a session that moves status moves between the filters that select it.
#[tokio::test]
async fn the_status_filter_selects_the_accounts_sessions_in_that_status() {
    let router = emulator();
    let application = ready_application(&router, "account-status", UNSTAGED_SOURCE_URI).await;
    let first = active_group(&router, "account-status-first", &application, 2).await;
    let second = active_group(&router, "account-status-second", &application, 1).await;

    let (_, active) = session_in_status(
        &router,
        "an active session",
        &first,
        &application,
        OFFER,
        "ACTIVE",
    )
    .await;
    let (stopping_id, terminated) = session_in_status(
        &router,
        "a session to terminate",
        &first,
        &application,
        OFFER,
        "ACTIVE",
    )
    .await;
    // In the OTHER group, so the filter is seen to reach across groups.
    let (_, errored) = session_in_status(
        &router,
        "a session whose placement failed",
        &second,
        &application,
        NOT_AN_OFFER,
        "ERROR",
    )
    .await;

    // Before the termination, both placed sessions are selected by the ACTIVE filter and
    // by no other.
    let mut placed = vec![active.clone(), terminated.clone()];
    placed.sort();
    let walked = walk(
        &router,
        Some(1),
        &["Status=ACTIVE".to_string()],
        "two active sessions",
    )
    .await;
    assert_eq!(
        walked, placed,
        "case \"two active sessions\": expected both placed sessions ({placed:?}), got \
         {walked:?}"
    );

    terminated_session(&router, "the terminated session", &first, &stopping_id).await;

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
        let walked = walk(&router, Some(1), &[format!("Status={status}")], &case).await;
        assert_eq!(
            walked, expected,
            "case {case:?}: expected {expected:?}, got {walked:?}"
        );
    }

    // Unfiltered, the account still holds all three: a filter narrows the answer, it does
    // not change the store.
    let mut all = vec![active, errored, terminated];
    all.sort();
    let walked = walk(&router, Some(2), &[], "no Status filter").await;
    assert_eq!(
        walked, all,
        "case \"no Status filter\": expected every session of the account ({all:?}), got \
         {walked:?}"
    );
}

/// RULE: a `NextToken` is a position inside ONE operation's ordered set, so a value this
/// operation never issued is refused and a genuine one keeps working.
#[tokio::test]
async fn a_next_token_this_operation_did_not_issue_is_refused() {
    let router = emulator();
    let application = ready_application(&router, "account-tokens", UNSTAGED_SOURCE_URI).await;
    // A second application, so `ListApplications` issues a token of its own for one of
    // the foreign-token rows below.
    let _second = ready_application(&router, "account-tokens-other", UNSTAGED_SOURCE_URI).await;
    let group = active_group(&router, "account-tokens-group", &application, 2).await;
    let (first_id, _) = session_in_status(
        &router,
        "the first session",
        &group,
        &application,
        OFFER,
        "ACTIVE",
    )
    .await;
    session_in_status(
        &router,
        "the second session",
        &group,
        &application,
        OFFER,
        "ACTIVE",
    )
    .await;

    // The token this operation itself issued for a page that left something to serve.
    let (status, code, page) = account_list(&router, &["MaxResults=1".to_string()]).await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "the first page of two sessions must be served, got {status} {code:?} {page}"
    );
    let issued = page["NextToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("a page that leaves a session to serve carries a NextToken: {page}")
        })
        .to_string();

    // A token from the stream group's OWN listing of the very same sessions: the same
    // records, a different ordered set, so its position does not carry over.
    let (status, group_page) = call(
        &router,
        "GET",
        &format!("/streamgroups/{group}/streamsessions?MaxResults=1"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "ListStreamSessions must serve a first page of two sessions, got {status} {group_page}"
    );
    let of_group = group_page["NextToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("a first page of two hosted sessions carries a NextToken: {group_page}")
        })
        .to_string();

    // And a token from another paginated read of this service altogether.
    let (status, applications) = call(&router, "GET", "/applications?MaxResults=1", None).await;
    assert_eq!(
        status, 200,
        "ListApplications must serve a first page of two applications, got {status} \
         {applications}"
    );
    let of_applications = applications["NextToken"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("a first page of two applications carries a NextToken: {applications}")
        })
        .to_string();
    assert!(
        of_group != issued && of_applications != issued,
        "no two paginated reads may issue one token: {of_group}, {of_applications} and \
         {issued}"
    );

    // The rows differ along the FORM of the value a client might send: a made-up word, a
    // bare resource id of each kind this service mints, an opaque-looking string, and the
    // tokens two OTHER paginated reads issued and still honour. One row is hex, the form
    // the issued token itself takes, so the refusal is about what the envelope SAYS and
    // not about the characters it is made of.
    let rows: [(&str, String); 7] = [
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
        ("a token of the group's own listing", of_group),
        ("a token of another paginated read", of_applications),
    ];
    for (case, token) in rows {
        let (status, code, refusal) = account_list(
            &router,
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
    let (status, code, resumed) = account_list(
        &router,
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

/// RULE: `ExportFilesStatus` selects exactly the sessions whose exported files are in that
/// status, and the `ExportFilesMetadata` of a session listed here shows the status alone —
/// the `OutputUri` and the `StatusReason` are what `GetStreamSession` is for.
#[tokio::test]
async fn an_account_listing_reports_an_export_by_its_status_alone() {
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
    let application = ready_application(&router, "account-exports", &staged_source_uri()).await;
    let first = active_group(&router, "account-exports-first", &application, 1).await;
    let second = active_group(&router, "account-exports-second", &application, 2).await;

    // The two sessions whose files are exported are hosted by DIFFERENT groups, so the
    // filter is seen to reach across the account.
    let (stored_id, stored) = session_in_status(
        &router,
        "a session whose files are stored",
        &first,
        &application,
        OFFER,
        "ACTIVE",
    )
    .await;
    let (refused_id, refused) = session_in_status(
        &router,
        "a session whose export the store refuses",
        &second,
        &application,
        OFFER,
        "ACTIVE",
    )
    .await;
    let (_, never) = session_in_status(
        &router,
        "a session nobody exported",
        &second,
        &application,
        OFFER,
        "ACTIVE",
    )
    .await;

    // One export the object store takes, and one it will not: the two statuses an export
    // settles in.
    for (case, group, session, output_uri) in [
        (
            "an export the store takes",
            &first,
            &stored_id,
            format!("s3://{EXPORTS}/stored.zip"),
        ),
        (
            "an export the store refuses",
            &second,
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

    // Wait for the CONDITION each export settles in, read through the session itself, and
    // keep the full read to compare the listing against.
    let mut reads: Vec<(&str, Value)> = Vec::new();
    for (case, group, session, settled) in [
        ("an export the store takes", &first, &stored_id, "SUCCEEDED"),
        (
            "an export the store refuses",
            &second,
            &refused_id,
            "FAILED",
        ),
    ] {
        let read = poll_until(
            &router,
            &format!("/streamgroups/{group}/streamsessions/{session}"),
            case,
            |body| body["ExportFilesMetadata"]["Status"] == json!(settled),
        )
        .await;
        reads.push((case, read));
    }

    // One row per value the model's `ExportFilesStatus` declares. `PENDING` is the status
    // an upload holds only until the clock makes its completion due, so no settled export
    // holds it and its row is the empty set.
    for status in EXPORT_FILES_STATUSES {
        let expected: Vec<String> = match status {
            "SUCCEEDED" => vec![stored.clone()],
            "FAILED" => vec![refused.clone()],
            _ => Vec::new(),
        };
        let case = format!("ExportFilesStatus={status}");
        let walked = walk(
            &router,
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
    let walked = walk(&router, Some(2), &[], "no ExportFilesStatus filter").await;
    assert_eq!(
        walked, all,
        "case \"no ExportFilesStatus filter\": expected every session of the account \
         ({all:?}), got {walked:?}"
    );

    // What a listed export reports: its `Status`, and neither of the two members the full
    // read of the same session carries.
    let (status, code, body) = account_list(&router, &[]).await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "the whole set must be served in one page, got {status} {code:?} {body}"
    );
    for (case, read) in &reads {
        let arn = text(read, "/Arn", case);
        let listed = body["Items"]
            .as_array()
            .and_then(|items| items.iter().find(|item| item["Arn"] == json!(arn)).cloned())
            .unwrap_or_else(|| panic!("case {case:?}: {arn} is not listed in {body}"));
        assert_eq!(
            listed["ExportFilesMetadata"]["Status"], read["ExportFilesMetadata"]["Status"],
            "case {case:?}: a listed export carries the status the session reports ({}), got \
             {listed}",
            read["ExportFilesMetadata"]["Status"]
        );
        assert!(
            listed["ExportFilesMetadata"]["OutputUri"].is_null(),
            "case {case:?}: a listed export shows the Status value alone, got {listed}"
        );
        assert!(
            listed["ExportFilesMetadata"]["StatusReason"].is_null(),
            "case {case:?}: a listed export shows the Status value alone, got {listed}"
        );
        assert!(
            read["ExportFilesMetadata"]["OutputUri"].is_string(),
            "case {case:?}: the full read is where the OutputUri comes from, got {read}"
        );
    }

    // The FAILED export is the one that carries a reason, and the full read is where it
    // comes from: the listing withholds it.
    let (case, failed_read) = reads
        .iter()
        .find(|(_, read)| read["ExportFilesMetadata"]["Status"] == json!("FAILED"))
        .expect("one of the two exports settled FAILED");
    assert!(
        failed_read["ExportFilesMetadata"]["StatusReason"].is_string(),
        "case {case:?}: a FAILED export reports its reason through GetStreamSession, got \
         {failed_read}"
    );
}
