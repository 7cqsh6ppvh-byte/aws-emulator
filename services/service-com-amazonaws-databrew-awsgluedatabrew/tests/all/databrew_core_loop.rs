// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the DataBrew core loop: dataset -> job (recipe or profile) ->
//! job run.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a
//! restJson1 request, exactly as the router serves one — so what is asserted is the
//! HTTP status, the error code and the JSON body a client sees, not an internal call.
//! The emulator and the request helpers live in `databrew_harness`, shared with this
//! crate's other suites.
//!
//! The tables below span the classes the implementation generalises over (every
//! `Source` an `Input` can imply, the documented name character set, every page size)
//! rather than one recorded request.

use std::time::Duration;

use serde_json::{json, Value};

use crate::databrew_harness::{
    create_dataset, create_project, job_outputs, label, poll_until_terminal, s3_input,
    seed_dataset_and_recipe, Emulator, ARN_PREFIX, CALLER_PRINCIPAL, ROLE_ARN,
};

/// `Source` is the input definition the dataset carries, for every value the model
/// declares (`smithy_query(query="shape", shape="Source")`: `S3`, `DATA-CATALOG`,
/// `DATABASE`), and the stored `Input` comes back unchanged. An `Input` carrying none
/// of the three definitions describes no readable data and is refused.
#[tokio::test]
async fn describe_dataset_reports_the_source_its_input_definition_implies() {
    let cases = [
        ("s3-dataset", s3_input("in/data.csv"), "S3"),
        (
            "catalog.dataset",
            json!({"DataCatalogInputDefinition": {"DatabaseName": "sales", "TableName": "orders"}}),
            "DATA-CATALOG",
        ),
        (
            "database dataset",
            json!({"DatabaseInputDefinition": {"GlueConnectionName": "conn", "DatabaseTableName": "orders"}}),
            "DATABASE",
        ),
    ];

    let emulator = Emulator::new();
    for (name, input, expected_source) in cases {
        let created = create_dataset(&emulator, name, input.clone()).await;
        assert_eq!(
            created.status, 200,
            "case {name:?}: expected CreateDataset to answer 200, got {} {:?}",
            created.status, created.body
        );
        assert_eq!(
            created.text("Name"),
            name,
            "case {name:?}: CreateDataset must echo the name it stored, got {:?}",
            created.body
        );

        let described = emulator
            .call("GET", &format!("/datasets/{}", label(name)), None)
            .await;
        assert_eq!(
            described.status, 200,
            "case {name:?}: expected DescribeDataset to answer 200, got {} {:?}",
            described.status, described.body
        );
        assert_eq!(
            described.text("Source"),
            expected_source,
            "case {name:?}: expected Source {expected_source}, got {:?}",
            described.body
        );
        assert_eq!(
            described.body["Input"], input,
            "case {name:?}: expected the stored Input back, got {:?}",
            described.body["Input"]
        );
        assert_eq!(
            described.text("ResourceArn"),
            format!("{ARN_PREFIX}dataset/{name}"),
            "case {name:?}: unexpected ResourceArn, got {:?}",
            described.body
        );
        assert!(
            described.body["CreateDate"].as_f64().unwrap_or_default() > 0.0,
            "case {name:?}: expected a server-generated CreateDate, got {:?}",
            described.body["CreateDate"]
        );
        assert_eq!(
            described.text("CreatedBy"),
            CALLER_PRINCIPAL,
            "case {name:?}: expected CreatedBy to name the calling principal, got {:?}",
            described.body["CreatedBy"]
        );
        assert_eq!(
            described.text("Format"),
            "CSV",
            "case {name:?}: expected the stored Format back, got {:?}",
            described.body
        );
    }

    let refused = create_dataset(&emulator, "no-definition", json!({})).await;
    assert_eq!(
        refused.status, 400,
        "case \"Input with no definition\": expected 400, got {} {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_type.as_deref(),
        Some("ValidationException"),
        "case \"Input with no definition\": expected ValidationException, got {:?}",
        refused.error_type
    );
}

/// The character set the model documents for a resource name — "Valid characters are
/// alphanumeric (A-Z, a-z, 0-9), hyphen (-), period (.), and space"
/// (`smithy_query(query="doc", shape="CreateDatasetRequest", member="Name")`) — is
/// what a name is accepted or refused on. A name of nothing but spaces names nothing.
#[tokio::test]
async fn a_name_outside_the_documented_character_set_is_refused() {
    let accepted = [
        "plain",
        "with-hyphen",
        "with.period",
        "with space",
        "MiXeD123",
    ];
    let refused = [
        "under_score",
        "with/slash",
        "with$dollar",
        "with:colon",
        "   ",
    ];

    let emulator = Emulator::new();
    for name in accepted {
        let created = create_dataset(&emulator, name, s3_input("in/data.csv")).await;
        assert_eq!(
            created.status, 200,
            "case {name:?}: a name inside the documented set must be accepted, got {} {:?}",
            created.status, created.body
        );
        let described = emulator
            .call("GET", &format!("/datasets/{}", label(name)), None)
            .await;
        assert_eq!(
            described.status, 200,
            "case {name:?}: the accepted name must read back, got {} {:?}",
            described.status, described.body
        );
    }

    for name in refused {
        let created = create_dataset(&emulator, name, s3_input("in/data.csv")).await;
        assert_eq!(
            created.status, 400,
            "case {name:?}: a name outside the documented set must be refused with 400, got {} {:?}",
            created.status, created.body
        );
        assert_eq!(
            created.error_type.as_deref(),
            Some("ValidationException"),
            "case {name:?}: expected ValidationException, got {:?}",
            created.error_type
        );
    }

    // A refused create stored nothing, so only the accepted names are listed.
    let listed = emulator.call("GET", "/datasets", None).await;
    let names: Vec<String> = listed.body["Datasets"]
        .as_array()
        .expect("Datasets is a required list")
        .iter()
        .map(|dataset| dataset["Name"].as_str().unwrap_or_default().to_string())
        .collect();
    let mut expected: Vec<String> = accepted.iter().map(ToString::to_string).collect();
    expected.sort();
    assert_eq!(
        names, expected,
        "expected only the accepted names to be stored, got {names:?}"
    );
}

/// A second create of a name already stored is a 409 `ConflictException`, and it
/// leaves the stored record alone.
#[tokio::test]
async fn creating_a_dataset_twice_conflicts_and_keeps_the_first_record() {
    let emulator = Emulator::new();
    assert_eq!(
        create_dataset(&emulator, "demo-ds", s3_input("first/data.csv"))
            .await
            .status,
        200,
        "the first create must succeed"
    );

    let again = create_dataset(&emulator, "demo-ds", s3_input("second/data.csv")).await;
    assert_eq!(
        again.status, 409,
        "expected the duplicate create to answer 409, got {} {:?}",
        again.status, again.body
    );
    assert_eq!(
        again.error_type.as_deref(),
        Some("ConflictException"),
        "expected ConflictException, got {:?}",
        again.error_type
    );
    // The message names the resource kind and the name the request carried, so a
    // client is told WHICH create conflicted.
    assert_eq!(
        again.text("Message"),
        "Dataset demo-ds already exists.",
        "expected the conflict message to name the dataset, got {:?}",
        again.body
    );

    let described = emulator.call("GET", "/datasets/demo-ds", None).await;
    assert_eq!(
        described.body["Input"],
        s3_input("first/data.csv"),
        "the conflicting create must not overwrite the stored record, got {:?}",
        described.body["Input"]
    );
}

