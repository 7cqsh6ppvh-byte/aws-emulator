// SPDX-License-Identifier: CC0-1.0

//! What a finished export answers for `itemsCount`, and what that answer does NOT depend
//! on.
//!
//! RULE: `itemsCount` is the number this service PUBLISHES for a completed export — one
//! fixed, request-independent value, the same for an export of a domain of any size — and
//! it is answered only once the export has completed. The total of items one export really
//! carried is published where that export writes it, in its own manifest summary object in
//! the caller's bucket; nothing about the exported domain's contents reaches the response
//! member. The member is modelled as a `long` with `@range(min: 0)` and documented "Total
//! number of exported items"
//! (`smithy_query(query="shape",shape="GetExportResponse",model_path="services/service-com-amazonaws-simpledbv2-simpledbv2/smithy-model/com-amazonaws-simpledbv2-simpledbv2.json")`),
//! and the number the service answers for it is the published one below.
//!
//! The rows span what the rule generalises over — how many items the exported domain
//! holds, from the modelled minimum of none upwards, and how many attribute pairs each of
//! those items carries — because a request-independent value must come out the same for
//! every one of them. The items are written over the API that owns them, the Amazon
//! SimpleDB 2009-04-15 `PutAttributes` this endpoint serves, so each row's domain really
//! holds the items its case names: the same store the 2009-04-15 `DomainMetadata` counts,
//! which is asserted here to keep reporting each domain's own real size.
//!
//! The manifest object the export writes is beyond a single-service router, which has no
//! Amazon S3 to write into: the half of the rule that reads the real total back out of that
//! object is pinned by `core/router/tests/all/simpledb_domain_export_writes_its_items_to_s3.rs`.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::domain_export_lifecycle::{
    emulator, member, ok_call, poll_until_succeeded, PUBLISHED_ITEMS_COUNT,
};
use crate::simpledb_query_api::{create_domain, put_attribute, served, text_of};

/// The bucket every export below is pointed at — a name the modelled `S3BucketName`
/// pattern admits, so no row is refused on it.
const BUCKET: &str = "items-count-bucket";

