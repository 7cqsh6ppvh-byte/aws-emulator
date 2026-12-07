// SPDX-License-Identifier: CC0-1.0

//! What instant a finished export publishes for `exportDataCutoffTime`.
//!
//! RULE: the cutoff an export publishes for data inclusion is the instant its data was
//! CAPTURED — the instant the service read the exported domain's items into the bytes the
//! export carries — never a later instant of its lifecycle, because the member promises
//! "all data inserted or modified before this time will be present in the exported data"
//! (`smithy_query(query="doc",shape="GetExportResponse",member="exportDataCutoffTime")`)
//! and nothing re-reads the domain after that capture. An export whose data was read
//! inside its `StartDomainExport` call therefore publishes an instant inside that call: at
//! or after the instant the request was received, and at or before the instant any LATER
//! call was received. An export that has not completed publishes no cutoff at all.
//!
//! Every instant a case compares is one the SERVICE published — a `requestedAt` of its own
//! or the cutoff itself — so nothing here depends on how fast the host runs: the upper
//! bound on the first export's capture instant is the `requestedAt` of a start the service
//! received after that export's own start had already answered. The one wait is a poll of
//! `GetExport` for the status move the clock owes, which is also what puts the second start
//! far enough past the first that a cutoff taken from the completion instant instead of the
//! capture instant is past it.
//!
//! The rows differ along what the rule generalises over: how many items the exported domain
//! holds when the export is started (none upwards), how many are written into it after that
//! capture, and the `s3KeyPrefix` the start names. The other half of the rule — that the
//! bytes the export left in the bucket really do hold every item written before the
//! published cutoff — needs an object store to read back, so it is pinned by
//! `core/router/tests/all/simpledb_export_cutoff_is_the_instant_the_data_was_read.rs`.

use serde_json::{json, Value};

use crate::domain_export_lifecycle::{
    emulator, member, ok_call, poll_get_export, poll_until_succeeded,
};
use crate::simpledb_query_api::{create_domain, put_attribute, served, text_of};

/// The bucket every export below is pointed at — a name the modelled `S3BucketName`
/// pattern admits, so no row is refused on it.
const BUCKET: &str = "cutoff-bucket";