/// `ListDatasets` walks the stored map: every page size reaches every dataset exactly
/// once, in name order, and the last page carries no token. The page size spans the
/// published bounds of `maxResults` (model: range 1..100) and the absent case.
#[tokio::test]
async fn list_datasets_pages_through_every_stored_dataset() {
    let emulator = Emulator::new();
    let stored: Vec<String> = (1..=7).map(|n| format!("ds-{n:02}")).collect();
    for name in &stored {
        assert_eq!(
            create_dataset(&emulator, name, s3_input("in/data.csv"))
                .await
                .status,
            200,
            "case {name:?}: the dataset must be created for the listing cases"
        );
    }

    for page_size in [None, Some(1), Some(2), Some(3), Some(7), Some(100)] {
        let mut seen: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut query: Vec<String> = Vec::new();
            if let Some(size) = page_size {
                query.push(format!("maxResults={size}"));
            }
            if let Some(token) = &token {
                query.push(format!("nextToken={token}"));
            }
            let uri = if query.is_empty() {
                "/datasets".to_string()
            } else {
                format!("/datasets?{}", query.join("&"))
            };

            let listed = emulator.call("GET", &uri, None).await;
            assert_eq!(
                listed.status, 200,
                "case {page_size:?}: expected 200 from {uri}, got {} {:?}",
                listed.status, listed.body
            );
            let page: Vec<String> = listed.body["Datasets"]
                .as_array()
                .expect("Datasets is a required list")
                .iter()
                .map(|dataset| dataset["Name"].as_str().unwrap_or_default().to_string())
                .collect();
            if let Some(size) = page_size {
                assert!(
                    page.len() <= size as usize,
                    "case {page_size:?}: a page held {} datasets, more than maxResults",
                    page.len()
                );
            }
            seen.extend(page);
            pages += 1;
            assert!(
                pages <= stored.len() + 1,
                "case {page_size:?}: paging did not terminate after {pages} pages, saw {seen:?}"
            );

            let next = listed.text("NextToken");
            token = (!next.is_empty()).then_some(next);
            if token.is_none() {
                break;
            }
        }

        assert_eq!(
            seen, stored,
            "case {page_size:?}: expected every stored dataset exactly once in name order, got {seen:?}"
        );
    }

    // A token this service did not issue is a client error, not an ignored input.
    let bogus = emulator.call("GET", "/datasets?nextToken=zzz-not-a-token", None).await;
    assert_eq!(
        bogus.status, 400,
        "case \"foreign nextToken\": expected 400, got {} {:?}",
        bogus.status, bogus.body
    );
    assert_eq!(
        bogus.error_type.as_deref(),
        Some("ValidationException"),
        "case \"foreign nextToken\": expected ValidationException, got {:?}",
        bogus.error_type
    );
}

/// The whole loop the issue describes: a dataset, a recipe job over it, a run of that
/// job, the run read back, the run listed, then the dataset deleted. Each step reads
/// what the previous step stored, and each resource that does not exist is a 404.
#[tokio::test]
async fn the_dataset_recipe_job_and_job_run_loop_is_served_from_state() {
    let emulator = Emulator::new();
    let outputs = json!([{"Location": {"Bucket": "brew-bucket", "Key": "out/"}}]);
    // `Output$Overwrite` carries `@default: false`, so the stored output reports it
    // explicitly even when the request left it out, and the create settles the two members
    // an output that named neither is written with: the account that owns the destination
    // bucket, and the options a comma-separated output is written with.
    let stored_outputs = json!([{
        "Location": {
            "Bucket": "brew-bucket",
            "Key": "out/",
            "BucketOwner": ::engine::emulator_account_id(),
        },
        "FormatOptions": {"Csv": {"Delimiter": ","}},
        "Overwrite": false,
    }]);
    // The model names `RecipeReference`'s members `Name` and `RecipeVersion` (the
    // issue's `RecipeName` is not a member of that shape).
    let recipe_reference = json!({"Name": "demo-recipe", "RecipeVersion": "1.0"});
    let job_body = json!({
        "Name": "demo-job",
        "RoleArn": "arn:aws:iam::000000000000:role/brew",
        "DatasetName": "demo-ds",
        "Outputs": outputs,
        "RecipeReference": recipe_reference,
        "LogSubscription": "ENABLE",
        "MaxRetries": 2,
        "Timeout": 2880,
    });

    // A job over a dataset nobody created resolves nothing.
    let orphan = emulator
        .call("POST", "/recipeJobs", Some(job_body.clone()))
        .await;
    assert_eq!(
        orphan.status, 404,
        "case \"job over an absent dataset\": expected 404, got {} {:?}",
        orphan.status, orphan.body
    );
    assert_eq!(
        orphan.error_type.as_deref(),
        Some("ResourceNotFoundException"),
        "case \"job over an absent dataset\": expected ResourceNotFoundException, got {:?}",
        orphan.error_type
    );

    assert_eq!(
        create_dataset(&emulator, "demo-ds", s3_input("in/data.csv"))
            .await
            .status,
        200,
        "the dataset must be created"
    );

    let created_job = emulator
        .call("POST", "/recipeJobs", Some(job_body.clone()))
        .await;
    assert_eq!(
        created_job.status, 200,
        "expected CreateRecipeJob to answer 200, got {} {:?}",
        created_job.status, created_job.body
    );
    assert_eq!(
        created_job.text("Name"),
        "demo-job",
        "CreateRecipeJob must echo the job it stored, got {:?}",
        created_job.body
    );

    let duplicate_job = emulator.call("POST", "/recipeJobs", Some(job_body)).await;
    assert_eq!(
        duplicate_job.status, 409,
        "case \"duplicate job name\": expected 409, got {} {:?}",
        duplicate_job.status, duplicate_job.body
    );

    // The create round trip: the job reads back through DescribeJob exactly as stored.
    let described_job = emulator.call("GET", "/jobs/demo-job", None).await;
    assert_eq!(
        described_job.status, 200,
        "expected DescribeJob to answer 200, got {} {:?}",
        described_job.status, described_job.body
    );
    for (member, expected) in [
        ("Name", json!("demo-job")),
        ("Type", json!("RECIPE")),
        ("DatasetName", json!("demo-ds")),
        ("RoleArn", json!("arn:aws:iam::000000000000:role/brew")),
        ("LogSubscription", json!("ENABLE")),
        ("MaxRetries", json!(2)),
        ("Timeout", json!(2880)),
        ("Outputs", stored_outputs.clone()),
        ("RecipeReference", recipe_reference.clone()),
        ("ResourceArn", json!(format!("{ARN_PREFIX}job/demo-job"))),
    ] {
        assert_eq!(
            described_job.body[member], expected,
            "case {member:?}: expected the stored job's {member} back, got {:?}",
            described_job.body[member]
        );
    }
    assert_eq!(
        described_job.text("CreatedBy"),
        CALLER_PRINCIPAL,
        "expected CreatedBy to name the calling principal, got {:?}",
        described_job.body["CreatedBy"]
    );

    let absent_described_job = emulator.call("GET", "/jobs/absent-job", None).await;
    assert_eq!(
        absent_described_job.status, 404,
        "case \"describe an absent job\": expected 404, got {} {:?}",
        absent_described_job.status, absent_described_job.body
    );

    // A run of a job nobody created resolves nothing either.
    let absent_job = emulator
        .call("POST", "/jobs/absent-job/startJobRun", None)
        .await;
    assert_eq!(
        absent_job.status, 404,
        "case \"run of an absent job\": expected 404, got {} {:?}",
        absent_job.status, absent_job.body
    );

    let started = emulator
        .call("POST", "/jobs/demo-job/startJobRun", None)
        .await;
    assert_eq!(
        started.status, 200,
        "expected StartJobRun to answer 200, got {} {:?}",
        started.status, started.body
    );
    let run_id = started.text("RunId");
    assert!(
        !run_id.is_empty(),
        "StartJobRun must mint a RunId, got {:?}",
        started.body
    );

    let described = emulator
        .call("GET", &format!("/jobs/demo-job/jobRun/{run_id}"), None)
        .await;
    assert_eq!(
        described.status, 200,
        "the minted RunId must resolve, got {} {:?}",
        described.status, described.body
    );
    assert_eq!(
        described.text("RunId"),
        run_id,
        "DescribeJobRun must report the run that was started, got {:?}",
        described.body
    );
    assert_eq!(
        described.text("JobName"),
        "demo-job",
        "expected JobName demo-job, got {:?}",
        described.body
    );
    assert_eq!(
        described.text("DatasetName"),
        "demo-ds",
        "expected the job's DatasetName on the run, got {:?}",
        described.body
    );
    assert_eq!(
        described.body["Outputs"], stored_outputs,
        "expected the job's Outputs copied onto the run, got {:?}",
        described.body["Outputs"]
    );
    assert_eq!(
        described.body["RecipeReference"], recipe_reference,
        "expected the job's RecipeReference copied onto the run, got {:?}",
        described.body["RecipeReference"]
    );
    assert_eq!(
        described.text("LogSubscription"),
        "ENABLE",
        "expected the job's LogSubscription on the run, got {:?}",
        described.body
    );
    assert!(
        described.body["StartedOn"].as_f64().unwrap_or_default() > 0.0,
        "expected a server-generated StartedOn, got {:?}",
        described.body["StartedOn"]
    );
    assert_eq!(
        described.text("StartedBy"),
        CALLER_PRINCIPAL,
        "expected StartedBy to name the calling principal, got {:?}",
        described.body["StartedBy"]
    );

    // A run id nobody minted resolves nothing. The id is of the form every DataBrew run
    // id has — `db_` and 64 hexadecimal characters — so what 404s is the run it addresses
    // and not the shape of the value.
    let absent_run = emulator
        .call(
            "GET",
            &format!("/jobs/demo-job/jobRun/db_{}", "f".repeat(64)),
            None,
        )
        .await;
    assert_eq!(
        absent_run.status, 404,
        "case \"absent run id\": expected 404, got {} {:?}",
        absent_run.status, absent_run.body
    );

    // A second run is a second stored record under its own id. A job runs at most ONE run
    // at a time, so the second start waits for the first run to reach a terminal state.
    poll_until_terminal(&emulator, &format!("/jobs/demo-job/jobRun/{run_id}")).await;
    let second = emulator
        .call("POST", "/jobs/demo-job/startJobRun", None)
        .await;
    let second_run_id = second.text("RunId");
    assert_ne!(
        second_run_id, run_id,
        "each StartJobRun must mint its own id, got {second_run_id:?} twice"
    );

    let listed = emulator.call("GET", "/jobs/demo-job/jobRuns", None).await;
    assert_eq!(
        listed.status, 200,
        "expected ListJobRuns to answer 200, got {} {:?}",
        listed.status, listed.body
    );
    let run_ids: Vec<String> = listed.body["JobRuns"]
        .as_array()
        .expect("JobRuns is a required list")
        .iter()
        .map(|run| run["RunId"].as_str().unwrap_or_default().to_string())
        .collect();
    // The listing reports both stored runs, in run-id order: a run id is opaque, so that
    // order is the ids' own rather than the order the runs were started in.
    let mut both_ids = vec![run_id.clone(), second_run_id];
    both_ids.sort();
    assert_eq!(
        run_ids, both_ids,
        "expected both stored runs listed in id order, got {run_ids:?}"
    );

    // Deleting the dataset removes the record: the describe that follows 404s and the
    // listing no longer carries it.
    let deleted = emulator.call("DELETE", "/datasets/demo-ds", None).await;
    assert_eq!(
        deleted.status, 200,
        "expected DeleteDataset to answer 200, got {} {:?}",
        deleted.status, deleted.body
    );
    assert_eq!(
        deleted.text("Name"),
        "demo-ds",
        "DeleteDataset must name the dataset it removed, got {:?}",
        deleted.body
    );

    let gone = emulator.call("GET", "/datasets/demo-ds", None).await;
    assert_eq!(
        gone.status, 404,
        "expected the deleted dataset to be gone, got {} {:?}",
        gone.status, gone.body
    );
    assert_eq!(
        gone.error_type.as_deref(),
        Some("ResourceNotFoundException"),
        "expected ResourceNotFoundException, got {:?}",
        gone.error_type
    );

    let after_delete = emulator.call("GET", "/datasets", None).await;
    assert_eq!(
        after_delete.body["Datasets"],
        json!([]),
        "expected the deleted dataset gone from the listing, got {:?}",
        after_delete.body["Datasets"]
    );

    let deleted_again = emulator.call("DELETE", "/datasets/demo-ds", None).await;
    assert_eq!(
        deleted_again.status, 404,
        "expected a second delete to 404, got {} {:?}",
        deleted_again.status, deleted_again.body
    );
}

