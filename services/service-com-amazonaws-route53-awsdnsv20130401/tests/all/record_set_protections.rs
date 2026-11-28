// SPDX-License-Identifier: CC0-1.0

//! The PROTECTION a hosted zone holds for the resource record sets with one name and type,
//! and what a change to a protected record set is answered with.
//!
//! The rule under test: a protection is state of the hosted zone, keyed by the (name, type)
//! pair it protects — `ResourceRecordSetProtection`: "A protection for the resource record
//! sets in a hosted zone that have the specified name and type. While the protection exists,
//! Route 53 rejects `ChangeResourceRecordSets` requests that create, update, or delete those
//! resource record sets." A create and a delete of protections are BATCHES: either every
//! entry is processed or none is, and a refusal names each failing entry with the reason it
//! failed.
//!
//! One protection and one change are ONE row of each class, so the tables below span it:
//! protections on the zone apex and on subdomains, of several record types; the three change
//! actions over a protected pair and over an unprotected one; and the per-entry reasons a
//! batch can fail for.
//!
//! Every test drives the service through the real router, using the SAME harness the sibling
//! record-set suites use, so what is asserted is the HTTP/restXml behaviour a Route 53
//! client sees.

use smithy_server_runtime::MultiServiceRouter;

use crate::hosted_zone_records::{call, change_batch_body, create_zone_ok, router, Reply};

/// The zone every test below protects record sets in.
const APEX: &str = "protected.example.com";

/// One protection the table creates: the name and type it protects, and the comment the
/// create gives it ("If you don't specify a comment, the protection doesn't have a
/// comment").
struct ProtectionRow {
    case: &'static str,
    record_name: &'static str,
    record_type: &'static str,
    comment: Option<&'static str>,
}

/// The protections one zone is given, spanning the names and types a protection can name: the
/// zone's own apex, a subdomain, a deeper subdomain, and the same name protected for two
/// different types — plus one with no comment at all.
const PROTECTIONS: &[ProtectionRow] = &[
    ProtectionRow {
        case: "the zone apex, type A",
        record_name: APEX,
        record_type: "A",
        comment: Some("the apex answers the brand"),
    },
    ProtectionRow {
        case: "a subdomain, type CNAME",
        record_name: "www.protected.example.com",
        record_type: "CNAME",
        comment: Some("the front door"),
    },
    ProtectionRow {
        case: "the same subdomain, type TXT",
        record_name: "www.protected.example.com",
        record_type: "TXT",
        comment: None,
    },
    ProtectionRow {
        case: "a deeper subdomain, type AAAA",
        record_name: "api.eu.protected.example.com",
        record_type: "AAAA",
        comment: Some("the regional API"),
    },
];

/// The `ResourceRecordSetProtectionConfig` element one row sends.
fn protection_element(row: &ProtectionRow) -> String {
    let comment = row
        .comment
        .map(|text| format!("<Comment>{text}</Comment>"))
        .unwrap_or_default();
    format!(
        "<ResourceRecordSetProtectionConfig><RecordName>{}</RecordName>\
         <RecordType>{}</RecordType>{comment}</ResourceRecordSetProtectionConfig>",
        row.record_name, row.record_type
    )
}

/// `CreateResourceRecordSetProtections` for a batch of entries.
async fn create_protections(
    router: &MultiServiceRouter,
    zone_id: &str,
    entries: &str,
) -> Reply {
    call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrsetprotection"),
        &format!(
            "<CreateResourceRecordSetProtectionsRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <Protections>{entries}</Protections>\
             </CreateResourceRecordSetProtectionsRequest>"
        ),
    )
    .await
}

/// `DeleteResourceRecordSetProtections` for a batch of (name, type) keys.
async fn delete_protections(
    router: &MultiServiceRouter,
    zone_id: &str,
    keys: &[(&str, &str)],
) -> Reply {
    let entries: String = keys
        .iter()
        .map(|(name, rr_type)| {
            format!(
                "<ResourceRecordSetProtectionKey><RecordName>{name}</RecordName>\
                 <RecordType>{rr_type}</RecordType></ResourceRecordSetProtectionKey>"
            )
        })
        .collect();
    call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrsetprotection/delete"),
        &format!(
            "<DeleteResourceRecordSetProtectionsRequest \
             xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
             <Protections>{entries}</Protections>\
             </DeleteResourceRecordSetProtectionsRequest>"
        ),
    )
    .await
}

