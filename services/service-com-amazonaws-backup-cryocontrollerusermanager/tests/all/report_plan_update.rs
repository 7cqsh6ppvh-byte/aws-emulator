// SPDX-License-Identifier: CC0-1.0

//! `UpdateReportPlan`: rewriting a stored report plan, and what a read of it
//! reports afterwards.
//!
//! The rules under test:
//!
//! * an update writes the body members it names onto the stored plan and leaves
//!   every member it does not name as it was, so a later `DescribeReportPlan`
//!   reports the merged plan — each written member under the rule that member
//!   carries (the delivery formats default to `CSV` where the request lists
//!   none, `NumberOfFrameworks` is counted from the frameworks the setting
//!   names) — while the name, the ARN and the creation instant, which this
//!   operation carries no member for, still read back as the create minted them;
//! * the plan the update wrote re-enters a non-terminal deployment status that
//!   the service's own clock settles to the terminal one;
//! * retrying an update with the `IdempotencyToken` of the update that last
//!   succeeded "results in a success message with no action taken", while a
//!   token the CREATE used is not such a retry and does write;
//! * a `ReportPlanName` this account holds no plan under is the one not-found
//!   refusal, and a report template or a delivery format outside the published
//!   values is `InvalidParameterValueException` naming the member it rejected —
//!   neither writes anything.
//!
//! Every case drives real HTTP through the router, so what is asserted is the
//! wire behaviour a `backup` SDK client sees. The request harness is the shared
//! one in `vault_and_backup_job.rs` and the report-plan helpers are the ones in
//! `report_plan.rs`, so there is ONE wire path for this service's suites.

use std::time::Instant;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::report_plan::{
    at, create_plan, describe_plan, minimal_body, read_plan, DEFAULT_FORMAT, POLL_DEADLINE,
    POLL_INTERVAL, REPORT_TEMPLATES, STATUS_COMPLETED,
};
use crate::vault_and_backup_job::{call, error_code, router, string_at, ACCOUNT, REGION};

/// `DeploymentStatus` of a report plan whose update is not deployed yet — one of
/// the statuses the model lists for `ReportPlan$DeploymentStatus`
/// (`CREATE_IN_PROGRESS | UPDATE_IN_PROGRESS | DELETE_IN_PROGRESS |
/// COMPLETED`).
const STATUS_UPDATE_IN_PROGRESS: &str = "UPDATE_IN_PROGRESS";

/// `PUT /audit/report-plans/{ReportPlanName}` — `UpdateReportPlan`'s HTTP
/// binding (`smithy_query` operation `UpdateReportPlan`).
async fn update_plan(router: &MultiServiceRouter, name: &str, body: &Value) -> (u16, Value) {
    call(
        router,
        "PUT",
        &format!("/audit/report-plans/{name}"),
        Some(&body.to_string()),
    )
    .await
}

/// A framework ARN of this account, for a setting that scopes a report to the
/// frameworks it covers.
fn framework_arn(name: &str) -> String {
    format!("arn:aws:backup:{REGION}:{ACCOUNT}:framework:{name}")
}

/// The delivery channel a read reports for a plan stored from `submitted`: as
/// submitted, with the formats filled in where none were listed ("If not
/// specified, the default format is CSV", model doc for
/// `ReportDeliveryChannel$Formats`).
fn stored_channel(submitted: &Value) -> Value {
    let mut channel = submitted.clone();
    if channel
        .get("Formats")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
    {
        channel["Formats"] = json!([DEFAULT_FORMAT]);
    }
    channel
}

/// The report setting the SINGLE-PLAN read reports for a plan stored from
/// `submitted`: the template as submitted, `NumberOfFrameworks` counted from the
/// frameworks it names ("the number of frameworks a report covers", model doc
/// for the member) and each of the four scoping lists as a list — empty where
/// the setting states none.
fn described_setting(submitted: &Value) -> Value {
    let list = |member: &str| submitted.get(member).cloned().unwrap_or_else(|| json!([]));
    let frameworks = list("FrameworkArns");
    let covered = frameworks.as_array().map_or(0, Vec::len);
    json!({
        "ReportTemplate": at(submitted, "ReportTemplate"),
        "NumberOfFrameworks": covered,
        "FrameworkArns": frameworks,
        "Accounts": list("Accounts"),
        "OrganizationUnits": list("OrganizationUnits"),
        "Regions": list("Regions"),
    })
}

