// SPDX-License-Identifier: CC0-1.0

//! Where a collection group's data is held — `storageConfiguration` — as every
//! representation of a collection group reports it, end to end over the wire.
//!
//! Every case drives the real request path (`MultiServiceRouter::dispatch` with `POST /`,
//! `X-Amz-Target: OpenSearchServerless.<Operation>` and an `awsJson1_0` body) through the
//! harness `collection_lifecycle` owns, so the boundary validator, the protocol codec and
//! the handler all take part exactly as they do for an SDK client.
//!
//! The rules under test:
//!
//! 1. every representation of a collection group — the create's
//!    `createCollectionGroupDetail`, the `collectionGroupDetails` entry a read answers
//!    with, and every `collectionGroupSummaries` row of the listing — carries a
//!    `storageConfiguration` object whose `v2Enabled` says whether the group sits on the
//!    next-generation storage stack, which is what the group's own `ServerlessGeneration`
//!    names: a group created as `NEXTGEN` is on it, one on the generation a create that
//!    names none leaves it (`CLASSIC`) is not;
//! 2. because all three are rendered from the one stored group, they agree — and reading a
//!    group changes nothing a later reader or lister sees;
//! 3. the value is per group, not a constant: a listing over groups on both stacks reports
//!    each row from its own group;
//! 4. it is the STORED group's own stack, and only a create names a generation, so no write
//!    this service offers after the create — an update, a tag write, a collection joining
//!    the group — moves what any representation of it reports.
//!
//! The table spans what rule 1 generalises over: every `ServerlessGeneration` member plus
//! the omitted case, crossed with both `StandbyReplicas` members, capacity limits whole /
//! partial / absent, and a description and tags present as well as absent — none of which
//! the storage stack may depend on.
//!
//! [`the_local_additions_overlay_restates_the_snapshot_but_for_what_aws_answers`] pins the
//! other half: the member is not in the published model snapshot, so the three structures
//! are generated from the overlay model beside it (`smithy-model/LOCAL-ADDITIONS.md`), and
//! what that overlay restates of the snapshot must still BE what the snapshot says.
//!
//! The table and the expectation helpers below are shared with
//! `list_collection_group_rows_storage_configuration`, which pins what only a LISTING adds:
//! the same rule over every row of every page, however the page was cut.

use serde_json::{json, Value};
use service_com_amazonaws_opensearchserverless_opensearchserverless::state::{
    SERVERLESS_GENERATION_CLASSIC, SERVERLESS_GENERATION_NEXTGEN,
};

use crate::collection_group_lifecycle::{batch_get, create_group, detail_at};
use crate::collection_lifecycle::{at, call, emulator, text};

/// One row of the table: how a create names (or omits) the group's generation, what the
/// rest of that create asks for, and the storage stack the group it stores therefore sits
/// on.
///
/// Shared with the suite that pins the listing's own half of the rule
/// (`list_collection_group_rows_storage_configuration`), so the generation table lives in
/// one place.
pub(crate) struct StorageCase {
    /// The `generation` the create names, or `None` for a create that names none.
    pub(crate) generation: Option<&'static str>,
    /// The `standbyReplicas` the create names — `@required`, so every create names one.
    standby_replicas: &'static str,
    /// The `capacityLimits` the create names: whole, partial, or absent.
    capacity_limits: Option<Value>,
    /// Whether the create also carries a description and tags.
    described: bool,
    /// What `storageConfiguration.v2Enabled` must report for the stored group.
    pub(crate) expected_v2_enabled: bool,
}

/// Every `ServerlessGeneration` member plus the omitted case, crossed with the other
/// create inputs the storage stack must NOT depend on.
pub(crate) fn storage_cases() -> Vec<StorageCase> {
    vec![
        StorageCase {
            generation: Some(SERVERLESS_GENERATION_NEXTGEN),
            standby_replicas: "ENABLED",
            capacity_limits: Some(json!({
                "maxIndexingCapacityInOCU": 8,
                "maxSearchCapacityInOCU": 8,
                "minIndexingCapacityInOCU": 2,
                "minSearchCapacityInOCU": 2,
            })),
            described: true,
            expected_v2_enabled: true,
        },
        StorageCase {
            generation: Some(SERVERLESS_GENERATION_NEXTGEN),
            standby_replicas: "DISABLED",
            capacity_limits: None,
            described: false,
            expected_v2_enabled: true,
        },
        StorageCase {
            generation: Some(SERVERLESS_GENERATION_CLASSIC),
            standby_replicas: "DISABLED",
            capacity_limits: Some(json!({ "maxSearchCapacityInOCU": 4 })),
            described: true,
            expected_v2_enabled: false,
        },
        StorageCase {
            generation: Some(SERVERLESS_GENERATION_CLASSIC),
            standby_replicas: "ENABLED",
            capacity_limits: None,
            described: false,
            expected_v2_enabled: false,
        },
        StorageCase {
            generation: None,
            standby_replicas: "ENABLED",
            capacity_limits: Some(json!({ "minIndexingCapacityInOCU": 0 })),
            described: true,
            expected_v2_enabled: false,
        },
        StorageCase {
            generation: None,
            standby_replicas: "DISABLED",
            capacity_limits: None,
            described: false,
            expected_v2_enabled: false,
        },
    ]
}