/// Every store a caller can grow is bounded: a run history is a rolling window of
/// the newest [`MAX_RUNS_PER_JOB`](service_com_amazonaws_databrew_awsgluedatabrew::state::MAX_RUNS_PER_JOB)
/// runs, and a create past the retained dataset/job count is refused with the
/// modelled `ServiceQuotaExceededException` instead of inserting.
#[tokio::test]
async fn the_stores_a_caller_can_grow_are_bounded() {
    use service_com_amazonaws_databrew_awsgluedatabrew::state::{
        MAX_DATASETS, MAX_JOBS, MAX_RUNS_PER_JOB,
    };

    // Case 1: the run history is a rolling window, oldest evicted first.
    let emulator = Emulator::new();
    assert_eq!(
        create_dataset(&emulator, "demo-ds", s3_input("in/data.csv"))
            .await
            .status,
        200,
        "the dataset must be created"
    );
    assert_eq!(
        emulator
            .call(
                "POST",
                "/recipeJobs",
                Some(json!({
                    "Name": "demo-job",
                    "RoleArn": "arn:aws:iam::000000000000:role/brew",
                    "DatasetName": "demo-ds",
                    "Outputs": [{"Location": {"Bucket": "brew-bucket", "Key": "out/"}}],
                })),
            )
            .await
            .status,
        200,
        "the job must be created"
    );

    let mut run_ids = Vec::new();
    // A job runs at most ONE run at a time, so a hundred runs of one job cannot be
    // STARTED over the wire: `StartJobRun` refuses the second while the first is still in
    // flight. The window is filled through the very recording `StartJobRun` records a run
    // through (`record_run`, which is what evicts), and then read back over the wire.
    let started_at = std::time::SystemTime::now();
    for nth in 0..MAX_RUNS_PER_JOB + 3 {
        // Each seeded run starts a millisecond after the one before it, so the oldest run
        // of the job is the one started first.
        run_ids.push(emulator.given_run("demo-job", started_at + Duration::from_millis(nth as u64)));
    }

    let mut listed_runs = 0;
    let mut token: Option<String> = None;
    loop {
        let uri = match &token {
            Some(token) => format!("/jobs/demo-job/jobRuns?maxResults=100&nextToken={token}"),
            None => "/jobs/demo-job/jobRuns?maxResults=100".to_string(),
        };
        let listed = emulator.call("GET", &uri, None).await;
        listed_runs += listed.body["JobRuns"]
            .as_array()
            .expect("JobRuns is a required list")
            .len();
        let next = listed.text("NextToken");
        token = (!next.is_empty()).then_some(next);
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        listed_runs, MAX_RUNS_PER_JOB,
        "expected the retained run window to hold exactly {MAX_RUNS_PER_JOB} runs, got {listed_runs}"
    );

    let evicted = emulator
        .call("GET", &format!("/jobs/demo-job/jobRun/{}", run_ids[0]), None)
        .await;
    assert_eq!(
        evicted.status, 404,
        "case \"oldest run\": expected the evicted run to be gone, got {} {:?}",
        evicted.status, evicted.body
    );
    let newest = run_ids.last().expect("a run was started");
    let retained = emulator
        .call("GET", &format!("/jobs/demo-job/jobRun/{newest}"), None)
        .await;
    assert_eq!(
        retained.status, 200,
        "case \"newest run\": the newest run must be retained, got {} {:?}",
        retained.status, retained.body
    );

    // Case 2: the dataset count has a ceiling, and the create past it is refused.
    let emulator = Emulator::new();
    for n in 0..MAX_DATASETS {
        let created = create_dataset(&emulator, &format!("ds-{n:06}"), s3_input("in/d.csv")).await;
        assert_eq!(
            created.status, 200,
            "case {n}: a create inside the ceiling must be served, got {} {:?}",
            created.status, created.body
        );
    }
    let over = create_dataset(&emulator, "one-too-many", s3_input("in/d.csv")).await;
    assert_eq!(
        over.status, 402,
        "case \"dataset past the ceiling\": expected 402, got {} {:?}",
        over.status, over.body
    );
    assert_eq!(
        over.error_type.as_deref(),
        Some("ServiceQuotaExceededException"),
        "case \"dataset past the ceiling\": expected ServiceQuotaExceededException, got {:?}",
        over.error_type
    );
    assert_eq!(
        emulator.call("GET", "/datasets/one-too-many", None).await.status,
        404,
        "case \"dataset past the ceiling\": the refused create must store nothing"
    );

    // Case 3: the job count has the same ceiling.
    let emulator = Emulator::new();
    for n in 0..MAX_JOBS {
        let created = emulator
            .call(
                "POST",
                "/recipeJobs",
                Some(json!({
                    "Name": format!("job-{n:06}"),
                    "RoleArn": "arn:aws:iam::000000000000:role/brew",
                    "Outputs": [{"Location": {"Bucket": "brew-bucket", "Key": "out/"}}],
                })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {n}: a job inside the ceiling must be served, got {} {:?}",
            created.status, created.body
        );
    }
    let over = emulator
        .call(
            "POST",
            "/recipeJobs",
            Some(json!({
                "Name": "one-too-many",
                "RoleArn": "arn:aws:iam::000000000000:role/brew",
                "Outputs": [{"Location": {"Bucket": "brew-bucket", "Key": "out/"}}],
            })),
        )
        .await;
    assert_eq!(
        over.status, 402,
        "case \"job past the ceiling\": expected 402, got {} {:?}",
        over.status, over.body
    );
    assert_eq!(
        over.error_type.as_deref(),
        Some("ServiceQuotaExceededException"),
        "case \"job past the ceiling\": expected ServiceQuotaExceededException, got {:?}",
        over.error_type
    );
}

/// A run is returned non-terminal and reaches a terminal state on its own: the
/// transition is owed to the clock, so a caller that describes the run immediately
/// still sees `STARTING`, and one that waits sees the terminal `SUCCEEDED` with the
/// `CompletedOn`/`ExecutionTime` that go with it. Once terminal it stays put.
///
/// The `SUCCEEDED` it reaches is backed by the object the run wrote, so the emulator is
/// assembled with its own Amazon S3 beside it and the dataset's object is staged there;
/// what the run writes is the subject of `crate::recipe_job_execution`.
#[tokio::test]
async fn a_job_run_progresses_to_a_terminal_state_on_its_own() {
    let emulator = Emulator::with_object_store_and_iam();
    emulator.given_bucket("brew-bucket").await;
    emulator
        .given_object("brew-bucket", "in/data.csv", "name,size\nhalyard,2\n")
        .await;
    assert_eq!(
        create_dataset(&emulator, "demo-ds", s3_input("in/data.csv"))
            .await
            .status,
        200,
        "the dataset must be created"
    );
    assert_eq!(
        emulator
            .call(
                "POST",
                "/recipeJobs",
                Some(json!({
                    "Name": "demo-job",
                    "RoleArn": "arn:aws:iam::000000000000:role/brew",
                    "DatasetName": "demo-ds",
                    "Outputs": [{"Location": {"Bucket": "brew-bucket", "Key": "out/"}}],
                })),
            )
            .await
            .status,
        200,
        "the job must be created"
    );

    let run_id = emulator
        .call("POST", "/jobs/demo-job/startJobRun", None)
        .await
        .text("RunId");
    let run_uri = format!("/jobs/demo-job/jobRun/{run_id}");

    let fresh = emulator.call("GET", &run_uri, None).await;
    assert_eq!(
        fresh.text("State"),
        "STARTING",
        "case \"read straight after StartJobRun\": expected STARTING, got {:?}",
        fresh.body
    );
    assert!(
        fresh.body.get("CompletedOn").is_none(),
        "case \"read straight after StartJobRun\": a non-terminal run has no CompletedOn, got {:?}",
        fresh.body["CompletedOn"]
    );

    // The transition is due a sub-second span after the start; nothing sleeps on the
    // request path, so the wait belongs here.
    std::thread::sleep(Duration::from_millis(900));

    let settled = emulator.call("GET", &run_uri, None).await;
    assert_eq!(
        settled.text("State"),
        "SUCCEEDED",
        "case \"read after the transition fell due\": expected SUCCEEDED, got {:?}",
        settled.body
    );
    let completed_on = settled.body["CompletedOn"].as_f64().unwrap_or_default();
    let started_on = settled.body["StartedOn"].as_f64().unwrap_or_default();
    assert!(
        completed_on >= started_on && started_on > 0.0,
        "case \"terminal run\": expected CompletedOn at or after StartedOn, got {started_on} -> {completed_on}"
    );
    assert!(
        settled.body["ExecutionTime"].as_i64().unwrap_or(-1) >= 0,
        "case \"terminal run\": expected the seconds the run consumed, got {:?}",
        settled.body["ExecutionTime"]
    );
    assert_eq!(
        settled.text("StartedBy"),
        fresh.text("StartedBy"),
        "case \"terminal run\": StartedBy must not change as the run progresses"
    );

    let again = emulator.call("GET", &run_uri, None).await;
    assert_eq!(
        again.text("State"),
        "SUCCEEDED",
        "case \"re-read a terminal run\": a terminal state must not move, got {:?}",
        again.body
    );
    assert_eq!(
        again.body["CompletedOn"], settled.body["CompletedOn"],
        "case \"re-read a terminal run\": CompletedOn must be stable across reads, got {:?}",
        again.body["CompletedOn"]
    );

    let listed = emulator.call("GET", "/jobs/demo-job/jobRuns", None).await;
    assert_eq!(
        listed.body["JobRuns"][0]["State"],
        json!("SUCCEEDED"),
        "ListJobRuns must report the same state as DescribeJobRun, got {:?}",
        listed.body["JobRuns"]
    );

    // The success is backed: the run wrote its output under the output location's key.
    assert_eq!(
        emulator.keys_under("brew-bucket", "out/").await,
        vec!["out/demo-job_part00000.csv".to_string()],
        "case \"terminal run\": a SUCCEEDED run must have written its output object"
    );
}

/// The dataset every profile-job case below is created against.
const PROFILE_DATASET: &str = "profile-ds";

/// One `CreateProfileJob` case: what the create asks for beyond the required members,
/// and what a read of the job it minted must report.
struct ProfileJobCase {
    case: &'static str,
    /// The job's `Name`, which is also how every later operation addresses it.
    name: &'static str,
    /// The members this create carries beyond `Name`, `DatasetName`, `RoleArn` and
    /// `OutputLocation`; an `OutputLocation` here replaces the default one.
    asked: Value,
    /// The members `DescribeJob` must report for the stored job.
    reported: Value,
}

/// The `CreateProfileJob` body of `case`: the members the model makes required (model:
/// `smithy_query(query="operation", operation="CreateProfileJob")` — `Name`,
/// `DatasetName`, `RoleArn`, `OutputLocation`) plus whatever the case asks for.
fn profile_job_body(case: &ProfileJobCase) -> Value {
    let mut body = json!({
        "Name": case.name,
        "DatasetName": PROFILE_DATASET,
        "RoleArn": ROLE_ARN,
        "OutputLocation": {"Bucket": "brew-bucket", "Key": "profile/"},
    });
    for (member, value) in case.asked.as_object().expect("the asked members are an object") {
        body[member] = value.clone();
    }
    body
}

/// The single output a profile job reports for the location it writes its profile to:
/// the location itself, the owner of the destination bucket, and the JSON format the
/// profile document is written in (`OutputFormat` is one of CSV, JSON, PARQUET,
/// GLUEPARQUET, AVRO, ORC, XML, TABLEAUHYPER — `smithy_query(query="shape",
/// shape="OutputFormat")`).
fn profile_output(key: &str, bucket_owner: &str) -> Value {
    json!([{
        "Location": {"Bucket": "brew-bucket", "Key": key, "BucketOwner": bucket_owner},
        "Format": "JSON",
        "Overwrite": false,
    }])
}

/// A job exists from the moment its create answered, whichever create minted it: so
/// every operation that resolves a job BY NAME serves a `PROFILE` job exactly as it
/// serves a `RECIPE` one — the read reports it, the run listing reports its (empty) run
/// set, and the delete removes it and echoes its name.
///
/// The table spans what the create generalises over: the sample it names (each value of
/// the modelled `SampleMode`, and each half of `JobSample` left out, whose default is
/// "CUSTOM_ROWS for the mode parameter and 20,000 for the size parameter" —
/// `smithy_query(query="shape", shape="JobSample")`), the capacity it asks for, the
/// profile and validation configuration it selects, and the owner of the bucket it
/// writes to.
#[tokio::test]
async fn a_profile_job_is_served_by_every_operation_that_resolves_a_job_by_name() {
    use service_com_amazonaws_databrew_awsgluedatabrew::state::{
        DEFAULT_JOB_SAMPLE_SIZE, DEFAULT_MAX_CAPACITY,
    };

    let account = ::engine::emulator_account_id().to_string();
    let cases = [
        ProfileJobCase {
            case: "the sample, capacity and tags the create names",
            name: "profile job one",
            asked: json!({
                "JobSample": {"Mode": "CUSTOM_ROWS", "Size": 20000},
                "MaxCapacity": 2,
                "MaxRetries": 0,
                "Timeout": 10,
                "LogSubscription": "DISABLE",
                "Tags": {"owner": "analytics"},
            }),
            reported: json!({
                "JobSample": {"Mode": "CUSTOM_ROWS", "Size": 20000},
                "MaxCapacity": 2,
                "MaxRetries": 0,
                "Timeout": 10,
                "LogSubscription": "DISABLE",
                "Tags": {"owner": "analytics"},
                "Outputs": profile_output("profile/", &account),
            }),
        },
        ProfileJobCase {
            case: "no sample and no capacity asked for",
            name: "profile.job-two",
            asked: json!({}),
            reported: json!({
                "JobSample": {"Mode": "CUSTOM_ROWS", "Size": DEFAULT_JOB_SAMPLE_SIZE},
                "MaxCapacity": DEFAULT_MAX_CAPACITY,
                "MaxRetries": 0,
                "Timeout": 0,
                "Outputs": profile_output("profile/", &account),
            }),
        },
        ProfileJobCase {
            case: "only the sampling mode named",
            name: "profile-job-three",
            asked: json!({"JobSample": {"Mode": "CUSTOM_ROWS"}}),
            reported: json!({
                "JobSample": {"Mode": "CUSTOM_ROWS", "Size": DEFAULT_JOB_SAMPLE_SIZE},
                "Outputs": profile_output("profile/", &account),
            }),
        },
        ProfileJobCase {
            case: "only the row count named",
            name: "profile-job-four",
            asked: json!({"JobSample": {"Size": 500}}),
            reported: json!({"JobSample": {"Mode": "CUSTOM_ROWS", "Size": 500}}),
        },
        ProfileJobCase {
            case: "the whole dataset profiled, which is no row count at all",
            name: "profile-job-five",
            asked: json!({"JobSample": {"Mode": "FULL_DATASET"}}),
            reported: json!({"JobSample": {"Mode": "FULL_DATASET"}}),
        },
        ProfileJobCase {
            case: "another account owns the destination bucket",
            name: "profile-job-six",
            asked: json!({
                "OutputLocation": {
                    "Bucket": "brew-bucket",
                    "Key": "profiles/deep/",
                    "BucketOwner": "111122223333",
                },
            }),
            reported: json!({"Outputs": profile_output("profiles/deep/", "111122223333")}),
        },
        ProfileJobCase {
            case: "the profile and validation configuration selected",
            name: "profile-job-seven",
            asked: json!({
                "Configuration": {"ProfileColumns": [{"Name": "size"}]},
                "ValidationConfigurations": [{
                    "RulesetArn": "arn:aws:databrew:us-east-1:000000000000:ruleset/rules",
                    "ValidationMode": "CHECK_ALL",
                }],
                "EncryptionMode": "SSE-S3",
            }),
            reported: json!({
                "ProfileConfiguration": {"ProfileColumns": [{"Name": "size"}]},
                "ValidationConfigurations": [{
                    "RulesetArn": "arn:aws:databrew:us-east-1:000000000000:ruleset/rules",
                    "ValidationMode": "CHECK_ALL",
                }],
                "EncryptionMode": "SSE-S3",
            }),
        },
    ];

    let emulator = Emulator::new();
    assert_eq!(
        create_dataset(&emulator, PROFILE_DATASET, s3_input("in/data.csv"))
            .await
            .status,
        200,
        "the dataset the profile jobs act upon must be created"
    );

    for case in &cases {
        let label_of_case = case.case;
        let name = case.name;
        let created = emulator
            .call("POST", "/profileJobs", Some(profile_job_body(case)))
            .await;
        assert_eq!(
            created.status, 200,
            "case {label_of_case:?}: expected CreateProfileJob to answer 200, got {} {:?}",
            created.status, created.body
        );
        assert_eq!(
            created.text("Name"),
            name,
            "case {label_of_case:?}: CreateProfileJob must echo the job it stored, got {:?}",
            created.body
        );

        let job_uri = format!("/jobs/{}", label(name));
        let described = emulator.call("GET", &job_uri, None).await;
        assert_eq!(
            described.status, 200,
            "case {label_of_case:?}: expected DescribeJob to answer 200, got {} {:?}",
            described.status, described.body
        );
        for (member, expected) in [
            ("Name", json!(name)),
            ("Type", json!("PROFILE")),
            ("DatasetName", json!(PROFILE_DATASET)),
            ("RoleArn", json!(ROLE_ARN)),
            ("ResourceArn", json!(format!("{ARN_PREFIX}job/{name}"))),
            ("CreatedBy", json!(CALLER_PRINCIPAL)),
        ] {
            assert_eq!(
                described.body[member], expected,
                "case {label_of_case:?}: expected {member} {expected:?}, got {:?}",
                described.body[member]
            );
        }
        for (member, expected) in case
            .reported
            .as_object()
            .expect("the reported members are an object")
        {
            assert_eq!(
                &described.body[member], expected,
                "case {label_of_case:?}: expected {member} {expected:?}, got {:?}",
                described.body[member]
            );
        }
        assert!(
            described.body["CreateDate"].as_f64().unwrap_or_default() > 0.0,
            "case {label_of_case:?}: expected a server-generated CreateDate, got {:?}",
            described.body["CreateDate"]
        );
        assert!(
            described.is_absent("LastModifiedDate"),
            "case {label_of_case:?}: a job nothing has modified reports no LastModifiedDate, got {:?}",
            described.body["LastModifiedDate"]
        );
        // A profile job runs no recipe and belongs to no project, so neither member is
        // reported for it.
        for member in ["RecipeReference", "ProjectName"] {
            assert!(
                described.is_absent(member),
                "case {label_of_case:?}: a profile job reports no {member}, got {:?}",
                described.body[member]
            );
        }

        // The job exists, so its run set is reported as the empty list it is — not as a
        // missing job.
        let runs = emulator
            .call("GET", &format!("{job_uri}/jobRuns"), None)
            .await;
        assert_eq!(
            runs.status, 200,
            "case {label_of_case:?}: expected ListJobRuns to answer 200, got {} {:?}",
            runs.status, runs.body
        );
        assert_eq!(
            runs.body["JobRuns"],
            json!([]),
            "case {label_of_case:?}: a job that has never run reports an empty JobRuns, got {:?}",
            runs.body["JobRuns"]
        );

        let deleted = emulator.call("DELETE", &job_uri, None).await;
        assert_eq!(
            deleted.status, 200,
            "case {label_of_case:?}: expected DeleteJob to answer 200, got {} {:?}",
            deleted.status, deleted.body
        );
        assert_eq!(
            deleted.text("Name"),
            name,
            "case {label_of_case:?}: DeleteJob must name the job it removed, got {:?}",
            deleted.body
        );

        for (operation, method, uri) in [
            ("DescribeJob", "GET", job_uri.clone()),
            ("ListJobRuns", "GET", format!("{job_uri}/jobRuns")),
            ("DeleteJob", "DELETE", job_uri.clone()),
        ] {
            let gone = emulator.call(method, &uri, None).await;
            assert_eq!(
                gone.status, 404,
                "case {label_of_case:?}: expected {operation} on the deleted job to answer 404, \
                 got {} {:?}",
                gone.status, gone.body
            );
            assert_eq!(
                gone.error_type.as_deref(),
                Some("ResourceNotFoundException"),
                "case {label_of_case:?}: expected {operation} to answer \
                 ResourceNotFoundException, got {:?}",
                gone.error_type
            );
        }
    }
}

/// A create that cannot mint the job it describes stores nothing and says which value it
/// refused: a profile job analyses the dataset it names, it carries a name from the
/// documented character set, and it shares ONE name space with every other job of the
/// account, so a name a job already holds conflicts whichever create minted that job.
#[tokio::test]
async fn a_profile_job_create_that_cannot_mint_the_job_stores_nothing() {
    let emulator = Emulator::new();
    assert_eq!(
        create_dataset(&emulator, PROFILE_DATASET, s3_input("in/data.csv"))
            .await
            .status,
        200,
        "the dataset the profile jobs act upon must be created"
    );

    let body = |name: &str, dataset: &str| {
        json!({
            "Name": name,
            "DatasetName": dataset,
            "RoleArn": ROLE_ARN,
            "OutputLocation": {"Bucket": "brew-bucket", "Key": "profile/"},
        })
    };

    // A job over a dataset nobody created resolves nothing.
    let orphan = emulator
        .call("POST", "/profileJobs", Some(body("orphan-profile", "absent-ds")))
        .await;
    assert_eq!(
        orphan.status, 404,
        "case \"profile job over an absent dataset\": expected 404, got {} {:?}",
        orphan.status, orphan.body
    );
    assert_eq!(
        orphan.error_type.as_deref(),
        Some("ResourceNotFoundException"),
        "case \"profile job over an absent dataset\": expected ResourceNotFoundException, got {:?}",
        orphan.error_type
    );
    assert_eq!(
        orphan.error_message(),
        "Dataset absent-ds wasn't found.",
        "case \"profile job over an absent dataset\": unexpected message, got {:?}",
        orphan.body
    );

    // A name outside the documented character set names no job.
    let malformed = emulator
        .call(
            "POST",
            "/profileJobs",
            Some(body("under_score", PROFILE_DATASET)),
        )
        .await;
    assert_eq!(
        malformed.status, 400,
        "case \"name outside the documented character set\": expected 400, got {} {:?}",
        malformed.status, malformed.body
    );
    assert_eq!(
        malformed.error_type.as_deref(),
        Some("ValidationException"),
        "case \"name outside the documented character set\": expected ValidationException, got {:?}",
        malformed.error_type
    );

    // Both refusals stored nothing.
    for name in ["orphan-profile", "under_score"] {
        let absent = emulator
            .call("GET", &format!("/jobs/{}", label(name)), None)
            .await;
        assert_eq!(
            absent.status, 404,
            "case {name:?}: a refused create must store no job, got {} {:?}",
            absent.status, absent.body
        );
    }

    // One name space: the name a RECIPE job holds is a name a profile create conflicts
    // on, and the stored job stays the one that was created first.
    assert_eq!(
        emulator
            .call(
                "POST",
                "/recipeJobs",
                Some(json!({
                    "Name": "shared name",
                    "RoleArn": ROLE_ARN,
                    "DatasetName": PROFILE_DATASET,
                    "Outputs": job_outputs("out/"),
                })),
            )
            .await
            .status,
        200,
        "the recipe job that holds the name must be created"
    );
    let conflict = emulator
        .call(
            "POST",
            "/profileJobs",
            Some(body("shared name", PROFILE_DATASET)),
        )
        .await;
    assert_eq!(
        conflict.status, 409,
        "case \"a name another job holds\": expected 409, got {} {:?}",
        conflict.status, conflict.body
    );
    assert_eq!(
        conflict.error_type.as_deref(),
        Some("ConflictException"),
        "case \"a name another job holds\": expected ConflictException, got {:?}",
        conflict.error_type
    );
    assert_eq!(
        conflict.error_message(),
        "Job shared name already exists.",
        "case \"a name another job holds\": unexpected message, got {:?}",
        conflict.body
    );
    let held = emulator
        .call("GET", &format!("/jobs/{}", label("shared name")), None)
        .await;
    assert_eq!(
        held.text("Type"),
        "RECIPE",
        "case \"a name another job holds\": the refused create must not replace the stored job, \
         got {:?}",
        held.body
    );
}

/// A run of a profile job is admitted and reports what the work answered: the dataset of
/// this job is an object no store holds, so the run reaches `FAILED` carrying the reason
/// its dataset could not be read — and the profile-only members of the job it ran are
/// reported on the run. What a run whose dataset IS readable computes and writes is the
/// subject of `crate::profile_job_run`.
#[tokio::test]
async fn a_profile_job_run_reports_what_its_work_answered() {
    let emulator = Emulator::new();
    assert_eq!(
        create_dataset(&emulator, PROFILE_DATASET, s3_input("in/data.csv"))
            .await
            .status,
        200,
        "the dataset the profile job acts upon must be created"
    );
    assert_eq!(
        emulator
            .call(
                "POST",
                "/profileJobs",
                Some(json!({
                    "Name": "profiled-job",
                    "DatasetName": PROFILE_DATASET,
                    "RoleArn": ROLE_ARN,
                    "OutputLocation": {"Bucket": "brew-bucket", "Key": "profile/"},
                    "JobSample": {"Mode": "CUSTOM_ROWS", "Size": 1000},
                })),
            )
            .await
            .status,
        200,
        "the profile job must be created"
    );

    let run_id = emulator
        .call("POST", "/jobs/profiled-job/startJobRun", None)
        .await
        .text("RunId");
    assert!(
        !run_id.is_empty(),
        "case \"run of a profile job\": StartJobRun must mint a RunId"
    );
    let run_uri = format!("/jobs/profiled-job/jobRun/{run_id}");

    let described = emulator.call("GET", &run_uri, None).await;
    assert_eq!(
        described.status, 200,
        "case \"run of a profile job\": the minted RunId must resolve, got {} {:?}",
        described.status, described.body
    );
    assert_eq!(
        described.body["JobSample"],
        json!({"Mode": "CUSTOM_ROWS", "Size": 1000}),
        "case \"run of a profile job\": expected the job's JobSample on the run, got {:?}",
        described.body["JobSample"]
    );

    // The run is non-terminal first and settles on the clock, so the terminal state is
    // polled for rather than timed.
    let settled = poll_until_terminal(&emulator, &run_uri).await;
    assert_eq!(
        settled.text("State"),
        "FAILED",
        "case \"run of a profile job\": expected FAILED, got {:?}",
        settled.body
    );
    assert!(
        settled
            .text("ErrorMessage")
            .contains("could not be read"),
        "case \"run of a profile job\": expected the reason the dataset could not be read, got {:?}",
        settled.body["ErrorMessage"]
    );
}

/// The role an updated profile job runs as: a DIFFERENT role from the one its create
/// named, so a read after the update proves the role was replaced too.
const UPDATED_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/brew-updated";

/// The `CreateProfileJob` body every update case starts from: a job carrying EVERY
/// optional member the create takes, so an update carrying fewer of them proves what a
/// replace clears.
fn profile_job_to_update(name: &str) -> Value {
    json!({
        "Name": name,
        "DatasetName": PROFILE_DATASET,
        "RoleArn": ROLE_ARN,
        "OutputLocation": {"Bucket": "brew-bucket", "Key": "profile/"},
        "MaxCapacity": 2,
        "MaxRetries": 1,
        "Timeout": 10,
        "LogSubscription": "DISABLE",
        "EncryptionMode": "SSE-S3",
        "JobSample": {"Mode": "CUSTOM_ROWS", "Size": 1000},
        "Configuration": {"ProfileColumns": [{"Name": "size"}]},
        "ValidationConfigurations": [{
            "RulesetArn": "arn:aws:databrew:us-east-1:000000000000:ruleset/rules",
            "ValidationMode": "CHECK_ALL",
        }],
        "Tags": {"owner": "analytics"},
    })
}

/// One `UpdateProfileJob` case: what the update carries, and what a read of the job must
/// report once it has been applied.
struct ProfileJobUpdateCase {
    case: &'static str,
    /// The job's `Name`; each case updates a job created for it, so the cases are
    /// independent of each other.
    name: &'static str,
    /// The `OutputLocation` this update writes the profile to (model:
    /// `UpdateProfileJobRequest$OutputLocation` is required).
    output_location: Value,
    /// The members this update carries beyond `OutputLocation` and `RoleArn`.
    asked: Value,
    /// The members `DescribeJob` must report for the updated job.
    reported: Value,
    /// The members the CREATED job reported that the updated job must no longer report,
    /// because the update carried none of them.
    cleared: &'static [&'static str],
}

