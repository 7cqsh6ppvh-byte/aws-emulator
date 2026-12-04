// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for reading ONE data source back: `GetDataSource`.
//!
//! Every case asserts on the HTTP answer alone, so a handler that answered from anything
//! other than the stored data sources fails here. The rules these suites pin, each over a
//! TABLE of inputs:
//!
//! 1. An `identifier` the served domain holds no data source for is a LOOKUP MISS, refused
//!    with HTTP 404 `ResourceNotFoundException` (smithy_query operation="GetDataSource")
//!    whose message is the recorded sentence for a missing data source with the identifier
//!    the request's path carried substituted into it — the SAME refusal, worded the same
//!    way, that `StartDataSourceRun` answers for a miss of the same resource.
//! 2. A data source the domain DOES hold is reported from the record the create persisted:
//!    every member the create reported is reported again, whatever configuration it
//!    carried.
//! 3. The read reports the status the CLOCK owes a data source, and the last run the
//!    domain holds for it once one has been started.

use crate::data_source_runs::data_source_miss;
use crate::harness::{Answer, Emulator};
use serde_json::{json, Value};
use service_com_amazonaws_datazone_datazone::state::{
    DATA_SOURCE_RUN_STATUS_REQUESTED, DATA_SOURCE_RUN_STATUS_RUNNING,
    DATA_SOURCE_RUN_STATUS_SUCCESS, DATA_SOURCE_STATUS_CREATING, DATA_SOURCE_STATUS_READY,
};
use std::time::{Duration, Instant};

/// A GENEROUS deadline for the status the clock owes a data source, far longer than the
/// span the service gives it, so a loaded host still reaches it. The wait is for the
/// CONDITION; this only bounds how long it is looked for.
const DATA_SOURCE_DEADLINE: Duration = Duration::from_secs(120);

/// How long to wait between two looks at a condition the clock owes.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The statuses a data source of this emulator reports: the one it is created in and the
/// one the clock settles it to.
const CREATED_STATUSES: &[&str] = &[DATA_SOURCE_STATUS_CREATING, DATA_SOURCE_STATUS_READY];

/// The statuses a run of this emulator reports.
const RUN_STATUSES: &[&str] = &[
    DATA_SOURCE_RUN_STATUS_REQUESTED,
    DATA_SOURCE_RUN_STATUS_RUNNING,
    DATA_SOURCE_RUN_STATUS_SUCCESS,
];

/// Send one `GetDataSource` for `data_source` of `domain`.
async fn get(dz: &Emulator, domain: &str, data_source: &str) -> Answer {
    dz.call(
        "GET",
        &format!("/v2/domains/{domain}/data-sources/{data_source}"),
        None,
    )
    .await
}

