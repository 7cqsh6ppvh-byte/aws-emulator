// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the PERMISSION a `PutBucketLogging` target grant may carry, and for
//! the local declaration that admits it.
//!
//! RULE: a `TargetGrants` grant is a grant on the log objects a bucket's server access logs
//! are delivered as, named by the very same `Grantee` every other grant in this API names its
//! grantee by, so it is admitted with any permission of S3's access control list vocabulary
//! (`smithy_query(query="shape",shape="Permission")`: `FULL_CONTROL`, `WRITE`, `WRITE_ACP`,
//! `READ`, `READ_ACP`) — the grant every server-access-logging setup needs, the log delivery
//! group with `READ_ACP`, among them. The published model snapshot targets
//! `TargetGrant$Permission` at a narrower three-value logging-permission enum, which would
//! refuse the two `_ACP` permissions as values outside the type, so the type is declared from
//! an overlay model beside the snapshot instead (`smithy-model/LOCAL-ADDITIONS.md`).
//!
//! Both halves of that are pinned here:
//!
//! 1. The overlay restates the snapshot exactly but for the permissions it adds, and the
//!    catalogue beside the local type is the overlay's own value set — which is the access
//!    control list vocabulary every grant of this service is judged against.
//! 2. On the wire: every admitted permission is stored and reported back by
//!    `GetBucketLogging` unchanged, for every grantee form a grant may name, and a permission
//!    outside the set is refused with the code a document the published schema does not admit
//!    earns, leaving the bucket's stored status exactly as it was.
//!
//! Every assertion drives a real HTTP request through the router (the harness the
//! bucket-lifecycle suite owns), so what is pinned is the wire behaviour rather than any
//! handler's internals.

use serde_json::{Map, Value};

use service_com_amazonaws_s3_amazons3::ops::types::{
    ADMITTED_TARGET_GRANT_PERMISSIONS, BUCKET_LOGS_PERMISSION_VALUES, PERMISSION_VALUES,
};
use service_com_amazonaws_s3_amazons3::state::{
    GRANTEE_CANONICAL_USER, GRANTEE_GROUP, LOG_DELIVERY_GROUP_URI, MALFORMED_XML_CODE,
};
use smithy_server_runtime::MultiServiceRouter;

use super::bucket_lifecycle::{create_bucket, router, send, Answer};

/// The published model snapshot this crate is generated from, embedded at compile time so the
/// local declaration is checked against the model rather than against a copy of it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-s3-amazons3.json"
));

/// The overlay model the local declaration is generated from, embedded for the same reason:
/// what it restates of the snapshot must still match it.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shape the overlay restates with values of its own, and the values it adds: the logging
/// permission enum, which the snapshot declares without the two `_ACP` permissions.
const RESTATED_WITH_LOCAL_VALUES: (&str, [&str; 2]) = (
    "com.amazonaws.s3#BucketLogsPermission",
    ["READ_ACP", "WRITE_ACP"],
);

/// The shape the local type is declared from.
const DECLARED_FROM_OVERLAY: &str = "com.amazonaws.s3#TargetGrant";

/// The shape the overlay restates as the TYPE it is and nothing more: codegen reads only a
/// structure-typed member's target TYPE (`classify_member`), and this one's own declaration —
/// its members, their targets and their traits — comes from the snapshot, where the `Grantee`
/// type itself is declared.
const RESTATED_AS_A_TYPE_ONLY: &str = "com.amazonaws.s3#Grantee";

/// The XML namespace botocore puts on an S3 request payload.
const XMLNS: &str = "http://s3.amazonaws.com/doc/2006-03-01/";

/// The namespace `Grantee$Type` travels in as an XML ATTRIBUTE.
const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

/// A canonical user id a grant may name a grantee by — any opaque id, since this emulator
/// serves one account and S3 resolves such an id against the account namespace.
const A_CANONICAL_USER_ID: &str = "8a6925ce4adf588a4532142d3f74dd8c71fa124b1ddee97f21c32aa379004fef";

/// The `shapes` object of one model document.
fn model_shapes(document: &str) -> Value {
    serde_json::from_str::<Value>(document)
        .expect("the model is JSON")
        .get("shapes")
        .expect("the model carries a shapes object")
        .clone()
}

