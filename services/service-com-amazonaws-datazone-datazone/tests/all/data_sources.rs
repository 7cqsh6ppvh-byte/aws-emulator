// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the data sources of a project: `CreateDataSource`, which
//! records one, and `ListDataSources`, which reports them back.
//!
//! Every case asserts on the HTTP answer alone, so a handler that answered from anything
//! other than the stored data sources fails here. The rules these suites pin, each over a
//! TABLE of inputs:
//!
//! 1. A listing reports one summary per PERSISTED data source of the project it names,
//!    described by what the create persisted — whatever configuration the create carried.
//! 2. The query filters narrow JOINTLY: a data source is reported only when it satisfies
//!    every filter the request carries.
//! 3. A listing is scoped to one project of one domain: no data source of another project
//!    or another domain is reported in it.
//! 4. A page carries at most `maxResults` rows and a `nextToken` only while rows are left,
//!    so walking the pages at ANY page size reports every data source exactly once.
//! 5. A listing reports the status the CLOCK owes a data source, so one whose creation has
//!    finished is found by the `READY` filter and no longer by the `CREATING` one.
//! 6. A repeated `clientToken` creates nothing further: it answers with the data source the
//!    first call created.

use crate::harness::Emulator;
use serde_json::{json, Value};
use service_com_amazonaws_datazone_datazone::state::{
    DATA_SOURCE_STATUS_CREATING, DATA_SOURCE_STATUS_READY,
};
use std::time::{Duration, Instant};

/// A GENEROUS deadline for the status the clock owes a data source, far longer than the
/// span the service gives it, so a loaded host still reaches it. The wait is for the
/// CONDITION; this only bounds how long it is looked for.
const DATA_SOURCE_DEADLINE: Duration = Duration::from_secs(90);

/// How long to wait between two looks at a condition the clock owes.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The region the harness's calls sign for, which is the region a reported configuration
/// names as the one the source is read in.
const SIGNED_REGION: &str = "us-west-2";

/// The statuses a data source of this emulator reports: the one it is created in and the
/// one the clock settles it to.
const CREATED_STATUSES: &[&str] = &[DATA_SOURCE_STATUS_CREATING, DATA_SOURCE_STATUS_READY];

/// Send one `CreateDataSource` for `domain`.
pub(crate) async fn create(dz: &Emulator, domain: &str, body: Value) -> crate::harness::Answer {
    dz.call(
        "POST",
        &format!("/v2/domains/{domain}/data-sources"),
        Some(body),
    )
    .await
}

/// Send one `ListDataSources` for `project` of `domain`, with `query` appended to the
/// required `projectIdentifier`.
pub(crate) async fn list(
    dz: &Emulator,
    domain: &str,
    project: &str,
    query: &str,
) -> crate::harness::Answer {
    dz.call(
        "GET",
        &format!("/v2/domains/{domain}/data-sources?projectIdentifier={project}{query}"),
        None,
    )
    .await
}

