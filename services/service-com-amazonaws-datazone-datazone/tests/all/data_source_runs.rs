// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the runs of a data source: `StartDataSourceRun`, which
//! starts one, and `GetDataSourceRun`, which reports it back.
//!
//! Every case asserts on the HTTP answer alone, so a handler that answered from anything
//! other than the stored runs fails here. The rules these suites pin, each over a TABLE of
//! inputs:
//!
//! 1. A `dataSourceIdentifier` the served domain holds no data source for is a LOOKUP
//!    MISS, not a constraint violation: the call is refused with HTTP 404
//!    `ResourceNotFoundException` (smithy_query operation="StartDataSourceRun"), whose
//!    message is the recorded sentence for a missing data source with the identifier the
//!    request's path carried substituted into it.
//! 2. A run of a data source the domain DOES hold is persisted and reported from the
//!    record: the modelled required members describe the data source the run ran, and
//!    `GetDataSourceRun` reports the very same run back.
//! 3. The run's statuses are owed to the CLOCK: a started run is non-terminal, and once
//!    its spans have passed it reports a terminal status with the instants it started and
//!    stopped at — which is also what the data source then reports as its last run.
//! 4. A repeated `clientToken` starts nothing further: it answers with the run the first
//!    call started.
//! 5. A `DataSourceRunId` the domain holds no run for is that read's own 404, and a run of
//!    one domain is not reported by another.
//! 6. A call scoped to a domain this store serves no record of is DENIED before any
//!    lookup, so the refusal says nothing about what exists.

use crate::harness::{Answer, Emulator};
use serde_json::{json, Value};
use service_com_amazonaws_datazone_datazone::state::{
    DATA_SOURCE_RUN_STATUS_REQUESTED, DATA_SOURCE_RUN_STATUS_RUNNING,
    DATA_SOURCE_RUN_STATUS_SUCCESS, DATA_SOURCE_RUN_TYPE_PRIORITIZED,
};
use std::time::{Duration, Instant};

/// A GENEROUS deadline for a status the clock owes a data source run, far longer than the
/// spans the service gives one, so a loaded host still reaches it. The wait is for the
/// CONDITION; this only bounds how long it is looked for.
const RUN_DEADLINE: Duration = Duration::from_secs(120);

/// How long to wait between two looks at a condition the clock owes.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The statuses a run of this emulator passes through, in the order it reaches them.
const RUN_STATUSES: &[&str] = &[
    DATA_SOURCE_RUN_STATUS_REQUESTED,
    DATA_SOURCE_RUN_STATUS_RUNNING,
    DATA_SOURCE_RUN_STATUS_SUCCESS,
];

/// Send one `StartDataSourceRun` for `data_source` of `domain`.
async fn start(dz: &Emulator, domain: &str, data_source: &str, body: Value) -> Answer {
    dz.call(
        "POST",
        &format!("/v2/domains/{domain}/data-sources/{data_source}/runs"),
        Some(body),
    )
    .await
}

/// Send one `GetDataSourceRun` for `run` of `domain`.
async fn get_run(dz: &Emulator, domain: &str, run: &str) -> Answer {
    dz.call(
        "GET",
        &format!("/v2/domains/{domain}/data-source-runs/{run}"),
        None,
    )
    .await
}

/// Create a data source in `project` of `domain` and answer its identifier together with
/// the `configuration` the create reported for it.
async fn data_source(
    dz: &Emulator,
    domain: &str,
    project: &str,
    name: &str,
    source_type: &str,
    configuration: Option<Value>,
) -> (String, Option<Value>) {
    let mut body = json!({
        "name": name,
        "projectIdentifier": project,
        "type": source_type,
    });
    if let Some(configuration) = configuration {
        body.as_object_mut()
            .expect("the create body is an object")
            .insert("configuration".to_string(), configuration);
    }
    let created = crate::data_sources::create(dz, domain, body).await;
    assert_eq!(
        created.status, 201,
        "creating data source {name:?}: expected 201, got {} {:?}",
        created.status, created.body
    );
    (created.s("id"), created.body.get("configuration").cloned())
}