/// Every protection the listing reports, as `(RecordName, RecordType)` in the order it
/// reports them, paging at `page_size`.
async fn listed_protections(
    router: &MultiServiceRouter,
    case: &str,
    zone_id: &str,
    page_size: Option<i32>,
) -> Vec<(String, String)> {
    let (pairs, _) = listed_protections_and_comments(router, case, zone_id, page_size).await;
    pairs
}

/// The protections the listing reports and, separately, the comments it carries, both in
/// document order.
///
/// The comment is OPTIONAL, so the two are read as two lists rather than zipped into pairs:
/// an entry that carries none would otherwise shift every later comment onto the wrong
/// protection.
async fn listed_protections_and_comments(
    router: &MultiServiceRouter,
    case: &str,
    zone_id: &str,
    page_size: Option<i32>,
) -> (Vec<(String, String)>, Vec<String>) {
    let mut seen = Vec::new();
    let mut comments = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..16 {
        let mut query: Vec<String> = Vec::new();
        if let Some(size) = page_size {
            query.push(format!("maxresults={size}"));
        }
        if let Some(at) = &token {
            query.push(format!("nexttoken={at}"));
        }
        let uri = if query.is_empty() {
            format!("/2013-04-01/hostedzone/{zone_id}/rrsetprotection")
        } else {
            format!(
                "/2013-04-01/hostedzone/{zone_id}/rrsetprotection?{}",
                query.join("&")
            )
        };
        let page = call(router, "GET", &uri, "").await;
        assert_eq!(
            page.status, 200,
            "case {case:?}: expected 200 from ListResourceRecordSetProtections, got {} with \
             body {}",
            page.status, page.body
        );
        let names = page.all("ResourceRecordSetProtection/RecordName");
        let types = page.all("ResourceRecordSetProtection/RecordType");
        if let Some(size) = page_size {
            assert!(
                names.len() <= size as usize,
                "case {case:?}: a page carries at most the maxresults asked for ({size}), got \
                 {}; body {}",
                names.len(),
                page.body
            );
        }
        assert_eq!(
            names.len(),
            types.len(),
            "case {case:?}: every reported protection names both its record name and its \
             record type; body {}",
            page.body
        );
        for (name, rr_type) in names.iter().zip(&types) {
            seen.push(((*name).to_string(), (*rr_type).to_string()));
        }
        for comment in page.all("ResourceRecordSetProtection/Comment") {
            comments.push(comment.to_string());
        }
        token = page.first("NextToken").map(str::to_string);
        if token.is_none() {
            return (seen, comments);
        }
    }
    panic!("case {case:?}: the protection listing did not finish within 16 pages");
}

/// One `<Change>` element for one action over one (name, type) pair.
fn change_element(action: &str, name: &str, rr_type: &str, value: &str) -> String {
    format!(
        "<Change><Action>{action}</Action><ResourceRecordSet><Name>{name}</Name>\
         <Type>{rr_type}</Type><TTL>300</TTL><ResourceRecords>\
         <ResourceRecord><Value>{value}</Value></ResourceRecord></ResourceRecords>\
         </ResourceRecordSet></Change>"
    )
}

/// Submit one change over one record set.
async fn submit_change(
    router: &MultiServiceRouter,
    zone_id: &str,
    action: &str,
    name: &str,
    rr_type: &str,
    value: &str,
) -> Reply {
    call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &change_batch_body(&change_element(action, name, rr_type, value), None),
    )
    .await
}

/// The canonical form of a record name, which is the form every name this service reports is
/// in: lower case and terminated by the root dot.
fn canonical(name: &str) -> String {
    let mut canonical = name.to_ascii_lowercase();
    if !canonical.ends_with('.') {
        canonical.push('.');
    }
    canonical
}

