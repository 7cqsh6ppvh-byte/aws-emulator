// SPDX-License-Identifier: CC0-1.0

//! `CreateMigrationProject`, and `DescribeMigrationProjects` — the reader a created
//! migration project is read back through.
//!
//! The rules under test:
//!
//! 1. A create persists ONE migration project built from the request and answers with it:
//!    the minted `migration-project` ARN that "uniquely identifies the migration project",
//!    the instant it was created, the instance profile and the data providers the request
//!    named — each resolved to the resource the account HOLDS, whichever of its two handles
//!    ("the name or ARN") the request used — and every other member only where the request
//!    carried one, since the `MigrationProject` shape publishes a default for none of them.
//! 2. Every later reading reports that same record: a describe answers exactly what the
//!    create answered, narrowed by the filter names the `Filters` member doc publishes —
//!    each of which selects on a name or an ARN — and paged by `MaxRecords` and `Marker`.
//! 3. A request DMS cannot accept persists nothing: an `InstanceProfileIdentifier` or a
//!    `DataProviderIdentifier` that names no resource the account holds ("You can run this
//!    action only after you create an instance profile and data providers using
//!    CreateInstanceProfile and CreateDataProvider"), a name outside the identifier grammar,
//!    and a name another project already holds are each refused, and the projects the
//!    account holds are unchanged afterwards. A create past the store's own ceiling is
//!    refused with the quota the operation models.
//!
//! The rows span what the rules generalise over: which handle the request names the profile
//! and each provider by (name, ARN, the two mixed), how many descriptors each side carries,
//! which Secrets Manager members a descriptor supplies, which optional project members the
//! request carries (none of them, one at a time, all at once), whether the project and the
//! profile are named at all, and how many projects the account holds (fewer and more than
//! one page).

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_databasemigrationservice_amazondmsv20160101::state::{
    MAX_MIGRATION_PROJECTS, MAX_RECORDS_MAX, MAX_RECORDS_MIN,
};

use crate::migration_task_slice::{error_code, text, Emulator, ACCOUNT, REGION};

/// Every member the model declares on the `MigrationProject` shape.
///
/// The catalog's source is the shape itself:
/// `smithy_query(query="shape",shape="MigrationProject",model_path="services/service-com-amazonaws-databasemigrationservice-amazondmsv20160101/smithy-model/com-amazonaws-databasemigrationservice-amazondmsv20160101.json")`.
/// It declares no status member and no tag list, so a project reports neither.
const PROJECT_MEMBERS: &[&str] = &[
    "MigrationProjectName",
    "MigrationProjectArn",
    "MigrationProjectCreationTime",
    "SourceDataProviderDescriptors",
    "TargetDataProviderDescriptors",
    "InstanceProfileArn",
    "InstanceProfileName",
    "TransformationRules",
    "Description",
    "SchemaConversionApplicationAttributes",
];

/// The members every project reports, whatever else the request carried: its handle, the
/// instant it was created, the profile it runs in and the two descriptor lists the create
/// requires.
const ALWAYS_REPORTED: &[&str] = &[
    "MigrationProjectArn",
    "MigrationProjectCreationTime",
    "SourceDataProviderDescriptors",
    "TargetDataProviderDescriptors",
    "InstanceProfileArn",
];

/// The project members a create ECHOES, each reported only where the request carried it.
const ECHOED: &[&str] = &[
    "MigrationProjectName",
    "Description",
    "TransformationRules",
    "SchemaConversionApplicationAttributes",
];

/// The error code the framework answers a request that breaks a rule the model does not
/// express with.
const VALIDATION: &str = "ValidationException";

/// The error code DMS answers a parameter whose value it does not accept with.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// The error this operation models for a resource the request names that the account does
/// not hold.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundFault";

/// The error this operation models for a name another project already holds.
const ALREADY_EXISTS: &str = "ResourceAlreadyExistsFault";

/// The member names of the JSON object `value`, or an empty set when it is not one.
fn member_names(value: &Value) -> BTreeSet<String> {
    value
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default()
}

/// The names in `catalog`, as a set to compare a reported object against.
fn declared(catalog: &[&str]) -> BTreeSet<String> {
    catalog.iter().map(|name| (*name).to_string()).collect()
}