/// Look again until `GetDataSourceRun` reports `run` in a TERMINAL status — one the clock
/// owes nothing further — or a generous deadline passes. Waits for the CONDITION, never
/// for a fixed time.
async fn await_terminal_run(dz: &Emulator, domain: &str, run: &str) -> Answer {
    let started = Instant::now();
    loop {
        let answer = get_run(dz, domain, run).await;
        if answer.status == 200 && answer.s("status") == DATA_SOURCE_RUN_STATUS_SUCCESS {
            return answer;
        }
        assert!(
            started.elapsed() < RUN_DEADLINE,
            "run {run:?} never reached {DATA_SOURCE_RUN_STATUS_SUCCESS}: last answer {} {:?}",
            answer.status,
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Data source identifiers no data source in the store carries, each satisfying
/// `DataSourceId`'s modelled pattern `^[a-zA-Z0-9_-]{1,36}$` (smithy_query
/// shape="DataSourceId") so that nothing refuses them before a handler runs. The rows
/// differ along what the pattern leaves open: the shortest and the longest identifier it
/// admits, digits only, mixed case, and a tail mixing hyphens and underscores.
fn absent_data_source_ids() -> Vec<(&'static str, String)> {
    vec![
        ("the shortest identifier the pattern admits", "a".to_string()),
        ("the longest identifier the pattern admits", "z".repeat(36)),
        ("digits only", "90210".to_string()),
        ("mixed case letters", "NoSuchDataSource".to_string()),
        (
            "a mix of hyphens, underscores and digits",
            "no-such_data-source_7".to_string(),
        ),
    ]
}

/// The `ResourceNotFoundException` message a missing data source is refused with: the
/// recorded sentence, whose only variable part is the identifier the request addressed.
///
/// Shared with [`crate::data_source_reads`], which asserts the same wording for the other
/// operation that addresses a data source by its identifier, so the two suites cannot pin
/// two different sentences for one refusal.
pub(crate) fn data_source_miss(data_source_id: &str) -> String {
    format!("The DataSource doesn't exist with dataSourceId={data_source_id}.")
}

#[tokio::test]
async fn an_unknown_data_source_is_refused_as_not_found() {
    let dz = Emulator::new();
    let domain = dz.available_domain("data-source-run-miss").await;
    let project = dz.project(&domain, "data source run miss").await;
    // One data source that DOES exist, so the refusals below are about the identifier
    // addressed and not about the operation.
    let (served, _) = data_source(&dz, &domain, &project, "run-miss-source", "GLUE", None).await;

    // A second domain holding its own data source: that identifier is not found THROUGH
    // this domain, because a data source belongs to the domain it was created in.
    let other_domain = dz.available_domain("data-source-run-miss-other").await;
    let other_project = dz
        .project(&other_domain, "data source run miss other")
        .await;
    let (elsewhere, _) = data_source(
        &dz,
        &other_domain,
        &other_project,
        "run-miss-elsewhere",
        "GLUE",
        None,
    )
    .await;

    let mut cases = absent_data_source_ids();
    cases.push((
        "a data source another domain holds",
        elsewhere.clone(),
    ));

    for (label, identifier) in cases {
        let answer = start(&dz, &domain, &identifier, json!({})).await;
        assert_eq!(
            answer.status, 404,
            "case {label:?}: starting a run on {identifier:?} expected 404, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, "ResourceNotFoundException",
            "case {label:?}: expected ResourceNotFoundException, got {:?} {:?}",
            answer.error_code, answer.body
        );
        assert_eq!(
            answer.s("message"),
            data_source_miss(&identifier),
            "case {label:?}: expected the recorded not-found message, got {:?}",
            answer.body
        );
    }

    // The data source this domain DOES hold still runs, so the refusals above are the
    // lookup's and not the operation's.
    let served_run = start(&dz, &domain, &served, json!({})).await;
    assert_eq!(
        served_run.status, 200,
        "the data source the domain holds expected 200, got {} {:?}",
        served_run.status, served_run.body
    );
}

#[tokio::test]
async fn an_unknown_run_is_refused_as_not_found() {
    let dz = Emulator::new();
    let domain = dz.available_domain("data-source-run-read-miss").await;
    let project = dz.project(&domain, "data source run read miss").await;
    let (source, _) = data_source(
        &dz,
        &domain,
        &project,
        "run-read-miss-source",
        "GLUE",
        None,
    )
    .await;
    let started = start(&dz, &domain, &source, json!({})).await;
    assert_eq!(
        started.status, 200,
        "starting a run expected 200, got {} {:?}",
        started.status, started.body
    );
    let run = started.s("id");

    // A second domain, so the run of one domain is looked for through the other.
    let other_domain = dz.available_domain("data-source-run-read-other").await;

    let mut cases: Vec<(&str, String, String)> = absent_data_source_ids()
        .into_iter()
        .map(|(label, identifier)| (label, domain.clone(), identifier))
        .collect();
    cases.push((
        "a run another domain holds",
        other_domain.clone(),
        run.clone(),
    ));

    for (label, scope, identifier) in cases {
        let answer = get_run(&dz, &scope, &identifier).await;
        assert_eq!(
            answer.status, 404,
            "case {label:?}: reading run {identifier:?} expected 404, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code, "ResourceNotFoundException",
            "case {label:?}: expected ResourceNotFoundException, got {:?} {:?}",
            answer.error_code, answer.body
        );
    }

    // The run the domain DOES hold is still reported, so the misses above are the lookup's.
    let read = get_run(&dz, &domain, &run).await;
    assert_eq!(
        read.status, 200,
        "the run the domain holds expected 200, got {} {:?}",
        read.status, read.body
    );
}

#[tokio::test]
async fn a_started_run_is_persisted_and_read_back() {
    let dz = Emulator::new();
    let domain = dz.available_domain("data-source-run-round-trip").await;
    let project = dz.project(&domain, "data source run round trip").await;

    // The rows differ along the data source's CONFIGURATION, which is what the run carries
    // a snapshot of: none at all, and each member of `DataSourceConfigurationInput`
    // (smithy_query shape="DataSourceConfigurationInput").
    let cases: Vec<(&str, &str, Option<Value>)> = vec![
        ("no configuration at all", "GLUE", None),
        (
            "a Glue run configuration",
            "GLUE",
            Some(json!({
                "glueRunConfiguration": {
                    "relationalFilterConfigurations": [
                        { "databaseName": "sales", "schemaName": "public" },
                    ],
                    "autoImportDataQualityResult": true,
                    "catalogName": "AwsDataCatalog",
                },
            })),
        ),
        (
            "a Redshift run configuration over a workgroup",
            "REDSHIFT",
            Some(json!({
                "redshiftRunConfiguration": {
                    "relationalFilterConfigurations": [{ "databaseName": "dev" }],
                    "redshiftStorage": {
                        "redshiftServerlessSource": { "workgroupName": "analytics" },
                    },
                },
            })),
        ),
        (
            "a SageMaker run configuration",
            "SAGEMAKER",
            Some(json!({
                "sageMakerRunConfiguration": {
                    "trackingAssets": {
                        "sagemaker": ["arn:aws:sagemaker:us-west-2:123456789012:model/demo"],
                    },
                },
            })),
        ),
    ];

    let mut run_ids: Vec<String> = Vec::new();
    for (label, source_type, configuration) in cases {
        let name = format!("run-source-{}", run_ids.len());
        let (source, reported_configuration) = data_source(
            &dz,
            &domain,
            &project,
            &name,
            source_type,
            configuration.clone(),
        )
        .await;

        let started = start(&dz, &domain, &source, json!({})).await;
        assert_eq!(
            started.status, 200,
            "case {label:?}: starting a run expected 200, got {} {:?}",
            started.status, started.body
        );
        for (member, expected) in [
            ("domainId", domain.clone()),
            ("dataSourceId", source.clone()),
            ("projectId", project.clone()),
            ("type", DATA_SOURCE_RUN_TYPE_PRIORITIZED.to_string()),
        ] {
            assert_eq!(
                started.s(member),
                expected,
                "case {label:?}: run {member:?} expected {expected:?}, got {:?}",
                started.body
            );
        }
        assert!(
            RUN_STATUSES.contains(&started.s("status").as_str()),
            "case {label:?}: the run's status expected one of {RUN_STATUSES:?}, got {:?}",
            started.body
        );
        for member in ["id", "createdAt", "updatedAt"] {
            assert!(
                started.body.get(member).is_some(),
                "case {label:?}: a started run expected a {member:?}, got {:?}",
                started.body
            );
        }
        let run = started.s("id");
        assert!(
            !run_ids.contains(&run),
            "case {label:?}: the run expected an identifier of its own, got {run:?} again"
        );

        // The snapshot is the data source's configuration as the data source's own reads
        // report it — rendered from state, so a data source carrying none has no snapshot.
        let snapshot = started
            .body
            .get("dataSourceConfigurationSnapshot")
            .and_then(Value::as_str)
            .map(|snapshot| {
                serde_json::from_str::<Value>(snapshot)
                    .unwrap_or_else(|_| panic!("case {label:?}: the snapshot is JSON: {snapshot}"))
            });
        assert_eq!(
            snapshot, reported_configuration,
            "case {label:?}: the run's configuration snapshot expected the data source's own configuration, got {:?}",
            started.body
        );

        // And the read reports the SAME run: every member is read off the stored record.
        let read = get_run(&dz, &domain, &run).await;
        assert_eq!(
            read.status, 200,
            "case {label:?}: reading the run expected 200, got {} {:?}",
            read.status, read.body
        );
        for member in [
            "domainId",
            "dataSourceId",
            "projectId",
            "id",
            "type",
            "createdAt",
            "dataSourceConfigurationSnapshot",
        ] {
            assert_eq!(
                read.body.get(member),
                started.body.get(member),
                "case {label:?}: the read's {member:?} expected the start's own, got {:?}",
                read.body
            );
        }
        run_ids.push(run);
    }
}

#[tokio::test]
async fn a_run_reaches_its_terminal_status_and_the_data_source_reports_it() {
    let dz = Emulator::new();
    let domain = dz.available_domain("data-source-run-clock").await;
    let project = dz.project(&domain, "data source run clock").await;
    let (source, _) =
        data_source(&dz, &domain, &project, "run-clock-source", "GLUE", None).await;

    let started = start(&dz, &domain, &source, json!({})).await;
    assert_eq!(
        started.status, 200,
        "starting a run expected 200, got {} {:?}",
        started.status, started.body
    );
    let run = started.s("id");
    assert_eq!(
        started.s("status"),
        DATA_SOURCE_RUN_STATUS_REQUESTED,
        "a run read straight after it was started expected {DATA_SOURCE_RUN_STATUS_REQUESTED}, got {:?}",
        started.body
    );
    assert!(
        started.body.get("startedAt").is_none() && started.body.get("stoppedAt").is_none(),
        "a run that has not begun importing expected neither startedAt nor stoppedAt, got {:?}",
        started.body
    );
    // A run that has not stopped has no settled asset statistics to report.
    assert!(
        started.body.get("runStatisticsForAssets").is_none(),
        "a run that has not stopped expected no runStatisticsForAssets, got {:?}",
        started.body
    );

    let settled = await_terminal_run(&dz, &domain, &run).await;
    for member in ["startedAt", "stoppedAt"] {
        assert!(
            settled.body.get(member).is_some(),
            "a run that has stopped expected a {member:?}, got {:?}",
            settled.body
        );
    }
    // A run of this emulator reads no source catalog, so a run that has stopped counts no
    // asset in any state — and the domain's inventory agrees, holding none.
    assert_eq!(
        settled.body.get("runStatisticsForAssets"),
        Some(&json!({
            "added": 0,
            "updated": 0,
            "unchanged": 0,
            "skipped": 0,
            "failed": 0,
        })),
        "a stopped run expected the assets it counted, got {:?}",
        settled.body
    );
    let instant = |answer: &Answer, member: &str| -> f64 {
        answer
            .body
            .get(member)
            .and_then(Value::as_f64)
            .unwrap_or_else(|| panic!("the run reports {member:?} as a number: {:?}", answer.body))
    };
    let created = instant(&settled, "createdAt");
    let begun = instant(&settled, "startedAt");
    let stopped = instant(&settled, "stoppedAt");
    assert!(
        created <= begun && begun <= stopped,
        "a run's instants expected createdAt <= startedAt <= stoppedAt, got {created} {begun} {stopped}"
    );

    // The data source now has a last run to describe, and it is THIS run: the listing
    // reports the status, the instant and the asset count the run itself reports.
    let listed = crate::data_sources::list(&dz, &domain, &project, "").await;
    assert_eq!(
        listed.status, 200,
        "the listing expected 200, got {} {:?}",
        listed.status, listed.body
    );
    let row = listed
        .body
        .get("items")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("dataSourceId").and_then(Value::as_str) == Some(&source))
        })
        .cloned()
        .unwrap_or_else(|| panic!("the listing expected to report {source}: {:?}", listed.body));
    assert_eq!(
        row.get("lastRunStatus").and_then(Value::as_str),
        Some(DATA_SOURCE_RUN_STATUS_SUCCESS),
        "the data source expected its last run's status, got {row:?}"
    );
    assert_eq!(
        row.get("lastRunAt"),
        settled.body.get("startedAt"),
        "the data source expected the instant its last run began, got {row:?}"
    );
    assert_eq!(
        row.get("lastRunAssetCount").and_then(Value::as_i64),
        Some(0),
        "the data source expected the assets its last run added, got {row:?}"
    );
}

