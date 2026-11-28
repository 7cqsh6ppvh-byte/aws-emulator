// SPDX-License-Identifier: CC0-1.0

//! The CHANGE HISTORY of a hosted zone, and the tier that decides whether a caller may read
//! it: `UpdateHostedZoneTier`, `ListHostedZoneChangeBatches`, `GetHostedZoneChangeBatch` and
//! `ListResourceRecordSetChanges`.
//!
//! The rule under test: the change batches submitted against a zone are state OF that zone,
//! retained from the zone's creation on, and the tier the zone is in decides whether a read
//! may report them — `ChangeHistoryFeature$Status`: "Route 53 turns Change History on or off
//! when the hosted zone moves to or from a tier that includes it", and `HostedZoneTier`:
//! "ADVANCED is a tier that includes Change History". A read of the history of a zone whose
//! tier does not include it is the modelled `FeatureNotEnabled`, and `RetentionStartsAt` —
//! "the earliest date and time from which you can read the change history" — is where the
//! retained history begins.
//!
//! One batch and one tier move are ONE row of each class, so the tests below span it: the
//! tier moved both ways and asked for twice over, with and without `DryRun`; batches
//! submitted before and after the feature was turned on; the three reads asserted for the
//! same zone; both sort orders; and the filters a record-set-change read takes.
//!
//! Every test drives the service through the real router, using the SAME harness the sibling
//! hosted-zone suites use, so what is asserted is the HTTP/restXml behaviour a Route 53
//! client sees.

use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_route53_awsdnsv20130401::state::change_history::{
    CHANGE_HISTORY_DISABLED, CHANGE_HISTORY_ENABLED, OPERATION_CHANGE_RESOURCE_RECORD_SETS,
    OPERATION_CREATE_HOSTED_ZONE, SORT_ORDER_ASCENDING, SORT_ORDER_DESCENDING,
};
use service_com_amazonaws_route53_awsdnsv20130401::state::{
    HOSTED_ZONE_TIER_ADVANCED, HOSTED_ZONE_TIER_STANDARD,
};

use crate::hosted_zone_records::{
    call, change_batch_body, create_zone_ok, router, router_holding_vpcs, Reply,
};
use crate::vpc_associations::{create_private_zone, HOME_REGION};

/// The zone every test below reads the history of.
const APEX: &str = "history.example.com";

/// `UpdateHostedZoneTier` for one zone.
async fn update_tier(
    router: &MultiServiceRouter,
    zone_id: &str,
    tier: &str,
    dry_run: bool,
) -> Reply {
    call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/tier"),
        &format!(
            "<UpdateHostedZoneTierRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <HostedZoneTier>{tier}</HostedZoneTier><DryRun>{dry_run}</DryRun>\
             </UpdateHostedZoneTierRequest>"
        ),
    )
    .await
}

/// Move a zone into a tier and assert the move was served.
async fn update_tier_ok(router: &MultiServiceRouter, case: &str, zone_id: &str, tier: &str) {
    let reply = update_tier(router, zone_id, tier, false).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 (501 = still scaffolded) from UpdateHostedZoneTier, got \
         {} with body {}",
        reply.status, reply.body
    );
}

/// `GetHostedZone` for one zone.
async fn get_zone(router: &MultiServiceRouter, zone_id: &str) -> Reply {
    call(router, "GET", &format!("/2013-04-01/hostedzone/{zone_id}"), "").await
}

/// Submit one record-set change and answer the BARE change id the batch was given.
async fn submit_change(
    router: &MultiServiceRouter,
    zone_id: &str,
    action: &str,
    name: &str,
    rr_type: &str,
    value: &str,
    comment: Option<&str>,
) -> String {
    let change = format!(
        "<Change><Action>{action}</Action><ResourceRecordSet><Name>{name}</Name>\
         <Type>{rr_type}</Type><TTL>300</TTL><ResourceRecords>\
         <ResourceRecord><Value>{value}</Value></ResourceRecord></ResourceRecords>\
         </ResourceRecordSet></Change>"
    );
    let reply = call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &change_batch_body(&change, comment),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "expected 200 from ChangeResourceRecordSets, got {} with body {}",
        reply.status, reply.body
    );
    reply
        .first("ChangeInfo/Id")
        .unwrap_or_else(|| panic!("the reply must carry ChangeInfo/Id; body {}", reply.body))
        .trim_start_matches("/change/")
        .to_string()
}