/// The projects a describe reported, in the order it reported them.
fn projects(response: &Value) -> Vec<Value> {
    response
        .pointer("/MigrationProjects")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// How many projects the account holds, read through the describe.
async fn held(emulator: &Emulator, case: &str) -> usize {
    projects(
        &emulator
            .ok(case, "DescribeMigrationProjects", &json!({}))
            .await,
    )
    .len()
}

/// Create a project, asserting a 200, and answer the project the create reports.
async fn create(emulator: &Emulator, case: &str, body: &Value) -> Value {
    emulator
        .ok(case, "CreateMigrationProject", body)
        .await
        .pointer("/MigrationProject")
        .cloned()
        .unwrap_or(Value::Null)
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

/// An instance profile with no name at all, which only its ARN can name, and that ARN.
async fn nameless_instance_profile(emulator: &Emulator, case: &str) -> String {
    let created = emulator
        .ok(case, "CreateInstanceProfile", &json!({}))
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
                        "DatabaseName": "sales",
                        "SslMode": "verify-full",
                    },
                },
            }),
        )
        .await;
    text(&created, "/DataProvider/DataProviderArn")
}

/// One data provider a request names, and the descriptor the project must report for it.
#[derive(Clone)]
struct Descriptor {
    /// The `DataProviderDescriptorDefinition` the request carries.
    definition: Value,
    /// The `DataProviderDescriptor` the project must report.
    reported: Value,
}

/// A descriptor naming the provider by `handle`, which is one of the two handles the
/// provider answers to: its name, or the `arn` it was minted with. The project reports the
/// provider's ARN and the name it carries whichever handle the request used, plus the
/// Secrets Manager members the request supplied for it.
fn descriptor(
    handle: &str,
    arn: &str,
    name: &str,
    secret_id: Option<&str>,
    access_role: Option<&str>,
) -> Descriptor {
    let mut definition = json!({ "DataProviderIdentifier": handle });
    let mut reported = json!({ "DataProviderArn": arn, "DataProviderName": name });
    for (member, value) in [
        ("SecretsManagerSecretId", secret_id),
        ("SecretsManagerAccessRoleArn", access_role),
    ] {
        if let Some(value) = value {
            definition[member] = json!(value);
            reported[member] = json!(value);
        }
    }
    Descriptor {
        definition,
        reported,
    }
}

/// One request the create rule is asserted over, with what the project it answers must
/// report.
struct Row {
    /// What this row varies.
    case: String,
    /// The request body.
    body: Value,
    /// The ARN of the instance profile the project must report, and the name that profile
    /// carries — `None` for a profile created without one.
    profile_arn: String,
    profile_name: Option<String>,
    /// The descriptors the project must report, in the order the request listed them.
    sources: Vec<Value>,
    targets: Vec<Value>,
}

/// A row naming the profile by `profile_handle` and the providers by the handles its
/// descriptors carry, with `extra` folded onto the request for the optional members under
/// test.
fn row(
    case: &str,
    profile_handle: &str,
    profile: (&str, Option<&str>),
    sources: &[Descriptor],
    targets: &[Descriptor],
    extra: Value,
) -> Row {
    let mut body = json!({
        "InstanceProfileIdentifier": profile_handle,
        "SourceDataProviderDescriptors": sources
            .iter()
            .map(|descriptor| descriptor.definition.clone())
            .collect::<Vec<Value>>(),
        "TargetDataProviderDescriptors": targets
            .iter()
            .map(|descriptor| descriptor.definition.clone())
            .collect::<Vec<Value>>(),
    });
    if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        for (member, value) in extra {
            body.insert(member.clone(), value.clone());
        }
    }
    Row {
        case: case.to_string(),
        body,
        profile_arn: profile.0.to_string(),
        profile_name: profile.1.map(str::to_string),
        sources: sources
            .iter()
            .map(|descriptor| descriptor.reported.clone())
            .collect(),
        targets: targets
            .iter()
            .map(|descriptor| descriptor.reported.clone())
            .collect(),
    }
}

impl Row {
    /// The members this row's project must report: the always-reported ones, the profile's
    /// name where that profile carries one, and every member the request echoes back.
    fn members(&self) -> BTreeSet<String> {
        let mut expected = declared(ALWAYS_REPORTED);
        if self.profile_name.is_some() {
            expected.insert("InstanceProfileName".to_string());
        }
        for member in ECHOED {
            if self.body.get(*member).is_some() {
                expected.insert((*member).to_string());
            }
        }
        expected
    }

    /// The name this row's project answers to besides its ARN, where the request gave it
    /// one.
    fn name(&self) -> Option<String> {
        self.body
            .get("MigrationProjectName")
            .and_then(Value::as_str)
            .map(str::to_string)
    }
}