/// The `dataSourceId` of every row of a listing, in the order the listing reported them.
pub(crate) fn listed_ids(body: &Value) -> Vec<String> {
    body.get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.get("dataSourceId")
                        .and_then(Value::as_str)
                        .unwrap_or("<absent>")
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The row of a listing that reports `data_source`, if the listing reported it.
fn listed_row(body: &Value, data_source: &str) -> Option<Value> {
    body.get("items")
        .and_then(Value::as_array)?
        .iter()
        .find(|item| item.get("dataSourceId").and_then(Value::as_str) == Some(data_source))
        .cloned()
}

/// The `nextToken` a listing answered with, if it carried one.
fn next_token(body: &Value) -> Option<String> {
    body.get("nextToken")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// A data source create body: the members every case needs, so a case states only what it
/// is about.
fn create_body(name: &str, project: &str, source_type: &str) -> Value {
    json!({
        "name": name,
        "projectIdentifier": project,
        "type": source_type,
    })
}

/// One configuration a create can carry, and the account/region members the reported
/// configuration adds to it.
///
/// The arms are the three members of `DataSourceConfigurationInput` (smithy_query
/// shape="DataSourceConfigurationInput"); the reported union is
/// `DataSourceConfigurationOutput`, whose arms each add `accountId` and `region` to the
/// members the input carried (smithy_query
/// shape="GlueRunConfigurationOutput,RedshiftRunConfigurationOutput,SageMakerRunConfigurationOutput").
struct ConfigurationCase {
    label: &'static str,
    /// The `type` the create names beside the configuration.
    source_type: &'static str,
    configuration: Value,
    /// The union member the reported configuration carries.
    reported_member: &'static str,
    /// The members of that reported arm, beside `accountId` and `region`.
    reported: Value,
}

fn configuration_cases() -> Vec<ConfigurationCase> {
    vec![
        ConfigurationCase {
            label: "a Glue run configuration",
            source_type: "GLUE",
            configuration: json!({
                "glueRunConfiguration": {
                    "relationalFilterConfigurations": [
                        { "databaseName": "sales", "schemaName": "public" },
                    ],
                    "autoImportDataQualityResult": true,
                    "catalogName": "AwsDataCatalog",
                },
            }),
            reported_member: "glueRunConfiguration",
            reported: json!({
                "relationalFilterConfigurations": [
                    { "databaseName": "sales", "schemaName": "public" },
                ],
                "autoImportDataQualityResult": true,
                "catalogName": "AwsDataCatalog",
            }),
        },
        ConfigurationCase {
            label: "a Redshift run configuration over a cluster",
            source_type: "REDSHIFT",
            configuration: json!({
                "redshiftRunConfiguration": {
                    "relationalFilterConfigurations": [{ "databaseName": "dev" }],
                    "redshiftStorage": { "redshiftClusterSource": { "clusterName": "analytics" } },
                },
            }),
            reported_member: "redshiftRunConfiguration",
            reported: json!({
                "relationalFilterConfigurations": [{ "databaseName": "dev" }],
                "redshiftStorage": { "redshiftClusterSource": { "clusterName": "analytics" } },
            }),
        },
        ConfigurationCase {
            label: "a SageMaker run configuration",
            source_type: "SAGEMAKER",
            configuration: json!({
                "sageMakerRunConfiguration": {
                    "trackingAssets": { "sagemaker": ["arn:aws:sagemaker:us-west-2:123456789012:model/demo"] },
                },
            }),
            reported_member: "sageMakerRunConfiguration",
            reported: json!({
                "trackingAssets": { "sagemaker": ["arn:aws:sagemaker:us-west-2:123456789012:model/demo"] },
            }),
        },
    ]
}

#[tokio::test]
async fn a_created_data_source_is_reported_by_the_listing_as_persisted() {
    let dz = Emulator::new();
    let domain = dz.available_domain("data-source-round-trip").await;
    let project = dz.project(&domain, "data source round trip").await;

    for case in configuration_cases() {
        let name = format!("source-{}", case.source_type.to_lowercase());
        let mut body = create_body(&name, &project, case.source_type);
        let object = body.as_object_mut().expect("the create body is an object");
        object.insert("configuration".to_string(), case.configuration.clone());
        object.insert(
            "description".to_string(),
            json!(format!("imports {}", case.source_type)),
        );
        object.insert("enableSetting".to_string(), json!("ENABLED"));
        object.insert("publishOnImport".to_string(), json!(true));
        object.insert(
            "schedule".to_string(),
            json!({ "timezone": "UTC", "schedule": "cron(0 1 * * ? *)" }),
        );
        object.insert(
            "assetFormsInput".to_string(),
            json!([{ "formName": "ownership", "content": "{\"owner\":\"analytics\"}" }]),
        );

        let created = create(&dz, &domain, body).await;
        assert_eq!(
            created.status, 201,
            "case {:?}: creating a data source expected 201, got {} {:?}",
            case.label, created.status, created.body
        );
        let id = created.s("id");
        assert_eq!(
            created.s("status"),
            DATA_SOURCE_STATUS_CREATING,
            "case {:?}: a fresh data source expected {DATA_SOURCE_STATUS_CREATING}, got {:?}",
            case.label,
            created.body
        );

        // What the create reported about the configuration: the input's own members, plus
        // the account and region the service fills in.
        let reported = created
            .body
            .get("configuration")
            .and_then(|configuration| configuration.get(case.reported_member))
            .cloned()
            .unwrap_or(Value::Null);
        for (member, expected) in case
            .reported
            .as_object()
            .expect("the expected configuration is an object")
        {
            assert_eq!(
                reported.get(member),
                Some(expected),
                "case {:?}: configuration member {member:?} expected {expected:?}, got {reported:?}",
                case.label
            );
        }
        assert_eq!(
            reported.get("accountId").and_then(Value::as_str),
            Some(::engine::emulator_account_id()),
            "case {:?}: the reported configuration expected this account, got {reported:?}",
            case.label
        );
        assert_eq!(
            reported.get("region").and_then(Value::as_str),
            Some(SIGNED_REGION),
            "case {:?}: the reported configuration expected the signed region, got {reported:?}",
            case.label
        );
        assert_eq!(
            created
                .body
                .get("assetFormsOutput")
                .and_then(Value::as_array)
                .map(|forms| forms.len()),
            Some(1),
            "case {:?}: the create expected the one form it carried back, got {:?}",
            case.label,
            created.body
        );

        // And the listing describes the SAME data source: every member it reports is read
        // off the stored record the create left behind.
        let listed = list(&dz, &domain, &project, "").await;
        assert_eq!(
            listed.status, 200,
            "case {:?}: the listing expected 200, got {} {:?}",
            case.label, listed.status, listed.body
        );
        let row = listed_row(&listed.body, &id).unwrap_or_else(|| {
            panic!(
                "case {:?}: the listing expected to report {id}, got {:?}",
                case.label, listed.body
            )
        });
        for (member, expected) in [
            ("domainId", domain.clone()),
            ("name", name.clone()),
            ("type", case.source_type.to_string()),
            ("description", format!("imports {}", case.source_type)),
            ("enableSetting", "ENABLED".to_string()),
        ] {
            assert_eq!(
                row.get(member).and_then(Value::as_str),
                Some(expected.as_str()),
                "case {:?}: listed {member:?} expected {expected:?}, got {row:?}",
                case.label
            );
        }
        assert_eq!(
            row.get("schedule"),
            Some(&json!({ "timezone": "UTC", "schedule": "cron(0 1 * * ? *)" })),
            "case {:?}: the listed schedule expected the one the create carried, got {row:?}",
            case.label
        );
        assert!(
            row.get("status")
                .and_then(Value::as_str)
                .is_some_and(|status| CREATED_STATUSES.contains(&status)),
            "case {:?}: the listed status expected one of {CREATED_STATUSES:?}, got {row:?}",
            case.label
        );
        assert_eq!(
            row.get("createdAt"),
            created.body.get("createdAt"),
            "case {:?}: the listed createdAt expected the create's own, got {row:?}",
            case.label
        );
        // A data source nothing has run carries no last run at all.
        for member in ["lastRunStatus", "lastRunAt", "lastRunAssetCount"] {
            assert!(
                row.get(member).is_none(),
                "case {:?}: a data source that has never run expected no {member:?}, got {row:?}",
                case.label
            );
        }
    }
}

#[tokio::test]
async fn a_redshift_configuration_naming_no_storage_is_refused() {
    let dz = Emulator::new();
    let domain = dz.available_domain("data-source-redshift-storage").await;
    let project = dz.project(&domain, "data source redshift storage").await;

    let mut body = create_body("source-no-storage", &project, "REDSHIFT");
    body.as_object_mut()
        .expect("the create body is an object")
        .insert(
            "configuration".to_string(),
            json!({
                "redshiftRunConfiguration": {
                    "relationalFilterConfigurations": [{ "databaseName": "dev" }],
                },
            }),
        );
    let refused = create(&dz, &domain, body).await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, "ValidationException"),
        "a Redshift configuration with no storage expected a 400 ValidationException, got {} {:?}",
        refused.status,
        refused.body
    );

    // Nothing was stored for it: the listing still reports no data source at all.
    let listed = list(&dz, &domain, &project, "").await;
    assert_eq!(
        (listed.status, listed_ids(&listed.body)),
        (200, Vec::<String>::new()),
        "the refused create expected to persist nothing, got {} {:?}",
        listed.status,
        listed.body
    );
}