/// `ListHostedZoneChangeBatches` with an arbitrary query.
async fn list_batches(router: &MultiServiceRouter, zone_id: &str, query: &str) -> Reply {
    let uri = if query.is_empty() {
        format!("/2013-04-01/hostedzone/{zone_id}/changebatches")
    } else {
        format!("/2013-04-01/hostedzone/{zone_id}/changebatches?{query}")
    };
    call(router, "GET", &uri, "").await
}

/// `ListResourceRecordSetChanges` with an arbitrary query.
async fn list_changes(router: &MultiServiceRouter, zone_id: &str, query: &str) -> Reply {
    let uri = if query.is_empty() {
        format!("/2013-04-01/hostedzone/{zone_id}/rrsetchanges")
    } else {
        format!("/2013-04-01/hostedzone/{zone_id}/rrsetchanges?{query}")
    };
    call(router, "GET", &uri, "").await
}

/// `GetHostedZoneChangeBatch` for one batch.
async fn get_batch(router: &MultiServiceRouter, zone_id: &str, change_id: &str) -> Reply {
    call(
        router,
        "GET",
        &format!("/2013-04-01/hostedzone/{zone_id}/changebatches/{change_id}"),
        "",
    )
    .await
}

/// The change ids one batch listing reports, in the order it reports them.
fn listed_ids(reply: &Reply) -> Vec<&str> {
    reply.all("ChangeBatchSummary/ChangeId")
}

