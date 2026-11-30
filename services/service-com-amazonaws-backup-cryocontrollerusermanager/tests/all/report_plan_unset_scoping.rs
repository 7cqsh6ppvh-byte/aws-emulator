// SPDX-License-Identifier: CC0-1.0

//! What `ListReportPlans` puts on the wire for the OPTIONAL scoping lists of a
//! listed plan's report setting, beside what the single-plan read reports for
//! the same stored plan.
//!
//! The rules under test:
//!
//! * the listing reports a listed plan AS STORED: each of the report setting's
//!   four scoping lists is reported exactly as the create stated it — the
//!   explicitly empty list included — and no member at all is reported for one
//!   the create stated nothing for, since the member is optional and carries no
//!   default, so "this plan states no scoping" and "this plan states an empty
//!   scope" stay apart in the listed entry;
//! * the members the model always fills — the `@required` `ReportTemplate` and
//!   the `@default 0` `NumberOfFrameworks`, which counts the frameworks the
//!   setting names — are reported for every listed plan;
//! * the single-plan read (`DescribeReportPlan`) reports each of those four
//!   lists as a list, empty where the plan states no entry, which is how AWS
//!   serializes the setting of that read, so a listed entry's scoping lists are
//!   a subset of it that agrees member for member.
//!
//! Every case drives real HTTP through the router; the harness is the shared one
//! in `vault_and_backup_job.rs`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::vault_and_backup_job::{call, router, string_at, ACCOUNT, REGION};

/// The scoping lists a report setting carries, as the model names them
/// (`smithy_query` shape `ReportSetting`: `FrameworkArns`, `Accounts`,
/// `OrganizationUnits` and `Regions`, each targeting `stringList`, none of them
/// `@required` and none carrying a `@default`).
const SCOPING_LISTS: [&str; 4] = ["FrameworkArns", "Accounts", "OrganizationUnits", "Regions"];

/// The members a report setting reports whatever the create stated: the
/// `@required` report template and the `@default 0` framework count
/// (`smithy_query` shape `ReportSetting`).
const ALWAYS_REPORTED: [&str; 2] = ["ReportTemplate", "NumberOfFrameworks"];

/// The report templates a report may be built from, as the model lists them
/// (`smithy_query` shape `ReportSetting`, member `ReportTemplate`).
const REPORT_TEMPLATES: [&str; 6] = [
    "RESOURCE_COMPLIANCE_REPORT",
    "CONTROL_COMPLIANCE_REPORT",
    "BACKUP_JOB_REPORT",
    "COPY_JOB_REPORT",
    "RESTORE_JOB_REPORT",
    "SCAN_JOB_REPORT",
];

/// `POST /audit/report-plans`, as the model binds the create.
async fn create_plan(router: &MultiServiceRouter, body: &Value) -> (u16, Value) {
    call(router, "POST", "/audit/report-plans", Some(&body.to_string())).await
}

/// `GET /audit/report-plans/{ReportPlanName}`, as the model binds the read.
async fn describe_plan(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    call(router, "GET", &format!("/audit/report-plans/{name}"), None).await
}

/// `GET /audit/report-plans`, as the model binds the listing.
async fn list_plans(router: &MultiServiceRouter) -> (u16, Value) {
    call(router, "GET", "/audit/report-plans", None).await
}

/// The listed entry of `name`, or `Value::Null` when the listing does not carry
/// it.
fn listed(body: &Value, name: &str) -> Value {
    body.get("ReportPlans")
        .and_then(Value::as_array)
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| string_at(entry, "ReportPlanName") == name)
                .cloned()
        })
        .unwrap_or(Value::Null)
}

/// A member of a body, or `Value::Null` when it is absent — the two the rule
/// keeps apart for a list are `Value::Null` (no member) and `json!([])` (an
/// empty one).
fn at(body: &Value, member: &str) -> Value {
    body.get(member).cloned().unwrap_or(Value::Null)
}

/// A framework ARN of this account, the form a `FrameworkArns` entry carries.
fn framework_arn(name: &str) -> String {
    format!("arn:aws:backup:{REGION}:{ACCOUNT}:framework:{name}-0")
}