impl StorageCase {
    /// The `CreateCollectionGroup` body this row asks for, under the group name `name`.
    pub(crate) fn create_body(&self, name: &str) -> Value {
        let mut body = json!({ "name": name, "standbyReplicas": self.standby_replicas });
        if let Some(generation) = self.generation {
            body["generation"] = json!(generation);
        }
        if let Some(capacity_limits) = &self.capacity_limits {
            body["capacityLimits"] = capacity_limits.clone();
        }
        if self.described {
            body["description"] = json!("a group whose storage stack is under test");
            body["tags"] = json!([{ "key": "suite", "value": "storage-configuration" }]);
        }
        body
    }

    /// A label naming this row in an assertion.
    pub(crate) fn label(&self) -> String {
        format!(
            "generation={:?} standbyReplicas={} capacityLimits={} described={}",
            self.generation,
            self.standby_replicas,
            self.capacity_limits
                .as_ref()
                .map(Value::to_string)
                .unwrap_or_else(|| "absent".to_string()),
            self.described
        )
    }
}

/// The `storageConfiguration` object a representation must carry for a group on (or off)
/// the next-generation storage stack.
pub(crate) fn expected_storage_configuration(v2_enabled: bool) -> Value {
    json!({ "v2Enabled": v2_enabled })
}

/// Every `collectionGroupSummaries` row `ListCollectionGroups` reports, across pages.
async fn list_all_summaries(router: &smithy_server_runtime::MultiServiceRouter) -> Vec<Value> {
    let mut rows = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = json!({ "maxResults": 20 });
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let case = request.to_string();
        let (status, code, answer) = call(router, "ListCollectionGroups", request).await;
        assert_eq!(
            status, 200,
            "case ListCollectionGroups({case}): expected 200, got {status} {code} with {answer}"
        );
        rows.extend(
            at(&answer, "collectionGroupSummaries")
                .as_array()
                .cloned()
                .unwrap_or_default(),
        );
        match at(&answer, "nextToken").as_str() {
            Some(next) => token = Some(next.to_string()),
            None => return rows,
        }
    }
}

/// The listing row whose `id` is `id`.
pub(crate) fn row_for<'a>(rows: &'a [Value], id: &str) -> &'a Value {
    rows.iter()
        .find(|row| text(row, "id") == id)
        .unwrap_or_else(|| panic!("the listing must report the group {id}, got {rows:?}"))
}