#[tokio::test]
async fn a_zones_change_history_is_readable_only_in_a_tier_that_includes_it() {
    let router = router();
    let zone = create_zone_ok(&router, APEX, "history-feature-gate").await;

    // Every zone is created in the tier that does not include the feature, and reports it:
    // "If you don't specify a tier when you create a hosted zone, Route 53 uses STANDARD."
    let read = get_zone(&router, &zone).await;
    assert_eq!(
        read.first("Config/HostedZoneTier"),
        Some(HOSTED_ZONE_TIER_STANDARD),
        "a new zone reports the tier it was created in; body {}",
        read.body
    );
    assert_eq!(
        read.first("ChangeHistory/Status"),
        Some(CHANGE_HISTORY_DISABLED),
        "a zone in a tier without Change History reports the feature off; body {}",
        read.body
    );
    assert_eq!(
        read.first("ChangeHistory/RetentionStartsAt"),
        None,
        "Route 53 returns RetentionStartsAt only when the feature is on; body {}",
        read.body
    );

    // A change submitted while the feature is off is still a change the zone accepted: it is
    // the READ that is refused, not the write.
    let before = submit_change(
        &router,
        &zone,
        "CREATE",
        &format!("before.{APEX}"),
        "A",
        "192.0.2.1",
        Some("submitted before the tier moved"),
    )
    .await;

    // The three reads of a zone whose tier does not include the feature are all refused, and
    // the refusal says which feature is not turned on.
    for (case, reply) in [
        ("the batch listing", list_batches(&router, &zone, "").await),
        ("the change listing", list_changes(&router, &zone, "").await),
        ("the batch read", get_batch(&router, &zone, &before).await),
    ] {
        assert_eq!(
            (reply.status, reply.error_code()),
            (403, "FeatureNotEnabled"),
            "case {case:?}: a history read of a zone without the feature is refused; body {}",
            reply.body
        );
        assert!(
            reply
                .first("Error/Message")
                .unwrap_or("")
                .contains("Change History"),
            "case {case:?}: the refusal names the feature that is not turned on; body {}",
            reply.body
        );
    }

    // A dry run "returns the same errors as for a real request, but doesn't change the
    // hosted zone", so the tier it asks for is not the tier the zone reports afterwards.
    let dry = update_tier(&router, &zone, HOSTED_ZONE_TIER_ADVANCED, true).await;
    assert_eq!(
        dry.status, 200,
        "expected 200 from a dry-run UpdateHostedZoneTier, got {} with body {}",
        dry.status, dry.body
    );
    let read = get_zone(&router, &zone).await;
    assert_eq!(
        read.first("Config/HostedZoneTier"),
        Some(HOSTED_ZONE_TIER_STANDARD),
        "a dry run leaves the zone in the tier it was in; body {}",
        read.body
    );
    assert_eq!(
        list_batches(&router, &zone, "").await.status,
        403,
        "a dry run turns no feature on"
    );

    // The move this operation exists for: the zone reports the new tier, and the feature the
    // new tier includes is on, with the instant its history can be read from.
    update_tier_ok(&router, "the move to ADVANCED", &zone, HOSTED_ZONE_TIER_ADVANCED).await;
    let read = get_zone(&router, &zone).await;
    assert_eq!(
        read.first("Config/HostedZoneTier"),
        Some(HOSTED_ZONE_TIER_ADVANCED),
        "the zone reports the tier the update left; body {}",
        read.body
    );
    assert_eq!(
        read.first("ChangeHistory/Status"),
        Some(CHANGE_HISTORY_ENABLED),
        "the tier that includes Change History reports it on; body {}",
        read.body
    );
    let retention = read
        .first("ChangeHistory/RetentionStartsAt")
        .unwrap_or_default()
        .to_string();
    assert!(
        !retention.is_empty(),
        "a zone the feature is on for reports the instant its history can be read from; \
         body {}",
        read.body
    );

    // The batch submitted BEFORE the feature was turned on is retained from the zone's
    // creation on, so turning the feature on makes it readable — together with the batch the
    // zone's own CREATE submitted, which carried no change at all.
    let listed = list_batches(&router, &zone, "").await;
    assert_eq!(
        listed.status, 200,
        "expected 200 from ListHostedZoneChangeBatches, got {} with body {}",
        listed.status, listed.body
    );
    assert_eq!(
        listed.all("ChangeBatchSummary/Operation"),
        vec![
            OPERATION_CREATE_HOSTED_ZONE,
            OPERATION_CHANGE_RESOURCE_RECORD_SETS
        ],
        "the readable history holds every batch the zone retained, oldest first; body {}",
        listed.body
    );
    assert_eq!(
        listed.all("ChangeBatchSummary/ChangeCount"),
        vec!["0", "1"],
        "the batch a create submits changes no record set; body {}",
        listed.body
    );
    let batch = get_batch(&router, &zone, &before).await;
    assert_eq!(
        batch.status, 200,
        "a batch of the readable history is read back by its own id, got {} with body {}",
        batch.status, batch.body
    );
    assert_eq!(
        batch.first("ChangeBatchSummary/Comment"),
        Some("submitted before the tier moved"),
        "the batch read reports the comment the batch was submitted with; body {}",
        batch.body
    );

    // A change submitted from now on joins the same history.
    let after = submit_change(
        &router,
        &zone,
        "CREATE",
        &format!("after.{APEX}"),
        "A",
        "192.0.2.2",
        Some("submitted after the tier moved"),
    )
    .await;
    let listed = list_batches(&router, &zone, "").await;
    assert_eq!(
        listed_ids(&listed).last(),
        Some(&after.as_str()),
        "a batch submitted while the feature is on joins the readable history; body {}",
        listed.body
    );
    let readable = listed_ids(&listed).len();

    // Asking for the tier the zone is already in changes nothing — the retention start stays
    // where it was, and so does the history.
    update_tier_ok(
        &router,
        "the move to the tier the zone is already in",
        &zone,
        HOSTED_ZONE_TIER_ADVANCED,
    )
    .await;
    let read = get_zone(&router, &zone).await;
    assert_eq!(
        read.first("ChangeHistory/RetentionStartsAt").map(str::to_string),
        Some(retention),
        "re-asking for the current tier does not move the retention start; body {}",
        read.body
    );
    assert_eq!(
        listed_ids(&list_batches(&router, &zone, "").await).len(),
        readable,
        "re-asking for the current tier leaves the readable history as it was"
    );

    // And moving BACK turns the feature off again: "Route 53 also disables any enabled
    // features that the new tier doesn't include."
    update_tier_ok(&router, "the move back to STANDARD", &zone, HOSTED_ZONE_TIER_STANDARD).await;
    let read = get_zone(&router, &zone).await;
    assert_eq!(
        read.first("ChangeHistory/Status"),
        Some(CHANGE_HISTORY_DISABLED),
        "a zone moved out of the tier reports the feature off again; body {}",
        read.body
    );
    assert_eq!(
        (
            list_batches(&router, &zone, "").await.status,
            list_changes(&router, &zone, "").await.status
        ),
        (403, 403),
        "a zone moved out of the tier refuses the history reads again"
    );
}