#[tokio::test]
async fn a_repeated_client_token_starts_no_further_run() {
    let dz = Emulator::new();
    let domain = dz.available_domain("data-source-run-token").await;
    let project = dz.project(&domain, "data source run token").await;
    let (source, _) =
        data_source(&dz, &domain, &project, "run-token-source", "GLUE", None).await;

    // The rows differ along the token STRING, which the model leaves a free
    // `@idempotencyToken` string (smithy_query operation="StartDataSourceRun").
    for token in ["run-token-1", "RunToken2", "7", &"t".repeat(64)] {
        let first = start(&dz, &domain, &source, json!({ "clientToken": token })).await;
        assert_eq!(
            first.status, 200,
            "token {token:?}: starting a run expected 200, got {} {:?}",
            first.status, first.body
        );
        let repeat = start(&dz, &domain, &source, json!({ "clientToken": token })).await;
        assert_eq!(
            repeat.status, 200,
            "token {token:?}: the repeat expected 200, got {} {:?}",
            repeat.status, repeat.body
        );
        assert_eq!(
            repeat.s("id"),
            first.s("id"),
            "token {token:?}: the repeat expected the run the first call started, got {:?}",
            repeat.body
        );

        // A token the store has not seen starts a run of its own.
        let fresh = start(
            &dz,
            &domain,
            &source,
            json!({ "clientToken": format!("{token}-other") }),
        )
        .await;
        assert_ne!(
            fresh.s("id"),
            first.s("id"),
            "token {token:?}: another token expected a run of its own, got {:?}",
            fresh.body
        );
    }
}