/// The delivery channel every row's plan is created with, so what an update does
/// to a channel is read against a known starting point.
fn created_channel() -> Value {
    json!({
        "S3BucketName": "audit-reports",
        "S3KeyPrefix": "as/created",
        "Formats": ["CSV"],
    })
}

/// The report setting every row's plan is created with.
fn created_setting() -> Value {
    json!({
        "ReportTemplate": REPORT_TEMPLATES[2],
        "FrameworkArns": [framework_arn("one")],
        "Regions": [REGION],
    })
}

/// The plan every row's update is applied to: the same starting state, named per
/// row so one router can hold them all.
fn create_request(name: &str) -> Value {
    json!({
        "ReportPlanName": name,
        "ReportPlanDescription": "as created",
        "ReportDeliveryChannel": created_channel(),
        "ReportSetting": created_setting(),
    })
}

/// A description of `length` characters that satisfies the model's `\S` pattern.
fn description_of_length(length: usize) -> String {
    "description-".chars().cycle().take(length).collect()
}

/// The longest `ReportPlanDescription` the model admits (`smithy_query`
/// operation `UpdateReportPlan`: `ReportPlanDescription`, `@length` 0..1024).
const MAX_DESCRIPTION_LENGTH: usize = 1024;

/// The rows of the merge table: each is (case, the update body, the description
/// the plan must report afterwards, the delivery channel it must report as
/// submitted, the report setting it must report as submitted). The rows differ
/// in WHICH members the update names, in whether the channel it names lists a
/// format, in how many frameworks and which scopes the setting it names carries,
/// and in the length of the description — which is what "an update writes the
/// members it names and leaves the rest" generalises over.
fn merge_cases() -> Vec<(&'static str, Value, Value, Value, Value)> {
    let two_frameworks = json!({
        "ReportTemplate": REPORT_TEMPLATES[1],
        "FrameworkArns": [framework_arn("one"), framework_arn("two")],
        "Accounts": ["ROOT"],
        "OrganizationUnits": ["ou-1111-22222222"],
        "Regions": ["*"],
    });
    vec![
        (
            "the description alone",
            json!({"ReportPlanDescription": "updated description"}),
            json!("updated description"),
            created_channel(),
            created_setting(),
        ),
        (
            "a delivery channel listing no format at all",
            json!({"ReportDeliveryChannel": {"S3BucketName": "other-bucket"}}),
            json!("as created"),
            json!({"S3BucketName": "other-bucket"}),
            created_setting(),
        ),
        (
            "a delivery channel listing both formats and a prefix",
            json!({
                "ReportDeliveryChannel": {
                    "S3BucketName": "audit-reports-two",
                    "S3KeyPrefix": "updated/prefix",
                    "Formats": ["CSV", "JSON"],
                },
            }),
            json!("as created"),
            json!({
                "S3BucketName": "audit-reports-two",
                "S3KeyPrefix": "updated/prefix",
                "Formats": ["CSV", "JSON"],
            }),
            created_setting(),
        ),
        (
            "a report setting naming two frameworks and three scopes",
            json!({"ReportSetting": two_frameworks.clone()}),
            json!("as created"),
            created_channel(),
            two_frameworks,
        ),
        (
            "a report setting naming a template and nothing else",
            json!({"ReportSetting": {"ReportTemplate": REPORT_TEMPLATES[3]}}),
            json!("as created"),
            created_channel(),
            json!({"ReportTemplate": REPORT_TEMPLATES[3]}),
        ),
        (
            "every member at once",
            json!({
                "ReportPlanDescription": "restated whole",
                "ReportDeliveryChannel": {
                    "S3BucketName": "audit-reports-three",
                    "Formats": ["JSON"],
                },
                "ReportSetting": {
                    "ReportTemplate": REPORT_TEMPLATES[5],
                    "Regions": ["us-east-1", "eu-west-1"],
                },
            }),
            json!("restated whole"),
            json!({"S3BucketName": "audit-reports-three", "Formats": ["JSON"]}),
            json!({
                "ReportTemplate": REPORT_TEMPLATES[5],
                "Regions": ["us-east-1", "eu-west-1"],
            }),
        ),
        (
            "no member at all",
            json!({}),
            json!("as created"),
            created_channel(),
            created_setting(),
        ),
        (
            "a description of one character, the shortest the pattern admits",
            json!({"ReportPlanDescription": "x"}),
            json!("x"),
            created_channel(),
            created_setting(),
        ),
        (
            "a description at the longest length the model admits",
            json!({"ReportPlanDescription": description_of_length(MAX_DESCRIPTION_LENGTH)}),
            json!(description_of_length(MAX_DESCRIPTION_LENGTH)),
            created_channel(),
            created_setting(),
        ),
        (
            "an idempotency token beside the members it writes",
            json!({
                "ReportPlanDescription": "written with a token",
                "IdempotencyToken": "merge-row-token",
            }),
            json!("written with a token"),
            created_channel(),
            created_setting(),
        ),
    ]
}