/// Look again until `GetDataSource` reports `data_source` as `READY`, or a generous
/// deadline passes. Waits for the CONDITION the clock owes, never for a fixed time.
async fn await_ready(dz: &Emulator, domain: &str, data_source: &str) -> Answer {
    let started = Instant::now();
    loop {
        let answer = get(dz, domain, data_source).await;
        if answer.status == 200 && answer.s("status") == DATA_SOURCE_STATUS_READY {
            return answer;
        }
        assert!(
            started.elapsed() < DATA_SOURCE_DEADLINE,
            "data source {data_source:?} never reached {DATA_SOURCE_STATUS_READY}: last answer {} {:?}",
            answer.status,
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Look again until `GetDataSource` reports `data_source`'s last run as STOPPED — the
/// terminal status the clock owes it — or a generous deadline passes. Waits for the
/// CONDITION, never for a fixed time, and answers the data source as it then stands.
async fn await_last_run_stopped(dz: &Emulator, domain: &str, data_source: &str) -> Answer {
    let started = Instant::now();
    loop {
        let answer = get(dz, domain, data_source).await;
        if answer.status == 200 && answer.s("lastRunStatus") == DATA_SOURCE_RUN_STATUS_SUCCESS {
            return answer;
        }
        assert!(
            started.elapsed() < DATA_SOURCE_DEADLINE,
            "data source {data_source:?}'s last run never reached {DATA_SOURCE_RUN_STATUS_SUCCESS}: last answer {} {:?}",
            answer.status,
            answer.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

#[tokio::test]
async fn an_unknown_data_source_is_refused_as_not_found() {
    let dz = Emulator::new();
    let domain = dz.available_domain("get-data-source-miss").await;
    let project = dz.project(&domain, "get data source miss").await;
    let created = crate::data_sources::create(
        &dz,
        &domain,
        json!({ "name": "read-miss-source", "projectIdentifier": project, "type": "GLUE" }),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "creating a data source expected 201, got {} {:?}",
        created.status, created.body
    );
    let served = created.s("id");

    // A second domain holding its own data source: that identifier is not found THROUGH
    // this domain, because a data source belongs to the domain it was created in.
    let other_domain = dz.available_domain("get-data-source-miss-other").await;
    let other_project = dz.project(&other_domain, "get data source miss other").await;
    let elsewhere = crate::data_sources::create(
        &dz,
        &other_domain,
        json!({ "name": "read-miss-elsewhere", "projectIdentifier": other_project, "type": "GLUE" }),
    )
    .await
    .s("id");

    // Identifiers no data source in this domain carries, each satisfying `DataSourceId`'s
    // modelled pattern `^[a-zA-Z0-9_-]{1,36}$` (smithy_query shape="DataSourceId") so that
    // nothing refuses them before a handler runs. The rows differ along what the pattern
    // leaves open: the shortest and the longest identifier it admits, digits only, mixed
    // case, a tail mixing hyphens and underscores, and a data source another domain holds.
    let cases: Vec<(&str, String)> = vec![
        ("the shortest identifier the pattern admits", "q".to_string()),
        ("the longest identifier the pattern admits", "y".repeat(36)),
        ("digits only", "4711".to_string()),
        ("mixed case letters", "NoSuchSource".to_string()),
        (
            "a mix of hyphens, underscores and digits",
            "no-such_source_3".to_string(),
        ),
        ("a data source another domain holds", elsewhere),
    ];
    for (label, identifier) in cases {
        let answer = get(&dz, &domain, &identifier).await;
        assert_eq!(
            answer.status, 404,
            "case {label:?}: reading {identifier:?} expected 404, got {} {:?}",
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

    // The two operations that address a data source by its identifier answer ONE refusal
    // for the same miss, so a client cannot tell them apart by the error it gets.
    let absent = "no-such-source-at-all";
    let read = get(&dz, &domain, absent).await;
    let run = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/data-sources/{absent}/runs"),
            Some(json!({})),
        )
        .await;
    assert_eq!(
        (read.status, read.error_code.clone(), read.s("message")),
        (run.status, run.error_code.clone(), run.s("message")),
        "GetDataSource and StartDataSourceRun expected one refusal for the same miss, got {:?} and {:?}",
        read.body,
        run.body
    );

    // And the data source this domain DOES hold is still reported, so the misses above are
    // the lookup's and not the operation's.
    let answer = get(&dz, &domain, &served).await;
    assert_eq!(
        answer.status, 200,
        "the data source the domain holds expected 200, got {} {:?}",
        answer.status, answer.body
    );
}

#[tokio::test]
async fn a_created_data_source_is_read_back_as_persisted() {
    let dz = Emulator::new();
    let domain = dz.available_domain("get-data-source-round-trip").await;
    let project = dz.project(&domain, "get data source round trip").await;

    // The rows differ along the data source's CONFIGURATION — none at all, and each member
    // of `DataSourceConfigurationInput` (smithy_query
    // shape="DataSourceConfigurationInput") — because that is the richest part of what a
    // read has to report back.
    let cases: Vec<(&str, &str, Option<Value>)> = vec![
        ("no configuration at all", "GLUE", None),
        (
            "a Glue run configuration",
            "GLUE",
            Some(json!({
                "glueRunConfiguration": {
                    "relationalFilterConfigurations": [
                        { "databaseName": "orders", "schemaName": "public" },
                    ],
                    "catalogName": "AwsDataCatalog",
                },
            })),
        ),
        (
            "a Redshift run configuration over a cluster",
            "REDSHIFT",
            Some(json!({
                "redshiftRunConfiguration": {
                    "relationalFilterConfigurations": [{ "databaseName": "dev" }],
                    "redshiftStorage": {
                        "redshiftClusterSource": { "clusterName": "warehouse" },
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

    for (index, (label, source_type, configuration)) in cases.into_iter().enumerate() {
        let name = format!("read-source-{index}");
        let mut body = json!({
            "name": name,
            "projectIdentifier": project,
            "type": source_type,
            "description": format!("imports {source_type}"),
            "enableSetting": "ENABLED",
            "publishOnImport": true,
            "schedule": { "timezone": "UTC", "schedule": "cron(0 1 * * ? *)" },
            "assetFormsInput": [{ "formName": "ownership", "content": "{\"owner\":\"analytics\"}" }],
        });
        if let Some(configuration) = configuration {
            body.as_object_mut()
                .expect("the create body is an object")
                .insert("configuration".to_string(), configuration);
        }
        let created = crate::data_sources::create(&dz, &domain, body).await;
        assert_eq!(
            created.status, 201,
            "case {label:?}: creating a data source expected 201, got {} {:?}",
            created.status, created.body
        );
        let id = created.s("id");

        let read = get(&dz, &domain, &id).await;
        assert_eq!(
            read.status, 200,
            "case {label:?}: reading the data source expected 200, got {} {:?}",
            read.status, read.body
        );
        // Every member the create reported is reported again, read off the one stored
        // record: a read cannot describe the data source differently from its create.
        for member in [
            "id",
            "name",
            "description",
            "domainId",
            "projectId",
            "type",
            "enableSetting",
            "publishOnImport",
            "schedule",
            "configuration",
            "assetFormsOutput",
            "createdAt",
        ] {
            assert_eq!(
                read.body.get(member),
                created.body.get(member),
                "case {label:?}: the read's {member:?} expected the create's own, got {:?}",
                read.body
            );
        }
        assert!(
            CREATED_STATUSES.contains(&read.s("status").as_str()),
            "case {label:?}: the read's status expected one of {CREATED_STATUSES:?}, got {:?}",
            read.body
        );
        // A data source nothing has run carries no last run at all.
        for member in ["lastRunStatus", "lastRunAt", "lastRunAssetCount"] {
            assert!(
                read.body.get(member).is_none(),
                "case {label:?}: a data source that has never run expected no {member:?}, got {:?}",
                read.body
            );
        }
    }
}

#[tokio::test]
async fn a_read_reports_the_status_the_clock_owes_and_the_last_run() {
    let dz = Emulator::new();
    let domain = dz.available_domain("get-data-source-clock").await;
    let project = dz.project(&domain, "get data source clock").await;
    let created = crate::data_sources::create(
        &dz,
        &domain,
        json!({ "name": "clock-source", "projectIdentifier": project, "type": "GLUE" }),
    )
    .await;
    let id = created.s("id");
    assert_eq!(
        created.s("status"),
        DATA_SOURCE_STATUS_CREATING,
        "a fresh data source expected {DATA_SOURCE_STATUS_CREATING}, got {:?}",
        created.body
    );

    // The creation the clock owes has finished, and the read reports it.
    let ready = await_ready(&dz, &domain, &id).await;
    assert!(
        ready.body.get("lastRunStatus").is_none(),
        "a data source that has never run expected no lastRunStatus, got {:?}",
        ready.body
    );

    // Once a run has been started, the read reports THAT run as the data source's last.
    let started = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/data-sources/{id}/runs"),
            Some(json!({})),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "starting a run expected 200, got {} {:?}",
        started.status, started.body
    );
    let run = started.s("id");
    let after_run = get(&dz, &domain, &id).await;
    assert!(
        RUN_STATUSES.contains(&after_run.s("lastRunStatus").as_str()),
        "the data source's lastRunStatus expected one of {RUN_STATUSES:?}, got {:?}",
        after_run.body
    );

    // Once the run has stopped, the read reports the instant it began and the assets it
    // added — read off the run itself, so the two cannot disagree. The wait is on the run
    // having stopped, which is a status the clock owes, and a stopped run's instants no
    // longer change.
    let settled = await_last_run_stopped(&dz, &domain, &id).await;
    let run_read = dz
        .call(
            "GET",
            &format!("/v2/domains/{domain}/data-source-runs/{run}"),
            None,
        )
        .await;
    assert_eq!(
        settled.body.get("lastRunAt"),
        run_read.body.get("startedAt"),
        "the data source's lastRunAt expected the instant its last run began, got {:?} against {:?}",
        settled.body,
        run_read.body
    );
    assert_eq!(
        settled.body.get("lastRunAssetCount"),
        run_read
            .body
            .get("runStatisticsForAssets")
            .and_then(|statistics| statistics.get("added")),
        "the data source's lastRunAssetCount expected the assets its last run added, got {:?} against {:?}",
        settled.body,
        run_read.body
    );
}