#[tokio::test]
async fn every_change_batch_is_reported_with_what_it_did() {
    let router = router();
    let zone = create_zone_ok(&router, APEX, "history-batches").await;
    update_tier_ok(&router, "the move to ADVANCED", &zone, HOSTED_ZONE_TIER_ADVANCED).await;

    // Three batches, each doing something different to the zone's record sets.
    let first = submit_change(
        &router,
        &zone,
        "CREATE",
        &format!("one.{APEX}"),
        "A",
        "192.0.2.1",
        Some("the first batch"),
    )
    .await;
    let second = submit_change(
        &router,
        &zone,
        "UPSERT",
        &format!("two.{APEX}"),
        "TXT",
        "\"hello\"",
        None,
    )
    .await;
    let third = submit_change(
        &router,
        &zone,
        "DELETE",
        &format!("one.{APEX}"),
        "A",
        "192.0.2.1",
        Some("the third batch"),
    )
    .await;

    // The listing reports one summary per batch, oldest first by default — the order the
    // batches were submitted in, the zone's own CREATE first.
    let listed = list_batches(&router, &zone, "").await;
    let ids = listed_ids(&listed);
    assert_eq!(
        ids.get(1..),
        Some([first.as_str(), second.as_str(), third.as_str()].as_slice()),
        "the listing reports every batch, oldest first; body {}",
        listed.body
    );
    assert_eq!(
        listed.all("ChangeBatchSummary/Operation"),
        vec![
            OPERATION_CREATE_HOSTED_ZONE,
            OPERATION_CHANGE_RESOURCE_RECORD_SETS,
            OPERATION_CHANGE_RESOURCE_RECORD_SETS,
            OPERATION_CHANGE_RESOURCE_RECORD_SETS
        ],
        "each summary names the operation that submitted the batch; body {}",
        listed.body
    );
    assert_eq!(
        listed.all("ChangeBatchSummary/ChangeCount"),
        vec!["0", "1", "1", "1"],
        "each summary counts the changes its batch carried; body {}",
        listed.body
    );
    assert_eq!(
        listed.all("ChangeBatchSummary/Comment"),
        vec!["the first batch", "the third batch"],
        "a summary carries the comment its batch was submitted with, and none where the \
         batch had none; body {}",
        listed.body
    );
    for principal in listed.all("ChangeBatchSummary/SubmittedBy") {
        assert!(
            principal.starts_with("arn:"),
            "a summary names the principal that submitted the batch, got {principal:?}"
        );
    }
    for submitted_at in listed.all("ChangeBatchSummary/SubmittedAt") {
        assert!(
            submitted_at.contains('T') && submitted_at.ends_with('Z'),
            "a summary reports when the batch was submitted, got {submitted_at:?}"
        );
    }

    // The order the listing reports in is the one the request asks for.
    let descending = list_batches(
        &router,
        &zone,
        &format!("sortorder={SORT_ORDER_DESCENDING}"),
    )
    .await;
    let mut reversed = ids.clone();
    reversed.reverse();
    assert_eq!(
        listed_ids(&descending),
        reversed,
        "the listing reports the newest batch first where the request asks for it; body {}",
        descending.body
    );
    let ascending = list_batches(&router, &zone, &format!("sortorder={SORT_ORDER_ASCENDING}")).await;
    assert_eq!(
        listed_ids(&ascending),
        ids,
        "the default order is the oldest first; body {}",
        ascending.body
    );

    // A page no longer than the size asked for, and the token resumes at the batch the page
    // left out.
    let page = list_batches(&router, &zone, "maxresults=2").await;
    assert_eq!(
        listed_ids(&page),
        ids[..2].to_vec(),
        "a page carries at most the maxresults asked for; body {}",
        page.body
    );
    let token = page
        .first("NextToken")
        .unwrap_or_else(|| panic!("a truncated listing carries a NextToken; body {}", page.body))
        .to_string();
    let rest = list_batches(&router, &zone, &format!("nexttoken={token}")).await;
    assert_eq!(
        listed_ids(&rest),
        ids[2..].to_vec(),
        "the token resumes at the batch the page left out; body {}",
        rest.body
    );
    assert_eq!(
        rest.first("NextToken"),
        None,
        "the last page carries no token; body {}",
        rest.body
    );
    // A token that stands at no batch of the listing identifies no page.
    let refused = list_batches(&router, &zone, "nexttoken=CZZZZZZZZZZZZZ").await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (400, "InvalidPaginationToken"),
        "a token that names no batch is refused; body {}",
        refused.body
    );

    // The batch READ reports the summary and the changes the batch carried.
    let read = get_batch(&router, &zone, &second).await;
    assert_eq!(
        read.status, 200,
        "expected 200 from GetHostedZoneChangeBatch, got {} with body {}",
        read.status, read.body
    );
    assert_eq!(
        read.first("ChangeBatchSummary/ChangeId"),
        Some(second.as_str()),
        "the read reports the batch it was asked for; body {}",
        read.body
    );
    assert_eq!(
        read.all("Change/Action"),
        vec!["UPSERT"],
        "the read reports the action the batch carried; body {}",
        read.body
    );
    assert_eq!(
        read.first("ResourceRecordSet/Name"),
        Some(format!("two.{APEX}.").as_str()),
        "the read reports the record set the change wrote, in the form a listing returns it; \
         body {}",
        read.body
    );
    // A change id nothing submitted against this zone is a not-found.
    let missing = get_batch(&router, &zone, "CZZZZZZZZZZZZZ").await;
    assert_eq!(
        (missing.status, missing.error_code()),
        (404, "NoSuchChange"),
        "a change id nothing submitted is a not-found; body {}",
        missing.body
    );

    // The zone's own CREATE is a batch of its history: a batch that changed no record set.
    let other = create_zone_ok(&router, "created.example.com", "history-create-batch").await;
    update_tier_ok(
        &router,
        "the move of the second zone",
        &other,
        HOSTED_ZONE_TIER_ADVANCED,
    )
    .await;
    let created = list_batches(&router, &other, "").await;
    assert_eq!(
        created.all("ChangeBatchSummary/Operation"),
        vec![OPERATION_CREATE_HOSTED_ZONE],
        "a zone that changed no record set has the batch of its own create; body {}",
        created.body
    );
    let create_batch = listed_ids(&created)
        .first()
        .unwrap_or_else(|| panic!("the create's batch must be reported; body {}", created.body))
        .to_string();
    let read = get_batch(&router, &other, &create_batch).await;
    assert_eq!(
        read.status, 200,
        "the create's batch is read back by its own id, got {} with body {}",
        read.status, read.body
    );
    assert!(
        read.all("Change/Action").is_empty(),
        "the batch a create submits carries no change to a record set; body {}",
        read.body
    );
    // Reading the first zone's history does not report the second zone's batches.
    assert_eq!(
        listed_ids(&list_batches(&router, &zone, "").await),
        ids,
        "one zone's history reports only its own batches"
    );
}

