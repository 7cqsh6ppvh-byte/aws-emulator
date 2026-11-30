// SPDX-License-Identifier: CC0-1.0

//! The ONE `QuickResponseData` declaration of this crate, pinned where a model refresh
//! can break it.
//!
//! This crate's model snapshot does not declare `attributeList`, so the type every
//! quick-response answer carries is generated from the overlay model beside the snapshot
//! and declared from the module the op-stub generator does not write
//! (`src/ops/types_local/mod.rs`, reached as `crate::service::types_local`), while the
//! generated `shared_types.rs` re-exports it. The rules under test:
//!
//! * there is exactly ONE `QuickResponseData` type in the crate — the one the local
//!   declaration renders — whether it is reached through the generated `ops::types` or
//!   through the module that declares it, so no path can answer with a narrower shape;
//! * every operation that answers with a `QuickResponseData` reports the members that one
//!   declaration carries and no others: each `@required` member of the overlay, the
//!   locally declared `attributeList`, nothing the overlay does not declare, and the same
//!   member set from `CreateQuickResponse`, `GetQuickResponse` and `UpdateQuickResponse`
//!   for one record.
//!
//! The expected member set is read from the overlay model itself rather than listed here,
//! so the wire is checked against the declaration it is generated from. The companion
//! suite `quick_response_optional_members.rs` checks the overlay against the snapshot and
//! the VALUES each member reports; this one checks the DECLARATION reaches every answer.
//!
//! The suite reuses `quick_response.rs`'s harness: the same router, the same signed
//! region, the same knowledge-base helper.

use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

use super::quick_response::{Emulator, Reply, CONTENT_TYPE_MARKDOWN, CONTENT_TYPE_PLAIN};

// The two paths the type is reachable by: the generated type module every handler reads
// through `use super::types::*`, and the hand-authored module that declares it. A function
// from one to the other compiles only while they are one type.
use service_com_amazonaws_qconnect_wisdomservice::ops::types::QuickResponseData as ThroughGeneratedTypes;
use service_com_amazonaws_qconnect_wisdomservice::service::types_local::quick_response_data_types::QuickResponseData as ThroughLocalDeclaration;

/// The overlay model the local `QuickResponseData` is generated from, embedded at compile
/// time so the member set asserted on the wire is the declared one.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shape the local declaration is of.
const DATA_SHAPE: &str = "com.amazonaws.qconnect#QuickResponseData";

/// The member this crate declares locally, which the snapshot does not.
const LOCAL_MEMBER: &str = "attributeList";

/// The members the overlay declares for [`DATA_SHAPE`], as they are spelled on the wire.
fn declared_members() -> Map<String, Value> {
    let parsed: Value = serde_json::from_str(OVERLAY).expect("the overlay must be JSON");
    parsed["shapes"][DATA_SHAPE]["members"]
        .as_object()
        .expect("the overlay declares the quick-response members")
        .clone()
}

/// The members of [`DATA_SHAPE`] the overlay marks `@required`, which every answer
/// carrying one must therefore report.
fn required_members() -> BTreeSet<String> {
    declared_members()
        .iter()
        .filter(|(_, declared)| !declared["traits"]["smithy.api#required"].is_null())
        .map(|(member, _)| member.clone())
        .collect()
}

/// One create, and the knowledge-base-scoped name it writes its record under.
#[derive(Debug, Clone)]
struct Case {
    label: &'static str,
    name: &'static str,
    body: fn(&str) -> Value,
}

/// The table: one row per axis the declaration is reported over — a create naming no
/// optional member, one naming every member the type reports a stored value for, each
/// modelled media type, and a content that names contact attributes against one that names
/// none.
fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "a create naming no optional member at all",
            name: "declaration-bare",
            body: |name| json!({ "name": name, "content": { "content": "Hello there." } }),
        },
        Case {
            label: "a create naming every optional member it accepts",
            name: "declaration-full",
            body: |name| {
                json!({
                    "name": name,
                    "content": { "content": "Hi {{Customer.FirstName}}, your order ships today." },
                    "contentType": CONTENT_TYPE_MARKDOWN,
                    "description": "every optional member named",
                    "shortcutKey": "ship",
                    "isActive": false,
                    "channels": ["Chat", "Email"],
                    "language": "ja_JP",
                    "groupingConfiguration": {
                        "criteria": "RoutingProfileArn",
                        "values": ["arn:aws:connect:eu-west-1:000000000000:instance/0/routing-profile/1"]
                    },
                    "tags": { "team": "support" }
                })
            },
        },
        Case {
            label: "the plain-text media type, with a content naming two attributes",
            name: "declaration-plain",
            body: |name| {
                json!({
                    "name": name,
                    "content": { "content": "{{Customer.FirstName}} / {{Order.Id}}" },
                    "contentType": CONTENT_TYPE_PLAIN
                })
            },
        },
        Case {
            label: "the richtext media type, with a content naming no attribute",
            name: "declaration-markdown",
            body: |name| {
                json!({
                    "name": name,
                    "content": { "content": "# Heading\n\nthe rich reply" },
                    "contentType": CONTENT_TYPE_MARKDOWN
                })
            },
        },
    ]
}

