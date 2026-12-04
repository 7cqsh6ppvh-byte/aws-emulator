// SPDX-License-Identifier: CC0-1.0

//! The criteria the two maintenance-window READS are held to beyond the shape constraints
//! the model declares: the statuses an invocation listing's filter may name, and the target
//! keys a schedule report resolves a registration by.
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body — so what is asserted is
//! what a client sees. Both refusals are about the REQUEST and are answered before anything
//! is asked about a window, so nothing needs seeding: a request that is served is served over
//! the windows this endpoint holds.
//!
//! The two rules under test:
//!
//! 1. The `STATUS` filter of `DescribeMaintenanceWindowExecutionTaskInvocations` narrows by
//!    the status an invocation holds, whose values are the modelled
//!    `MaintenanceWindowExecutionStatus` set. A value outside that set is no status an
//!    invocation could hold, so the read is refused `ValidationException` naming the values
//!    it rejected rather than served an empty page.
//! 2. `DescribeMaintenanceWindowSchedule` resolves a `Targets` entry against the targets
//!    REGISTERED with a window, which are reached by node id or by tag: a key outside
//!    `InstanceIds`, `tag-key` and `tag:<tag-key>` reaches no registration at all, so the
//!    request is refused `ValidationException` naming the key it was given — even where the
//!    modelled `TargetKey` expression admits that key.

use serde_json::{json, Value};

use crate::parameter_store::{call, error_code, error_message, router};

/// A well-formed execution id and task id, which the modelled pattern of each requires: both
/// reads refuse the criteria before either id is resolved.
const A_UUID: &str = "11111111-2222-4333-8444-555555555555";

/// The statuses the invocation filter admits, written out here from the member's own
/// documentation ("the supported filter key is STATUS with the corresponding values PENDING,
/// IN_PROGRESS, SUCCESS, FAILED, TIMED_OUT, CANCELLING, and CANCELLED") plus the one further
/// value the modelled `MaintenanceWindowExecutionStatus` declares
/// (`smithy_query(query="shape", shape="MaintenanceWindowExecutionStatus")`).
const INVOCATION_STATUSES: &[&str] = &[
    "PENDING",
    "IN_PROGRESS",
    "SUCCESS",
    "FAILED",
    "TIMED_OUT",
    "CANCELLING",
    "CANCELLED",
    "SKIPPED_OVERLAPPING",
];

/// The invocation listing narrowed by one `STATUS` filter carrying `values`.
async fn invocations(
    router: &smithy_server_runtime::MultiServiceRouter,
    values: &[String],
) -> (u16, Value) {
    call(
        router,
        "DescribeMaintenanceWindowExecutionTaskInvocations",
        &json!({
            "WindowExecutionId": A_UUID,
            "TaskId": A_UUID,
            "Filters": [{ "Key": "STATUS", "Values": values }],
        }),
    )
    .await
}

/// RULE 1, the admitting side: every status the enumerated type declares is served.
#[tokio::test]
async fn every_modelled_invocation_status_narrows_the_listing() {
    let router = router();

    for status in INVOCATION_STATUSES {
        let case = format!("the status {status}");
        let (code, body) = invocations(&router, &[(*status).to_string()]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected the listing served, got {code} with {body}"
        );
        assert!(
            body["WindowExecutionTaskInvocationIdentities"].is_array(),
            "case {case:?}: expected a listing carrying the identities, got {body}"
        );
    }

    // Several statuses at once union, and are served the same way.
    let several: Vec<String> = INVOCATION_STATUSES
        .iter()
        .map(|status| (*status).to_string())
        .collect();
    let (code, body) = invocations(&router, &several).await;
    assert_eq!(
        code, 200,
        "case \"every status at once\": expected the listing served, got {code} with {body}"
    );
}

