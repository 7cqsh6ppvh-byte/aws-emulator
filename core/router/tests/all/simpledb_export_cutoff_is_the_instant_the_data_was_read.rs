// SPDX-License-Identifier: CC0-1.0

//! What the `exportDataCutoffTime` a finished SimpleDBv2 export publishes says about the
//! bytes that export left in the caller's bucket.
//!
//! RULE: the cutoff an export publishes is the instant its data was CAPTURED — the instant
//! the service read the exported domain's items into the objects it writes — so every item
//! the domain held before that instant is in those objects, and an item written afterwards
//! is outside what the member promises ("All data inserted or modified before this time
//! will be present in the exported data",
//! `smithy_query(query="doc",shape="GetExportResponse",member="exportDataCutoffTime")`).
//! A cutoff taken from any later instant of the lifecycle would promise a client items the
//! written bytes cannot hold, because nothing re-reads the domain after the capture.
//!
//! Each row drives two exports of ONE domain: the first is started before a batch of items
//! is written, the second after it. Every instant compared is one the service published —
//! a `requestedAt` or a cutoff — so no case depends on how fast the host runs: the second
//! start is received after the first start had already answered, which bounds the first
//! export's capture instant from above, and its own `requestedAt` is after those items were
//! written, which bounds the second export's capture instant from below. The written bytes
//! are then read back out of the bucket and have to agree: the first export carries the
//! items that existed at its capture and not the later ones, and the second carries both.
//!
//! The rows differ along what the rule generalises over: how many items exist at the first
//! capture (none upwards), how many are written between the two captures, and the
//! `s3KeyPrefix` the starts name. The write goes through the in-process callback into this
//! emulator's own object store, so these assertions need the assembled emulator; the halves
//! of the rule that need no object store are pinned by the service crate's own
//! `tests/all/export_data_cutoff_time.rs`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::simpledb_domain_export_writes_its_items_to_s3::{
    emulator, given_bucket, listed_keys, poll_until_terminal, s3, sdb, simpledbv2, BUCKET,
};
use crate::simpledb_export_artifacts_are_located_by_listing::{
    export_id_of, key_space, MANIFEST_FILE,
};

/// How long a case polls an export for the status move the clock owes before it concludes
/// the lifecycle is stuck: generous next to the spans the service publishes for it, room
/// for a slow machine rather than a bound on how fast the host runs.
const POLL_BUDGET: Duration = Duration::from_secs(45);

/// How long a case waits between two reads of an export while it polls it.
const POLL_STEP: Duration = Duration::from_millis(50);

/// One row: the case, the domain both exports are taken of, how many items it holds at the
/// first capture, how many are written between the two captures, and the prefix the starts
/// name.
struct Row {
    case: &'static str,
    domain: &'static str,
    items_at_first_capture: usize,
    items_between_captures: usize,
    prefix: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one item at the first capture, one written between the two",
            domain: "cutoff-one-then-one",
            items_at_first_capture: 1,
            items_between_captures: 1,
            prefix: Some("exports/"),
        },
        Row {
            case: "a domain nothing was written to yet, two written between the captures",
            domain: "cutoff-empty-then-two",
            items_at_first_capture: 0,
            items_between_captures: 2,
            prefix: None,
        },
        Row {
            case: "three items at the first capture, two written between the two",
            domain: "cutoff-three-then-two",
            items_at_first_capture: 3,
            items_between_captures: 2,
            prefix: Some("dumps/2026/q1/"),
        },
    ]
}

/// A timestamp member of a response document, as a client reads it off the wire.
fn instant(document: &Value, name: &str, case: &str) -> f64 {
    document
        .get(name)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {name} timestamp, got {document:?}"))
}

