// SPDX-License-Identifier: CC0-1.0

//! What a State Manager association reports for its TARGETS, and how the association plane
//! words the refusals of a read or a write it cannot serve.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body, dispatched by the
//! multi-service router (`OPERATIONS.md`, "Wire protocol"). The suites are tables whose rows
//! differ along what the rule under test generalises over, rather than along the one request
//! a recording happened to make.
//!
//! The rules asserted here:
//!
//! 1. An association that names the resources it runs on through a target MAP or a target
//!    LOCATION rather than through target criteria is registered against the no-op automation
//!    target, and every projection of the association — the create's own answer, a batch
//!    entry's, the read of one association, the listing and the version history — reports that
//!    one target. An association that names criteria echoes them, and one that names its node
//!    the deprecated way, or names no resources at all, reports no targets.
//! 2. A rate control outside the expression its shape publishes is refused quoting that
//!    expression as the model declares it, the whole-value anchors included — at whichever
//!    member of whichever operation carries one.
//! 3. An `AssociationVersion` outside the expression its shape publishes is refused quoting
//!    the bare alternation the model's group encloses.
//! 4. A version the association does not hold is refused naming the version asked for, the
//!    association asked about and the version that association holds last.
//! 5. The keys an association listing filters on are the value set this service's own model
//!    declares, and a key outside that set is refused stating the whole set.
//! 6. A `NextToken` the service never issued is refused with the `InvalidNextToken` code
//!    alone: the body carries no message member at all.

use serde_json::{json, Value};
use service_com_amazonaws_ssm_amazonssm::ops::types::ADMITTED_ASSOCIATION_FILTER_KEYS;

use crate::state_manager_associations::{
    call, created, described, error_code, service, AGENT, NODE, OTHER_NODE,
};

/// An automation document Systems Manager publishes, whose one parameter a target map binds
/// (the same published catalogue `all/state_manager_associations.rs` creates against).
const AUTOMATION: &str = "AWS-EnableS3BucketEncryption";

/// The parameter that automation runbook declares, which a target map keys its mapping by.
const AUTOMATION_PARAMETER: &str = "BucketName";

/// A value for that parameter.
const BUCKET: &str = "association-targets";

/// The no-op automation target, as every projection of an association registered against it
/// reports it (`state::associations::NO_OP_AUTOMATION_TARGET_KEY` and its one value).
fn no_op_target() -> Value {
    json!([{"Key": "aws:NoOpAutomationTag", "Values": ["AWS-NoOpAutomationTarget-Value"]}])
}

/// One target location, which names the accounts and Regions an association runs in.
fn target_location() -> Value {
    json!([{"Accounts": ["123456789012"], "Regions": ["us-east-1"]}])
}

/// One target map, which binds the runbook parameter above to the resource it names.
fn target_map() -> Value {
    json!([{AUTOMATION_PARAMETER: [BUCKET]}])
}

/// The refusal message of a failure body, whichever member the channel carries it in.
fn error_message(body: &Value) -> String {
    body["message"]
        .as_str()
        .or_else(|| body["Message"].as_str())
        .unwrap_or("<no message>")
        .to_string()
}

/// A create, and the `Targets` every projection of the association it persists must report.
struct TargetRow {
    case: &'static str,
    /// The document the create names.
    name: &'static str,
    /// The members the create carries beside `Name`.
    members: Value,
    /// The `Targets` member every projection reports, or `None` where the association
    /// carries none.
    targets: Option<Value>,
}