// ---------------------------------------------------------------------------
// Rules 1 and 2: the stack a group sits on, as the create, the read and the listing row
// of that one group each report it.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn every_collection_group_representation_reports_the_storage_stack_of_its_generation() {
    let router = emulator();

    for (index, case) in storage_cases().iter().enumerate() {
        let label = case.label();
        let name = format!("storage-group-{index}");
        let expected = expected_storage_configuration(case.expected_v2_enabled);

        let created = create_group(&router, "us-east-1", case.create_body(&name)).await;
        let id = text(&created, "id");
        assert_eq!(
            at(&created, "storageConfiguration"),
            &expected,
            "case {label}: the create detail must report the group's storage stack as \
             {expected}, got {created}"
        );

        let read = detail_at(&batch_get(&router, "us-east-1", json!({ "ids": [&id] })).await, 0);
        assert_eq!(
            at(&read, "storageConfiguration"),
            &expected,
            "case {label}: a read must report the storage stack the create reported \
             ({expected}), got {read}"
        );

        let rows = list_all_summaries(&router).await;
        let row = row_for(&rows, &id);
        assert_eq!(
            at(row, "storageConfiguration"),
            &expected,
            "case {label}: the listing row must report the storage stack the read reported \
             ({expected}), got {row}"
        );

        // Reading and listing the group changed nothing a later reader sees.
        let read_again =
            detail_at(&batch_get(&router, "us-east-1", json!({ "names": [&name] })).await, 0);
        assert_eq!(
            at(&read_again, "storageConfiguration"),
            &expected,
            "case {label}: a second read must report {expected} unchanged, got {read_again}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 3: the stack is a property of the group, so one listing reports both.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_listing_over_both_storage_stacks_reports_each_row_from_its_own_group() {
    let router = emulator();

    // One group per row of the table, all in one account, so a single listing has to tell
    // them apart.
    let mut expected_by_id: Vec<(String, bool)> = Vec::new();
    for (index, case) in storage_cases().iter().enumerate() {
        let name = format!("mixed-stack-group-{index}");
        let created = create_group(&router, "us-east-1", case.create_body(&name)).await;
        expected_by_id.push((text(&created, "id"), case.expected_v2_enabled));
    }

    let rows = list_all_summaries(&router).await;
    for (id, expected_v2_enabled) in &expected_by_id {
        let row = row_for(&rows, id);
        assert_eq!(
            at(row, "storageConfiguration"),
            &expected_storage_configuration(*expected_v2_enabled),
            "case {id}: the row must report v2Enabled {expected_v2_enabled} for this group, \
             got {row}"
        );
    }

    let reported: Vec<bool> = expected_by_id
        .iter()
        .map(|(id, _)| at(row_for(&rows, id), "storageConfiguration")["v2Enabled"] == json!(true))
        .collect();
    assert!(
        reported.contains(&true) && reported.contains(&false),
        "case mixed listing: the rows must distinguish the two storage stacks, got {reported:?}"
    );
}

// ---------------------------------------------------------------------------
// Rule 1, continued: the stack is the STORED group's own, so no write this service offers
// after the create moves what a representation reports.
// ---------------------------------------------------------------------------

/// A write this service offers around a stored collection group. Only the create takes a
/// `generation`: `UpdateCollectionGroup` takes `id`, `description`, `capacityLimits` and
/// `clientToken`, and the tag writes take a `resourceArn` with tags or tag keys
/// (`smithy_query(query="operation",
/// operation="CreateCollectionGroup,UpdateCollectionGroup,TagResource,UntagResource")`), so
/// none of them may move the storage stack the group sits on.
#[derive(Debug, Clone, Copy)]
enum WriteAfterCreate {
    /// Nothing written after the create: the base row of the table.
    Nothing,
    /// An update writing a description.
    Description,
    /// An update writing capacity limits.
    CapacityLimits,
    /// A tag written onto the group.
    Tagged,
    /// A tag written onto the group and then removed again.
    Untagged,
    /// A collection joining the group, so the count its representations report moves.
    CollectionJoins,
}

/// Apply `write` to the group `id`/`arn`, named `name`, asserting each call was accepted.
async fn write_after_create(
    router: &smithy_server_runtime::MultiServiceRouter,
    write: WriteAfterCreate,
    id: &str,
    arn: &str,
    name: &str,
) {
    match write {
        WriteAfterCreate::Nothing => {}
        WriteAfterCreate::Description => {
            accepted(
                router,
                "UpdateCollectionGroup",
                json!({ "id": id, "description": "written after the create" }),
            )
            .await;
        }
        WriteAfterCreate::CapacityLimits => {
            accepted(
                router,
                "UpdateCollectionGroup",
                json!({
                    "id": id,
                    "capacityLimits": {
                        "minSearchCapacityInOCU": 2.0,
                        "maxSearchCapacityInOCU": 8.0,
                    },
                }),
            )
            .await;
        }
        WriteAfterCreate::Tagged => {
            accepted(
                router,
                "TagResource",
                json!({ "resourceArn": arn, "tags": [{ "key": "stack", "value": "untouched" }] }),
            )
            .await;
        }
        WriteAfterCreate::Untagged => {
            accepted(
                router,
                "TagResource",
                json!({ "resourceArn": arn, "tags": [{ "key": "stack", "value": "untouched" }] }),
            )
            .await;
            accepted(
                router,
                "UntagResource",
                json!({ "resourceArn": arn, "tagKeys": ["stack"] }),
            )
            .await;
        }
        WriteAfterCreate::CollectionJoins => {
            // A collection's encryption setting has to come from somewhere, and this case
            // is about the group it joins, so it carries the AWS-owned key.
            accepted(
                router,
                "CreateCollection",
                json!({
                    "name": format!("joined-{name}"),
                    "collectionGroupName": name,
                    "encryptionConfig": { "aWSOwnedKey": true },
                }),
            )
            .await;
        }
    }
}

/// Call `operation` with `body`, asserting it was accepted.
async fn accepted(
    router: &smithy_server_runtime::MultiServiceRouter,
    operation: &str,
    body: Value,
) {
    let case = body.to_string();
    let (status, code, answer) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {operation}({case}): expected 200, got {status} {code} with {answer}"
    );
}