/// `UpdateProfileJob` "modifies the definition of an existing profile job" — a PUT that
/// carries that whole definition (`smithy_query(query="operation",
/// operation="UpdateProfileJob")`), so every definition member is REPLACED by what the
/// request carries, a member it omits is cleared, the members that are not in its input
/// keep their values, and the job's last-modified pair records the change.
///
/// The table spans what the update generalises over: the location it writes to (including
/// another account's bucket), the role, the capacity/retries/timeout it runs with, the
/// sample it profiles (each value of the modelled `SampleMode`, and a half left out whose
/// default is "CUSTOM_ROWS for the mode parameter and 20,000 for the size parameter" —
/// `smithy_query(query="shape", shape="JobSample")`), and an update that carries only the
/// members the model makes required.
#[tokio::test]
async fn an_update_of_a_profile_job_replaces_its_definition_and_keeps_the_rest() {
    use service_com_amazonaws_databrew_awsgluedatabrew::state::{
        DEFAULT_JOB_SAMPLE_SIZE, DEFAULT_MAX_CAPACITY,
    };

    let account = ::engine::emulator_account_id().to_string();
    let cases = [
        ProfileJobUpdateCase {
            case: "every member of the definition replaced",
            name: "profile update one",
            output_location: json!({"Bucket": "brew-bucket", "Key": "profile-v2/"}),
            asked: json!({
                "MaxCapacity": 7,
                "MaxRetries": 3,
                "Timeout": 20,
                "LogSubscription": "ENABLE",
                "EncryptionMode": "SSE-KMS",
                "EncryptionKeyArn": "arn:aws:kms:us-east-1:000000000000:key/brew-key",
                "JobSample": {"Mode": "FULL_DATASET"},
                "Configuration": {"ProfileColumns": [{"Name": "total"}]},
                "ValidationConfigurations": [{
                    "RulesetArn": "arn:aws:databrew:us-east-1:000000000000:ruleset/checks",
                    "ValidationMode": "CHECK_ALL",
                }],
            }),
            reported: json!({
                "MaxCapacity": 7,
                "MaxRetries": 3,
                "Timeout": 20,
                "LogSubscription": "ENABLE",
                "EncryptionMode": "SSE-KMS",
                "EncryptionKeyArn": "arn:aws:kms:us-east-1:000000000000:key/brew-key",
                "JobSample": {"Mode": "FULL_DATASET"},
                "ProfileConfiguration": {"ProfileColumns": [{"Name": "total"}]},
                "ValidationConfigurations": [{
                    "RulesetArn": "arn:aws:databrew:us-east-1:000000000000:ruleset/checks",
                    "ValidationMode": "CHECK_ALL",
                }],
                "Outputs": profile_output("profile-v2/", &account),
            }),
            cleared: &[],
        },
        ProfileJobUpdateCase {
            case: "only the members the model makes required carried",
            name: "profile.update-two",
            output_location: json!({"Bucket": "brew-bucket", "Key": "profile-v3/"}),
            asked: json!({}),
            reported: json!({
                "MaxCapacity": DEFAULT_MAX_CAPACITY,
                "MaxRetries": 0,
                "Timeout": 0,
                "JobSample": {"Mode": "CUSTOM_ROWS", "Size": DEFAULT_JOB_SAMPLE_SIZE},
                "Outputs": profile_output("profile-v3/", &account),
            }),
            cleared: &[
                "LogSubscription",
                "EncryptionMode",
                "ProfileConfiguration",
                "ValidationConfigurations",
            ],
        },
        ProfileJobUpdateCase {
            case: "only the sampling mode named",
            name: "profile-update-three",
            output_location: json!({"Bucket": "brew-bucket", "Key": "profile-v4/"}),
            asked: json!({"JobSample": {"Mode": "CUSTOM_ROWS"}, "Timeout": 45}),
            reported: json!({
                "JobSample": {"Mode": "CUSTOM_ROWS", "Size": DEFAULT_JOB_SAMPLE_SIZE},
                "Timeout": 45,
                "Outputs": profile_output("profile-v4/", &account),
            }),
            cleared: &["ProfileConfiguration"],
        },
        ProfileJobUpdateCase {
            case: "another account owns the destination bucket",
            name: "profile-update-four",
            output_location: json!({
                "Bucket": "brew-bucket",
                "Key": "profiles/deep/",
                "BucketOwner": "111122223333",
            }),
            asked: json!({"JobSample": {"Size": 750}}),
            reported: json!({
                "JobSample": {"Mode": "CUSTOM_ROWS", "Size": 750},
                "Outputs": profile_output("profiles/deep/", "111122223333"),
            }),
            cleared: &[],
        },
    ];

    let emulator = Emulator::new();
    assert_eq!(
        create_dataset(&emulator, PROFILE_DATASET, s3_input("in/data.csv"))
            .await
            .status,
        200,
        "the dataset the profile jobs act upon must be created"
    );

    for case in &cases {
        let label_of_case = case.case;
        let name = case.name;
        assert_eq!(
            emulator
                .call("POST", "/profileJobs", Some(profile_job_to_update(name)))
                .await
                .status,
            200,
            "case {label_of_case:?}: the profile job the update modifies must be created"
        );
        let job_uri = format!("/jobs/{}", label(name));
        let before = emulator.call("GET", &job_uri, None).await;
        for member in case.cleared {
            assert!(
                !before.is_absent(member),
                "case {label_of_case:?}: the created job must report {member} before the update, \
                 got {:?}",
                before.body
            );
        }

        let mut body = json!({
            "OutputLocation": case.output_location,
            "RoleArn": UPDATED_ROLE_ARN,
        });
        for (member, value) in case.asked.as_object().expect("the asked members are an object") {
            body[member] = value.clone();
        }
        let updated = emulator
            .call("PUT", &format!("/profileJobs/{}", label(name)), Some(body))
            .await;
        assert_eq!(
            updated.status, 200,
            "case {label_of_case:?}: expected UpdateProfileJob to answer 200, got {} {:?}",
            updated.status, updated.body
        );
        assert_eq!(
            updated.text("Name"),
            name,
            "case {label_of_case:?}: UpdateProfileJob must echo the job it modified, got {:?}",
            updated.body
        );

        let after = emulator.call("GET", &job_uri, None).await;
        assert_eq!(
            after.status, 200,
            "case {label_of_case:?}: expected DescribeJob to answer 200, got {} {:?}",
            after.status, after.body
        );
        for (member, expected) in case
            .reported
            .as_object()
            .expect("the reported members are an object")
        {
            assert_eq!(
                &after.body[member], expected,
                "case {label_of_case:?}: expected {member} {expected:?} after the update, got {:?}",
                after.body[member]
            );
        }
        for member in case.cleared {
            assert!(
                after.is_absent(member),
                "case {label_of_case:?}: an update that carried no {member} must clear it, got {:?}",
                after.body[member]
            );
        }
        // The role the job runs as is the one the update named.
        assert_eq!(
            after.text("RoleArn"),
            UPDATED_ROLE_ARN,
            "case {label_of_case:?}: expected the updated RoleArn, got {:?}",
            after.body["RoleArn"]
        );
        // The members an update does not carry are not an update's to change.
        for member in ["Name", "Type", "DatasetName", "ResourceArn", "CreateDate", "CreatedBy", "Tags"] {
            assert_eq!(
                after.member(member),
                before.member(member),
                "case {label_of_case:?}: {member} must not change across an update, got {:?}",
                after.body[member]
            );
        }
        assert_eq!(
            after.text("Type"),
            "PROFILE",
            "case {label_of_case:?}: the updated job is still a profile job, got {:?}",
            after.body
        );
        // The modification is recorded: a job nothing had modified reported no
        // last-modified pair, and the updated job reports both halves of it.
        assert!(
            before.is_absent("LastModifiedDate"),
            "case {label_of_case:?}: a created job reports no LastModifiedDate, got {:?}",
            before.body["LastModifiedDate"]
        );
        assert!(
            after.body["LastModifiedDate"].as_f64().unwrap_or_default() > 0.0,
            "case {label_of_case:?}: expected a LastModifiedDate after the update, got {:?}",
            after.body["LastModifiedDate"]
        );
        assert_eq!(
            after.text("LastModifiedBy"),
            CALLER_PRINCIPAL,
            "case {label_of_case:?}: expected the caller as LastModifiedBy, got {:?}",
            after.body["LastModifiedBy"]
        );
    }
}