/// Create `domain` over the 2009-04-15 `CreateDomain` this same endpoint serves.
async fn given_domain(router: &MultiServiceRouter, case: &str, domain: &str) {
    let (status, body) = sdb(
        router,
        &[("Action", "CreateDomain"), ("DomainName", domain)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the domain must be created, got {status} with {body}"
    );
}

/// Write `items` items into `domain` over the 2009-04-15 `PutAttributes`, each named from
/// `stem`, and hand back the names written.
async fn write_items(
    router: &MultiServiceRouter,
    case: &str,
    domain: &str,
    stem: &str,
    items: usize,
) -> Vec<String> {
    let mut written = Vec::new();
    for index in 0..items {
        let item = format!("{stem}-{index}");
        let (status, body) = sdb(
            router,
            &[
                ("Action", "PutAttributes"),
                ("DomainName", domain),
                ("ItemName", &item),
                ("Attribute.0.Name", "colour"),
                ("Attribute.0.Value", "blue"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the item {item:?} must be written, got {status} with {body}"
        );
        written.push(item);
    }
    written
}

/// Start an export of `domain` under `prefix` with `client_token`, and hand back the
/// document the start answered.
async fn start(
    router: &MultiServiceRouter,
    case: &str,
    domain: &str,
    prefix: Option<&str>,
    client_token: &str,
) -> Value {
    let mut request = json!({
        "domainName": domain,
        "s3Bucket": BUCKET,
        "clientToken": client_token,
    });
    if let Some(prefix) = prefix {
        request["s3KeyPrefix"] = json!(prefix);
    }
    let (status, accepted) = simpledbv2(router, "StartDomainExport", &request).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the export must be accepted, got {status} with {accepted:?}"
    );
    accepted
}

/// Read `export_arn` until it reports a status other than `PENDING`.
///
/// Waits for the CONDITION, never for a fixed time: what the case needs is that the first
/// status move the clock owes has happened, so that the start below is received well after
/// the start whose data was already captured.
async fn poll_past_pending(router: &MultiServiceRouter, case: &str, export_arn: &str) {
    let started = Instant::now();
    loop {
        let (status, document) =
            simpledbv2(router, "GetExport", &json!({ "exportArn": export_arn })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the export must stay readable while it is polled, got {status} \
             with {document:?}"
        );
        let reported = document
            .get("exportStatus")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if reported != "PENDING" {
            return;
        }
        assert!(
            started.elapsed() < POLL_BUDGET,
            "case {case:?}: the export must leave PENDING inside {POLL_BUDGET:?}, last \
             report {document:?}"
        );
        ::tokio::time::sleep(POLL_STEP).await;
    }
}

/// Every item name the finished export `arn` really wrote into the bucket, read the way a
/// client reads them: list the prefix the start named, parse the manifest file of this
/// export's own key space, and fetch the data objects it names.
async fn exported_item_names(
    router: &MultiServiceRouter,
    case: &str,
    arn: &str,
    domain: &str,
    prefix: Option<&str>,
) -> Vec<String> {
    let space = key_space(prefix, &export_id_of(arn), domain);
    let keys = listed_keys(router, case, prefix.unwrap_or("")).await;
    let manifest_file_key = format!("{space}{MANIFEST_FILE}");
    assert!(
        keys.contains(&manifest_file_key),
        "case {case:?}: the export writes its manifest file at {manifest_file_key:?}, got \
         {keys:?}"
    );
    let (status, listing) = s3(
        router,
        "GET",
        &format!("/{BUCKET}/{manifest_file_key}"),
        &[],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the manifest file must be readable, got {status} with {listing:?}"
    );
    let named: Vec<String> = serde_json::from_str::<Vec<Value>>(&listing)
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the manifest file must be a list: {error}: {listing}")
        })
        .iter()
        .filter_map(|entry| {
            entry
                .get("dataFileS3Key")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    assert!(
        !named.is_empty(),
        "case {case:?}: the manifest file enumerates the export's data objects, got \
         {listing:?}"
    );
    let mut items = Vec::new();
    for key in &named {
        let (status, body) = s3(router, "GET", &format!("/{BUCKET}/{key}"), &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the data object {key:?} must be readable, got {status} with \
             {body:?}"
        );
        let records: Vec<Value> = serde_json::from_str(&body).unwrap_or_else(|error| {
            panic!("case {case:?}: the data object {key:?} is not JSON: {error}: {body}")
        });
        items.extend(
            records
                .iter()
                .filter_map(|record| record.get("itemName").and_then(Value::as_str))
                .map(str::to_string),
        );
    }
    items.sort();
    items
}

/// The finished export `arn`, polled to its terminal status, which has to be `SUCCEEDED`
/// for an export whose data was written.
async fn finished(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let settled = poll_until_terminal(router, case, arn).await;
    assert_eq!(
        settled.get("exportStatus").and_then(Value::as_str),
        Some("SUCCEEDED"),
        "case {case:?}: an export whose data was written reaches SUCCEEDED, got {settled:?}"
    );
    settled
}

#[tokio::test]
async fn an_exports_published_cutoff_is_the_instant_its_written_bytes_were_read() {
    let router = emulator();
    given_bucket(&router).await;

    for row in rows() {
        let case = row.case;
        given_domain(&router, case, row.domain).await;
        let mut early =
            write_items(&router, case, row.domain, "early", row.items_at_first_capture).await;
        early.sort();

        let first = start(
            &router,
            case,
            row.domain,
            row.prefix,
            &format!("{}-first", row.domain),
        )
        .await;
        let first_requested_at = instant(&first, "requestedAt", case);
        let first_arn = first
            .get("exportArn")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case:?}: the start answers an exportArn, got {first:?}")
            })
            .to_string();

        // Looked at until the clock has moved the export on, so everything below happens
        // well after the call that captured its data answered.
        poll_past_pending(&router, case, &first_arn).await;

        // The items that land between the two captures.
        let mut between = write_items(
            &router,
            case,
            row.domain,
            "between",
            row.items_between_captures,
        )
        .await;
        between.sort();

        // The second start: received after the first start answered — so it bounds the
        // first export's capture instant from above — and after the items above were
        // written, so it bounds its own capture instant from below.
        let second = start(
            &router,
            case,
            row.domain,
            row.prefix,
            &format!("{}-second", row.domain),
        )
        .await;
        let second_requested_at = instant(&second, "requestedAt", case);
        let second_arn = second
            .get("exportArn")
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("case {case:?}: the start answers an exportArn, got {second:?}")
            })
            .to_string();

        let first_settled = finished(&router, case, &first_arn).await;
        let first_cutoff = instant(&first_settled, "exportDataCutoffTime", case);
        assert!(
            first_cutoff >= first_requested_at && first_cutoff <= second_requested_at,
            "case {case:?}: the first export's cutoff is the instant its data was read, \
             inside the call that read it; its requestedAt {first_requested_at}, its \
             cutoff {first_cutoff}, the later start received at {second_requested_at}"
        );

        // And the bytes agree with what that cutoff promises: the items that existed at
        // the capture are in them, and the ones written afterwards — which were written
        // before the later start was received, hence after this cutoff — are not.
        let first_written =
            exported_item_names(&router, case, &first_arn, row.domain, row.prefix).await;
        assert_eq!(
            first_written, early,
            "case {case:?}: every item the domain held before the published cutoff \
             {first_cutoff} must be in the export's data, and nothing written after it; \
             expected {early:?}, got {first_written:?}"
        );

        let second_settled = finished(&router, case, &second_arn).await;
        let second_cutoff = instant(&second_settled, "exportDataCutoffTime", case);
        assert!(
            second_cutoff >= second_requested_at && second_cutoff >= first_cutoff,
            "case {case:?}: the second export's cutoff is its own capture instant; its \
             requestedAt {second_requested_at}, its cutoff {second_cutoff}, the first \
             export's cutoff {first_cutoff}"
        );
        let mut expected_second = early.clone();
        expected_second.extend(between.iter().cloned());
        expected_second.sort();
        let second_written =
            exported_item_names(&router, case, &second_arn, row.domain, row.prefix).await;
        assert_eq!(
            second_written, expected_second,
            "case {case:?}: every item written before the published cutoff \
             {second_cutoff} must be in that export's data; expected {expected_second:?}, \
             got {second_written:?}"
        );
    }
}