/// A report plan name for row `index` of the merge table.
fn merge_row_name(index: usize) -> String {
    format!("report_merge_row_{index}")
}

/// An update writes the members it names, leaves the rest as they were, and
/// changes neither the name, the ARN nor the creation instant.
#[tokio::test]
async fn an_update_writes_the_members_it_names_and_leaves_the_rest() {
    let router = router();
    let cases = merge_cases();

    let mut created = Vec::new();
    for (index, (case, _, _, _, _)) in cases.iter().enumerate() {
        let name = merge_row_name(index);
        let (status, body) = create_plan(&router, &create_request(&name)).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (200, "<none>"),
            "case {case:?}: setup: expected CreateReportPlan 200, got {status} {body:?}"
        );
        created.push(body);
    }

    for (index, (case, request, description, channel, setting)) in cases.iter().enumerate() {
        let name = merge_row_name(index);
        let (status, updated) = update_plan(&router, &name, request).await;
        assert_eq!(
            (status, error_code(&updated).as_str()),
            (200, "<none>"),
            "case {case:?}: expected UpdateReportPlan 200, got {status} {updated:?}"
        );
        assert_eq!(
            (
                at(&updated, "ReportPlanName"),
                at(&updated, "ReportPlanArn"),
                at(&updated, "CreationTime"),
            ),
            (
                at(&created[index], "ReportPlanName"),
                at(&created[index], "ReportPlanArn"),
                at(&created[index], "CreationTime"),
            ),
            "case {case:?}: an update reports the identifiers and the creation instant the \
             create minted, got {updated:?} against {:?}",
            created[index]
        );

        let (status, read) = describe_plan(&router, &name).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (200, "<none>"),
            "case {case:?}: expected DescribeReportPlan 200, got {status} {read:?}"
        );
        let stored = read_plan(&read);
        assert_eq!(
            at(&stored, "ReportPlanDescription"),
            *description,
            "case {case:?}: expected the merged description, got {stored:?}"
        );
        assert_eq!(
            at(&stored, "ReportDeliveryChannel"),
            stored_channel(channel),
            "case {case:?}: expected the merged delivery channel, got {stored:?}"
        );
        assert_eq!(
            at(&stored, "ReportSetting"),
            described_setting(setting),
            "case {case:?}: expected the merged report setting, got {stored:?}"
        );
        assert_eq!(
            (
                at(&stored, "ReportPlanName"),
                at(&stored, "ReportPlanArn"),
                at(&stored, "CreationTime"),
            ),
            (
                at(&created[index], "ReportPlanName"),
                at(&created[index], "ReportPlanArn"),
                at(&created[index], "CreationTime"),
            ),
            "case {case:?}: an update must change neither the name, the ARN nor the creation \
             instant, got {stored:?}"
        );
        assert_eq!(
            at(&stored, "ReportTiming"),
            json!({"ReportFrequencyHours": 24, "ReportStartHour": 0}),
            "case {case:?}: an update carries no member for the plan's timing, so the stored \
             schedule is reported, got {stored:?}"
        );
    }
}