/// The data sources of one project the filter cases run against: each row varies along one
/// of the members a filter selects by — the type, the name, the environment and the
/// connection.
struct Fixture {
    domain: String,
    project: String,
    /// The ids of the created data sources, in the order of [`FIXTURE_SOURCES`].
    ids: Vec<String>,
}

/// `(name, type, environmentIdentifier, connectionIdentifier)` of each data source the
/// filter fixture creates. The environment and connection are opaque identifiers the
/// request carries (`^[a-zA-Z0-9_-]{1,36}$`, smithy_query operation="CreateDataSource").
const FIXTURE_SOURCES: &[(&str, &str, Option<&str>, Option<&str>)] = &[
    ("inventory-glue", "GLUE", Some("env-one"), None),
    ("inventory-redshift", "REDSHIFT", Some("env-one"), None),
    ("reporting-glue", "GLUE", Some("env-two"), None),
    ("reporting-glue-connected", "GLUE", None, Some("conn-one")),
];

async fn fixture(dz: &Emulator, name: &str) -> Fixture {
    let domain = dz.available_domain(name).await;
    let project = dz.project(&domain, &format!("{name} project")).await;
    let mut ids = Vec::new();
    for (source_name, source_type, environment, connection) in FIXTURE_SOURCES {
        let mut body = create_body(source_name, &project, source_type);
        let object = body.as_object_mut().expect("the create body is an object");
        if let Some(environment) = environment {
            object.insert("environmentIdentifier".to_string(), json!(environment));
        }
        if let Some(connection) = connection {
            object.insert("connectionIdentifier".to_string(), json!(connection));
        }
        let created = create(dz, &domain, body).await;
        assert_eq!(
            created.status, 201,
            "creating {source_name:?}: expected 201, got {} {:?}",
            created.status, created.body
        );
        ids.push(created.s("id"));
    }
    Fixture {
        domain,
        project,
        ids,
    }
}