#[tokio::test]
async fn every_protection_round_trips_through_the_listing_in_record_set_order() {
    let router = router();
    let zone = create_zone_ok(&router, APEX, "protections-round-trip").await;

    // An empty zone reports the container with nothing in it, not an absent one.
    assert!(
        listed_protections(&router, "before any create", &zone, None)
            .await
            .is_empty(),
        "a zone nothing protected reports no protection"
    );

    let entries: String = PROTECTIONS.iter().map(protection_element).collect();
    let created = create_protections(&router, &zone, &entries).await;
    assert_eq!(
        created.status, 200,
        "expected 200 (501 = still scaffolded) from CreateResourceRecordSetProtections, got \
         {} with body {}",
        created.status, created.body
    );

    // The listing reports every protection, in the order record sets themselves list in:
    // by DNS name with the labels reversed, then by type.
    let (listed, comments) =
        listed_protections_and_comments(&router, "after the creates", &zone, None).await;
    let mut expected: Vec<(String, String, Option<&str>)> = PROTECTIONS
        .iter()
        .map(|row| {
            (
                canonical(row.record_name),
                row.record_type.to_string(),
                row.comment,
            )
        })
        .collect();
    expected.sort_by_key(|(name, rr_type, _)| {
        let mut labels: Vec<&str> = name.trim_end_matches('.').split('.').collect();
        labels.reverse();
        (labels.join("."), rr_type.clone())
    });
    assert_eq!(
        listed,
        expected
            .iter()
            .map(|(name, rr_type, _)| (name.clone(), rr_type.clone()))
            .collect::<Vec<_>>(),
        "the listing reports every protection in record-set order"
    );
    // The comments the listing carries are the ones the creates gave, in the same order —
    // and a protection created without one carries none, so there are fewer comments than
    // protections.
    assert_eq!(
        comments,
        expected
            .iter()
            .filter_map(|(_, _, comment)| comment.map(str::to_string))
            .collect::<Vec<_>>(),
        "the listing carries the comment of each protection that was given one"
    );
    for row in PROTECTIONS {
        assert!(
            listed
                .iter()
                .any(|(name, rr_type)| name == &canonical(row.record_name)
                    && rr_type == row.record_type),
            "case {:?}: the listing reports this protection; got {listed:?}",
            row.case
        );
    }

    // A page no longer than the size asked for still enumerates every protection, in the
    // same order.
    let paged = listed_protections(&router, "one protection per page", &zone, Some(1)).await;
    assert_eq!(
        paged, listed,
        "paging the listing one protection at a time enumerates the same protections"
    );

    // The position a listing starts at is the record sets' own: the name and type asked for.
    let from = call(
        &router,
        "GET",
        &format!(
            "/2013-04-01/hostedzone/{zone}/rrsetprotection?name=www.protected.example.com&\
             type=CNAME"
        ),
        "",
    )
    .await;
    assert_eq!(
        from.status, 200,
        "expected 200 from the positioned listing, got {} with body {}",
        from.status, from.body
    );
    let positioned: Vec<(String, String)> = from
        .all("ResourceRecordSetProtection/RecordName")
        .into_iter()
        .map(str::to_string)
        .zip(
            from.all("ResourceRecordSetProtection/RecordType")
                .into_iter()
                .map(str::to_string),
        )
        .collect();
    let want: Vec<(String, String)> = listed
        .iter()
        .skip_while(|(name, rr_type)| {
            !(name == "www.protected.example.com." && rr_type == "CNAME")
        })
        .cloned()
        .collect();
    assert_eq!(
        positioned, want,
        "a positioned listing begins at the name and type it was given; body {}",
        from.body
    );

    // A type without a name names no position in that order.
    let typeless = call(
        &router,
        "GET",
        &format!("/2013-04-01/hostedzone/{zone}/rrsetprotection?type=CNAME"),
        "",
    )
    .await;
    assert_eq!(
        (typeless.status, typeless.error_code()),
        (400, "InvalidInput"),
        "a start type without a start name is refused; body {}",
        typeless.body
    );
}

/// One row of the change table: the action, the pair it names, and whether the zone protects
/// that pair.
struct ChangeRow {
    case: &'static str,
    action: &'static str,
    record_name: &'static str,
    record_type: &'static str,
    value: &'static str,
    protected: bool,
}

const CHANGES: &[ChangeRow] = &[
    ChangeRow {
        case: "creating a protected record set",
        action: "CREATE",
        record_name: "www.protected.example.com",
        record_type: "TXT",
        value: "\"v=spf1 -all\"",
        protected: true,
    },
    ChangeRow {
        case: "upserting a protected record set",
        action: "UPSERT",
        record_name: "www.protected.example.com",
        record_type: "TXT",
        value: "\"v=spf1 -all\"",
        protected: true,
    },
    ChangeRow {
        case: "deleting a protected record set",
        action: "DELETE",
        record_name: "www.protected.example.com",
        record_type: "TXT",
        value: "\"v=spf1 -all\"",
        protected: true,
    },
    ChangeRow {
        case: "upserting a record set of the same name, another type",
        action: "UPSERT",
        record_name: "www.protected.example.com",
        record_type: "A",
        value: "192.0.2.10",
        protected: false,
    },
    ChangeRow {
        case: "upserting a record set of another name, the protected type",
        action: "UPSERT",
        record_name: "other.protected.example.com",
        record_type: "TXT",
        value: "\"v=spf1 -all\"",
        protected: false,
    },
];