/// One row per form a create can take along what rule 1 generalises over: the way the
/// resources are named (criteria, a target map, a target location, both, the deprecated node
/// member, nothing at all) and the document type they are named for.
fn target_rows() -> Vec<TargetRow> {
    vec![
        TargetRow {
            case: "a target map and no criteria",
            name: AUTOMATION,
            members: json!({
                "Parameters": {AUTOMATION_PARAMETER: [BUCKET]},
                "TargetMaps": target_map(),
                "AutomationTargetParameterName": AUTOMATION_PARAMETER,
            }),
            targets: Some(no_op_target()),
        },
        TargetRow {
            case: "a target location and no criteria",
            name: AGENT,
            members: json!({"TargetLocations": target_location()}),
            targets: Some(no_op_target()),
        },
        TargetRow {
            case: "a target map and a target location, and no criteria",
            name: AUTOMATION,
            members: json!({
                "Parameters": {AUTOMATION_PARAMETER: [BUCKET]},
                "TargetMaps": target_map(),
                "TargetLocations": target_location(),
            }),
            targets: Some(no_op_target()),
        },
        TargetRow {
            case: "node-id criteria",
            name: AGENT,
            members: json!({"Targets": [{"Key": "InstanceIds", "Values": [NODE, OTHER_NODE]}]}),
            targets: Some(json!([{"Key": "InstanceIds", "Values": [NODE, OTHER_NODE]}])),
        },
        TargetRow {
            case: "tag criteria beside a target location, so the criteria are the targets",
            name: AGENT,
            members: json!({
                "Targets": [{"Key": "tag:Env", "Values": ["prod"]}],
                "TargetLocations": target_location(),
            }),
            targets: Some(json!([{"Key": "tag:Env", "Values": ["prod"]}])),
        },
        TargetRow {
            case: "the deprecated InstanceId member, which IS the resource",
            name: AGENT,
            members: json!({"InstanceId": NODE}),
            targets: None,
        },
        TargetRow {
            case: "neither criteria, nor a map, nor a location",
            name: AGENT,
            members: json!({}),
            targets: None,
        },
    ]
}

/// The request a row makes.
fn request(row: &TargetRow) -> Value {
    let mut request = json!({"Name": row.name});
    for (member, value) in row
        .members
        .as_object()
        .expect("a row's members are an object")
    {
        request[member] = value.clone();
    }
    request
}

/// What `projection` reports for `Targets`, as a row states it.
fn reported_targets(projection: &Value) -> Option<Value> {
    match &projection["Targets"] {
        Value::Null => None,
        targets => Some(targets.clone()),
    }
}

/// RULE 1: the targets an association is registered with are the criteria the create
/// supplied, or the no-op automation target where the create named its resources through a
/// target map or a target location — and every projection of the association reports the same
/// list.
#[tokio::test]
async fn an_association_reports_the_targets_it_was_registered_with() {
    for row in target_rows() {
        let (router, _engine) = service();
        let created = created(&router, row.case, &request(&row)).await;
        assert_eq!(
            reported_targets(&created),
            row.targets,
            "case {:?}: expected the create to report {:?}, got {:?}",
            row.case,
            row.targets,
            created["Targets"]
        );

        let association_id = created["AssociationId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {:?}: a create mints an id, got {created:?}", row.case))
            .to_string();
        let read = described(&router, row.case, &json!({"AssociationId": association_id})).await;
        assert_eq!(
            reported_targets(&read),
            row.targets,
            "case {:?}: expected the read to report {:?}, got {:?}",
            row.case,
            row.targets,
            read["Targets"]
        );

        let (status, listed) = call(&router, "ListAssociations", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the listing to be served, got {status} with {listed:?}",
            row.case
        );
        let listing = listed["Associations"]
            .as_array()
            .and_then(|associations| {
                associations
                    .iter()
                    .find(|listed| listed["AssociationId"] == association_id.as_str())
                    .cloned()
            })
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: expected the listing to carry the association, got {listed:?}",
                    row.case
                )
            });
        assert_eq!(
            reported_targets(&listing),
            row.targets,
            "case {:?}: expected the listing to report {:?}, got {:?}",
            row.case,
            row.targets,
            listing["Targets"]
        );

        let (status, versions) = call(
            &router,
            "ListAssociationVersions",
            &json!({"AssociationId": association_id}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the version history to be served, got {status} with \
             {versions:?}",
            row.case
        );
        assert_eq!(
            reported_targets(&versions["AssociationVersions"][0]),
            row.targets,
            "case {:?}: expected the first version to report {:?}, got {:?}",
            row.case,
            row.targets,
            versions["AssociationVersions"][0]["Targets"]
        );
    }
}