/// An update that resolves no PROFILE job of the account modifies nothing and says so with
/// the sentence every job lookup of this service states: the operation modifies "an
/// existing profile job" addressed as `PUT /profileJobs/{Name}`
/// (`smithy_query(query="operation", operation="UpdateProfileJob")`), so a name holding no
/// profile job — none at all, or a job of the other type — resolves nothing here.
#[tokio::test]
async fn an_update_of_a_profile_job_that_resolves_nothing_writes_nothing() {
    let emulator = Emulator::new();
    assert_eq!(
        create_dataset(&emulator, PROFILE_DATASET, s3_input("in/data.csv"))
            .await
            .status,
        200,
        "the dataset the jobs act upon must be created"
    );
    assert_eq!(
        emulator
            .call(
                "POST",
                "/recipeJobs",
                Some(json!({
                    "Name": "recipe-held-name",
                    "RoleArn": ROLE_ARN,
                    "DatasetName": PROFILE_DATASET,
                    "Outputs": job_outputs("out/"),
                })),
            )
            .await
            .status,
        200,
        "the recipe job the update must not modify has to be created"
    );

    let update = json!({
        "OutputLocation": {"Bucket": "brew-bucket", "Key": "profile-v2/"},
        "RoleArn": UPDATED_ROLE_ARN,
        "Timeout": 30,
    });
    for (case, name) in [
        ("a name no job holds", "absent-profile-job"),
        ("a name a RECIPE job holds", "recipe-held-name"),
    ] {
        let refused = emulator
            .call(
                "PUT",
                &format!("/profileJobs/{}", label(name)),
                Some(update.clone()),
            )
            .await;
        assert_eq!(
            refused.status, 404,
            "case {case:?}: expected 404, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_type.as_deref(),
            Some("ResourceNotFoundException"),
            "case {case:?}: expected ResourceNotFoundException, got {:?}",
            refused.error_type
        );
        assert_eq!(
            refused.error_message(),
            format!("Job {name} wasn't found."),
            "case {case:?}: unexpected message, got {:?}",
            refused.body
        );
    }

    // The refusal wrote nothing: no job was minted under the absent name, and the recipe
    // job still reports the definition its own create stored.
    let absent = emulator.call("GET", "/jobs/absent-profile-job", None).await;
    assert_eq!(
        absent.status, 404,
        "case \"a name no job holds\": a refused update must mint no job, got {} {:?}",
        absent.status, absent.body
    );
    let held = emulator.call("GET", "/jobs/recipe-held-name", None).await;
    assert_eq!(
        held.text("Type"),
        "RECIPE",
        "case \"a name a RECIPE job holds\": the job type must not change, got {:?}",
        held.body
    );
    assert_eq!(
        held.text("RoleArn"),
        ROLE_ARN,
        "case \"a name a RECIPE job holds\": the refused update must not replace the role, got {:?}",
        held.body["RoleArn"]
    );
    assert_eq!(
        held.body["Outputs"][0]["Location"]["Key"],
        json!("out/"),
        "case \"a name a RECIPE job holds\": the refused update must not replace the outputs, got \
         {:?}",
        held.body["Outputs"]
    );
    assert!(
        held.is_absent("LastModifiedDate"),
        "case \"a name a RECIPE job holds\": a refused update modifies nothing, got {:?}",
        held.body["LastModifiedDate"]
    );
}