/// The member names the `quickResponse` of one answer carries.
fn reported_members(case: &Case, reply: &Reply, source: &str) -> BTreeSet<String> {
    let label = case.label;
    assert_eq!(
        reply.status, 200,
        "case {label:?} ({source}): expected HTTP 200, got {} with body {}",
        reply.status, reply.body
    );
    reply
        .field("/quickResponse")
        .and_then(Value::as_object)
        .unwrap_or_else(|| {
            panic!(
                "case {label:?} ({source}): the answer carries no quickResponse object, got {}",
                reply.body
            )
        })
        .keys()
        .cloned()
        .collect()
}

#[test]
fn the_crate_has_one_quick_response_data_type() {
    // Compiles only while both paths name one type: a value of the generated module's
    // type is returned as the declaring module's.
    fn one_type(data: ThroughGeneratedTypes) -> ThroughLocalDeclaration {
        data
    }
    let _: fn(ThroughGeneratedTypes) -> ThroughLocalDeclaration = one_type;
    assert_eq!(
        std::any::type_name::<ThroughGeneratedTypes>(),
        std::any::type_name::<ThroughLocalDeclaration>(),
        "the generated type module and the module declaring QuickResponseData must resolve \
         one type, got {} and {}",
        std::any::type_name::<ThroughGeneratedTypes>(),
        std::any::type_name::<ThroughLocalDeclaration>()
    );
}

#[test]
fn the_overlay_declares_the_locally_added_member_as_required_of_nothing() {
    // The member the snapshot omits is OPTIONAL in the overlay, so the one declaration
    // stays assignable from a record that names no contact attribute.
    let declared = declared_members();
    assert!(
        declared.contains_key(LOCAL_MEMBER),
        "the overlay must declare {LOCAL_MEMBER}, got the members {:?}",
        declared.keys().collect::<Vec<_>>()
    );
    assert!(
        !required_members().contains(LOCAL_MEMBER),
        "{LOCAL_MEMBER} must not be declared @required, got the required members {:?}",
        required_members()
    );
}

#[tokio::test]
async fn every_operation_answering_with_a_quick_response_reports_the_declared_members() {
    let emulator = Emulator::new();
    let knowledge_base = emulator.knowledge_base_id("declaration-kb").await;
    let declared: BTreeSet<String> = declared_members().keys().cloned().collect();
    let required = required_members();

    for case in cases() {
        let label = case.label;
        let created = emulator
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base}/quickResponses"),
                Some((case.body)(case.name)),
            )
            .await;
        let quick_response_id = created
            .string("/quickResponse/quickResponseId")
            .unwrap_or_else(|| {
                panic!(
                    "case {label:?}: the create answered no quickResponseId, got {}",
                    created.body
                )
            });
        let read = emulator
            .send(
                "GET",
                &format!("/knowledgeBases/{knowledge_base}/quickResponses/{quick_response_id}"),
                None,
            )
            .await;
        // The update names one member, so the record it leaves — and every answer about it
        // from then on, the update's own included — carries that member too.
        let updated = emulator
            .send(
                "POST",
                &format!("/knowledgeBases/{knowledge_base}/quickResponses/{quick_response_id}"),
                Some(json!({ "description": "read back through the declaration" })),
            )
            .await;
        let read_again = emulator
            .send(
                "GET",
                &format!("/knowledgeBases/{knowledge_base}/quickResponses/{quick_response_id}"),
                None,
            )
            .await;

        let answers = [
            ("the create's answer", &created, 0usize),
            ("the read of the stored record", &read, 0),
            ("the update's answer", &updated, 1),
            ("the read of the updated record", &read_again, 1),
        ];
        let mut sets = Vec::new();
        for (source, reply, record_state) in answers {
            let reported = reported_members(&case, reply, source);
            let undeclared: Vec<&String> =
                reported.difference(&declared).collect();
            assert!(
                undeclared.is_empty(),
                "case {label:?} ({source}): the answer reports members the one declaration \
                 does not declare: {undeclared:?}"
            );
            let missing: Vec<&String> = required.difference(&reported).collect();
            assert!(
                missing.is_empty(),
                "case {label:?} ({source}): the answer omits required members {missing:?}, \
                 reported {reported:?}"
            );
            assert!(
                reported.contains(LOCAL_MEMBER),
                "case {label:?} ({source}): the answer omits {LOCAL_MEMBER}, reported \
                 {reported:?}"
            );
            assert_eq!(
                reply.string("/quickResponse/quickResponseId").as_deref(),
                Some(quick_response_id.as_str()),
                "case {label:?} ({source}): every answer must report the same record's id, \
                 got {:?}",
                reply.field("/quickResponse/quickResponseId")
            );
            sets.push((source, record_state, reported));
        }

        // Two answers about the SAME state of one record report the same member set: the
        // create against the read that follows it, and the update against the read that
        // follows that.
        for state in [0usize, 1] {
            let about: Vec<&(&str, usize, BTreeSet<String>)> =
                sets.iter().filter(|(_, which, _)| *which == state).collect();
            let (first_source, _, first) = about[0];
            for (source, _, reported) in &about[1..] {
                assert_eq!(
                    reported, first,
                    "case {label:?}: {source} must report the same member set as \
                     {first_source} for one record, got {reported:?} against {first:?}"
                );
            }
        }
    }
}
