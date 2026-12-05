// SPDX-License-Identifier: CC0-1.0

//! Where this service states a constraint one of a COLLECTION's ELEMENTS broke, and in what
//! order it lists an enumerated type's admissible values.
//!
//! Every call goes through the production path: the service is mounted in the real
//! `MultiServiceRouter` by the harness [`crate::virtual_cluster_job_run_loop::Emr`] and
//! driven with restJson1 HTTP requests, so routing, deserialization, constraint validation
//! and the refusal wording all run exactly as they do for an AWS SDK client.
//!
//! The rules under test, each a property of the SERVICE rather than of one operation:
//!
//! 1. a constraint broken by an element of a collection member is stated ONCE at the
//!    COLLECTION member — no element position and no `member` step in the path — quoting the
//!    whole collection the request carried and nesting the ELEMENT shape's whole declared
//!    constraint set inside `Member must satisfy constraint: [ … ]`. So two offending
//!    elements of one collection are one validation error about one member;
//! 2. an enumerated type's value set is listed in the order of the hash table the layer in
//!    front of this service holds its admissible values in — ascending bucket of each
//!    value's string hash (`service_common::validation_message::hashed_enum_order`) — which
//!    is neither the order the model declares its members in nor the sorted one. The order
//!    belongs to the TYPE, so one enum reads the same way under every member carrying it.
//!
//! The table spans what the rules generalise over: which operation and member carries the
//! collection (three listings' `states`, plus `ListManagedEndpoints`' `types`), whether the
//! element shape is an enumerated type or a constrained string, how many values that type
//! declares (five and seven), how many of the submitted elements are offending and at which
//! position, and whether the collection also carried elements the member admits.

use serde_json::json;
use service_common::validation_message::hashed_enum_order;

use crate::managed_endpoint_listing::{create_endpoint, endpoint_body};
use crate::virtual_cluster_job_run_loop::{text, Answer, Emr};
use crate::virtual_cluster_scheduler_status::run_id;

/// `JobRunState` as the model declares it (smithy_query: shape `JobRunState`).
const JOB_RUN_STATES: [&str; 7] = [
    "PENDING",
    "SUBMITTED",
    "RUNNING",
    "FAILED",
    "CANCELLED",
    "CANCEL_PENDING",
    "COMPLETED",
];

/// `VirtualClusterState` as the model declares it (smithy_query: shape
/// `VirtualClusterState`).
const VIRTUAL_CLUSTER_STATES: [&str; 7] = [
    "RUNNING",
    "TERMINATING",
    "TERMINATED",
    "ARRESTED",
    "SUBMITTED",
    "BOOTSTRAPPING",
    "TERMINATED_WITH_ERRORS",
];

/// `EndpointState` as the model declares it (smithy_query: shape `EndpointState`).
const ENDPOINT_STATES: [&str; 5] = [
    "CREATING",
    "ACTIVE",
    "TERMINATING",
    "TERMINATED",
    "TERMINATED_WITH_ERRORS",
];

/// The whole constraint set `EndpointType` declares — `@length` 1..64 and `@pattern` `\S`
/// (smithy_query: shape `EndpointTypes`) — in the order a clause states them: the length
/// ceiling, its floor, then the expression as the model writes it.
const ENDPOINT_TYPE_SET: &str = "Member must have length less than or equal to 64, \
                                 Member must have length greater than or equal to 1, \
                                 Member must satisfy regular expression pattern: \\S";

/// One collection member under test: where it is served and what its elements must satisfy.
struct Collection {
    label: &'static str,
    /// The request path, one query string away from a call.
    path: String,
    /// The member the clause must be stated at, as the model spells it.
    member: &'static str,
    /// The nested requirement the clause carries for that member's elements.
    element_set: String,
    /// An element the member DOES admit, for the rows that mix one in.
    admitted: &'static str,
    /// Two elements the member does NOT admit: a value outside an enumerated type's set, or
    /// a string past the length its shape declares.
    rejected: [String; 2],
}