#[tokio::test]
async fn the_record_set_changes_of_a_zone_are_reported_change_by_change() {
    let router = router();
    let zone = create_zone_ok(&router, APEX, "history-record-set-changes").await;
    update_tier_ok(&router, "the move to ADVANCED", &zone, HOSTED_ZONE_TIER_ADVANCED).await;

    // One batch carrying two changes, then a second batch carrying one.
    let batch = call(
        &router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone}/rrset"),
        &change_batch_body(
            &format!(
                "<Change><Action>CREATE</Action><ResourceRecordSet><Name>a.{APEX}</Name>\
                 <Type>A</Type><TTL>300</TTL><ResourceRecords>\
                 <ResourceRecord><Value>192.0.2.1</Value></ResourceRecord></ResourceRecords>\
                 </ResourceRecordSet></Change>\
                 <Change><Action>CREATE</Action><ResourceRecordSet><Name>b.{APEX}</Name>\
                 <Type>TXT</Type><TTL>60</TTL><ResourceRecords>\
                 <ResourceRecord><Value>\"b\"</Value></ResourceRecord></ResourceRecords>\
                 </ResourceRecordSet></Change>"
            ),
            Some("two changes in one batch"),
        ),
    )
    .await;
    assert_eq!(
        batch.status, 200,
        "expected 200 from ChangeResourceRecordSets, got {} with body {}",
        batch.status, batch.body
    );
    let first = batch
        .first("ChangeInfo/Id")
        .unwrap_or_default()
        .trim_start_matches("/change/")
        .to_string();
    let second = submit_change(
        &router,
        &zone,
        "UPSERT",
        &format!("a.{APEX}"),
        "A",
        "192.0.2.9",
        None,
    )
    .await;

    // Every change of every readable batch, one entry each, each naming the batch it
    // belonged to and the record set it wrote.
    let listed = list_changes(&router, &zone, "").await;
    assert_eq!(
        listed.status, 200,
        "expected 200 from ListResourceRecordSetChanges, got {} with body {}",
        listed.status, listed.body
    );
    assert_eq!(
        listed.all("ResourceRecordSetChange/ChangeId"),
        vec![first.as_str(), first.as_str(), second.as_str()],
        "each change names the batch that carried it; body {}",
        listed.body
    );
    assert_eq!(
        listed.all("ResourceRecordSetChange/Action"),
        vec!["CREATE", "CREATE", "UPSERT"],
        "each change reports the action it carried; body {}",
        listed.body
    );
    assert_eq!(
        listed.all("ResourceRecordSet/Name"),
        vec![
            format!("a.{APEX}."),
            format!("b.{APEX}."),
            format!("a.{APEX}.")
        ],
        "each change reports the record set it wrote, in the form a listing returns it; \
         body {}",
        listed.body
    );
    assert_eq!(
        listed.all("ResourceRecordSetChange/Operation"),
        vec![OPERATION_CHANGE_RESOURCE_RECORD_SETS; 3],
        "each change names the operation that submitted it; body {}",
        listed.body
    );

    // The filters select the changes to ONE record set, by name and by type.
    let by_name = list_changes(&router, &zone, &format!("recordname=a.{APEX}")).await;
    assert_eq!(
        by_name.all("ResourceRecordSetChange/Action"),
        vec!["CREATE", "UPSERT"],
        "a name selects the changes to the record sets with that name; body {}",
        by_name.body
    );
    let by_type = list_changes(&router, &zone, "recordtype=TXT").await;
    assert_eq!(
        by_type.all("ResourceRecordSet/Name"),
        vec![format!("b.{APEX}.")],
        "a type selects the changes to the record sets of that type; body {}",
        by_type.body
    );
    let by_both = list_changes(
        &router,
        &zone,
        &format!("recordname=a.{APEX}&recordtype=TXT"),
    )
    .await;
    assert!(
        by_both.all("ResourceRecordSetChange/ChangeId").is_empty(),
        "a name and a type nothing of the history matches report nothing; body {}",
        by_both.body
    );

    // The newest change first where the request asks for it, and a page no longer than the
    // size asked for, resumed by the token.
    let descending = list_changes(
        &router,
        &zone,
        &format!("sortorder={SORT_ORDER_DESCENDING}"),
    )
    .await;
    assert_eq!(
        descending.all("ResourceRecordSetChange/ChangeId"),
        vec![second.as_str(), first.as_str(), first.as_str()],
        "the newest change comes first where the request asks for it; body {}",
        descending.body
    );
    let page = list_changes(&router, &zone, "maxresults=2").await;
    assert_eq!(
        page.all("ResourceRecordSetChange/ChangeId").len(),
        2,
        "a page carries at most the maxresults asked for; body {}",
        page.body
    );
    let token = page
        .first("NextToken")
        .unwrap_or_else(|| panic!("a truncated listing carries a NextToken; body {}", page.body))
        .to_string();
    let rest = list_changes(&router, &zone, &format!("nexttoken={token}")).await;
    assert_eq!(
        rest.all("ResourceRecordSetChange/ChangeId"),
        vec![second.as_str()],
        "the token resumes at the change the page left out; body {}",
        rest.body
    );

    // A time bound that is not an instant names no window.
    let refused = list_changes(&router, &zone, "submittedafter=yesterday").await;
    assert_eq!(
        refused.status, 400,
        "a time bound that is not an instant is refused, got {} with body {}",
        refused.status, refused.body
    );
    // A window that ends before the history began reports nothing of it.
    let empty = list_changes(&router, &zone, "submittedbefore=2000-01-01T00:00:00Z").await;
    assert_eq!(
        empty.status, 200,
        "a window the history lies outside is served empty, got {} with body {}",
        empty.status, empty.body
    );
    assert!(
        empty.all("ResourceRecordSetChange/ChangeId").is_empty(),
        "a window the history lies outside reports nothing; body {}",
        empty.body
    );
    // And a window that opens before it reports all of it.
    let whole = list_changes(&router, &zone, "submittedafter=2000-01-01T00:00:00Z").await;
    assert_eq!(
        whole.all("ResourceRecordSetChange/ChangeId").len(),
        3,
        "a window the whole history lies inside reports all of it; body {}",
        whole.body
    );
}