/// Assert that `project` is what `row` asked for.
fn assert_row(row: &Row, project: &Value) {
    let case = &row.case;
    assert_eq!(
        member_names(project),
        row.members(),
        "case {case:?}: expected a project to report the always-reported members plus the \
         ones the request carried, got {project}"
    );
    for name in member_names(project) {
        assert!(
            PROJECT_MEMBERS.contains(&name.as_str()),
            "case {case:?}: expected only members the model declares on the MigrationProject \
             shape, got {name:?} in {project}"
        );
    }

    let arn = text(project, "/MigrationProjectArn");
    let prefix = format!("arn:aws:dms:{REGION}:{ACCOUNT}:migration-project:");
    assert!(
        arn.starts_with(&prefix) && arn.len() > prefix.len(),
        "case {case:?}: expected a migration-project ARN under {prefix:?}, got {arn:?}"
    );
    assert!(
        project
            .get("MigrationProjectCreationTime")
            .and_then(Value::as_str)
            .and_then(|at| ::aws_smithy_types::DateTime::from_str(
                at,
                ::aws_smithy_types::date_time::Format::DateTime
            )
            .ok())
            .is_some_and(|at| at.secs() > 0),
        "case {case:?}: expected the instant the project was created, as the ISO-8601 \
         date-time string the model declares for the member, got {project}"
    );

    let profile_arn = text(project, "/InstanceProfileArn");
    assert_eq!(
        profile_arn, row.profile_arn,
        "case {case:?}: expected the ARN of the instance profile the request named, got \
         {profile_arn:?}"
    );
    assert_eq!(
        project
            .get("InstanceProfileName")
            .and_then(Value::as_str)
            .map(str::to_string),
        row.profile_name,
        "case {case:?}: expected the name that instance profile carries, got {project}"
    );

    for (member, expected) in [
        ("SourceDataProviderDescriptors", &row.sources),
        ("TargetDataProviderDescriptors", &row.targets),
    ] {
        let reported = project
            .get(member)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            &reported, expected,
            "case {case:?}: expected {member} to report the providers the request named, got \
             {project}"
        );
    }

    for member in ECHOED {
        if let Some(expected) = row.body.get(*member) {
            assert_eq!(
                project.get(*member),
                Some(expected),
                "case {case:?}: expected {member} {expected}, got {project}"
            );
        }
    }
}

/// Every row, over one account's instance profiles and data providers.
struct Fixture {
    profile: String,
    profile_arn: String,
    nameless_profile_arn: String,
    source: String,
    source_arn: String,
    second_source: String,
    second_source_arn: String,
    target: String,
    target_arn: String,
}

impl Fixture {
    /// The instance profiles and data providers every row names, each created through its own
    /// operation so a project only ever resolves resources the account really holds.
    async fn seed(emulator: &Emulator) -> Self {
        let profile = "mp-profile".to_string();
        let profile_arn = instance_profile(emulator, &profile).await;
        let nameless_profile_arn =
            nameless_instance_profile(emulator, "a profile with no name").await;
        let source = "mp-source".to_string();
        let source_arn = data_provider(emulator, &source).await;
        let second_source = "mp-second-source".to_string();
        let second_source_arn = data_provider(emulator, &second_source).await;
        let target = "mp-target".to_string();
        let target_arn = data_provider(emulator, &target).await;
        Self {
            profile,
            profile_arn,
            nameless_profile_arn,
            source,
            source_arn,
            second_source,
            second_source_arn,
            target,
            target_arn,
        }
    }

    /// A source descriptor naming the first provider by `handle`.
    fn source_by(&self, handle: &str) -> Descriptor {
        descriptor(handle, &self.source_arn, &self.source, None, None)
    }

    /// A target descriptor naming the target provider by `handle`.
    fn target_by(&self, handle: &str) -> Descriptor {
        descriptor(handle, &self.target_arn, &self.target, None, None)
    }