/// One listing request and the data sources it must report, named by their index in
/// [`FIXTURE_SOURCES`].
struct FilterCase {
    label: &'static str,
    query: &'static str,
    expect: &'static [usize],
}

#[tokio::test]
async fn the_filters_narrow_the_listing_jointly() {
    let dz = Emulator::new();
    let fixture = fixture(&dz, "data-source-filters").await;

    for case in [
        FilterCase {
            label: "no filter at all",
            query: "",
            expect: &[0, 1, 2, 3],
        },
        FilterCase {
            label: "one type",
            query: "&type=GLUE",
            expect: &[0, 2, 3],
        },
        FilterCase {
            label: "one name",
            query: "&name=inventory-redshift",
            expect: &[1],
        },
        FilterCase {
            label: "one environment",
            query: "&environmentIdentifier=env-one",
            expect: &[0, 1],
        },
        FilterCase {
            label: "a type and an environment together",
            query: "&type=GLUE&environmentIdentifier=env-one",
            expect: &[0],
        },
        FilterCase {
            label: "one connection",
            query: "&connectionIdentifier=conn-one",
            expect: &[3],
        },
        FilterCase {
            label: "a connection and the environment of another row",
            query: "&connectionIdentifier=conn-one&environmentIdentifier=env-one",
            expect: &[],
        },
        FilterCase {
            label: "a name and a type that do not describe one row",
            query: "&name=inventory-glue&type=REDSHIFT",
            expect: &[],
        },
        FilterCase {
            label: "a status no data source of this emulator is in",
            query: "&status=DELETING",
            expect: &[],
        },
        FilterCase {
            label: "a type nothing was created with",
            query: "&type=SAGEMAKER",
            expect: &[],
        },
    ] {
        let answer = list(&dz, &fixture.domain, &fixture.project, case.query).await;
        assert_eq!(
            answer.status, 200,
            "case {:?}: expected 200, got {} {:?}",
            case.label, answer.status, answer.body
        );
        let mut reported = listed_ids(&answer.body);
        reported.sort();
        let mut expected: Vec<String> = case
            .expect
            .iter()
            .map(|index| fixture.ids[*index].clone())
            .collect();
        expected.sort();
        assert_eq!(
            reported, expected,
            "case {:?} ({}): expected {expected:?}, got {:?}",
            case.label, case.query, answer.body
        );
        assert!(
            next_token(&answer.body).is_none(),
            "case {:?}: a page that reported every match expected no token, got {:?}",
            case.label,
            answer.body
        );
    }

    // A status outside the member set the model declares for `DataSourceStatus` is bad
    // input, not an empty page.
    let refused = list(&dz, &fixture.domain, &fixture.project, "&status=SETTLING").await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, "ValidationException"),
        "a status outside the modelled enum expected a 400 ValidationException, got {} {:?}",
        refused.status,
        refused.body
    );
}

