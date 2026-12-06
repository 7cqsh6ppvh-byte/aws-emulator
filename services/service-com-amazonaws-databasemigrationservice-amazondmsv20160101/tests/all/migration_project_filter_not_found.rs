// SPDX-License-Identifier: CC0-1.0

//! What `DescribeMigrationProjects` answers when its `Filters` select no migration project —
//! end to end over the real request path (`POST /` with `X-Amz-Target:
//! AmazonDMSv20160101.<Op>` and an awsJson1_1 body), so the protocol codec takes part exactly
//! as it does for an SDK client.
//!
//! The rules under test:
//!
//! 1. A `DescribeMigrationProjects` whose `Filters` narrow the answer to no project is
//!    refused with HTTP 400 `ResourceNotFoundFault` and AWS's fixed sentence, which quotes
//!    back neither the filter names nor the values the request carried. The refusal is about
//!    the narrowing, so it holds for every filter name the `Filters` member doc publishes,
//!    whichever of the two handles ("the name or ARN") a value is written as, however many
//!    values one filter carries, and whether the narrowing happens because no filter matches
//!    or because two filters that each match alone cannot both be satisfied.
//! 2. An UNFILTERED describe is not narrowed by anything, so it still reports what the account
//!    holds — which may legitimately be nothing — and a filter one of whose values IS held
//!    still answers 200 with the projects it selects.
//!
//! The lifecycle of a project — what a create persists, what a describe reports, which
//! projects each documented filter name selects, how the scan pages — is
//! `tests/all/migration_projects.rs`.

use serde_json::{json, Value};

use crate::migration_task_slice::{error_code, text, Emulator, ACCOUNT, REGION};

/// The error code and the fixed message `DescribeMigrationProjects` answers `Filters` that
/// select no migration project with.
const NO_PROJECT_MATCHES: (&str, &str) = (
    "ResourceNotFoundFault",
    "DMS can't find migration project that match the provided filters. Change the filter \
     values, and try again.",
);

/// Every filter name the `Filters` member doc publishes: "migration-project-identifier – The
/// migration project name or ARN. instance-profile-identifier – The instance profile name or
/// ARN. data-provider-identifier – The source or target data provider name or ARN.
/// source-data-provider-identifier – The source data provider name or ARN.
/// target-data-provider-identifier – The target data provider name or ARN."
/// (`smithy_query(query="doc",shape="DescribeMigrationProjectsMessage",member="Filters",model_path="services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json")`).
const DOCUMENTED_FILTERS: &[&str] = &[
    "migration-project-identifier",
    "instance-profile-identifier",
    "data-provider-identifier",
    "source-data-provider-identifier",
    "target-data-provider-identifier",
];