    fn rows(&self) -> Vec<Row> {
        let profile = (self.profile_arn.as_str(), Some(self.profile.as_str()));
        let secrets = descriptor(
            &self.source,
            &self.source_arn,
            &self.source,
            Some("dms/migration/source"),
            Some(&format!("arn:aws:iam::{ACCOUNT}:role/dms-secrets")),
        );
        let secret_only = descriptor(
            &self.target,
            &self.target_arn,
            &self.target,
            Some("dms/migration/target"),
            None,
        );
        vec![
            row(
                "the profile and the providers named by name",
                &self.profile,
                profile,
                &[self.source_by(&self.source)],
                &[self.target_by(&self.target)],
                json!({ "MigrationProjectName": "mp-by-name" }),
            ),
            row(
                "the profile and the providers named by ARN",
                &self.profile_arn,
                profile,
                &[self.source_by(&self.source_arn)],
                &[self.target_by(&self.target_arn)],
                json!({ "MigrationProjectName": "mp-by-arn" }),
            ),
            row(
                "a profile named by ARN and providers named by name",
                &self.profile_arn,
                profile,
                &[self.source_by(&self.source)],
                &[self.target_by(&self.target_arn)],
                json!({ "MigrationProjectName": "mp-mixed-handles" }),
            ),
            row(
                "two source providers and one target",
                &self.profile,
                profile,
                &[
                    self.source_by(&self.source),
                    descriptor(
                        &self.second_source,
                        &self.second_source_arn,
                        &self.second_source,
                        None,
                        None,
                    ),
                ],
                &[self.target_by(&self.target)],
                json!({ "MigrationProjectName": "mp-two-sources" }),
            ),
            row(
                "descriptors carrying both Secrets Manager members, and one carrying only \
                 the secret",
                &self.profile,
                profile,
                &[secrets],
                &[secret_only],
                json!({ "MigrationProjectName": "mp-secrets" }),
            ),
            row(
                "a profile with no name of its own, which only its ARN names",
                &self.nameless_profile_arn,
                (self.nameless_profile_arn.as_str(), None),
                &[self.source_by(&self.source)],
                &[self.target_by(&self.target)],
                json!({ "MigrationProjectName": "mp-nameless-profile" }),
            ),
            row(
                "no optional member at all, so the project carries no name of its own",
                &self.profile,
                profile,
                &[self.source_by(&self.source)],
                &[self.target_by(&self.target)],
                json!({}),
            ),
            row(
                "a second project with no name, which no name can collide with",
                &self.profile,
                profile,
                &[self.source_by(&self.source_arn)],
                &[self.target_by(&self.target)],
                json!({}),
            ),
            row(
                "the narrowest name the grammar allows: one letter",
                &self.profile,
                profile,
                &[self.source_by(&self.source)],
                &[self.target_by(&self.target)],
                json!({ "MigrationProjectName": "m" }),
            ),
            row(
                "a description",
                &self.profile,
                profile,
                &[self.source_by(&self.source)],
                &[self.target_by(&self.target)],
                json!({ "MigrationProjectName": "mp-described", "Description": "the schema conversion" }),
            ),
            row(
                "transformation rules",
                &self.profile,
                profile,
                &[self.source_by(&self.source)],
                &[self.target_by(&self.target)],
                json!({
                    "MigrationProjectName": "mp-rules",
                    "TransformationRules": "{\"rules\":[{\"rule-type\":\"transformation\"}]}",
                }),
            ),
            row(
                "the schema conversion application attributes",
                &self.profile,
                profile,
                &[self.source_by(&self.source)],
                &[self.target_by(&self.target)],
                json!({
                    "MigrationProjectName": "mp-attributes",
                    "SchemaConversionApplicationAttributes": {
                        "S3BucketPath": "mp-reports/assessments",
                        "S3BucketRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/dms-s3"),
                    },
                }),
            ),
            row(
                "tags, which the MigrationProject shape declares no member for",
                &self.profile,
                profile,
                &[self.source_by(&self.source)],
                &[self.target_by(&self.target)],
                json!({
                    "MigrationProjectName": "mp-tagged",
                    "Tags": [{ "Key": "owner", "Value": "migration" }],
                }),
            ),
            row(
                "every optional member at once",
                &self.profile,
                profile,
                &[self.source_by(&self.source)],
                &[self.target_by(&self.target)],
                json!({
                    "MigrationProjectName": "mp-everything",
                    "Description": "every optional member at once",
                    "TransformationRules": "{\"rules\":[]}",
                    "SchemaConversionApplicationAttributes": {
                        "S3BucketPath": "mp-reports/everything",
                        "S3BucketRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/dms-s3"),
                    },
                    "Tags": [{ "Key": "owner", "Value": "migration" }],
                }),
            ),
        ]
    }
}