/// A reported plan with the report setting's four optional scoping lists taken
/// off, so bodies the two reporting sites serialize differently are compared on
/// the members they serialize the same way.
///
/// `pub(crate)` so the sibling suites that compare a listed entry against the
/// single-plan read (`report_plan_listing.rs`,
/// `report_plan_local_members.rs`) state the difference THIS suite pins rather
/// than keeping copies of it.
pub(crate) fn without_scoping_lists(plan: &Value) -> Value {
    let mut plan = plan.clone();
    if let Some(setting) = plan.get_mut("ReportSetting").and_then(Value::as_object_mut) {
        for member in SCOPING_LISTS {
            setting.remove(member);
        }
    }
    plan
}

/// The create body of a plan whose setting carries `scoping` beside its report
/// template.
fn plan_body(name: &str, template: &str, scoping: &Value) -> Value {
    let mut report_setting = json!({"ReportTemplate": template});
    for (member, value) in scoping.as_object().into_iter().flatten() {
        report_setting[member] = value.clone();
    }
    json!({
        "ReportPlanName": name,
        "ReportDeliveryChannel": {"S3BucketName": "audit-reports"},
        "ReportSetting": report_setting,
    })
}

/// The rows the table walks. They differ along what the rule generalises over:
/// WHICH of the four optional lists the create states (none, one, two, all
/// four), whether a stated list is explicitly EMPTY or carries entries, how many
/// entries it carries (one, two), and the report template the plan is built
/// from.
fn rows() -> Vec<(&'static str, &'static str, &'static str, Value)> {
    vec![
        (
            "no scoping list stated at all",
            "scope_none",
            REPORT_TEMPLATES[2],
            json!({}),
        ),
        (
            "only the frameworks a report covers stated",
            "scope_frameworks",
            REPORT_TEMPLATES[0],
            json!({"FrameworkArns": [framework_arn("One")]}),
        ),
        (
            "only the accounts stated, two of them",
            "scope_accounts",
            REPORT_TEMPLATES[1],
            json!({"Accounts": ["ROOT", "111122223333"]}),
        ),
        (
            "only the organizational units stated",
            "scope_units",
            REPORT_TEMPLATES[3],
            json!({"OrganizationUnits": ["ou-1111-22222222"]}),
        ),
        (
            "only the Regions stated, as the wildcard",
            "scope_regions",
            REPORT_TEMPLATES[4],
            json!({"Regions": ["*"]}),
        ),
        (
            "two of the four lists stated",
            "scope_two_lists",
            REPORT_TEMPLATES[5],
            json!({
                "Accounts": ["ROOT"],
                "Regions": [REGION, "us-east-1"],
            }),
        ),
        (
            "all four lists stated",
            "scope_all_four",
            REPORT_TEMPLATES[1],
            json!({
                "FrameworkArns": [framework_arn("One"), framework_arn("Two")],
                "Accounts": ["ROOT"],
                "OrganizationUnits": ["ou-1111-22222222", "ou-3333-44444444"],
                "Regions": ["*"],
            }),
        ),
        (
            "one list stated explicitly empty, the others not stated",
            "scope_one_empty",
            REPORT_TEMPLATES[0],
            json!({"Accounts": []}),
        ),
        (
            "all four lists stated explicitly empty",
            "scope_all_empty",
            REPORT_TEMPLATES[2],
            json!({
                "FrameworkArns": [],
                "Accounts": [],
                "OrganizationUnits": [],
                "Regions": [],
            }),
        ),
        (
            "an empty list beside a stated one",
            "scope_empty_and_stated",
            REPORT_TEMPLATES[4],
            json!({
                "FrameworkArns": [],
                "OrganizationUnits": ["ou-5555-66666666"],
            }),
        ),
    ]
}