#[tokio::test]
async fn no_write_after_the_create_moves_the_storage_stack_a_representation_reports() {
    let router = emulator();

    // `ServerlessGeneration` is `CLASSIC | NEXTGEN` (`smithy_query(query="shape",
    // shape="ServerlessGeneration")` -> `values`); `None` is the omitted case, which leaves
    // the group on the generation a create that names none stores.
    let generations: [Option<&str>; 3] = [
        None,
        Some(SERVERLESS_GENERATION_CLASSIC),
        Some(SERVERLESS_GENERATION_NEXTGEN),
    ];
    let writes = [
        WriteAfterCreate::Nothing,
        WriteAfterCreate::Description,
        WriteAfterCreate::CapacityLimits,
        WriteAfterCreate::Tagged,
        WriteAfterCreate::Untagged,
        WriteAfterCreate::CollectionJoins,
    ];

    // (id, the label of the row, the stack the group was created on).
    let mut stored: Vec<(String, String, bool)> = Vec::new();
    for (write_index, write) in writes.into_iter().enumerate() {
        for (generation_index, generation) in generations.into_iter().enumerate() {
            let name = format!("written-group-{write_index}-{generation_index}");
            let label = format!("generation={generation:?} write={write:?}");
            let expected_v2_enabled = generation == Some(SERVERLESS_GENERATION_NEXTGEN);
            let expected = expected_storage_configuration(expected_v2_enabled);

            let mut body = json!({ "name": &name, "standbyReplicas": "ENABLED" });
            if let Some(generation) = generation {
                body["generation"] = json!(generation);
            }
            let created = create_group(&router, "us-east-1", body).await;
            let id = text(&created, "id");
            assert_eq!(
                at(&created, "storageConfiguration"),
                &expected,
                "case {label}: the create detail must report {expected}, got {created}"
            );

            write_after_create(&router, write, &id, &text(&created, "arn"), &name).await;

            let read =
                detail_at(&batch_get(&router, "us-east-1", json!({ "ids": [&id] })).await, 0);
            assert_eq!(
                at(&read, "storageConfiguration"),
                &expected,
                "case {label}: the write cannot move the group's storage stack, so the read \
                 must still report {expected}, got {read}"
            );

            stored.push((id, label, expected_v2_enabled));
        }
    }

    // And one listing over every written group reports each row from its own group.
    let rows = list_all_summaries(&router).await;
    for (id, label, expected_v2_enabled) in &stored {
        let row = row_for(&rows, id);
        assert_eq!(
            at(row, "storageConfiguration"),
            &expected_storage_configuration(*expected_v2_enabled),
            "case {label}: the listing row must report the storage stack the read reported, \
             got {row}"
        );
    }
}

// ---------------------------------------------------------------------------
// The member against the model: the overlay the three structures are generated from.
// ---------------------------------------------------------------------------

/// The published model snapshot, embedded so a refresh of it is compared against the
/// overlay rather than silently diverging from it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-opensearchserverless-opensearchserverless.json"
));

/// The overlay model the three local declarations are generated from.
const OVERLAY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/local-additions.json"
));

/// The shapes the overlay restates with one member more than the snapshot declares.
const REPRESENTATION_SHAPES: [&str; 3] = [
    "com.amazonaws.opensearchserverless#CreateCollectionGroupDetail",
    "com.amazonaws.opensearchserverless#CollectionGroupDetail",
    "com.amazonaws.opensearchserverless#CollectionGroupSummary",
];

/// The member AWS answers every collection-group representation with, which the snapshot
/// does not declare.
const LOCAL_MEMBER: &str = "storageConfiguration";

/// The shape that member targets, which the snapshot declares nowhere.
const LOCAL_SHAPE: &str = "com.amazonaws.opensearchserverless#CollectionGroupStorageConfiguration";