/// The traits one declaration states that codegen reads, as a map — empty where it states
/// none of them.
///
/// What is kept is the `smithy.api` namespace: the `@enumValue`, `@xmlNamespace` and naming
/// traits the validating walk and the codec read. What is dropped is prose documentation,
/// which nothing reads off the overlay.
fn read_traits(declaration: &Value) -> Map<String, Value> {
    declaration["traits"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(trait_id, _)| trait_id.starts_with("smithy.api#"))
        .filter(|(trait_id, _)| trait_id.as_str() != "smithy.api#documentation")
        .map(|(trait_id, value)| (trait_id.clone(), value.clone()))
        .collect()
}

/// The declaration of one member, as codegen reads it: its target and the traits above.
fn as_read(declaration: &Value) -> Value {
    match declaration {
        Value::Null => Value::Null,
        _ => {
            let mut read = Map::new();
            read.insert("target".to_string(), declaration["target"].clone());
            read.insert("traits".to_string(), Value::Object(read_traits(declaration)));
            Value::Object(read)
        }
    }
}

/// The enum values one shape's declaration states, sorted.
fn enum_values(declaration: &Value) -> Vec<String> {
    let mut values: Vec<String> = declaration["members"]
        .as_object()
        .expect("the declaration carries members")
        .iter()
        .map(|(name, member)| {
            member["traits"]["smithy.api#enumValue"]
                .as_str()
                .unwrap_or(name.as_str())
                .to_string()
        })
        .collect();
    values.sort_unstable();
    values
}

#[test]
fn the_overlay_restates_the_snapshot_exactly_but_for_the_permissions_it_adds() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");

    let (local_enum, local_values) = RESTATED_WITH_LOCAL_VALUES;
    for (shape_id, declared) in restated {
        let case = shape_id.as_str();
        let modelled = &snapshot[case];
        assert!(
            !modelled.is_null(),
            "case {case}: the overlay restates a shape the snapshot does not declare"
        );
        assert_eq!(
            declared["type"], modelled["type"],
            "case {case}: expected the type the snapshot gives it, got {}",
            declared["type"]
        );
        if case == RESTATED_AS_A_TYPE_ONLY {
            // Restated as the type it is and nothing more — see the constant.
            assert_eq!(
                declared["members"].as_object().map(Map::len),
                Some(0),
                "case {case}: expected the type alone, got {}",
                declared["members"]
            );
            continue;
        }

        let modelled_members = modelled["members"].as_object().cloned().unwrap_or_default();
        let declared_members = declared["members"].as_object().cloned().unwrap_or_default();
        for (member, restated_member) in &declared_members {
            if case == local_enum && local_values.contains(&member.as_str()) {
                continue;
            }
            assert_eq!(
                as_read(restated_member),
                as_read(&modelled_members[member]),
                "case {case}: member {member} must be restated as the snapshot declares it, \
                 got {restated_member}"
            );
        }

        // Nothing the snapshot declares may be dropped: a member left out would be dropped
        // from the wire, and an enum value left out would be refused where the service admits
        // it.
        let dropped: Vec<&String> = modelled_members
            .keys()
            .filter(|member| !declared_members.contains_key(*member))
            .collect();
        assert!(
            dropped.is_empty(),
            "case {case}: every modelled member must be restated, dropped {dropped:?}"
        );
        let added: Vec<&str> = declared_members
            .keys()
            .filter(|member| !modelled_members.contains_key(*member))
            .map(String::as_str)
            .collect();
        let expected: Vec<&str> = match case == local_enum {
            true => local_values.to_vec(),
            false => Vec::new(),
        };
        assert_eq!(
            added, expected,
            "case {case}: expected only the local values the overlay adds, added {added:?}"
        );
    }

    // The shape the local type is declared from is restated, and the snapshot still declares
    // none of the local values: when it does, the local declaration should give way to the
    // modelled one.
    assert!(
        restated.contains_key(DECLARED_FROM_OVERLAY),
        "case {DECLARED_FROM_OVERLAY}: the overlay must restate the shape its local type is \
         declared from"
    );
    for local in local_values {
        assert!(
            !snapshot[local_enum]["members"]
                .as_object()
                .cloned()
                .unwrap_or_default()
                .contains_key(local),
            "case {local_enum}: the snapshot now declares {local}, so the local declaration \
             should give way to the modelled one"
        );
    }
}