#[tokio::test]
async fn a_listing_reports_only_the_addressed_projects_data_sources() {
    let dz = Emulator::new();
    let first = fixture(&dz, "data-source-scope-one").await;
    let second = fixture(&dz, "data-source-scope-two").await;

    // Another project of the FIRST domain, with one data source of its own: the two
    // projects share a domain, so only the project named is reported.
    let sibling = dz.project(&first.domain, "data source sibling").await;
    let sibling_created = create(
        &dz,
        &first.domain,
        create_body("sibling-glue", &sibling, "GLUE"),
    )
    .await;
    assert_eq!(
        sibling_created.status, 201,
        "creating the sibling project's data source expected 201, got {} {:?}",
        sibling_created.status, sibling_created.body
    );
    let sibling_id = sibling_created.s("id");

    for (label, domain, project, expected) in [
        (
            "the first domain's own project",
            &first.domain,
            &first.project,
            first.ids.clone(),
        ),
        (
            "the second domain's own project",
            &second.domain,
            &second.project,
            second.ids.clone(),
        ),
        (
            "the sibling project of the first domain",
            &first.domain,
            &sibling,
            vec![sibling_id.clone()],
        ),
    ] {
        let answer = list(&dz, domain, project, "").await;
        assert_eq!(
            answer.status, 200,
            "case {label:?}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        let mut reported = listed_ids(&answer.body);
        reported.sort();
        let mut want = expected;
        want.sort();
        assert_eq!(
            reported, want,
            "case {label:?}: expected {want:?}, got {:?}",
            answer.body
        );
        for row in answer
            .body
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            assert_eq!(
                row.get("domainId").and_then(Value::as_str),
                Some(domain.as_str()),
                "case {label:?}: a row named another domain: {row:?}"
            );
        }
    }

    // A project of the domain holding no data sources answers an empty page; a project the
    // domain has no record of, and a domain this store serves none of, are refusals.
    let empty_project = dz.project(&first.domain, "data source empty project").await;
    let empty = list(&dz, &first.domain, &empty_project, "").await;
    assert_eq!(
        (empty.status, listed_ids(&empty.body)),
        (200, Vec::<String>::new()),
        "a project holding no data sources expected an empty page, got {} {:?}",
        empty.status,
        empty.body
    );
    let unknown_project = list(&dz, &first.domain, "nosuchproject", "").await;
    assert_eq!(
        (unknown_project.status, unknown_project.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "a project the domain has no record of expected a 404, got {} {:?}",
        unknown_project.status,
        unknown_project.body
    );
    let unknown_domain = list(&dz, "dzd_nosuchdomain", &first.project, "").await;
    assert_eq!(
        (unknown_domain.status, unknown_domain.error_code.as_str()),
        (403, "AccessDeniedException"),
        "a domain this store serves none of expected a 403, got {} {:?}",
        unknown_domain.status,
        unknown_domain.body
    );
}

/// One `maxResults` a request names, and the page size the listing admits it as.
///
/// The bounds are the `@range` the model declares on this operation's `maxResults` (min 1,
/// max 50, smithy_query operation="ListDataSources"); the rows are each published bound,
/// one step past each of them, and a value that is no page size at all.
struct PageSizeCase {
    named: &'static str,
    /// The page size that value asks for, or `None` when it is outside the modelled range
    /// and so refused.
    page_size: Option<usize>,
}

#[tokio::test]
async fn every_page_size_walks_the_projects_data_sources_exactly_once() {
    let dz = Emulator::new();
    let fixture = fixture(&dz, "data-source-paging").await;

    let unpaged = list(&dz, &fixture.domain, &fixture.project, "").await;
    assert_eq!(
        unpaged.status, 200,
        "the unpaged listing expected 200, got {} {:?}",
        unpaged.status, unpaged.body
    );
    let order = listed_ids(&unpaged.body);
    assert_eq!(
        order.len(),
        fixture.ids.len(),
        "the unpaged listing expected every data source of the project, got {:?}",
        unpaged.body
    );

    for page_size in [1usize, 2, 3, 4, 5, 50] {
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0usize;
        loop {
            let query = match &token {
                Some(token) => format!("&maxResults={page_size}&nextToken={token}"),
                None => format!("&maxResults={page_size}"),
            };
            let answer = list(&dz, &fixture.domain, &fixture.project, &query).await;
            assert_eq!(
                answer.status, 200,
                "page size {page_size}, page {pages}: expected 200, got {} {:?}",
                answer.status, answer.body
            );
            let ids = listed_ids(&answer.body);
            assert!(
                ids.len() <= page_size,
                "page size {page_size}, page {pages}: expected at most {page_size} rows, got {ids:?}"
            );
            token = next_token(&answer.body);
            assert!(
                token.is_none() || ids.len() == page_size,
                "page size {page_size}, page {pages}: a token came with a short page {ids:?}"
            );
            walked.extend(ids);
            pages += 1;
            assert!(
                pages <= order.len() + 1,
                "page size {page_size}: the pages never ran out after {pages} of them, walked {walked:?}"
            );
            if token.is_none() {
                break;
            }
        }
        assert_eq!(
            walked, order,
            "page size {page_size}: walking the pages expected the listing's own order, got {walked:?}"
        );
    }

    for case in [
        PageSizeCase {
            named: "1",
            page_size: Some(1),
        },
        PageSizeCase {
            named: "50",
            page_size: Some(50),
        },
        PageSizeCase {
            named: "0",
            page_size: None,
        },
        PageSizeCase {
            named: "51",
            page_size: None,
        },
        PageSizeCase {
            named: "-1",
            page_size: None,
        },
    ] {
        let label = case.named;
        let answer = list(
            &dz,
            &fixture.domain,
            &fixture.project,
            &format!("&maxResults={label}"),
        )
        .await;
        match case.page_size {
            Some(page_size) => {
                assert_eq!(
                    answer.status, 200,
                    "maxResults={label}: expected 200, got {} {:?}",
                    answer.status, answer.body
                );
                let rows = listed_ids(&answer.body).len();
                let expected = page_size.min(order.len());
                assert_eq!(
                    rows, expected,
                    "maxResults={label}: expected {expected} rows, got {:?}",
                    answer.body
                );
            }
            None => assert_eq!(
                (answer.status, answer.error_code.as_str()),
                (400, "ValidationException"),
                "maxResults={label}: expected a 400 ValidationException, got {} {:?}",
                answer.status,
                answer.body
            ),
        }
    }

    // A token this service never issued is bad input, however well-formed it looks.
    let refused = list(
        &dz,
        &fixture.domain,
        &fixture.project,
        "&nextToken=notatokenthisserviceissued",
    )
    .await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, "ValidationException"),
        "a token this service never issued expected a 400 ValidationException, got {} {:?}",
        refused.status,
        refused.body
    );
}