/// The names `ListJobs` reports for `query`, walking every page of at most `page_size`
/// jobs. The walk follows the token the service minted rather than assuming one page.
async fn listed_job_names(emulator: &Emulator, query: &str, page_size: i32) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut uri = format!("/jobs?maxResults={page_size}{query}");
        if let Some(value) = &token {
            uri.push_str(&format!("&nextToken={value}"));
        }
        let page = emulator.call("GET", &uri, None).await;
        assert_eq!(
            page.status, 200,
            "case {query:?}: expected ListJobs to answer 200, got {} {:?}",
            page.status, page.body
        );
        let jobs = page.body["Jobs"].as_array().cloned().unwrap_or_default();
        assert!(
            jobs.len() <= page_size as usize,
            "case {query:?}: a page must hold at most the {page_size} jobs asked for, got {:?}",
            page.body["Jobs"]
        );
        names.extend(
            jobs.iter()
                .map(|job| job["Name"].as_str().unwrap_or_default().to_string()),
        );
        match page.body.get("NextToken").and_then(Value::as_str) {
            Some(next) => token = Some(next.to_string()),
            None => break,
        }
        assert!(
            names.len() <= 16,
            "case {query:?}: the paging walk must terminate, collected {names:?}"
        );
    }
    names
}

/// `ListJobs` "lists all of the DataBrew jobs that are defined" in name order, one
/// modelled page at a time, and NARROWS what it reports to the dataset or the project the
/// request names: naming a dataset "indicates to return only those jobs that act on the
/// specified dataset" and naming a project "only those jobs that are associated with the
/// specified project" (`smithy_query(query="operation", operation="ListJobs")`). A recipe
/// job and a profile job share one name space, so one listing reports both.
///
/// The table spans what the listing generalises over: which parameters narrow it, a
/// parameter nothing matches, and the page size — walked at the smallest page as well as
/// at the default, so a page is proved full of MATCHING jobs rather than thinned by the
/// jobs it skipped.
#[tokio::test]
async fn list_jobs_pages_the_jobs_the_request_narrows_to() {
    let emulator = Emulator::new();
    for dataset in ["ds-one", "ds-two"] {
        assert_eq!(
            create_dataset(&emulator, dataset, s3_input("in/data.csv"))
                .await
                .status,
            200,
            "the dataset {dataset} the jobs act upon must be created"
        );
    }
    let (project_dataset, project_recipe) = seed_dataset_and_recipe(&emulator, "listed").await;
    assert_eq!(
        create_project(
            &emulator,
            json!({
                "Name": "proj-one",
                "DatasetName": project_dataset,
                "RecipeName": project_recipe,
                "RoleArn": ROLE_ARN,
            }),
        )
        .await
        .status,
        200,
        "the project a job is created against must be created"
    );

    // Four jobs, created out of name order so the listing's own order is what is asserted:
    // two profile jobs, a recipe job over a dataset, and a recipe job over the project.
    for (uri, body) in [
        (
            "/recipeJobs",
            json!({
                "Name": "job-d-project",
                "RoleArn": ROLE_ARN,
                "ProjectName": "proj-one",
                "Outputs": job_outputs("out/d/"),
            }),
        ),
        (
            "/profileJobs",
            json!({
                "Name": "job-a-profile",
                "DatasetName": "ds-one",
                "RoleArn": ROLE_ARN,
                "OutputLocation": {"Bucket": "brew-bucket", "Key": "profile/a/"},
                "Tags": {"owner": "analytics"},
            }),
        ),
        (
            "/recipeJobs",
            json!({
                "Name": "job-b-recipe",
                "RoleArn": ROLE_ARN,
                "DatasetName": "ds-one",
                "Outputs": job_outputs("out/b/"),
            }),
        ),
        (
            "/profileJobs",
            json!({
                "Name": "job-c-profile",
                "DatasetName": "ds-two",
                "RoleArn": ROLE_ARN,
                "OutputLocation": {"Bucket": "brew-bucket", "Key": "profile/c/"},
            }),
        ),
    ] {
        let created = emulator.call("POST", uri, Some(body.clone())).await;
        assert_eq!(
            created.status, 200,
            "the job {:?} must be created, got {} {:?}",
            body["Name"], created.status, created.body
        );
    }

    let every_job = vec![
        "job-a-profile".to_string(),
        "job-b-recipe".to_string(),
        "job-c-profile".to_string(),
        "job-d-project".to_string(),
    ];
    let cases: [(&str, &str, Vec<String>); 6] = [
        ("every job of the account", "", every_job.clone()),
        (
            "narrowed to a dataset two jobs act on",
            "&datasetName=ds-one",
            vec!["job-a-profile".to_string(), "job-b-recipe".to_string()],
        ),
        (
            "narrowed to a dataset one job acts on",
            "&datasetName=ds-two",
            vec!["job-c-profile".to_string()],
        ),
        (
            "narrowed to the project a job belongs to",
            "&projectName=proj-one",
            vec!["job-d-project".to_string()],
        ),
        (
            "narrowed by both parameters, which no job matches at once",
            "&datasetName=ds-one&projectName=proj-one",
            Vec::new(),
        ),
        (
            "narrowed to a dataset no job acts on",
            "&datasetName=ds-absent",
            Vec::new(),
        ),
    ];

    for (case, query, expected) in &cases {
        // The modelled page size range is 1..100 (`ListJobsRequest$MaxResults`), so each
        // narrowing is walked at both published bounds.
        for page_size in [1, 100] {
            let listed = listed_job_names(&emulator, query, page_size).await;
            assert_eq!(
                &listed, expected,
                "case {case:?} at maxResults={page_size}: expected {expected:?}, got {listed:?}"
            );
        }
    }

    // A listing that fits in one page hands out no token to resume from.
    let whole = emulator.call("GET", "/jobs", None).await;
    assert!(
        whole.is_absent("NextToken"),
        "case \"one page holds every job\": expected no NextToken, got {:?}",
        whole.body["NextToken"]
    );
    assert_eq!(
        whole
            .body["Jobs"]
            .as_array()
            .map(|jobs| jobs.len())
            .unwrap_or_default(),
        every_job.len(),
        "case \"one page holds every job\": expected every job, got {:?}",
        whole.body["Jobs"]
    );

    // A job read out of the listing says what a read of it BY NAME says, plus the account
    // that owns it (model: `Job$AccountId`).
    let described = emulator.call("GET", "/jobs/job-a-profile", None).await;
    let listed_job = whole.body["Jobs"][0].clone();
    for member in [
        "Name",
        "Type",
        "DatasetName",
        "RoleArn",
        "ResourceArn",
        "Outputs",
        "MaxCapacity",
        "MaxRetries",
        "Timeout",
        "CreateDate",
        "CreatedBy",
        "JobSample",
        "Tags",
    ] {
        assert_eq!(
            listed_job.get(member).cloned().unwrap_or(Value::Null),
            described.member(member),
            "case \"a listed job reads like the job itself\": {member} diverges, listed {:?}",
            listed_job.get(member)
        );
    }
    assert_eq!(
        listed_job["AccountId"],
        json!(::engine::emulator_account_id().to_string()),
        "case \"a listed job reads like the job itself\": expected the owning account, got {:?}",
        listed_job["AccountId"]
    );

    // A token this service did not mint names no page to resume from.
    let refused = emulator.call("GET", "/jobs?nextToken=not-a-token", None).await;
    assert_eq!(
        refused.status, 400,
        "case \"a token this service did not mint\": expected 400, got {} {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_type.as_deref(),
        Some("ValidationException"),
        "case \"a token this service did not mint\": expected ValidationException, got {:?}",
        refused.error_type
    );
}
