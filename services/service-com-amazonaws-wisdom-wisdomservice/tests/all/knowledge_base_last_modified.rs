// SPDX-License-Identifier: CC0-1.0

//! When and WHERE a knowledge base was last written, as every answer that reports one
//! states it — over the wire, through the same [`MultiServiceRouter`] the production
//! emulator mounts.
//!
//! The rule under test, asserted over a TABLE of creates rather than one recorded request:
//! every answer carrying a knowledge base reports `lastModifiedTime`, the moment that
//! record was last written, and `lastModifiedRegion`, the Region that write was served in
//! — so a create reports the create's own instant and the Region its request was served
//! in, a later read of the same record reports the same pair, and a read never moves
//! either.
//!
//! The rows differ along what the rule generalises over: the Region the request is served
//! in (three of them, from different partitions' naming shapes), the type of the knowledge
//! base, and whether it was created with the optional configuration members.
//!
//! The harness is `content_api_refusals`'s, whose emulator signs its requests for a Region
//! this suite chooses per row.

use std::time::SystemTime;

use serde_json::{json, Value};

use super::content_api_refusals::{label, Emulator, Reply};

/// The Regions the rows are served in: a long three-part name, a two-part one, and one
/// whose middle word is not a compass point — so no row is the shape of the others.
const REGIONS: [&str; 3] = ["ap-southeast-4", "us-west-2", "eu-central-1"];

/// The `KnowledgeBaseType` values a create may name
/// (`smithy_query(query="shape",shape="KnowledgeBaseType")`).
const TYPES: [&str; 3] = ["CUSTOM", "EXTERNAL", "QUICK_RESPONSES"];

/// One create: the Region it is served in, the type it names, and the optional members it
/// carries.
struct Case {
    region: &'static str,
    kind: &'static str,
    extra: Value,
}

fn cases() -> Vec<Case> {
    vec![
        Case {
            region: REGIONS[0],
            kind: TYPES[0],
            extra: json!({}),
        },
        Case {
            region: REGIONS[1],
            kind: TYPES[1],
            extra: json!({ "description": "an external knowledge base" }),
        },
        Case {
            region: REGIONS[2],
            kind: TYPES[2],
            extra: json!({
                "description": "a quick response knowledge base",
                "renderingConfiguration": { "templateUri": "https://example.invalid/{{id}}" },
                "tags": { "owner": "ops" }
            }),
        },
    ]
}

/// The two members every answer carrying a knowledge base reports about its own last
/// write, named as the wire names them.
const LAST_MODIFIED_TIME: &str = "/knowledgeBase/lastModifiedTime";
const LAST_MODIFIED_REGION: &str = "/knowledgeBase/lastModifiedRegion";

/// The epoch-seconds instant of `at`, as a `restJson1` timestamp carries it.
fn epoch_seconds(at: SystemTime) -> f64 {
    at.duration_since(SystemTime::UNIX_EPOCH)
        .expect("an instant after the epoch")
        .as_secs_f64()
}

/// The Region field of a Wisdom ARN — `arn:aws:wisdom:<region>:<account>:<resource>`.
fn arn_region(arn: &str) -> String {
    arn.split(':').nth(3).unwrap_or_default().to_string()
}

/// Assert the pair `reply` reports is the Region the call was served in and an instant
/// inside the window the call ran in.
fn assert_last_modified(case: &str, reply: &Reply, region: &str, window: (f64, f64)) {
    assert_eq!(
        reply.string(LAST_MODIFIED_REGION),
        region,
        "case {case:?}: expected the Region the write was served in, got {}",
        reply.body
    );
    let reported = reply.number(LAST_MODIFIED_TIME).unwrap_or_else(|| {
        panic!("case {case:?}: expected an epoch-seconds lastModifiedTime, got {}", reply.body)
    });
    assert!(
        reported >= window.0 && reported <= window.1,
        "case {case:?}: expected the instant of the write, inside [{}, {}], got {reported}",
        window.0,
        window.1
    );
}