#[tokio::test]
async fn a_call_scoped_to_an_unserved_domain_is_denied() {
    let dz = Emulator::new();
    let domain = dz.available_domain("data-source-run-scope").await;
    let project = dz.project(&domain, "data source run scope").await;
    let (source, _) =
        data_source(&dz, &domain, &project, "run-scope-source", "GLUE", None).await;
    let started = start(&dz, &domain, &source, json!({})).await;
    let run = started.s("id");

    // Domain identifiers no domain in the store carries, each satisfying `DomainId`'s
    // modelled pattern `^dzd[-_][a-zA-Z0-9_-]{1,36}$` (smithy_query shape="DomainId"), so
    // the rows differ along the separator, the shortest and the longest tail it admits.
    let unserved = [
        ("an underscore separator", "dzd_norunscope000".to_string()),
        ("a hyphen separator", "dzd-norunscope001".to_string()),
        ("the shortest tail the pattern admits", "dzd_r".to_string()),
        (
            "the longest tail the pattern admits",
            format!("dzd_{}", "r".repeat(36)),
        ),
    ];
    for (label, scope) in unserved {
        for (operation, answer) in [
            ("StartDataSourceRun", start(&dz, &scope, &source, json!({})).await),
            ("GetDataSourceRun", get_run(&dz, &scope, &run).await),
        ] {
            assert_eq!(
                answer.status, 403,
                "case {label:?} {operation}: expected 403, got {} {:?}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_code, "AccessDeniedException",
                "case {label:?} {operation}: expected AccessDeniedException, got {:?} {:?}",
                answer.error_code, answer.body
            );
            assert_eq!(
                answer.s("message"),
                format!("User is not permitted to perform operation: {operation}"),
                "case {label:?} {operation}: expected the recorded denial, got {:?}",
                answer.body
            );
        }
    }
}