/// The projects a describe reported, in the order it reported them.
fn projects(response: &Value) -> Vec<Value> {
    response
        .pointer("/MigrationProjects")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Assert that a describe narrowed by `filters` is refused as a migration project DMS could
/// not find, with the fixed sentence and nothing of the request in it.
async fn assert_not_found(emulator: &Emulator, case: &str, filters: &Value) {
    let (status, response) = emulator
        .call(
            "DescribeMigrationProjects",
            &json!({ "Filters": filters.clone() }),
        )
        .await;
    assert_eq!(
        (status, error_code(&response), text(&response, "/message")),
        (
            400,
            NO_PROJECT_MATCHES.0.to_string(),
            NO_PROJECT_MATCHES.1.to_string()
        ),
        "case {case:?}: expected 400 {} {:?}, got {status} {response}",
        NO_PROJECT_MATCHES.0,
        NO_PROJECT_MATCHES.1
    );
    assert!(
        projects(&response).is_empty(),
        "case {case:?}: expected a refusal carrying no listing, got {response}"
    );
}

/// One filter on `name`, carrying `values`.
fn filter(name: &str, values: &[&str]) -> Value {
    json!([{ "Name": name, "Values": values }])
}

/// An instance profile named `name`, and its ARN.
async fn instance_profile(emulator: &Emulator, name: &str) -> String {
    let created = emulator
        .ok(
            name,
            "CreateInstanceProfile",
            &json!({ "InstanceProfileName": name }),
        )
        .await;
    text(&created, "/InstanceProfile/InstanceProfileArn")
}

/// A data provider named `name`, and its ARN.
async fn data_provider(emulator: &Emulator, name: &str) -> String {
    let created = emulator
        .ok(
            name,
            "CreateDataProvider",
            &json!({
                "DataProviderName": name,
                "Engine": "postgres",
                "Settings": {
                    "PostgreSqlSettings": {
                        "ServerName": format!("{name}.data.example.com"),
                        "Port": 5432,
                        "DatabaseName": "appdb",
                    },
                },
            }),
        )
        .await;
    text(&created, "/DataProvider/DataProviderArn")
}

/// The resources one project ties together, and the project itself.
struct Held {
    project: Value,
    project_name: String,
    project_arn: String,
    profile: String,
    source: String,
    target: String,
}

impl Held {
    /// A project named `name`, with its own instance profile and its own source and target
    /// data providers, each created through its own operation so the project only ever
    /// resolves resources the account really holds.
    async fn seed(emulator: &Emulator, name: &str) -> Self {
        let profile = format!("{name}-profile");
        instance_profile(emulator, &profile).await;
        let source = format!("{name}-source");
        data_provider(emulator, &source).await;
        let target = format!("{name}-target");
        data_provider(emulator, &target).await;
        let created = emulator
            .ok(
                name,
                "CreateMigrationProject",
                &json!({
                    "MigrationProjectName": name,
                    "InstanceProfileIdentifier": profile,
                    "SourceDataProviderDescriptors": [{ "DataProviderIdentifier": source }],
                    "TargetDataProviderDescriptors": [{ "DataProviderIdentifier": target }],
                }),
            )
            .await;
        let project = created
            .pointer("/MigrationProject")
            .cloned()
            .unwrap_or(Value::Null);
        let project_arn = text(&project, "/MigrationProjectArn");
        Self {
            project,
            project_name: name.to_string(),
            project_arn,
            profile,
            source,
            target,
        }
    }
}

#[tokio::test]
async fn filters_that_select_no_migration_project_are_refused_as_not_found() {
    let emulator = Emulator::new();

    // An EMPTY account answers an unfiltered describe with what it holds — nothing.
    let empty = emulator
        .ok(
            "an unfiltered describe of an empty account",
            "DescribeMigrationProjects",
            &json!({}),
        )
        .await;
    assert_eq!(
        projects(&empty),
        Vec::<Value>::new(),
        "case \"an unfiltered describe of an empty account\": expected an empty list, got {empty}"
    );

    // A filter selects nothing whether or not the account holds projects: the narrowing is
    // what the refusal is about. Every documented name, on an account holding none.
    for name in DOCUMENTED_FILTERS {
        assert_not_found(
            &emulator,
            &format!("{name} on an empty account"),
            &filter(name, &["mp-nobody-holds"]),
        )
        .await;
    }

    let held = Held::seed(&emulator, "mp-held").await;
    // A second project, so a filter that matches THIS one still selects no project once
    // another filter narrows away from it.
    let other = Held::seed(&emulator, "mp-other").await;

    // An ARN of this service that names no project, built the way this emulator mints one.
    let absent_arn =
        format!("arn:aws:dms:{REGION}:{ACCOUNT}:migration-project:ABSENTABSENTABSENTABSENTABSENT");

    let rows: Vec<(String, Value)> = vec![
        // Each documented name, on an account that DOES hold projects.
        (
            "a project name nobody holds".to_string(),
            filter("migration-project-identifier", &["mp-nobody-holds"]),
        ),
        (
            "a project ARN nobody holds".to_string(),
            filter("migration-project-identifier", &[absent_arn.as_str()]),
        ),
        (
            "an instance profile nobody holds".to_string(),
            filter("instance-profile-identifier", &["mp-nobody-holds"]),
        ),
        (
            "a data provider nobody holds".to_string(),
            filter("data-provider-identifier", &["mp-nobody-holds"]),
        ),
        (
            "a source data provider nobody holds".to_string(),
            filter("source-data-provider-identifier", &["mp-nobody-holds"]),
        ),
        (
            "a target data provider nobody holds".to_string(),
            filter("target-data-provider-identifier", &["mp-nobody-holds"]),
        ),
        // Several values in ONE filter, none of them held.
        (
            "several values, none of them held".to_string(),
            filter(
                "migration-project-identifier",
                &["mp-nobody-holds", "mp-nobody-else-holds", &absent_arn],
            ),
        ),
        // A value that names a resource the account HOLDS, on a side that does not hold it:
        // a source filter naming a provider only ever used as a target.
        (
            "a source filter naming a provider used only as a target".to_string(),
            filter("source-data-provider-identifier", &[held.target.as_str()]),
        ),
        (
            "a target filter naming a provider used only as a source".to_string(),
            filter("target-data-provider-identifier", &[held.source.as_str()]),
        ),
        // Two filters that each select a project on their own, but no project satisfies both.
        (
            "two filters whose selections do not meet".to_string(),
            json!([
                { "Name": "migration-project-identifier", "Values": [held.project_name] },
                { "Name": "instance-profile-identifier", "Values": [other.profile] },
            ]),
        ),
        (
            "a held project narrowed away by a provider of the other".to_string(),
            json!([
                { "Name": "migration-project-identifier", "Values": [other.project_arn] },
                { "Name": "data-provider-identifier", "Values": [held.source] },
            ]),
        ),
    ];

    for (case, filters) in &rows {
        assert_not_found(&emulator, case, filters).await;
    }
}

#[tokio::test]
async fn a_filter_that_selects_a_project_still_answers_with_it() {
    let emulator = Emulator::new();
    let held = Held::seed(&emulator, "mp-selected").await;
    let other = Held::seed(&emulator, "mp-beside").await;

    // One value that IS held selects that project, whatever else the filter names: the
    // refusal is only for a filter that selects NOTHING. The rows span the two handles a
    // project answers to and every documented filter name.
    let rows: Vec<(String, Value, Vec<Value>)> = vec![
        (
            "the project by name".to_string(),
            filter("migration-project-identifier", &[&held.project_name]),
            vec![held.project.clone()],
        ),
        (
            "the project by ARN".to_string(),
            filter("migration-project-identifier", &[&held.project_arn]),
            vec![held.project.clone()],
        ),
        (
            "one held value beside one nobody holds".to_string(),
            filter(
                "migration-project-identifier",
                &["mp-nobody-holds", &held.project_name],
            ),
            vec![held.project.clone()],
        ),
        (
            "the instance profile the project runs in".to_string(),
            filter("instance-profile-identifier", &[&held.profile]),
            vec![held.project.clone()],
        ),
        (
            "either side's data provider".to_string(),
            filter("data-provider-identifier", &[&held.target]),
            vec![held.project.clone()],
        ),
        (
            "the source data provider".to_string(),
            filter("source-data-provider-identifier", &[&held.source]),
            vec![held.project.clone()],
        ),
        (
            "the target data provider".to_string(),
            filter("target-data-provider-identifier", &[&held.target]),
            vec![held.project.clone()],
        ),
        (
            "both projects, by the two names one filter carries".to_string(),
            filter(
                "migration-project-identifier",
                &[&held.project_name, &other.project_name],
            ),
            vec![held.project.clone(), other.project.clone()],
        ),
    ];

    for (case, filters, expected) in &rows {
        let described = emulator
            .ok(
                case,
                "DescribeMigrationProjects",
                &json!({ "Filters": filters.clone() }),
            )
            .await;
        assert_eq!(
            &projects(&described),
            expected,
            "case {case:?}: expected the filter to select {} project(s), got {described}",
            expected.len()
        );
    }

    // And an unfiltered describe of an account that holds projects still answers with them.
    let all = emulator
        .ok("an unfiltered describe", "DescribeMigrationProjects", &json!({}))
        .await;
    assert_eq!(
        projects(&all),
        vec![held.project.clone(), other.project.clone()],
        "case \"an unfiltered describe\": expected every project the account holds, got {all}"
    );
}