/// RULE: a create reports when and where the record it minted was last written, and a
/// later read of that record reports the same pair.
#[tokio::test]
async fn a_knowledge_base_reports_when_and_where_it_was_last_written() {
    for (index, case) in cases().into_iter().enumerate() {
        let label_of_case = format!("a {} knowledge base in {}", case.kind, case.region);
        let emulator = Emulator::in_region(case.region);
        let mut body = json!({
            "name": format!("last-modified-{index}"),
            "knowledgeBaseType": case.kind,
        });
        if let Some(members) = case.extra.as_object() {
            for (member, value) in members {
                body[member.clone()] = value.clone();
            }
        }

        // The window the create ran in. Generous by construction: it opens before the call
        // and closes after it, so nothing here depends on how fast the host is.
        let before = epoch_seconds(SystemTime::now());
        let created = emulator.send("POST", "/knowledgeBases", Some(body)).await;
        let after = epoch_seconds(SystemTime::now());
        assert_eq!(
            created.status, 200,
            "case {label_of_case:?}: expected HTTP 200, got {} with {}",
            created.status, created.body
        );
        assert_last_modified(&label_of_case, &created, case.region, (before, after));

        let knowledge_base_id = created.string("/knowledgeBase/knowledgeBaseId");
        let knowledge_base_arn = created.string("/knowledgeBase/knowledgeBaseArn");
        // The Region reported is the record's OWN, which is the one its ARN names: the two
        // cannot disagree about where the knowledge base lives.
        assert_eq!(
            created.string(LAST_MODIFIED_REGION),
            arn_region(&knowledge_base_arn),
            "case {label_of_case:?}: the Region reported must be the one the record's ARN \
             names, got {}",
            created.body
        );

        // A read of the stored record reports the same pair, in either label form, and
        // reading it does not move either value.
        for (form, addressed) in [
            ("by id", knowledge_base_id.as_str()),
            ("by ARN", knowledge_base_arn.as_str()),
        ] {
            let case_label = format!("{label_of_case}, read {form}");
            let read = emulator
                .send(
                    "GET",
                    &format!("/knowledgeBases/{}", label(addressed)),
                    None,
                )
                .await;
            assert_eq!(
                read.status, 200,
                "case {case_label:?}: expected HTTP 200, got {} with {}",
                read.status, read.body
            );
            assert_eq!(
                read.field(LAST_MODIFIED_REGION),
                created.field(LAST_MODIFIED_REGION),
                "case {case_label:?}: a read reports the Region the create reported, got {}",
                read.body
            );
            assert_eq!(
                read.number(LAST_MODIFIED_TIME),
                created.number(LAST_MODIFIED_TIME),
                "case {case_label:?}: a read reports the instant the create reported, got {}",
                read.body
            );
        }
    }
}

/// RULE: both members are reported for EVERY knowledge base the account holds, so a
/// client that reads either never finds a null — including on a record created by a
/// retried create, which replays the first call's answer rather than minting a second
/// record.
#[tokio::test]
async fn a_replayed_create_reports_the_pair_the_first_call_reported() {
    let emulator = Emulator::in_region(REGIONS[1]);
    let body = json!({
        "name": "last-modified-idempotent",
        "knowledgeBaseType": TYPES[0],
        "clientToken": "a-client-token-for-this-create",
    });

    let first = emulator
        .send("POST", "/knowledgeBases", Some(body.clone()))
        .await;
    assert_eq!(
        first.status, 200,
        "case \"the first create\": expected HTTP 200, got {} with {}",
        first.status, first.body
    );
    let replayed = emulator.send("POST", "/knowledgeBases", Some(body)).await;
    assert_eq!(
        replayed.status, 200,
        "case \"the retried create\": expected HTTP 200, got {} with {}",
        replayed.status, replayed.body
    );
    assert_eq!(
        replayed.string("/knowledgeBase/knowledgeBaseId"),
        first.string("/knowledgeBase/knowledgeBaseId"),
        "case \"the retried create\": it must replay the record the first call minted, got {}",
        replayed.body
    );
    assert_eq!(
        (
            replayed.field(LAST_MODIFIED_REGION).cloned(),
            replayed.number(LAST_MODIFIED_TIME)
        ),
        (
            first.field(LAST_MODIFIED_REGION).cloned(),
            first.number(LAST_MODIFIED_TIME)
        ),
        "case \"the retried create\": it must report the first call's pair, got {}",
        replayed.body
    );
}