/// The comment the protection under test carries, which the refusal of a change to it
/// includes: "When Route 53 rejects a `ChangeResourceRecordSets` request because of this
/// protection, the error message includes the comment."
const PROTECTION_COMMENT: &str = "owned by the platform team";

#[tokio::test]
async fn a_change_to_a_protected_record_set_is_refused_whatever_it_asks_for() {
    let router = router();
    let zone = create_zone_ok(&router, APEX, "protections-change-gate").await;

    let protected = create_protections(
        &router,
        &zone,
        &format!(
            "<ResourceRecordSetProtectionConfig>\
             <RecordName>www.protected.example.com</RecordName><RecordType>TXT</RecordType>\
             <Comment>{PROTECTION_COMMENT}</Comment></ResourceRecordSetProtectionConfig>"
        ),
    )
    .await;
    assert_eq!(
        protected.status, 200,
        "expected 200 from CreateResourceRecordSetProtections, got {} with body {}",
        protected.status, protected.body
    );

    for row in CHANGES {
        let reply = submit_change(
            &router,
            &zone,
            row.action,
            row.record_name,
            row.record_type,
            row.value,
        )
        .await;
        if !row.protected {
            assert_eq!(
                reply.status, 200,
                "case {:?}: a change to an unprotected record set is served, got {} with body \
                 {}",
                row.case, reply.status, reply.body
            );
            continue;
        }
        assert_eq!(
            (reply.status, reply.error_code()),
            (400, "InvalidChangeBatch"),
            "case {:?}: a change to a protected record set is refused; body {}",
            row.case,
            reply.body
        );
        let message = reply.first("Error/Message").unwrap_or("");
        assert!(
            message.contains("www.protected.example.com.")
                && message.contains(row.record_type)
                && message.contains(PROTECTION_COMMENT),
            "case {:?}: the refusal names the protected record set and the protection's \
             comment, got {message:?}",
            row.case
        );
    }

    // The protection is what refuses the change, so removing it is what lets the change
    // through — and the record set the earlier refusals named is written by the same request
    // that was refused before.
    let removed = delete_protections(&router, &zone, &[("www.protected.example.com", "TXT")]).await;
    assert_eq!(
        removed.status, 200,
        "expected 200 from DeleteResourceRecordSetProtections, got {} with body {}",
        removed.status, removed.body
    );
    assert!(
        listed_protections(&router, "after the delete", &zone, None)
            .await
            .is_empty(),
        "a deleted protection is reported by no listing"
    );
    let served = submit_change(
        &router,
        &zone,
        "CREATE",
        "www.protected.example.com",
        "TXT",
        "\"v=spf1 -all\"",
    )
    .await;
    assert_eq!(
        served.status, 200,
        "once the protection is gone the change is served, got {} with body {}",
        served.status, served.body
    );
}