/// RULE 1, through the BATCH create: one entry per targeting form, each reported in
/// `Successful` with the targets that entry registered.
#[tokio::test]
async fn a_batch_reports_the_targets_each_entry_registered() {
    let (router, _engine) = service();
    let entries = vec![
        json!({
            "Name": AUTOMATION,
            "Parameters": {AUTOMATION_PARAMETER: [BUCKET]},
            "TargetMaps": target_map(),
        }),
        json!({"Name": AGENT, "Targets": [{"Key": "InstanceIds", "Values": [NODE]}]}),
        json!({"Name": AGENT, "InstanceId": OTHER_NODE}),
    ];
    let expected: Vec<Option<Value>> = vec![
        Some(no_op_target()),
        Some(json!([{"Key": "InstanceIds", "Values": [NODE]}])),
        None,
    ];

    let case = "one entry per targeting form";
    let (status, batched) = call(&router, "CreateAssociationBatch", &json!({"Entries": entries})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200, got {status} with {batched:?}"
    );
    let successful = batched["Successful"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        (successful.len(), batched["Failed"].as_array().map_or(0, Vec::len)),
        (expected.len(), 0),
        "case {case:?}: expected every entry to be created, got {batched:?}"
    );
    for (position, wanted) in expected.iter().enumerate() {
        assert_eq!(
            reported_targets(&successful[position]),
            *wanted,
            "case {case:?}: expected entry {position} to report {wanted:?}, got {:?}",
            successful[position]["Targets"]
        );
        let association_id = successful[position]["AssociationId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let read = described(&router, case, &json!({"AssociationId": association_id})).await;
        assert_eq!(
            reported_targets(&read),
            *wanted,
            "case {case:?}: expected the read of entry {position} to report {wanted:?}, got \
             {:?}",
            read["Targets"]
        );
    }
}

/// RULE 1, through the UPDATE: a version that leaves the association with no criteria while
/// its resources are named through a target map is registered against the same target, and an
/// update that names no targeting member keeps the criteria the association already ran on.
#[tokio::test]
async fn an_update_registers_the_targets_the_version_it_applies_names() {
    // (case, the members the update supplies, the targets the applied version reports)
    let rows: Vec<(&str, Value, Option<Value>)> = vec![
        (
            "an update that moves the association onto a target map",
            json!({"Name": AUTOMATION, "Parameters": {AUTOMATION_PARAMETER: [BUCKET]},
                   "Targets": [], "TargetMaps": target_map()}),
            Some(no_op_target()),
        ),
        (
            "an update that names no targeting member",
            json!({"ScheduleExpression": "rate(2 hours)"}),
            Some(json!([{"Key": "InstanceIds", "Values": [NODE]}])),
        ),
        (
            "an update that clears the criteria and names no other resource",
            json!({"Targets": []}),
            None,
        ),
    ];

    for (case, members, wanted) in rows {
        let (router, _engine) = service();
        let created = created(
            &router,
            case,
            &json!({"Name": AGENT, "Targets": [{"Key": "InstanceIds", "Values": [NODE]}]}),
        )
        .await;
        let association_id = created["AssociationId"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        let mut request = json!({"AssociationId": association_id});
        for (member, value) in members.as_object().expect("the members are an object") {
            request[member] = value.clone();
        }
        let (status, updated) = call(&router, "UpdateAssociation", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the update to be served, got {status} with {updated:?}"
        );
        assert_eq!(
            reported_targets(&updated["AssociationDescription"]),
            wanted,
            "case {case:?}: expected the applied version to report {wanted:?}, got {:?}",
            updated["AssociationDescription"]["Targets"]
        );
        let read = described(&router, case, &json!({"AssociationId": association_id})).await;
        assert_eq!(
            reported_targets(&read),
            wanted,
            "case {case:?}: expected the read to report {wanted:?}, got {:?}",
            read["Targets"]
        );
    }
}

/// The expression every rate control of this service is held to, as the model declares it and
/// as a clause quotes it (`smithy_query(query="shape",shape="MaxConcurrency")`).
const MAX_CONCURRENCY_PATTERN: &str = "^([1-9][0-9]*|[1-9][0-9]%|[1-9]%|100%)$";

/// One create carrying a rate control, and how the service answers it.
struct RateRow {
    case: &'static str,
    /// The members the create carries beside the document and its criteria.
    members: Value,
    /// The member path a clause names and the value it quotes, or `None` for a create that is
    /// served.
    refusal: Option<(&'static str, &'static str)>,
}

/// RULE 2: a rate control outside that expression is refused quoting it with its anchors, at
/// whichever member carries one — and a value inside it is served.
#[tokio::test]
async fn a_rate_control_is_refused_quoting_the_expression_the_service_publishes() {
    let rows = vec![
        RateRow {
            case: "the association's own concurrency, above the percentage the expression admits",
            members: json!({"MaxConcurrency": "101%"}),
            refusal: Some(("maxConcurrency", "101%")),
        },
        RateRow {
            case: "the concurrency of a target location's targets",
            members: json!({"TargetLocations": [{"Accounts": ["123456789012"],
                                                 "Regions": ["us-east-1"],
                                                 "TargetsMaxConcurrency": "101%"}]}),
            refusal: Some(("targetLocations.1.member.targetsMaxConcurrency", "101%")),
        },
        RateRow {
            case: "the concurrency of the target locations themselves",
            members: json!({"TargetLocations": [{"Accounts": ["123456789012"],
                                                 "Regions": ["us-east-1"],
                                                 "TargetLocationMaxConcurrency": "0%"}]}),
            refusal: Some((
                "targetLocations.1.member.targetLocationMaxConcurrency",
                "0%",
            )),
        },
        RateRow {
            case: "the ceiling the expression does admit, as a percentage",
            members: json!({"MaxConcurrency": "100%"}),
            refusal: None,
        },
        RateRow {
            case: "a count rather than a percentage, at every member at once",
            members: json!({"MaxConcurrency": "7",
                            "TargetLocations": [{"Accounts": ["123456789012"],
                                                 "Regions": ["us-east-1"],
                                                 "TargetsMaxConcurrency": "10%",
                                                 "TargetLocationMaxConcurrency": "1"}]}),
            refusal: None,
        },
    ];

    for RateRow {
        case,
        members,
        refusal,
    } in rows
    {
        let (router, _engine) = service();
        let mut request =
            json!({"Name": AGENT, "Targets": [{"Key": "InstanceIds", "Values": [NODE]}]});
        for (member, value) in members.as_object().expect("the members are an object") {
            request[member] = value.clone();
        }
        let (status, parsed) = call(&router, "CreateAssociation", &request).await;
        match refusal {
            None => assert_eq!(
                status, 200,
                "case {case:?}: expected the create to be served, got {status} with {parsed:?}"
            ),
            Some((path, value)) => {
                let expected = format!(
                    "1 validation error detected: Value '{value}' at '{path}' failed to \
                     satisfy constraint: Member must satisfy regular expression pattern: \
                     {MAX_CONCURRENCY_PATTERN}"
                );
                assert_eq!(
                    (status, error_code(&parsed).as_str(), error_message(&parsed)),
                    (400, "ValidationException", expected.clone()),
                    "case {case:?}: expected {expected:?}, got {status} with {parsed:?}"
                );
            }
        }
    }
}

/// The expression an `AssociationVersion` is held to, as a clause quotes it: the bare
/// alternation the model's own group encloses
/// (`smithy_query(query="shape",shape="AssociationVersion")` declares
/// `^(([$]LATEST)|([1-9][0-9]*))$`).
const ASSOCIATION_VERSION_PATTERN: &str = "([$]LATEST)|([1-9][0-9]*)";

/// RULE 3: an `AssociationVersion` outside that expression is refused quoting it, whichever
/// operation carries the member — and a value inside it is read.
#[tokio::test]
async fn an_association_version_is_refused_quoting_the_published_alternation() {
    // (case, the operation, the version the request names, whether it is outside the
    // expression)
    let rows: &[(&str, &str, &str, bool)] = &[
        ("zero, which the alternation's digits exclude", "DescribeAssociation", "0", true),
        ("a leading zero", "DescribeAssociation", "01", true),
        ("the label without its sigil", "DescribeAssociation", "LATEST", true),
        ("a number with a suffix", "DescribeAssociation", "1x", true),
        ("the same member of the write", "UpdateAssociation", "0", true),
        ("the label the alternation admits", "DescribeAssociation", "$LATEST", false),
        ("the version the association holds", "DescribeAssociation", "1", false),
        ("the same label, on the write", "UpdateAssociation", "$LATEST", false),
    ];

    for (case, operation, version, refused) in rows {
        let (router, _engine) = service();
        let created = created(
            &router,
            case,
            &json!({"Name": AGENT, "Targets": [{"Key": "InstanceIds", "Values": [NODE]}]}),
        )
        .await;
        let association_id = created["AssociationId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let (status, parsed) = call(
            &router,
            operation,
            &json!({"AssociationId": association_id, "AssociationVersion": version}),
        )
        .await;
        if !*refused {
            assert_eq!(
                status, 200,
                "case {case:?}: expected {operation} to be served, got {status} with {parsed:?}"
            );
            continue;
        }
        let expected = format!(
            "1 validation error detected: Value '{version}' at 'associationVersion' failed to \
             satisfy constraint: Member must satisfy regular expression pattern: \
             {ASSOCIATION_VERSION_PATTERN}"
        );
        assert_eq!(
            (status, error_code(&parsed).as_str(), error_message(&parsed)),
            (400, "ValidationException", expected.clone()),
            "case {case:?}: expected {expected:?}, got {status} with {parsed:?}"
        );
    }
}

/// RULE 4: a version the association does not hold is refused naming the version asked for,
/// the association asked about and the version it holds last.
#[tokio::test]
async fn an_unheld_version_is_refused_naming_the_latest_version() {
    // (case, how many updates the association has had, the version the read names)
    let rows: &[(&str, u64, &str)] = &[
        ("the version after the only one a create minted", 0, "2"),
        ("a version far past the one a create minted", 0, "9"),
        ("the version after the last of three", 2, "4"),
        ("a version past the last of three", 2, "17"),
    ];

    for (case, updates, asked) in rows {
        let (router, _engine) = service();
        let created = created(
            &router,
            case,
            &json!({"Name": AGENT, "Targets": [{"Key": "InstanceIds", "Values": [NODE]}]}),
        )
        .await;
        let association_id = created["AssociationId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        for update in 0..*updates {
            let (status, applied) = call(
                &router,
                "UpdateAssociation",
                &json!({"AssociationId": association_id,
                        "ScheduleExpression": format!("rate({} hours)", update + 2)}),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected the update to be served, got {status} with {applied:?}"
            );
        }
        let latest = updates + 1;
        let (status, parsed) = call(
            &router,
            "DescribeAssociation",
            &json!({"AssociationId": association_id, "AssociationVersion": asked}),
        )
        .await;
        let expected = format!(
            "Association version {asked} does not exist for association {association_id}. \
             Association version must be greater than 0 and less than or equal to the latest \
             version. The latest version is {latest}."
        );
        assert_eq!(
            (status, error_code(&parsed).as_str(), error_message(&parsed)),
            (400, "InvalidAssociationVersion", expected.clone()),
            "case {case:?}: expected {expected:?}, got {status} with {parsed:?}"
        );
    }
}

/// The value set a refusal states for the association filter key, in the order this service
/// lists one (recorded behaviour, fixture `ssm-list-associations-filter-key-enum` step
/// `task#2`).
const LISTED_FILTER_KEYS: &str = "[LastExecutedBefore, Name, AssociationName, InstanceId, \
                                  CloudConnectorId, LastExecutedAfter, ResourceGroupName, \
                                  AssociationId, PluginName, AssociationStatusName]";

/// A plausible value for the filter `key`, so no row rests on what a key narrows BY.
fn filter_value(key: &str) -> &'static str {
    match key {
        "InstanceId" => NODE,
        "AssociationId" => "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0",
        "LastExecutedBefore" | "LastExecutedAfter" => "2024-01-01T00:00:00Z",
        _ => "a-value",
    }
}

/// RULE 5: every key this service's model admits narrows a listing, and a key outside the set
/// is refused stating the whole set.
#[tokio::test]
async fn an_association_listing_filters_on_the_keys_its_model_admits() {
    let (router, _engine) = service();
    created(
        &router,
        "the association every filter is applied to",
        &json!({"Name": AGENT, "Targets": [{"Key": "InstanceIds", "Values": [NODE]}]}),
    )
    .await;

    for key in ADMITTED_ASSOCIATION_FILTER_KEYS {
        let (status, listed) = call(
            &router,
            "ListAssociations",
            &json!({"AssociationFilterList": [{"key": key, "value": filter_value(key)}]}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {key:?}: expected a filter on an admitted key to be served, got {status} \
             with {listed:?}"
        );
        assert!(
            listed["Associations"].is_array(),
            "case {key:?}: expected a page of associations, got {listed:?}"
        );
    }

    // A key no value of the set spells names no attribute of an association: the refusal
    // states the whole set a caller may choose from.
    for key in ["DocumentName", "pluginname", "Status"] {
        let (status, parsed) = call(
            &router,
            "ListAssociations",
            &json!({"AssociationFilterList": [{"key": key, "value": "a-value"}]}),
        )
        .await;
        let expected = format!(
            "1 validation error detected: Value '{key}' at \
             'associationFilterList.1.member.key' failed to satisfy constraint: Member must \
             satisfy enum value set: {LISTED_FILTER_KEYS}"
        );
        assert_eq!(
            (status, error_code(&parsed).as_str(), error_message(&parsed)),
            (400, "ValidationException", expected.clone()),
            "case {key:?}: expected {expected:?}, got {status} with {parsed:?}"
        );
    }
}

/// RULE 6: a `NextToken` the service never issued is refused with the error code alone — the
/// body carries no message member — whichever association read was asked.
#[tokio::test]
async fn an_unissued_next_token_is_refused_with_the_code_alone() {
    let (router, _engine) = service();
    let first_association = created(
        &router,
        "the association the reads are asked about",
        &json!({"Name": AGENT, "Targets": [{"Key": "InstanceIds", "Values": [NODE]}]}),
    )
    .await;
    let association_id = first_association["AssociationId"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // (case, the operation, the request it refuses)
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a token shaped like no association id",
            "ListAssociations",
            json!({"NextToken": "not-a-token"}),
        ),
        (
            "a token naming no version of this association",
            "ListAssociationVersions",
            json!({"AssociationId": association_id, "NextToken": "not-a-token"}),
        ),
        (
            "a token naming no execution of this association",
            "DescribeAssociationExecutions",
            json!({"AssociationId": association_id, "NextToken": "not-a-token"}),
        ),
    ];

    for (case, operation, request) in rows {
        let (status, parsed) = call(&router, operation, &request).await;
        assert_eq!(
            (status, error_code(&parsed).as_str()),
            (400, "InvalidNextToken"),
            "case {case:?}: expected {operation} to refuse the token, got {status} with \
             {parsed:?}"
        );
        assert!(
            parsed.get("Message").is_none() && parsed.get("message").is_none(),
            "case {case:?}: expected no message member in the body, got {parsed:?}"
        );
    }

    // The token a page DID hand out still resumes the read it came from.
    created(
        &router,
        "a second association, so a bounded page hands out a token",
        &json!({"Name": AGENT, "Targets": [{"Key": "InstanceIds", "Values": [OTHER_NODE]}]}),
    )
    .await;
    let (status, first) = call(&router, "ListAssociations", &json!({"MaxResults": 1})).await;
    assert_eq!(
        status, 200,
        "expected a bounded page to be served, got {status} with {first:?}"
    );
    let token = first["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("expected a bounded page to hand out a token, got {first:?}"))
        .to_string();
    let (status, second) = call(
        &router,
        "ListAssociations",
        &json!({"MaxResults": 1, "NextToken": token}),
    )
    .await;
    assert_eq!(
        (status, second["Associations"].as_array().map_or(0, Vec::len)),
        (200, 1),
        "expected the token the first page handed out to resume the listing, got {status} with \
         {second:?}"
    );
}