/// One row: the case, how many items the exported domain holds, and how many attribute
/// pairs each of those items carries.
///
/// The pairs per item vary independently of the item count, so a row whose items are
/// multi-valued is a different input along the same rule.
type Row = (&'static str, usize, usize);

/// The rows, spanning the sizes a domain an export is started for may have.
fn rows() -> Vec<Row> {
    vec![
        ("a domain nothing was ever written to", 0, 1),
        ("a domain holding one single-valued item", 1, 1),
        ("a domain holding two items", 2, 1),
        ("a domain holding two multi-valued items", 2, 3),
        ("a domain holding three single-valued items", 3, 1),
        ("a domain holding seven items", 7, 2),
    ]
}

/// The domain name one row's items are written into.
fn domain_of(items: usize, pairs_per_item: usize) -> String {
    format!("sized-{items}-by-{pairs_per_item}")
}

/// Write `items` items, each carrying `pairs_per_item` attribute pairs, into a fresh
/// domain on the 2009-04-15 wire, and hand back that domain's name.
async fn given_domain(router: &MultiServiceRouter, items: usize, pairs_per_item: usize) -> String {
    let domain = domain_of(items, pairs_per_item);
    create_domain(router, &domain).await;
    for item in 0..items {
        for pair in 0..pairs_per_item {
            put_attribute(
                router,
                &domain,
                &format!("item-{item}"),
                "colour",
                &format!("shade-{pair}"),
                false,
            )
            .await;
        }
    }
    domain
}

/// The `itemsCount` member of a response document, as a client reads it.
fn items_count(document: &Value) -> Option<i64> {
    document.get("itemsCount").and_then(Value::as_i64)
}

#[tokio::test]
async fn a_finished_export_answers_the_published_items_count_whatever_the_domain_holds() {
    let router = emulator();
    let rows = rows();

    // Every row's export is started first, so the clock runs all of them at once and no
    // row waits on another's span.
    let mut started: Vec<(Row, String)> = Vec::new();
    for row in rows {
        let (case, items, pairs_per_item) = row;
        let domain = given_domain(&router, items, pairs_per_item).await;
        let accepted = ok_call(
            &router,
            "StartDomainExport",
            &json!({ "domainName": domain, "s3Bucket": BUCKET }),
        )
        .await;
        // Before it completes, the export carried nothing out, so it answers no count.
        assert_eq!(
            items_count(&accepted),
            None,
            "case {case:?}: a just-started export reports no itemsCount, got {accepted:?}"
        );
        let export_arn = member(&accepted, "exportArn")
            .unwrap_or_else(|| panic!("case {case:?}: no exportArn in {accepted:?}"));
        started.push((row, export_arn));
    }

    let mut answered: BTreeSet<i64> = BTreeSet::new();
    for ((case, items, pairs_per_item), export_arn) in started {
        let succeeded = poll_until_succeeded(&router, case, &export_arn).await;
        let actual = items_count(&succeeded);
        assert_eq!(
            actual,
            Some(PUBLISHED_ITEMS_COUNT),
            "case {case:?}: a completed export answers the published itemsCount \
             {PUBLISHED_ITEMS_COUNT}, got {actual:?} in {succeeded:?}"
        );
        answered.extend(actual);

        // The domain's own real size is reported where this endpoint publishes it: the
        // 2009-04-15 `DomainMetadata` of the very domain that was exported, read out of
        // the same store the export read.
        let domain = domain_of(items, pairs_per_item);
        let metadata = served(&router, "DomainMetadata", &[("DomainName", &domain)]).await;
        let counted = text_of(&metadata, "ItemCount");
        assert_eq!(
            counted.as_deref(),
            Some(items.to_string().as_str()),
            "case {case:?}: the domain itself still holds its {items} items, got {metadata}"
        );

        // A write made AFTER the export completed changes neither half: the published
        // answer is request-independent, and the domain keeps counting what it holds.
        put_attribute(&router, &domain, "item-written-later", "colour", "late", false).await;
        let again = ok_call(&router, "GetExport", &json!({ "exportArn": export_arn })).await;
        assert_eq!(
            items_count(&again),
            Some(PUBLISHED_ITEMS_COUNT),
            "case {case:?}: a second read of the finished export answers the same \
             published itemsCount, got {again:?}"
        );
        let grown = served(&router, "DomainMetadata", &[("DomainName", &domain)]).await;
        assert_eq!(
            text_of(&grown, "ItemCount").as_deref(),
            Some((items + 1).to_string().as_str()),
            "case {case:?}: the later write is counted by the domain it was made on, got \
             {grown}"
        );
    }

    // The point of the rule: one number came back for every row, so nothing about the
    // exported domain's size reached the member.
    assert_eq!(
        answered,
        BTreeSet::from([PUBLISHED_ITEMS_COUNT]),
        "case every row at once: the published itemsCount may not vary with the exported \
         domain's size, got {answered:?}"
    );
}

#[tokio::test]
async fn an_export_that_has_not_completed_answers_no_items_count() {
    let router = emulator();
    let domain = given_domain(&router, 2, 1).await;
    let accepted = ok_call(
        &router,
        "StartDomainExport",
        &json!({ "domainName": domain, "s3Bucket": BUCKET }),
    )
    .await;
    let export_arn = member(&accepted, "exportArn").expect("the start minted an ARN");

    // Straight after the start the export is still PENDING: it carried nothing out yet,
    // so it reports no count either.
    let pending = ok_call(
        &router,
        "GetExport",
        &json!({ "exportArn": export_arn.clone() }),
    )
    .await;
    assert_eq!(
        member(&pending, "exportStatus").as_deref(),
        Some("PENDING"),
        "case immediately after the start: expected PENDING, got {pending:?}"
    );
    assert_eq!(
        items_count(&pending),
        None,
        "case a PENDING export: no itemsCount belongs to an export that has not \
         completed, got {pending:?}"
    );

    // Waited for by looking again rather than by sleeping a span: the count appears with
    // the completion the clock owed, and not before it.
    let succeeded = poll_until_succeeded(&router, "the export completes", &export_arn).await;
    assert_eq!(
        items_count(&succeeded),
        Some(PUBLISHED_ITEMS_COUNT),
        "case the completed export: expected the published {PUBLISHED_ITEMS_COUNT}, got \
         {succeeded:?}"
    );
}