#[tokio::test]
async fn a_created_migration_project_reports_the_record_and_reads_back_identically() {
    let emulator = Emulator::new();
    let fixture = Fixture::seed(&emulator).await;

    let mut created: Vec<Value> = Vec::new();
    let mut arns: BTreeSet<String> = BTreeSet::new();
    for row in fixture.rows() {
        let project = create(&emulator, &row.case, &row.body).await;
        assert_row(&row, &project);

        let arn = text(&project, "/MigrationProjectArn");
        assert!(
            arns.insert(arn.clone()),
            "case {:?}: expected an ARN no other project holds, got {arn:?} twice",
            row.case
        );

        // The ROUND TRIP, over both handles the documented filter name resolves: "the
        // migration project name or ARN".
        let mut handles = vec![arn];
        handles.extend(row.name());
        for handle in handles {
            let described = emulator
                .ok(
                    &row.case,
                    "DescribeMigrationProjects",
                    &json!({
                        "Filters": [{
                            "Name": "migration-project-identifier",
                            "Values": [handle],
                        }],
                    }),
                )
                .await;
            assert_eq!(
                projects(&described),
                vec![project.clone()],
                "case {:?}: expected the filter {handle:?} to select the project the create \
                 answered, got {described}",
                row.case
            );
        }

        created.push(project);
    }

    // Every project the account holds, in the order the describe reports them, each exactly
    // as its create answered.
    let described = emulator
        .ok("every project", "DescribeMigrationProjects", &json!({}))
        .await;
    assert_eq!(
        projects(&described),
        created,
        "case \"every project\": expected the describe to report every project the account \
         holds as its create answered, got {described}"
    );
    assert!(
        described.get("Marker").is_none(),
        "case \"every project\": expected no Marker when one page covers the account, got \
         {described}"
    );

    // The reading is stable: a second describe of an unchanged account answers identically.
    let again = emulator
        .ok("read twice", "DescribeMigrationProjects", &json!({}))
        .await;
    assert_eq!(
        again, described,
        "case \"read twice\": expected an unchanged account to read back identically, got \
         {again}"
    );
}