#[tokio::test]
async fn a_zone_with_no_tier_is_not_moved_between_tiers() {
    // A PRIVATE zone is "visible only in the VPCs that you specify", so it is in no tier at
    // all — which is why a projection of one reports no `HostedZoneTier` — and there is no
    // tier to move it between.
    let vpc = "vpc-0a1b2c3d";
    let router = router_holding_vpcs(&[(vpc, HOME_REGION)]);
    let private = create_private_zone(&router, "private.example.com", "history-private", vpc).await;
    let read = get_zone(&router, &private).await;
    assert_eq!(
        read.first("Config/HostedZoneTier"),
        None,
        "a private zone reports no tier; body {}",
        read.body
    );
    let refused = update_tier(&router, &private, HOSTED_ZONE_TIER_ADVANCED, false).await;
    assert_eq!(
        (refused.status, refused.error_code()),
        (400, "InvalidInput"),
        "a private zone cannot be moved between tiers; body {}",
        refused.body
    );
    let refused = update_tier(&router, &private, HOSTED_ZONE_TIER_ADVANCED, true).await;
    assert_eq!(
        refused.status, 400,
        "a dry run \"returns the same errors as for a real request\", got {} with body {}",
        refused.status, refused.body
    );

    // A zone id nothing created is a not-found, on the tier move and on each history read.
    let absent = "ZZZZZZZZZZZZZZ";
    for (case, reply) in [
        (
            "the tier move",
            update_tier(&router, absent, HOSTED_ZONE_TIER_ADVANCED, false).await,
        ),
        ("the batch listing", list_batches(&router, absent, "").await),
        ("the change listing", list_changes(&router, absent, "").await),
        (
            "the batch read",
            get_batch(&router, absent, "CZZZZZZZZZZZZZ").await,
        ),
    ] {
        assert_eq!(
            (reply.status, reply.error_code()),
            (404, "NoSuchHostedZone"),
            "case {case:?}: a zone id nothing created is a not-found; body {}",
            reply.body
        );
    }
}