/// The `shapes` object of one model document.
fn model_shapes(model: &str) -> Value {
    let parsed: Value = serde_json::from_str(model).expect("a model document must be JSON");
    Value::Object(
        parsed["shapes"]
            .as_object()
            .expect("a model document must carry a shapes object")
            .clone(),
    )
}

/// `declaration` with every documentation trait dropped, recursively — and with a traits
/// object left empty by that dropped too, so a member the snapshot documents and nothing
/// else compares equal to the same member restated with no traits at all.
fn without_docs(declaration: &Value) -> Value {
    match declaration {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .filter(|(key, _)| key.as_str() != "smithy.api#documentation")
                .map(|(key, value)| (key.clone(), without_docs(value)))
                .filter(|(key, value)| {
                    key.as_str() != "traits" || !value.as_object().is_some_and(|it| it.is_empty())
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_docs).collect()),
        other => other.clone(),
    }
}

/// Whether `declaration` names a target only for its shape kind, leaving its own members to
/// the generated module the snapshot renders.
fn is_target_stub(declaration: &Value) -> bool {
    declaration["type"] == json!("structure")
        && declaration.get("members").is_none()
        && declaration.get("traits").is_none()
}

/// The three structures are generated from the overlay model beside the snapshot
/// (`smithy-model/LOCAL-ADDITIONS.md`), so anything the overlay restates of the snapshot —
/// a member's target, a shape's type, an enum's value set, a length or a pattern — must
/// still BE what the snapshot says. The only thing it may add is the member AWS answers
/// every collection-group representation with and the snapshot does not declare.
///
/// A refreshed snapshot that declares that member, adds a member the overlay does not
/// restate, or changes a target, value set or constraint fails here rather than silently
/// narrowing what this service reports.
#[test]
fn the_local_additions_overlay_restates_the_snapshot_but_for_what_aws_answers() {
    let snapshot = model_shapes(SNAPSHOT);
    let overlay = model_shapes(OVERLAY);
    let restated = overlay
        .as_object()
        .expect("the overlay carries a shapes object");

    for (shape_id, declared) in restated {
        if shape_id == LOCAL_SHAPE {
            assert!(
                snapshot[shape_id].is_null(),
                "case {shape_id:?}: the snapshot now declares it, so the local declaration \
                 should give way to the modelled shape"
            );
            continue;
        }
        let modelled = &snapshot[shape_id];
        assert!(
            !modelled.is_null(),
            "case {shape_id:?}: the overlay restates a shape the snapshot no longer declares"
        );

        if REPRESENTATION_SHAPES.contains(&shape_id.as_str()) {
            let declared_members = declared["members"]
                .as_object()
                .unwrap_or_else(|| panic!("the overlay declares the members of {shape_id}"));
            let modelled_members = modelled["members"]
                .as_object()
                .unwrap_or_else(|| panic!("the snapshot declares the members of {shape_id}"));
            for (member, modelled_member) in modelled_members {
                assert_eq!(
                    without_docs(&declared_members[member]),
                    without_docs(modelled_member),
                    "case {shape_id:?}: member {member} must be restated as the snapshot \
                     declares it, got {:?}",
                    declared_members.get(member)
                );
            }
            let added: Vec<&String> = declared_members
                .keys()
                .filter(|member| !modelled_members.contains_key(*member))
                .collect();
            assert_eq!(
                added,
                vec![LOCAL_MEMBER],
                "case {shape_id:?}: it may add {LOCAL_MEMBER} and nothing else, added {added:?}"
            );
            continue;
        }

        if is_target_stub(declared) {
            assert_eq!(
                declared["type"], modelled["type"],
                "case {shape_id:?}: the snapshot declares another kind of shape"
            );
            continue;
        }

        assert_eq!(
            without_docs(declared),
            without_docs(modelled),
            "case {shape_id:?}: it must be restated exactly as the snapshot declares it"
        );
    }

    // And every shape a restated member targets is itself restated — or is a prelude shape,
    // which no model's `shapes` object declares — so nothing the local declarations read
    // comes from outside the overlay.
    for shape_id in REPRESENTATION_SHAPES {
        for (member, declared) in restated[shape_id]["members"]
            .as_object()
            .unwrap_or_else(|| panic!("the overlay declares the members of {shape_id}"))
        {
            let target = declared["target"].as_str().unwrap_or_default();
            assert!(
                target.starts_with("smithy.api#") || restated.contains_key(target),
                "case {shape_id:?}/{member:?}: its target {target:?} must be restated in the \
                 overlay too"
            );
        }
    }
}