#[tokio::test]
async fn a_request_dms_cannot_accept_persists_no_migration_project() {
    let emulator = Emulator::new();
    let fixture = Fixture::seed(&emulator).await;

    let taken = create(
        &emulator,
        "the name another project holds",
        &json!({
            "MigrationProjectName": "mp-taken",
            "InstanceProfileIdentifier": fixture.profile,
            "SourceDataProviderDescriptors": [{ "DataProviderIdentifier": fixture.source }],
            "TargetDataProviderDescriptors": [{ "DataProviderIdentifier": fixture.target }],
        }),
    )
    .await;
    let taken_arn = text(&taken, "/MigrationProjectArn");
    let before = held(&emulator, "before the refusals").await;

    // A request that resolves, with only the member under test changed.
    let request = |name: &str, profile: &str, source: &str, target: &str| {
        json!({
            "MigrationProjectName": name,
            "InstanceProfileIdentifier": profile,
            "SourceDataProviderDescriptors": [{ "DataProviderIdentifier": source }],
            "TargetDataProviderDescriptors": [{ "DataProviderIdentifier": target }],
        })
    };

    // The grammar is the one this model publishes for the identifier a later operation names
    // a project by: "Identifiers must begin with a letter and must contain only ASCII
    // letters, digits, and hyphens. They can't end with a hyphen, or contain two consecutive
    // hyphens" (`CreateMigrationProject$InstanceProfileIdentifier`).
    let rows: Vec<(&str, Value, &str, String)> = vec![
        (
            "a name with an underscore",
            request(
                "mp_underscore",
                &fixture.profile,
                &fixture.source,
                &fixture.target,
            ),
            VALIDATION,
            "MigrationProjectName must contain only ASCII letters, digits and hyphens: \
             mp_underscore"
                .to_string(),
        ),
        (
            "a name beginning with a digit",
            request(
                "1-project",
                &fixture.profile,
                &fixture.source,
                &fixture.target,
            ),
            VALIDATION,
            "MigrationProjectName must begin with a letter: 1-project".to_string(),
        ),
        (
            "a name ending with a hyphen",
            request(
                "mp-trailing-",
                &fixture.profile,
                &fixture.source,
                &fixture.target,
            ),
            VALIDATION,
            "MigrationProjectName must not end with a hyphen: mp-trailing-".to_string(),
        ),
        (
            "a name with two consecutive hyphens",
            request(
                "mp--double",
                &fixture.profile,
                &fixture.source,
                &fixture.target,
            ),
            VALIDATION,
            "MigrationProjectName must not contain two consecutive hyphens: mp--double"
                .to_string(),
        ),
        (
            "an empty name",
            request("", &fixture.profile, &fixture.source, &fixture.target),
            VALIDATION,
            "MigrationProjectName must not be empty".to_string(),
        ),
        (
            "an instance profile name the account holds none under",
            request(
                "mp-absent-profile",
                "mp-no-such-profile",
                &fixture.source,
                &fixture.target,
            ),
            RESOURCE_NOT_FOUND,
            "Instance Profile 'mp-no-such-profile' does not exist.".to_string(),
        ),
        (
            "an instance profile ARN the account holds none under",
            request(
                "mp-absent-profile-arn",
                &format!("arn:aws:dms:{REGION}:{ACCOUNT}:instance-profile:ABSENT"),
                &fixture.source,
                &fixture.target,
            ),
            RESOURCE_NOT_FOUND,
            format!(
                "Instance Profile 'arn:aws:dms:{REGION}:{ACCOUNT}:instance-profile:ABSENT' \
                 does not exist."
            ),
        ),
        (
            "a source data provider the account holds none under",
            request(
                "mp-absent-source",
                &fixture.profile,
                "mp-no-such-provider",
                &fixture.target,
            ),
            RESOURCE_NOT_FOUND,
            "Data Provider 'mp-no-such-provider' does not exist.".to_string(),
        ),
        (
            "a target data provider the account holds none under",
            request(
                "mp-absent-target",
                &fixture.profile,
                &fixture.source,
                "mp-no-such-provider",
            ),
            RESOURCE_NOT_FOUND,
            "Data Provider 'mp-no-such-provider' does not exist.".to_string(),
        ),
        (
            "an instance profile that names a data provider",
            request(
                "mp-profile-is-a-provider",
                &fixture.source,
                &fixture.source,
                &fixture.target,
            ),
            RESOURCE_NOT_FOUND,
            format!("Instance Profile '{}' does not exist.", fixture.source),
        ),
        (
            "the name another project already holds",
            request(
                "mp-taken",
                &fixture.profile,
                &fixture.source,
                &fixture.target,
            ),
            ALREADY_EXISTS,
            format!("migration project mp-taken already exists as {taken_arn}"),
        ),
    ];

    for (case, body, code, message) in rows {
        let (status, response) = emulator.call("CreateMigrationProject", &body).await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (400, code.to_string(), message.clone()),
            "case {case:?}: expected the create to be refused as DMS words it, got {status} \
             {response}"
        );
    }

    let after = held(&emulator, "after the refusals").await;
    assert_eq!(
        after, before,
        "expected a refused create to persist nothing, so the account still holds {before} \
         project(s), got {after}"
    );
}

#[tokio::test]
async fn the_account_holds_no_more_projects_than_the_store_ceiling() {
    let emulator = Emulator::new();
    let fixture = Fixture::seed(&emulator).await;

    let body = |name: Option<&str>| {
        let mut body = json!({
            "InstanceProfileIdentifier": fixture.profile,
            "SourceDataProviderDescriptors": [{ "DataProviderIdentifier": fixture.source }],
            "TargetDataProviderDescriptors": [{ "DataProviderIdentifier": fixture.target }],
        });
        if let Some(name) = name {
            body["MigrationProjectName"] = json!(name);
        }
        body
    };

    // The emulator keeps every project in memory for the life of the process and the create
    // is the only operation that adds one, so the store ceilings itself and reports reaching
    // it as the quota this operation models.
    for index in 0..MAX_MIGRATION_PROJECTS {
        create(
            &emulator,
            "filling the store to its ceiling",
            &body(Some(&format!("mp-filled-{index:03}"))),
        )
        .await;
    }

    // One past the ceiling, with and without a name, so the refusal is the ceiling's and not
    // the duplicate-name rule's.
    for (case, body) in [
        ("one project past the ceiling", body(Some("mp-one-too-many"))),
        (
            "one project past the ceiling, with no name of its own",
            body(None),
        ),
    ] {
        let (status, response) = emulator.call("CreateMigrationProject", &body).await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                "ResourceQuotaExceededFault".to_string(),
                format!(
                    "this emulator already holds the maximum of {MAX_MIGRATION_PROJECTS} \
                     migration projects"
                )
            ),
            "case {case:?}: expected the create to be refused with the modelled quota fault, \
             got {status} {response}"
        );
    }

    let after = held(&emulator, "at the ceiling").await;
    assert_eq!(
        after, MAX_MIGRATION_PROJECTS,
        "expected the account to still hold exactly {MAX_MIGRATION_PROJECTS} projects, got \
         {after}"
    );
}