/// The plan an update wrote re-enters a non-terminal deployment status and
/// reaches the terminal one on the service's own clock, with the body the update
/// wrote unchanged by that transition.
#[tokio::test]
async fn an_updated_report_plan_settles_on_the_services_clock() {
    let router = router();
    let name = "report_redeployed";
    let (status, created) = create_plan(&router, &create_request(name)).await;
    assert_eq!(
        status, 200,
        "setup: expected CreateReportPlan 200, got {status} {created:?}"
    );

    let (status, updated) =
        update_plan(&router, name, &json!({"ReportPlanDescription": "redeployed"})).await;
    assert_eq!(
        status, 200,
        "expected UpdateReportPlan 200, got {status} {updated:?}"
    );

    let (status, read) = describe_plan(&router, name).await;
    assert_eq!(
        (status, string_at(&read_plan(&read), "DeploymentStatus")),
        (200, STATUS_UPDATE_IN_PROGRESS.to_string()),
        "a plan read straight after an update is deploying it, got {status} {read:?}"
    );

    // Wait for the STATUS, not for a span: the transition falls due on the
    // emulator's own clock, so a loaded or a slow host still sees it.
    let deadline = Instant::now() + POLL_DEADLINE;
    let settled = loop {
        let (status, read) = describe_plan(&router, name).await;
        assert_eq!(status, 200, "polling: expected 200, got {status} {read:?}");
        let stored = read_plan(&read);
        if string_at(&stored, "DeploymentStatus") == STATUS_COMPLETED {
            break stored;
        }
        assert_eq!(
            string_at(&stored, "DeploymentStatus"),
            STATUS_UPDATE_IN_PROGRESS,
            "polling: a plan on its way to {STATUS_COMPLETED} reports \
             {STATUS_UPDATE_IN_PROGRESS} until it gets there, got {stored:?}"
        );
        assert!(
            Instant::now() < deadline,
            "expected the update's deployment to finish within {POLL_DEADLINE:?}, got {stored:?}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    };

    assert_eq!(
        (
            at(&settled, "ReportPlanDescription"),
            at(&settled, "ReportSetting"),
            at(&settled, "ReportPlanArn"),
        ),
        (
            json!("redeployed"),
            described_setting(&created_setting()),
            at(&created, "ReportPlanArn"),
        ),
        "settling must not change what the update wrote, got {settled:?}"
    );
}

/// Retrying an update with the `IdempotencyToken` of the update that last
/// succeeded takes no action; a token the CREATE used is not such a retry, and a
/// new token writes.
#[tokio::test]
async fn a_repeated_update_token_takes_no_action() {
    let router = router();
    let name = "report_tokened";
    let mut create = create_request(name);
    create["IdempotencyToken"] = json!("the-create-token");
    let (status, created) = create_plan(&router, &create).await;
    assert_eq!(
        status, 200,
        "setup: expected CreateReportPlan 200, got {status} {created:?}"
    );

    // The create's token is not the token of any update, so an update repeating
    // it is a first action and DOES write.
    let (status, applied) = update_plan(
        &router,
        name,
        &json!({
            "ReportPlanDescription": "written once",
            "IdempotencyToken": "the-create-token",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "an update repeating the create's token writes, got {status} {applied:?}"
    );
    let (_, read) = describe_plan(&router, name).await;
    assert_eq!(
        at(&read_plan(&read), "ReportPlanDescription"),
        json!("written once"),
        "an update repeating the create's token writes, got {read:?}"
    );

    // The retries of THAT update: the same body, and the same token carrying a
    // different description. Neither acts.
    let retries = vec![
        (
            "the same body",
            json!({
                "ReportPlanDescription": "written once",
                "IdempotencyToken": "the-create-token",
            }),
        ),
        (
            "the same token with another description",
            json!({
                "ReportPlanDescription": "never applied",
                "IdempotencyToken": "the-create-token",
            }),
        ),
        (
            "the same token with another delivery channel",
            json!({
                "ReportDeliveryChannel": {"S3BucketName": "never-written", "Formats": ["JSON"]},
                "IdempotencyToken": "the-create-token",
            }),
        ),
    ];
    for (case, retry) in retries {
        let (status, replayed) = update_plan(&router, name, &retry).await;
        assert_eq!(
            (status, &replayed),
            (200, &applied),
            "case {case:?}: a replayed token answers with what the update already did, got \
             {status} {replayed:?}"
        );
        let (_, read) = describe_plan(&router, name).await;
        let stored = read_plan(&read);
        assert_eq!(
            (
                at(&stored, "ReportPlanDescription"),
                at(&stored, "ReportDeliveryChannel"),
            ),
            (
                json!("written once"),
                stored_channel(&created_channel()),
            ),
            "case {case:?}: a replayed token takes no action, got {stored:?}"
        );
    }

    // A NEW token on the same plan is a new action, which does write.
    let (status, second) = update_plan(
        &router,
        name,
        &json!({
            "ReportPlanDescription": "written twice",
            "IdempotencyToken": "another-update-token",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected a new token's update to be applied, got {status} {second:?}"
    );
    let (_, read) = describe_plan(&router, name).await;
    assert_eq!(
        at(&read_plan(&read), "ReportPlanDescription"),
        json!("written twice"),
        "a new token's update writes, got {read:?}"
    );
}

/// An update of a `ReportPlanName` this account holds no plan under is refused
/// by the same not-found refusal a read answers, and stores nothing under that
/// name.
#[tokio::test]
async fn an_update_of_an_unheld_name_is_resource_not_found() {
    let router = router();
    let (status, created) = create_plan(&router, &create_request("report_held")).await;
    assert_eq!(
        status, 200,
        "setup: expected CreateReportPlan 200, got {status} {created:?}"
    );

    for name in ["report_absent", "Report_Held", "REPORT_HELD"] {
        let (status, refused) = update_plan(
            &router,
            name,
            &json!({"ReportPlanDescription": "nothing to write to"}),
        )
        .await;
        assert_eq!(
            (
                status,
                error_code(&refused).as_str(),
                string_at(&refused, "Message").as_str(),
            ),
            (
                400,
                "ResourceNotFoundException",
                format!("Report plan {name} not found in account {ACCOUNT}.").as_str(),
            ),
            "name {name:?}: expected the update to be refused, got {status} {refused:?}"
        );
        let (status, read) = describe_plan(&router, name).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (400, "ResourceNotFoundException"),
            "name {name:?}: a refused update stores nothing, got {status} {read:?}"
        );
    }

    // The name the account DOES hold is written, which is what makes the rows
    // above about the name rather than about the body.
    let (status, updated) = update_plan(
        &router,
        "report_held",
        &json!({"ReportPlanDescription": "written"}),
    )
    .await;
    assert_eq!(
        (status, at(&updated, "ReportPlanArn")),
        (200, at(&created, "ReportPlanArn")),
        "the name the account does hold is updated, got {status} {updated:?}"
    );
}

/// An update whose body carries a value outside the published ones is refused
/// `InvalidParameterValueException` naming the member it rejected, and writes
/// nothing.
///
/// The rows span the class: a report template that is no published template
/// (unknown, differently cased, empty) and a delivery format that is no
/// published format, each beside the member the refusal has to name and the
/// sentence that refusal states — a rejected delivery format is stated in the
/// sentence itself, whichever entry of the list it was.
#[tokio::test]
async fn an_update_outside_the_published_values_is_refused_and_writes_nothing() {
    let templates: Vec<(&str, Value)> = vec![
        ("a template nothing publishes", json!("AUDIT_REPORT")),
        (
            "a published template in the wrong case",
            json!("backup_job_report"),
        ),
        ("no template at all", json!("")),
        (
            "a published template with trailing space",
            json!("BACKUP_JOB_REPORT "),
        ),
    ];
    for (case, template) in templates {
        let router = router();
        let body = json!({"ReportSetting": {"ReportTemplate": template}});
        assert_refused(
            &router,
            case,
            &body,
            "ReportTemplate",
            "Parameter ReportTemplate is invalid.",
        )
        .await;
    }

    // Each row names the entry the refusal has to quote: the FIRST entry of the
    // list that is no published format, whether it stands alone, follows a
    // published one or is empty.
    let formats: Vec<(&str, Value, &str)> = vec![
        ("a format nothing publishes", json!(["XML"]), "XML"),
        ("a published format in the wrong case", json!(["csv"]), "csv"),
        (
            "an unpublished format beside a published one",
            json!(["JSON", "PARQUET"]),
            "PARQUET",
        ),
        ("the empty string as a format", json!([""]), ""),
    ];
    for (case, listed, rejected) in formats {
        let router = router();
        let body = json!({
            "ReportDeliveryChannel": {"S3BucketName": "audit-reports", "Formats": listed},
        });
        assert_refused(&router, case, &body, "Formats", &invalid_format_message(rejected)).await;
    }
}

/// The sentence a rejected delivery format is refused with: fixed text around
/// the offending value, then the clause naming the accepted formats.
fn invalid_format_message(rejected: &str) -> String {
    format!(
        "Invalid delivery format {rejected}. Choose one or both of the valid formats, JSON and/or CSV."
    )
}

/// The one refusal every row of the table above expects: 400
/// `InvalidParameterValueException` naming `member`, with the stored plan
/// untouched.
async fn assert_refused(
    router: &MultiServiceRouter,
    case: &str,
    update: &Value,
    member: &str,
    expected_message: &str,
) {
    let name = "report_guarded";
    let (status, created) = create_plan(router, &create_request(name)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: setup: expected CreateReportPlan 200, got {status} {created:?}"
    );

    let (status, refused) = update_plan(router, name, update).await;
    assert_eq!(
        (
            status,
            error_code(&refused).as_str(),
            string_at(&refused, "Message").as_str(),
            string_at(&refused, "Context").as_str(),
        ),
        (
            400,
            "InvalidParameterValueException",
            expected_message,
            member,
        ),
        "case {case:?}: expected the refusal to state {expected_message:?}, \
         got {status} {refused:?}"
    );

    let (status, read) = describe_plan(router, name).await;
    let stored = read_plan(&read);
    assert_eq!(
        (
            status,
            at(&stored, "ReportPlanDescription"),
            at(&stored, "ReportDeliveryChannel"),
            at(&stored, "ReportSetting"),
        ),
        (
            200,
            json!("as created"),
            stored_channel(&created_channel()),
            described_setting(&created_setting()),
        ),
        "case {case:?}: a refused update must write nothing, got {status} {read:?}"
    );
}

/// A plan created with the smallest body the model admits is updatable too: the
/// update is what fills in the members the create left out, and the read reports
/// them.
#[tokio::test]
async fn an_update_fills_in_members_the_create_left_out() {
    let router = router();
    let name = "report_minimal";
    let (status, created) = create_plan(&router, &minimal_body(name, REPORT_TEMPLATES[2])).await;
    assert_eq!(
        status, 200,
        "setup: expected CreateReportPlan 200, got {status} {created:?}"
    );
    let (_, read) = describe_plan(&router, name).await;
    assert_eq!(
        at(&read_plan(&read), "ReportPlanDescription"),
        Value::Null,
        "setup: a create stating no description stores none, got {read:?}"
    );

    let channel = json!({
        "S3BucketName": "audit-reports",
        "S3KeyPrefix": "filled/in",
        "Formats": ["JSON"],
    });
    let setting = json!({
        "ReportTemplate": REPORT_TEMPLATES[0],
        "FrameworkArns": [framework_arn("one"), framework_arn("two")],
        "Accounts": ["ROOT"],
    });
    let (status, updated) = update_plan(
        &router,
        name,
        &json!({
            "ReportPlanDescription": "filled in by the update",
            "ReportDeliveryChannel": channel,
            "ReportSetting": setting,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected UpdateReportPlan 200, got {status} {updated:?}"
    );

    let (status, read) = describe_plan(&router, name).await;
    let stored = read_plan(&read);
    assert_eq!(
        (
            status,
            at(&stored, "ReportPlanDescription"),
            at(&stored, "ReportDeliveryChannel"),
            at(&stored, "ReportSetting"),
        ),
        (
            200,
            json!("filled in by the update"),
            stored_channel(&channel),
            described_setting(&setting),
        ),
        "expected the update's body to be what the read reports, got {status} {read:?}"
    );
}