/// A fresh emulator and the four collections this suite drives.
async fn fixture() -> (Emr, Vec<Collection>) {
    let emr = Emr::new();
    let cluster = emr.cluster("element-refusal", "tok-element-refusal").await;
    // One stored record behind each listing, so a refusal is not the only thing the call
    // could have answered.
    run_id(&emr, "ListJobRuns", &cluster, "tok-element-run").await;
    create_endpoint(
        &emr,
        &cluster,
        endpoint_body(
            "element-endpoint",
            "tok-element-endpoint",
            "JUPYTER_ENTERPRISE_GATEWAY",
        ),
    )
    .await
    .ok("ListManagedEndpoints");

    let collections = vec![
        Collection {
            label: "ListJobRuns states",
            path: format!("/virtualclusters/{cluster}/jobruns"),
            member: "states",
            element_set: enum_value_set(&JOB_RUN_STATES),
            admitted: "RUNNING",
            rejected: outside_an_enum(),
        },
        Collection {
            label: "ListVirtualClusters states",
            path: "/virtualclusters".to_string(),
            member: "states",
            element_set: enum_value_set(&VIRTUAL_CLUSTER_STATES),
            admitted: "RUNNING",
            rejected: outside_an_enum(),
        },
        Collection {
            label: "ListManagedEndpoints states",
            path: format!("/virtualclusters/{cluster}/endpoints"),
            member: "states",
            element_set: enum_value_set(&ENDPOINT_STATES),
            admitted: "ACTIVE",
            rejected: outside_an_enum(),
        },
        Collection {
            label: "ListManagedEndpoints types",
            path: format!("/virtualclusters/{cluster}/endpoints"),
            member: "types",
            element_set: ENDPOINT_TYPE_SET.to_string(),
            admitted: "JUPYTER_ENTERPRISE_GATEWAY",
            // One past the 64 characters an `EndpointType` may hold, and one well past it.
            rejected: ["a".repeat(65), "b".repeat(70)],
        },
    ];
    (emr, collections)
}

/// The nested requirement a clause carries for an element of an enumerated type: the whole
/// declared value set, in the order this service lists one (rule 2).
fn enum_value_set(declared: &[&str]) -> String {
    format!(
        "Member must satisfy enum value set: [{}]",
        hashed_enum_order(declared).join(", ")
    )
}

/// The message rule 1 states for `collection`, quoting `submitted` as the collection the
/// request carried.
fn expected_message(collection: &Collection, submitted: &[String]) -> String {
    format!(
        "1 validation error detected: Value '[{}]' at '{}' failed to satisfy constraint: \
         Member must satisfy constraint: [{}]",
        submitted.join(", "),
        collection.member,
        collection.element_set
    )
}

/// One call to `collection` carrying `submitted` as that member's elements, in order.
async fn list_with(emr: &Emr, collection: &Collection, submitted: &[String]) -> Answer {
    let query: Vec<String> = submitted
        .iter()
        .map(|value| format!("{}={value}", collection.member))
        .collect();
    emr.send(
        "GET",
        &format!("{}?{}", collection.path, query.join("&")),
        None,
    )
    .await
}

/// Two values none of the enumerated types above declares, so each is an element its
/// `states` member refuses.
fn outside_an_enum() -> [String; 2] {
    ["NOT_A_VALUE".to_string(), "FINISHED".to_string()]
}

/// RULES 1 and 2: a constraint an element broke is stated at the collection member, with the
/// whole submitted collection quoted and the element shape's whole set nested.
#[tokio::test]
async fn an_element_constraint_is_stated_at_the_collection_member() {
    let (emr, collections) = fixture().await;

    for collection in &collections {
        let [first_rejected, second_rejected] = collection.rejected.clone();
        let rows: Vec<(&str, Vec<String>)> = vec![
            ("one offending element alone", vec![first_rejected.clone()]),
            (
                "an offending element after one the member admits",
                vec![collection.admitted.to_string(), first_rejected.clone()],
            ),
            (
                "two offending elements",
                vec![first_rejected, second_rejected.clone()],
            ),
            (
                "an offending element between two the member admits",
                vec![
                    collection.admitted.to_string(),
                    second_rejected,
                    collection.admitted.to_string(),
                ],
            ),
        ];

        for (row, submitted) in rows {
            let case = format!("{} / {row}", collection.label);
            let answer = list_with(&emr, collection, &submitted).await;
            answer.refused(&case, 400, "ValidationException");
            let reported = text(&answer.body, "/message", &case);
            let expected = expected_message(collection, &submitted);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected the refusal {expected:?}, got {reported:?}"
            );
            // The two halves rule 1 moves: the element's own position is nowhere in the
            // clause, and the member it is stated at carries no `member` step.
            assert!(
                !reported.contains(&format!("{}.1.member", collection.member)),
                "case {case:?}: expected no element position in the clause, got {reported:?}"
            );
        }
    }

    // A refusal is wording: every listing still answers what it holds.
    for collection in &collections {
        let served = emr.send("GET", &collection.path, None).await;
        served.ok(collection.label);
    }
}