#[tokio::test]
async fn filters_narrow_a_describe_to_the_projects_the_documented_names_select() {
    let emulator = Emulator::new();
    let fixture = Fixture::seed(&emulator).await;

    // A second account of resources, so every filter name has a project it must NOT select.
    let other_profile = instance_profile(&emulator, "mp-other-profile").await;
    let other_source = data_provider(&emulator, "mp-other-source").await;
    let other_target = data_provider(&emulator, "mp-other-target").await;

    let first = create(
        &emulator,
        "the first project",
        &json!({
            "MigrationProjectName": "mp-first",
            "InstanceProfileIdentifier": fixture.profile,
            "SourceDataProviderDescriptors": [{ "DataProviderIdentifier": fixture.source }],
            "TargetDataProviderDescriptors": [{ "DataProviderIdentifier": fixture.target }],
        }),
    )
    .await;
    let second = create(
        &emulator,
        "the second project",
        &json!({
            "MigrationProjectName": "mp-second",
            "InstanceProfileIdentifier": "mp-other-profile",
            "SourceDataProviderDescriptors": [{ "DataProviderIdentifier": "mp-other-source" }],
            "TargetDataProviderDescriptors": [{ "DataProviderIdentifier": "mp-other-target" }],
        }),
    )
    .await;

    // Each filter name the `Filters` member doc publishes, over BOTH handles the identifier
    // it selects on resolves: "the name or ARN".
    let selections: Vec<(&str, &str, String, Vec<Value>)> = vec![
        (
            "a project by name",
            "migration-project-identifier",
            "mp-first".to_string(),
            vec![first.clone()],
        ),
        (
            "a project by ARN",
            "migration-project-identifier",
            text(&second, "/MigrationProjectArn"),
            vec![second.clone()],
        ),
        (
            "the instance profile by name",
            "instance-profile-identifier",
            fixture.profile.clone(),
            vec![first.clone()],
        ),
        (
            "the instance profile by ARN",
            "instance-profile-identifier",
            other_profile.clone(),
            vec![second.clone()],
        ),
        (
            "either side's data provider by name",
            "data-provider-identifier",
            fixture.source.clone(),
            vec![first.clone()],
        ),
        (
            "either side's data provider, matching the target",
            "data-provider-identifier",
            other_target.clone(),
            vec![second.clone()],
        ),
        (
            "the source data provider by name",
            "source-data-provider-identifier",
            fixture.source.clone(),
            vec![first.clone()],
        ),
        (
            "the source data provider by ARN",
            "source-data-provider-identifier",
            other_source.clone(),
            vec![second.clone()],
        ),
        (
            "the target data provider by name",
            "target-data-provider-identifier",
            "mp-other-target".to_string(),
            vec![second.clone()],
        ),
        (
            "the target data provider by ARN",
            "target-data-provider-identifier",
            fixture.target_arn.clone(),
            vec![first.clone()],
        ),
        (
            "a source filter naming a provider only used as a target",
            "source-data-provider-identifier",
            fixture.target.clone(),
            Vec::new(),
        ),
        (
            "a value naming no resource at all",
            "data-provider-identifier",
            "mp-nobody-holds".to_string(),
            Vec::new(),
        ),
    ];

    for (case, name, value, expected) in selections {
        let described = emulator
            .ok(
                case,
                "DescribeMigrationProjects",
                &json!({ "Filters": [{ "Name": name, "Values": [value] }] }),
            )
            .await;
        assert_eq!(
            projects(&described),
            expected,
            "case {case:?}: expected the filter {name} {value:?} to select {} project(s), got \
             {described}",
            expected.len()
        );
    }

    // A filter name the operation does not document selects nothing it can narrow by, so the
    // request is refused rather than answered with projects the caller excluded.
    for (case, name) in [
        ("a filter name from another describe", "endpoint-arn"),
        (
            "a documented name in upper case",
            "MIGRATION-PROJECT-IDENTIFIER",
        ),
    ] {
        let (status, response) = emulator
            .call(
                "DescribeMigrationProjects",
                &json!({ "Filters": [{ "Name": name, "Values": ["mp-first"] }] }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response), text(&response, "/message")),
            (
                400,
                INVALID_PARAMETER_VALUE.to_string(),
                format!("Unrecognized filter name: {name}")
            ),
            "case {case:?}: expected the describe to be refused, got {status} {response}"
        );
    }
}