/// RULE 1, the refusing side: a value outside the enumerated type is refused, naming the
/// values it rejected.
///
/// The rows differ along the FORM of the offending value (another case of a modelled status,
/// a status of another plane of this service, a value at the filter value band's ceiling, a
/// value that is no word at all), how many values the filter carries, and where in the
/// filter's value list the offending one sits.
#[tokio::test]
async fn an_invocation_status_outside_the_modelled_set_is_refused() {
    let router = router();
    let at_the_band_ceiling = "F".repeat(256);

    // (case, the filter's values, the values the refusal names)
    let rows: Vec<(&str, Vec<String>, Vec<String>)> = vec![
        (
            "a modelled status in another case",
            vec!["Success".to_string()],
            vec!["Success".to_string()],
        ),
        (
            "a status of this service's own command plane",
            vec!["Incomplete".to_string()],
            vec!["Incomplete".to_string()],
        ),
        (
            "a value at the filter value band's ceiling",
            vec![at_the_band_ceiling.clone()],
            vec![at_the_band_ceiling.clone()],
        ),
        (
            "a value that is no word at all",
            vec!["42".to_string()],
            vec!["42".to_string()],
        ),
        (
            "an offending value AFTER an admitted one",
            vec!["SUCCESS".to_string(), "Nope".to_string()],
            vec!["Nope".to_string()],
        ),
        (
            "an offending value BEFORE an admitted one",
            vec!["Nope".to_string(), "SUCCESS".to_string()],
            vec!["Nope".to_string()],
        ),
        (
            "two offending values, both named in the order they were sent",
            vec!["Nope".to_string(), "SUCCESS".to_string(), "Nah".to_string()],
            vec!["Nope".to_string(), "Nah".to_string()],
        ),
    ];

    for (case, values, rejected) in rows {
        let (code, body) = invocations(&router, &values).await;
        assert_eq!(
            (code, error_code(&body)),
            (400, "ValidationException".to_string()),
            "case {case:?}: expected the listing refused, got {code} with {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("Invocation Status [{}] are not valid", rejected.join(", ")),
            "case {case:?}: expected the refusal to name the values it rejected, got {body}"
        );
    }
}

/// RULE 2: a schedule report resolves a target by node id or by tag, and any other key is
/// refused naming it.
///
/// The rows differ along the FORM of the key (the node-id list, both tag forms, an EC2
/// resource type, a resource group under either spelling, an automation's parameter values, a
/// key of another plane's vocabulary), and the admitted rows include a tag key the issue did
/// not cite. The resource-group spellings matter because the modelled `TargetKey` expression
/// names them explicitly, so the refusal is the READ's and not the shape's.
#[tokio::test]
async fn a_schedule_report_resolves_only_the_target_keys_it_names() {
    let router = router();

    // (case, the target key, whether the report resolves it)
    let rows: &[(&str, &str, bool)] = &[
        ("the node-id list", "InstanceIds", true),
        ("a tag key, whatever its value", "tag-key", true),
        ("a tag of a given value", "tag:Environment", true),
        ("another tag key", "tag:PatchGroup", true),
        ("a tag key carrying a space", "tag:Patch Group", true),
        ("the EC2 resource type", "AWS::EC2::Instance", false),
        ("a resource group by name", "resource-groups:Name", false),
        ("a resource group's type filters", "resource-groups:ResourceTypeFilters", false),
        ("the resource group of an automation", "ResourceGroup", false),
        ("an automation's parameter values", "ParameterValues", false),
        ("the tag prefix with no tag key after it", "tag:", false),
    ];

    for (case, key, resolves) in rows {
        let (code, body) = call(
            &router,
            "DescribeMaintenanceWindowSchedule",
            &json!({ "Targets": [{ "Key": key, "Values": ["anything"] }] }),
        )
        .await;
        if *resolves {
            assert_eq!(
                code, 200,
                "case {case:?}: expected the report served, got {code} with {body}"
            );
            assert!(
                body["ScheduledWindowExecutions"].is_array(),
                "case {case:?}: expected a report carrying the executions, got {body}"
            );
            continue;
        }
        assert_eq!(
            (code, error_code(&body)),
            (400, "ValidationException".to_string()),
            "case {case:?}: expected the report refused, got {code} with {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "{key} is not an known target key. Keys can one of the following: \
                 InstanceIds, tag-key, or tag:<tag-key>"
            ),
            "case {case:?}: expected the refusal to name the key it was given, got {body}"
        );
    }
}