#[tokio::test]
async fn a_protection_batch_is_all_or_nothing() {
    let router = router();
    let zone = create_zone_ok(&router, APEX, "protections-batch").await;

    // One entry the zone cannot protect refuses the WHOLE batch, and the refusal names each
    // failing entry with the reason it failed.
    let outside = create_protections(
        &router,
        &zone,
        &format!(
            "{}{}",
            protection_element(&PROTECTIONS[0]),
            "<ResourceRecordSetProtectionConfig><RecordName>www.example.org</RecordName>\
             <RecordType>A</RecordType></ResourceRecordSetProtectionConfig>"
        ),
    )
    .await;
    assert_eq!(
        (outside.status, outside.error_code()),
        (400, "InvalidResourceRecordSetProtectionBatch"),
        "a batch with an entry outside the zone is refused; body {}",
        outside.body
    );
    assert_eq!(
        outside.all("Errors/member/RecordName"),
        vec!["www.example.org"],
        "the refusal names the failing entry only; body {}",
        outside.body
    );
    assert_eq!(
        outside.all("Errors/member/Code"),
        vec!["InvalidInput"],
        "an entry that is not a valid entry fails as InvalidInput; body {}",
        outside.body
    );
    assert!(
        listed_protections(&router, "after the refused batch", &zone, None)
            .await
            .is_empty(),
        "a refused batch creates no protection at all"
    );

    // The same (name, type) pair twice in one request asks for one protection twice.
    let repeated = create_protections(
        &router,
        &zone,
        &format!(
            "{}{}",
            protection_element(&PROTECTIONS[0]),
            protection_element(&PROTECTIONS[0])
        ),
    )
    .await;
    assert_eq!(
        (repeated.status, repeated.error_code()),
        (400, "InvalidResourceRecordSetProtectionBatch"),
        "a batch naming one pair twice is refused; body {}",
        repeated.body
    );

    // A batch whose every entry is already protected is its OWN refusal: "A protection
    // already exists for every name and type in the request, so Route 53 didn't create any
    // protections."
    let created = create_protections(&router, &zone, &protection_element(&PROTECTIONS[0])).await;
    assert_eq!(
        created.status, 200,
        "expected 200 from CreateResourceRecordSetProtections, got {} with body {}",
        created.status, created.body
    );
    let all_exist = create_protections(&router, &zone, &protection_element(&PROTECTIONS[0])).await;
    assert_eq!(
        (all_exist.status, all_exist.error_code()),
        (409, "ProtectionAlreadyExists"),
        "a batch whose every entry already exists is a conflict; body {}",
        all_exist.body
    );
    assert_eq!(
        all_exist.all("Errors/member/Code"),
        vec!["ProtectionAlreadyExists"],
        "the conflict lists the entries that already have a protection; body {}",
        all_exist.body
    );

    // A batch where only SOME entries already exist is the batch refusal instead.
    let mixed = create_protections(
        &router,
        &zone,
        &format!(
            "{}{}",
            protection_element(&PROTECTIONS[0]),
            protection_element(&PROTECTIONS[1])
        ),
    )
    .await;
    assert_eq!(
        (mixed.status, mixed.error_code()),
        (400, "InvalidResourceRecordSetProtectionBatch"),
        "a batch that fails for a mix of reasons is the batch refusal; body {}",
        mixed.body
    );

    // A delete names protections the zone holds: an entry it holds none for fails as
    // ProtectionNotFound, and the whole batch is refused.
    let missing = delete_protections(
        &router,
        &zone,
        &[
            (PROTECTIONS[0].record_name, PROTECTIONS[0].record_type),
            ("absent.protected.example.com", "A"),
        ],
    )
    .await;
    assert_eq!(
        (missing.status, missing.error_code()),
        (400, "InvalidResourceRecordSetProtectionBatch"),
        "a delete naming a protection the zone does not hold is refused; body {}",
        missing.body
    );
    assert_eq!(
        missing.all("Errors/member/Code"),
        vec!["ProtectionNotFound"],
        "an entry the zone holds no protection for fails as ProtectionNotFound; body {}",
        missing.body
    );
    assert_eq!(
        listed_protections(&router, "after the refused delete", &zone, None)
            .await
            .len(),
        1,
        "a refused delete removes no protection at all"
    );
}

#[tokio::test]
async fn a_protection_belongs_to_the_zone_it_was_created_in() {
    let router = router();
    let zone = create_zone_ok(&router, APEX, "protections-zone-scope").await;
    let other = create_zone_ok(&router, "other.example.com", "protections-other-zone").await;
    create_protections(&router, &zone, &protection_element(&PROTECTIONS[0])).await;

    // The protection is the first zone's: the second zone reports none, and the change the
    // first zone refuses the second zone serves.
    assert!(
        listed_protections(&router, "the other zone", &other, None)
            .await
            .is_empty(),
        "a protection is reported only by the zone it was created in"
    );

    // A zone id nothing created is a not-found on every one of the three operations.
    let absent = "ZZZZZZZZZZZZZZ";
    for (case, reply) in [
        (
            "the create",
            create_protections(&router, absent, &protection_element(&PROTECTIONS[0])).await,
        ),
        (
            "the delete",
            delete_protections(
                &router,
                absent,
                &[(PROTECTIONS[0].record_name, PROTECTIONS[0].record_type)],
            )
            .await,
        ),
        (
            "the listing",
            call(
                &router,
                "GET",
                &format!("/2013-04-01/hostedzone/{absent}/rrsetprotection"),
                "",
            )
            .await,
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