/// RULE 2, pinned as the recorded refusal of `ListJobRuns` shows it: the order `JobRunState`
/// is listed in is the one AWS states, which is neither the model's declaration order nor
/// the sorted one.
#[tokio::test]
async fn the_job_run_state_value_set_is_listed_in_the_order_aws_states_it() {
    let listed = hashed_enum_order(&JOB_RUN_STATES).join(", ");
    assert_eq!(
        listed, "COMPLETED, CANCELLED, CANCEL_PENDING, PENDING, SUBMITTED, FAILED, RUNNING",
        "case \"JobRunState\": expected the order AWS states, got {listed:?}"
    );
    let mut sorted = JOB_RUN_STATES;
    sorted.sort_unstable();
    assert_ne!(
        listed,
        sorted.join(", "),
        "case \"JobRunState\": the stated order must not be the sorted one"
    );
    assert_ne!(
        listed,
        JOB_RUN_STATES.join(", "),
        "case \"JobRunState\": the stated order must not be the model's declaration order"
    );

    // And the wire says the same for a `states` filter the member does not admit.
    let emr = Emr::new();
    let cluster = emr.cluster("stated-order", "tok-stated-order").await;
    let answer = emr
        .send(
            "GET",
            &format!("/virtualclusters/{cluster}/jobruns?states=FINISHED"),
            None,
        )
        .await;
    answer.refused("ListJobRuns states FINISHED", 400, "ValidationException");
    let reported = text(&answer.body, "/message", "ListJobRuns states FINISHED");
    assert_eq!(
        reported,
        format!(
            "1 validation error detected: Value '[FINISHED]' at 'states' failed to satisfy \
             constraint: Member must satisfy constraint: [Member must satisfy enum value set: \
             [{listed}]]"
        ),
        "case \"ListJobRuns states FINISHED\": got {reported:?}"
    );
}

/// The same rules through a member bound to the request BODY rather than to the query
/// string, and under another operation: `tagKeys`' element shape declares a `@length` and a
/// `@pattern`, so its nested set is a constrained string's rather than an enum's.
#[tokio::test]
async fn an_element_constraint_of_a_tagging_call_is_stated_the_same_way() {
    let emr = Emr::new();
    let cluster = emr.cluster("element-tagging", "tok-element-tagging").await;
    let arn = text(
        emr.send("GET", &format!("/virtualclusters/{cluster}"), None)
            .await
            .ok("DescribeVirtualCluster"),
        "/virtualCluster/arn",
        "DescribeVirtualCluster",
    );
    // A tag to remove, so the call is refused for the KEY it names and nothing else.
    emr.send(
        "POST",
        &format!("/tags/{}", crate::resource_tag_removal::encoded(&arn)),
        Some(json!({"tags": {"owner": "data"}})),
    )
    .await
    .ok("TagResource");

    // `String128`'s `@length` 1..128 and `@pattern` `\S` (smithy_query: shape `TagKeyList`).
    let element_set = "Member must have length less than or equal to 128, \
                       Member must have length greater than or equal to 1, \
                       Member must satisfy regular expression pattern: \\S";
    let offending = "k".repeat(129);
    let case = "UntagResource tagKeys past the element length";
    let answer = emr
        .send(
            "DELETE",
            &format!(
                "/tags/{}?tagKeys=owner&tagKeys={offending}",
                crate::resource_tag_removal::encoded(&arn)
            ),
            None,
        )
        .await;
    answer.refused(case, 400, "ValidationException");
    let reported = text(&answer.body, "/message", case);
    assert_eq!(
        reported,
        format!(
            "1 validation error detected: Value '[owner, {offending}]' at 'tagKeys' failed to \
             satisfy constraint: Member must satisfy constraint: [{element_set}]"
        ),
        "case {case:?}: got {reported:?}"
    );

    // The refused removal removed nothing.
    let tags = emr
        .send(
            "GET",
            &format!("/tags/{}", crate::resource_tag_removal::encoded(&arn)),
            None,
        )
        .await;
    assert_eq!(
        tags.ok("ListTagsForResource").pointer("/tags"),
        Some(&json!({"owner": "data"})),
        "case {case:?}: expected the refused removal to leave the tag, got {}",
        tags.body
    );
}