/// RULE: a listed plan's report setting carries each scoping list exactly as the
/// create stated it and carries NO member for one the create stated nothing for,
/// while `ReportTemplate` and `NumberOfFrameworks` are reported for every plan.
#[tokio::test]
async fn a_listed_report_setting_carries_only_the_scoping_lists_its_create_stated() {
    for (case, name, template, scoping) in rows() {
        // One router per row: the row's account holds only the plan it created.
        let router = router();
        let body = plan_body(name, template, &scoping);
        let submitted = at(&body, "ReportSetting");
        let (status, created) = create_plan(&router, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateReportPlan 200, got {status} {created:?}"
        );

        let (status, listing) = list_plans(&router).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListReportPlans 200, got {status} {listing:?}"
        );
        let entry = listed(&listing, name);
        let setting = at(&entry, "ReportSetting");
        let reported = setting.as_object().unwrap_or_else(|| {
            panic!("case {case:?}: the listed entry must carry a report setting, got {entry:?}")
        });

        for member in SCOPING_LISTS {
            let expected = at(&submitted, member);
            let actual = at(&setting, member);
            assert_eq!(
                actual, expected,
                "case {case:?}: the listing must report {member} as the create stated it \
                 ({expected:?}), got {actual:?} in {setting:?}"
            );
            assert_eq!(
                reported.contains_key(member),
                submitted.get(member).is_some(),
                "case {case:?}: the listing must carry a {member} member only where the create \
                 stated one, got {setting:?}"
            );
        }

        for member in ALWAYS_REPORTED {
            assert!(
                reported.get(member).is_some_and(|value| !value.is_null()),
                "case {case:?}: the listing must report {member} for every plan, got {setting:?}"
            );
        }
        assert_eq!(
            string_at(&setting, "ReportTemplate"),
            template,
            "case {case:?}: the listing must report the template the create stated, got \
             {setting:?}"
        );
        // "The number of frameworks a report covers" — the count of the
        // frameworks the setting names, and 0 where it names no list.
        let frameworks = submitted
            .get("FrameworkArns")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        assert_eq!(
            at(&setting, "NumberOfFrameworks"),
            json!(frameworks),
            "case {case:?}: the listing must report {frameworks} covered frameworks, got \
             {setting:?}"
        );

        // A listing is a report: a second one answers exactly what the first
        // did, scoping lists and absences included.
        let (status, again) = list_plans(&router).await;
        assert_eq!(
            (status, listed(&again, name)),
            (200, entry.clone()),
            "case {case:?}: a listing must not change what a later listing reports, got \
             {status} {again:?}"
        );
    }
}

/// RULE: the single-plan read reports each of the four scoping lists as a list —
/// the entries the create stated, or the empty list where it stated none — and
/// every scoping list a listed entry carries agrees with it.
#[tokio::test]
async fn the_single_plan_read_reports_every_scoping_list_the_listing_agrees_with() {
    for (case, name, template, scoping) in rows() {
        let router = router();
        let body = plan_body(name, template, &scoping);
        let submitted = at(&body, "ReportSetting");
        let (status, created) = create_plan(&router, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateReportPlan 200, got {status} {created:?}"
        );

        let (status, read) = describe_plan(&router, name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeReportPlan 200, got {status} {read:?}"
        );
        let described = at(&read, "ReportPlan");
        let setting = at(&described, "ReportSetting");
        let (status, listing) = list_plans(&router).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListReportPlans 200, got {status} {listing:?}"
        );
        let listed_setting = at(&listed(&listing, name), "ReportSetting");

        for member in SCOPING_LISTS {
            let expected = submitted
                .get(member)
                .cloned()
                .unwrap_or_else(|| json!([]));
            let actual = at(&setting, member);
            assert_eq!(
                actual, expected,
                "case {case:?}: the read must report {member} as a list ({expected:?}), got \
                 {actual:?} in {setting:?}"
            );
            if let Some(listed_value) = listed_setting.get(member) {
                assert_eq!(
                    listed_value, &actual,
                    "case {case:?}: the listed {member} must agree with the read's, got \
                     {listed_value:?} and {actual:?}"
                );
            }
        }

        // The read reports one stored plan and changes nothing a later read
        // sees.
        let (status, again) = describe_plan(&router, name).await;
        assert_eq!(
            (status, at(&again, "ReportPlan")),
            (200, described.clone()),
            "case {case:?}: a read must not change what a later read reports, got {status} \
             {again:?}"
        );
    }
}