#[tokio::test]
async fn max_records_is_bounded_and_a_marker_pages_the_projects() {
    let emulator = Emulator::new();
    let fixture = Fixture::seed(&emulator).await;

    // Each published bound of `MaxRecords` ("Default: 100", "Constraints: Minimum 20,
    // maximum 100"), and one value past each.
    for (case, max_records, expected) in [
        ("no MaxRecords", None, 200),
        ("one below the minimum", Some(MAX_RECORDS_MIN - 1), 400),
        ("the published minimum", Some(MAX_RECORDS_MIN), 200),
        ("the published maximum", Some(MAX_RECORDS_MAX), 200),
        ("one above the maximum", Some(MAX_RECORDS_MAX + 1), 400),
        ("zero", Some(0), 400),
        ("negative", Some(-1), 400),
    ] {
        let body = match max_records {
            Some(max_records) => json!({ "MaxRecords": max_records }),
            None => json!({}),
        };
        let (status, response) = emulator.call("DescribeMigrationProjects", &body).await;
        assert_eq!(
            status, expected,
            "case {case:?}: expected {expected}, got {status} {response}"
        );
        if expected == 400 {
            assert_eq!(
                error_code(&response),
                VALIDATION,
                "case {case:?}: expected a ValidationException, got {response}"
            );
        }
    }

    // More projects than a minimum-sized page holds, so the scan has to resume.
    let page = usize::try_from(MAX_RECORDS_MIN).expect("a positive page size");
    let total = page + 3;
    for index in 0..total {
        create(
            &emulator,
            "paged scan",
            &json!({
                "MigrationProjectName": format!("mp-paged-{index:03}"),
                "InstanceProfileIdentifier": fixture.profile,
                "SourceDataProviderDescriptors": [{
                    "DataProviderIdentifier": fixture.source_arn,
                }],
                "TargetDataProviderDescriptors": [{
                    "DataProviderIdentifier": fixture.target_arn,
                }],
            }),
        )
        .await;
    }

    let whole = emulator
        .ok(
            "one page for the whole scan",
            "DescribeMigrationProjects",
            &json!({ "MaxRecords": MAX_RECORDS_MAX }),
        )
        .await;
    let whole = projects(&whole);
    assert_eq!(
        whole.len(),
        total,
        "case \"one page for the whole scan\": expected every project, got {}",
        whole.len()
    );

    let first = emulator
        .ok(
            "first page",
            "DescribeMigrationProjects",
            &json!({ "MaxRecords": MAX_RECORDS_MIN }),
        )
        .await;
    let first_page = projects(&first);
    assert_eq!(
        first_page.len(),
        page,
        "case \"first page\": expected {page} projects, got {first}"
    );
    let marker = first
        .get("Marker")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        !marker.is_empty(),
        "case \"first page\": expected a Marker when projects remain, got {first}"
    );
    assert!(
        !marker.contains(':'),
        "case \"first page\": expected an opaque Marker, got {marker:?}"
    );

    let second = emulator
        .ok(
            "second page",
            "DescribeMigrationProjects",
            &json!({ "MaxRecords": MAX_RECORDS_MIN, "Marker": marker }),
        )
        .await;
    let second_page = projects(&second);
    assert_eq!(
        second_page.len(),
        total - page,
        "case \"second page\": expected the remaining {} projects, got {second}",
        total - page
    );
    assert!(
        second.get("Marker").is_none(),
        "case \"second page\": expected no Marker on the final page, got {second}"
    );

    let paged: Vec<Value> = first_page.into_iter().chain(second_page).collect();
    assert_eq!(
        paged, whole,
        "case \"paged scan\": expected the pages to cover every project exactly once, in the \
         order the describe reports them"
    );

    // A marker this emulator did not mint is refused rather than silently ignored.
    for (case, marker) in [
        ("not hex", "mp-paged-000"),
        ("hex that names nothing", "6e6f742d616e2d61726e"),
    ] {
        let (status, response) = emulator
            .call(
                "DescribeMigrationProjects",
                &json!({ "MaxRecords": MAX_RECORDS_MIN, "Marker": marker }),
            )
            .await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, VALIDATION),
            "case {case:?}: expected the marker to be refused, got {status} {response}"
        );
    }
}