#[test]
fn the_admitted_permission_catalogue_is_the_overlays_own_set() {
    // The catalogue beside the local type is held to the overlay's own enum values rather
    // than to whatever the service happens to accept.
    let overlay = model_shapes(OVERLAY);
    let (local_enum, _) = RESTATED_WITH_LOCAL_VALUES;
    let declared = enum_values(&overlay[local_enum]);
    let catalogue: Vec<String> = ADMITTED_TARGET_GRANT_PERMISSIONS
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    assert_eq!(
        catalogue, declared,
        "case \"the permission catalogue\": expected the overlay's value set {declared:?}, \
         got {catalogue:?}"
    );

    // And that set is S3's access control list vocabulary — the one every grant of this
    // service is judged against — rather than a set of this suite's own.
    let mut vocabulary: Vec<String> = PERMISSION_VALUES
        .iter()
        .map(|value| (*value).to_string())
        .collect();
    vocabulary.sort_unstable();
    assert_eq!(
        catalogue, vocabulary,
        "case \"the ACL vocabulary\": expected the permissions every grant is judged against \
         {vocabulary:?}, got {catalogue:?}"
    );

    // The snapshot's own narrower set is a SUBSET of it: what the overlay does is widen, so
    // nothing the snapshot admitted may have been lost.
    for published in BUCKET_LOGS_PERMISSION_VALUES {
        assert!(
            ADMITTED_TARGET_GRANT_PERMISSIONS.contains(published),
            "case {published:?}: a permission the snapshot publishes must still be admitted, \
             got {ADMITTED_TARGET_GRANT_PERMISSIONS:?}"
        );
    }
}

/// One grantee a target grant may name: the `Grantee$Type` attribute and the element that
/// names it with its value.
struct Grantee {
    case: &'static str,
    grantee_type: &'static str,
    element: &'static str,
    value: &'static str,
}

/// Every grantee FORM a grant may name, which is what the permission rule holds over beside
/// the permission itself: a predefined group named by its URI — the log delivery group, which
/// is the grantee a server-access-logging setup grants to — and an account named by its
/// canonical user id (`crate::state::validate_acl_grants` is the one rule that reads both).
const GRANTEES: [Grantee; 2] = [
    Grantee {
        case: "the log delivery group",
        grantee_type: GRANTEE_GROUP,
        element: "URI",
        value: LOG_DELIVERY_GROUP_URI,
    },
    Grantee {
        case: "a canonical user",
        grantee_type: GRANTEE_CANONICAL_USER,
        element: "ID",
        value: A_CANONICAL_USER_ID,
    },
];

/// The `BucketLoggingStatus` payload delivering a bucket's logs to `target` under `prefix`
/// with one grant of `permission` to `grantee`.
fn status_payload(target: &str, prefix: &str, grantee: &Grantee, permission: &str) -> String {
    format!(
        "<BucketLoggingStatus xmlns=\"{XMLNS}\"><LoggingEnabled>\
         <TargetBucket>{target}</TargetBucket>\
         <TargetGrants><Grant>\
         <Grantee xmlns:xsi=\"{XSI}\" xsi:type=\"{}\"><{element}>{}</{element}></Grantee>\
         <Permission>{permission}</Permission>\
         </Grant></TargetGrants>\
         <TargetPrefix>{prefix}</TargetPrefix>\
         </LoggingEnabled></BucketLoggingStatus>",
        grantee.grantee_type,
        grantee.value,
        element = grantee.element,
    )
}

/// `PUT /<bucket>?logging` — `PutBucketLogging` with the payload spelled out.
async fn put_logging(router: &MultiServiceRouter, bucket: &str, payload: &str) -> Answer {
    send(router, "PUT", &format!("/{bucket}?logging"), &[], payload).await
}

/// `GET /<bucket>?logging` — `GetBucketLogging`.
async fn get_logging(router: &MultiServiceRouter, bucket: &str) -> Answer {
    send(router, "GET", &format!("/{bucket}?logging"), &[], "").await
}

/// Create the bucket named `name`, asserting it was created.
async fn bucket(router: &MultiServiceRouter, name: &str) {
    let created = create_bucket(router, name, None, None).await;
    assert_eq!(
        created.status,
        200,
        "the bucket {name:?} must be created, got {} with body {:?}",
        created.status,
        String::from_utf8_lossy(&created.body)
    );
}