#[tokio::test]
async fn a_listing_reports_the_status_the_clock_owes_a_data_source() {
    let dz = Emulator::new();
    let domain = dz.available_domain("data-source-clock").await;
    let project = dz.project(&domain, "data source clock").await;
    let created = create(
        &dz,
        &domain,
        create_body("clocked-glue", &project, "GLUE"),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "creating the data source expected 201, got {} {:?}",
        created.status, created.body
    );
    let id = created.s("id");

    // Look again until the listing filtered by the status the clock owes the data source
    // reports it: the wait is for that CONDITION, never for a fixed time.
    let started_at = Instant::now();
    let settled = loop {
        let answer = list(
            &dz,
            &domain,
            &project,
            &format!("&status={DATA_SOURCE_STATUS_READY}"),
        )
        .await;
        if answer.status == 200 && listed_ids(&answer.body) == vec![id.clone()] {
            break answer;
        }
        assert!(
            started_at.elapsed() < DATA_SOURCE_DEADLINE,
            "the data source was never listed as {DATA_SOURCE_STATUS_READY}: last answer {} {:?}",
            answer.status,
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    let row = listed_row(&settled.body, &id)
        .unwrap_or_else(|| panic!("the settled listing expected {id}, got {:?}", settled.body));
    assert_eq!(
        row.get("status").and_then(Value::as_str),
        Some(DATA_SOURCE_STATUS_READY),
        "the settled row expected {DATA_SOURCE_STATUS_READY}, got {row:?}"
    );

    // And it is no longer found by the status it was created in.
    let creating = list(
        &dz,
        &domain,
        &project,
        &format!("&status={DATA_SOURCE_STATUS_CREATING}"),
    )
    .await;
    assert_eq!(
        (creating.status, listed_ids(&creating.body)),
        (200, Vec::<String>::new()),
        "the data source has settled, so the {DATA_SOURCE_STATUS_CREATING} filter expected nothing, got {} {:?}",
        creating.status,
        creating.body
    );
}

#[tokio::test]
async fn a_repeated_client_token_creates_no_second_data_source() {
    let dz = Emulator::new();
    let domain = dz.available_domain("data-source-idempotency").await;
    let project = dz.project(&domain, "data source idempotency").await;

    let mut body = create_body("token-glue", &project, "GLUE");
    body.as_object_mut()
        .expect("the create body is an object")
        .insert("clientToken".to_string(), json!("one-token-for-one-source"));

    let first = create(&dz, &domain, body.clone()).await;
    assert_eq!(
        first.status, 201,
        "the first create expected 201, got {} {:?}",
        first.status, first.body
    );
    let replay = create(&dz, &domain, body).await;
    assert_eq!(
        replay.status, 201,
        "the replay expected 201, got {} {:?}",
        replay.status, replay.body
    );
    assert_eq!(
        replay.s("id"),
        first.s("id"),
        "the replay expected the first call's data source, got {:?}",
        replay.body
    );

    let listed = list(&dz, &domain, &project, "").await;
    assert_eq!(
        (listed.status, listed_ids(&listed.body)),
        (200, vec![first.s("id")]),
        "the project expected exactly the one data source, got {} {:?}",
        listed.status,
        listed.body
    );
}