/// One row: the case, how many items the exported domain holds when the export is started,
/// how many are written into it afterwards, and the `s3KeyPrefix` the start names.
struct Row {
    case: &'static str,
    items_at_start: usize,
    items_written_after: usize,
    prefix: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one item exported, one written after the capture",
            items_at_start: 1,
            items_written_after: 1,
            prefix: Some("dumps/"),
        },
        Row {
            case: "a domain nothing was ever written to, grown after the capture",
            items_at_start: 0,
            items_written_after: 2,
            prefix: None,
        },
        Row {
            case: "three items exported, nothing written after the capture",
            items_at_start: 3,
            items_written_after: 0,
            prefix: Some("tenant/42/"),
        },
        Row {
            case: "two items exported, three written after the capture",
            items_at_start: 2,
            items_written_after: 3,
            prefix: Some("exports/2026/q1/"),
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

/// Start an export of `domain` under `prefix` and hand back the answered document.
async fn start(
    router: &smithy_server_runtime::MultiServiceRouter,
    domain: &str,
    prefix: Option<&str>,
) -> Value {
    let mut request = json!({ "domainName": domain, "s3Bucket": BUCKET });
    if let Some(prefix) = prefix {
        request["s3KeyPrefix"] = json!(prefix);
    }
    ok_call(router, "StartDomainExport", &request).await
}

/// Write `items` items into `domain` over the API that owns them, each named from `stem`.
async fn write_items(
    router: &smithy_server_runtime::MultiServiceRouter,
    domain: &str,
    stem: &str,
    items: usize,
) {
    for item in 0..items {
        put_attribute(
            router,
            domain,
            &format!("{stem}-{item}"),
            "colour",
            "blue",
            false,
        )
        .await;
    }
}

/// How many items the domain `domain` holds, as the 2009-04-15 `DomainMetadata` of this
/// same endpoint counts them.
async fn held_items(router: &smithy_server_runtime::MultiServiceRouter, domain: &str) -> String {
    let metadata = served(router, "DomainMetadata", &[("DomainName", domain)]).await;
    text_of(&metadata, "ItemCount").unwrap_or_default()
}

#[tokio::test]
async fn the_published_cutoff_is_the_instant_the_exported_data_was_read() {
    let router = emulator();

    for (round, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let domain = format!("cutoff-{round}");
        create_domain(&router, &domain).await;
        write_items(&router, &domain, "early", row.items_at_start).await;

        let started = start(&router, &domain, row.prefix).await;
        let requested_at = instant(&started, "requestedAt", case);
        let export_arn = member(&started, "exportArn").unwrap_or_else(|| {
            panic!("case {case:?}: the start answers an exportArn, got {started:?}")
        });
        let get = json!({ "exportArn": export_arn.clone() });

        // An export that has not completed carried nothing out, so it publishes no cutoff.
        let before = ok_call(&router, "GetExport", &get).await;
        assert!(
            before.get("exportDataCutoffTime").is_none(),
            "case {case:?}: an export that has not completed publishes no \
             exportDataCutoffTime, got {before:?}"
        );

        // Waited for by looking again rather than by sleeping: the first status move the
        // clock owes is what puts everything below well past the start that captured the
        // data.
        let moved = poll_get_export(&router, case, &export_arn, |reported| {
            member(reported, "exportStatus").as_deref() != Some("PENDING")
        })
        .await;
        assert!(
            moved.get("exportDataCutoffTime").is_none(),
            "case {case:?}: the cutoff belongs to a completed export, got {moved:?}"
        );

        // The items that land AFTER the first export's data was read. The domain itself
        // counts them, so the write really happened.
        write_items(&router, &domain, "late", row.items_written_after).await;
        let counted = held_items(&router, &domain).await;
        let expected_count = (row.items_at_start + row.items_written_after).to_string();
        assert_eq!(
            counted, expected_count,
            "case {case:?}: the domain holds every item that was written into it; expected \
             {expected_count}, got {counted:?}"
        );

        // The upper bound every assertion below uses, published by the service rather than
        // read off a clock of this test's own: a start RECEIVED after the first start had
        // answered, so the first export's data was read before this instant — and so were
        // the items above.
        let later = start(&router, &domain, row.prefix).await;
        let later_requested_at = instant(&later, "requestedAt", case);
        let later_arn = member(&later, "exportArn").unwrap_or_else(|| {
            panic!("case {case:?}: the start answers an exportArn, got {later:?}")
        });

        let succeeded = poll_until_succeeded(&router, case, &export_arn).await;
        let cutoff = instant(&succeeded, "exportDataCutoffTime", case);
        assert!(
            cutoff >= requested_at,
            "case {case:?}: the exported data cannot have been read before the request \
             arrived; requestedAt {requested_at}, cutoff {cutoff}"
        );
        assert!(
            cutoff <= later_requested_at,
            "case {case:?}: the cutoff names the instant the export's data was read, which \
             is inside the call that read it, so it cannot be later than a call received \
             afterwards; requestedAt {requested_at}, cutoff {cutoff}, later call received \
             at {later_requested_at}"
        );

        // Terminal is terminal: the cutoff a completed export published does not move when
        // it is read again.
        let again = ok_call(&router, "GetExport", &get).await;
        assert_eq!(
            again.get("exportDataCutoffTime").and_then(Value::as_f64),
            Some(cutoff),
            "case {case:?}: a second read of the completed export publishes the same \
             cutoff {cutoff}, got {again:?}"
        );

        // Each export's cutoff is its OWN capture instant: the one started later read a
        // later state of the domain, so its cutoff is at or after both its own request and
        // the first export's cutoff.
        let later_succeeded = poll_until_succeeded(&router, case, &later_arn).await;
        let later_cutoff = instant(&later_succeeded, "exportDataCutoffTime", case);
        assert!(
            later_cutoff >= later_requested_at && later_cutoff >= cutoff,
            "case {case:?}: the later export's cutoff is its own capture instant; its \
             requestedAt {later_requested_at}, its cutoff {later_cutoff}, the first \
             export's cutoff {cutoff}"
        );
    }
}