#[tokio::test]
async fn every_admitted_target_grant_permission_is_stored_and_reported_back() {
    let router = router();
    let target = "logging-grant-target";
    bucket(&router, target).await;

    // The catalogue comes from the model the type is declared from, so a declaration that
    // loses a permission cannot leave it untested; the grantee forms are the two a grant may
    // name. One bucket per case, so what a case reports is what its own put recorded.
    for grantee in &GRANTEES {
        for permission in ADMITTED_TARGET_GRANT_PERMISSIONS {
            let case = format!("{} granted {permission}", grantee.case);
            let source = format!(
                "logging-grant-{}-{}",
                grantee.element.to_ascii_lowercase(),
                permission.to_ascii_lowercase().replace('_', "-")
            );
            bucket(&router, &source).await;

            let prefix = format!("{}/", permission.to_ascii_lowercase());
            let payload = status_payload(target, &prefix, grantee, permission);
            let put = put_logging(&router, &source, &payload).await;
            assert_eq!(
                put.status,
                200,
                "case {case:?}: expected the put to answer 200, got {} with body {:?}",
                put.status,
                String::from_utf8_lossy(&put.body)
            );

            let reported = get_logging(&router, &source).await;
            assert_eq!(
                reported.status,
                200,
                "case {case:?}: expected the read to answer 200, got {} with body {:?}",
                reported.status,
                String::from_utf8_lossy(&reported.body)
            );
            assert_eq!(
                reported.element("TargetBucket"),
                Some(target.to_string()),
                "case {case:?}: expected the target bucket to be reported, got {:?}",
                reported.element("TargetBucket")
            );
            assert_eq!(
                reported.element("TargetPrefix"),
                Some(prefix.clone()),
                "case {case:?}: expected the target prefix {prefix:?}, got {:?}",
                reported.element("TargetPrefix")
            );
            assert_eq!(
                reported.elements("Permission"),
                vec![(*permission).to_string()],
                "case {case:?}: expected the grant's permission to be reported back, got {:?}",
                reported.elements("Permission")
            );
            assert_eq!(
                reported.elements(grantee.element),
                vec![grantee.value.to_string()],
                "case {case:?}: expected the grantee to be reported back, got {:?}",
                reported.elements(grantee.element)
            );
        }
    }
}

#[tokio::test]
async fn a_permission_outside_the_admitted_set_is_refused_and_stores_nothing() {
    let router = router();
    let target = "logging-grant-refusal-target";
    let source = "logging-grant-refusal-source";
    bucket(&router, target).await;
    bucket(&router, source).await;

    // A status the bucket really holds, so every refusal below can be shown to have left it
    // alone.
    let held = status_payload(target, "held/", &GRANTEES[0], "READ_ACP");
    let put = put_logging(&router, source, &held).await;
    assert_eq!(
        put.status,
        200,
        "the status to be preserved must be recorded first, got {} with body {:?}",
        put.status,
        String::from_utf8_lossy(&put.body)
    );

    // The rows differ along HOW the value falls outside the admitted set: a permission of
    // another API's vocabulary, an admitted permission spelled in another case (the set is
    // matched as written), a permission naming a verb S3 has no grant for, and the element
    // spelled empty.
    let rows: [(&str, &str); 4] = [
        ("a permission of another vocabulary", "s3:GetObject"),
        ("an admitted permission in another case", "read_acp"),
        ("a verb no grant names", "DELETE_ACP"),
        ("no permission at all", ""),
    ];
    for (case, permission) in rows {
        let payload = status_payload(target, "refused/", &GRANTEES[0], permission);
        let refused = put_logging(&router, source, &payload).await;
        assert_eq!(
            refused.status,
            400,
            "case {case:?}: expected HTTP 400 for a permission outside the admitted set, got \
             {} with body {:?}",
            refused.status,
            String::from_utf8_lossy(&refused.body)
        );
        assert_eq!(
            refused.error_code(),
            MALFORMED_XML_CODE,
            "case {case:?}: expected the {MALFORMED_XML_CODE:?} code, got {:?} with body {:?}",
            refused.error_code(),
            String::from_utf8_lossy(&refused.body)
        );

        let reported = get_logging(&router, source).await;
        assert_eq!(
            reported.element("TargetPrefix"),
            Some("held/".to_string()),
            "case {case:?}: a refused put must leave the stored status alone, got {:?}",
            reported.element("TargetPrefix")
        );
        assert_eq!(
            reported.elements("Permission"),
            vec!["READ_ACP".to_string()],
            "case {case:?}: a refused put must leave the stored grant alone, got {:?}",
            reported.elements("Permission")
        );
    }
}
