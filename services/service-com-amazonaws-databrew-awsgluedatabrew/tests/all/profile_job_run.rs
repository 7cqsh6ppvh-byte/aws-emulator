// SPDX-License-Identifier: CC0-1.0

//! What a RUN of a PROFILE job does, and what admits a run at all.
//!
//! Driven end to end with the emulator's own Amazon S3 and IAM mounted beside this service
//! on one engine — what `core/router` assembles — so every case stages the dataset's object
//! with `PutObject`, runs the job, and reads the profile back out of the service that owns
//! objects.
//!
//! RULE ONE: a profile job "analyzes a dataset, to determine its size, data types, data
//! distribution, and more" (model: `Job$Type`), so a run of one COMPUTES the dataset's
//! profile from the rows it read and writes it as one JSON document under the job's
//! `OutputLocation`, reaching `SUCCEEDED` with that written object as the run's output.
//! Every statistic in the document is a function of those rows: how many were sampled, how
//! many of them repeat, and per column its name, its type, how many rows hold no value for
//! it, how many different values it holds, how many of them only one row carries, and —
//! for a numeric column — the smallest, the largest and the sum of its values.
//!
//! RULE TWO: the rows the profile is computed over are the ones the job's `JobSample`
//! names — "FULL_DATASET - the profile job is run on the entire dataset. CUSTOM_ROWS - the
//! profile job is run on the number of rows specified in the `Size` parameter" (model:
//! `JobSample$Mode`).
//!
//! RULE THREE: every `RunId` `StartJobRun` mints is the fixed prefix `db_` followed by 64
//! lowercase hexadecimal characters, opaque: it is neither a counter nor derived from the
//! job, and each run of the emulator gets its own.
//!
//! RULE FOUR: a job runs at most ONE run at a time — a `StartJobRun` while the job's run is
//! in a non-terminal state is refused HTTP 409 `ConflictException`, creates no run, and the
//! same call is accepted again, minting a new id, once that run is terminal.
//!
//! RULE FIVE: "a job that attempts to run longer than this timeout period ends with a
//! status of `TIMEOUT`" (model: `CreateProfileJobRequest$Timeout`, in minutes, where the
//! wire default of 0 is no value given): a job whose `Timeout` is shorter than a run takes
//! ends `TIMEOUT`, having consumed the period it was given and written nothing, while a job
//! given a period a run fits inside reaches its work's outcome.
//!
//! RULE SIX: `StopJobRun` stops a particular run — a run still in flight is moved to
//! `STOPPING` and reaches `STOPPED`, while the stop of a run that has already finished
//! changes nothing and still answers the run id it addressed.
//!
//! The tables span what each rule generalises over: the dataset's format (CSV and JSON),
//! the types its columns hold (whole numbers, fractional numbers, text, a column with no
//! value at all), whether rows repeat, how many rows there are (none, one, several), the
//! sample the job names, the prefix the output is addressed by (a bare one, a nested one,
//! none), and the timeout the job carries.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::databrew_harness::{poll_until_terminal, Emulator, Reply, ROLE_ARN};

/// The bucket every case stages its dataset object in and writes its profile to.
const BUCKET: &str = "brew-profiles";

/// One `CreateProfileJob` + `StartJobRun` case: the dataset object the run reads, and the
/// profile document the run must write for it.
struct ProfileCase {
    case: &'static str,
    /// The object's key, whose extension is what a dataset naming no `Format` is read as.
    key: &'static str,
    /// The dataset's `Format`, or `None` to let the object's name say.
    format: Option<&'static str>,
    /// The object's own bytes.
    body: &'static str,
    /// The key prefix the job's `OutputLocation` names, or `""` for a location naming no
    /// key at all — `S3Location$Key` is optional, and is `len 1..` when it is given.
    prefix: &'static str,
    /// The `sampleSize`, `duplicateRowsCount` and `columns` the document must carry.
    expected: Value,
}

/// `CreateDataset` over a staged object.
async fn create_dataset(
    emulator: &Emulator,
    name: &str,
    key: &str,
    format: Option<&str>,
) -> Reply {
    let mut body = json!({
        "Name": name,
        "Input": {"S3InputDefinition": {"Bucket": BUCKET, "Key": key}},
    });
    if let Some(format) = format {
        body["Format"] = json!(format);
    }
    emulator.call("POST", "/datasets", Some(body)).await
}

/// `CreateProfileJob` writing its profile under `prefix`, with the members `asked` adds.
async fn create_profile_job(
    emulator: &Emulator,
    name: &str,
    dataset: &str,
    prefix: &str,
    asked: &Value,
) -> Reply {
    let mut body = json!({
        "Name": name,
        "DatasetName": dataset,
        "RoleArn": ROLE_ARN,
        "OutputLocation": {"Bucket": BUCKET},
    });
    if !prefix.is_empty() {
        body["OutputLocation"]["Key"] = json!(prefix);
    }
    for (member, value) in asked.as_object().expect("the asked members are an object") {
        body[member] = value.clone();
    }
    emulator.call("POST", "/profileJobs", Some(body)).await
}

/// `StartJobRun` on `job`, answering the reply so a case can read the minted id or the
/// refusal.
async fn start_job_run(emulator: &Emulator, job: &str) -> Reply {
    emulator
        .call("POST", &format!("/jobs/{job}/startJobRun"), None)
        .await
}

/// Start `job` and wait for the run it minted to reach a terminal state, answering the
/// `(RunId, DescribeJobRun)` pair.
async fn run_to_completion(emulator: &Emulator, job: &str) -> (String, Reply) {
    let started = start_job_run(emulator, job).await;
    assert_eq!(
        started.status, 200,
        "job {job:?}: expected StartJobRun to answer 200, got {} {:?}",
        started.status, started.body
    );
    let run_id = started.text("RunId");
    let settled = poll_until_terminal(emulator, &format!("/jobs/{job}/jobRun/{run_id}")).await;
    (run_id, settled)
}

/// The document the run wrote, read back out of Amazon S3 and decoded as the JSON it is.
async fn written_profile(emulator: &Emulator, key: &str) -> Value {
    let text = emulator
        .object_text(BUCKET, key)
        .await
        .unwrap_or_else(|| panic!("the profile object {key} must be readable"));
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("the profile object {key} must be JSON ({error}): {text}"))
}

/// The one output a terminal run reports, as the location the run wrote to.
fn reported_output(run: &Reply) -> Value {
    let outputs = run.member("Outputs");
    let outputs = outputs
        .as_array()
        .unwrap_or_else(|| panic!("a profile run reports its output, got {outputs:?}"));
    assert_eq!(
        outputs.len(),
        1,
        "a profile run writes ONE document, so it reports one output, got {outputs:?}"
    );
    outputs[0].clone()
}

/// RULE ONE: a profile run computes the dataset's profile from the rows it read and writes
/// it as one JSON document under the job's output location, which the run reports.
#[tokio::test]
async fn a_profile_run_writes_the_profile_its_dataset_rows_compute_to() {
    let cases = [
        ProfileCase {
            case: "whole numbers, text and a cell holding nothing",
            key: "in/people.csv",
            format: Some("CSV"),
            body: "name,status,size\nhalyard,Active,2\nboom,,7\ngaff,Active,2\n",
            prefix: "profiles/",
            expected: json!({
                "sampleSize": 3,
                "duplicateRowsCount": 0,
                "columns": [
                    {
                        "name": "name",
                        "type": "string",
                        "missingValuesCount": 0,
                        "distinctValuesCount": 3,
                        "uniqueValuesCount": 3,
                    },
                    {
                        "name": "status",
                        "type": "string",
                        "missingValuesCount": 1,
                        "distinctValuesCount": 1,
                        "uniqueValuesCount": 0,
                    },
                    {
                        "name": "size",
                        "type": "int",
                        "missingValuesCount": 0,
                        "distinctValuesCount": 2,
                        "uniqueValuesCount": 1,
                        "min": 2,
                        "max": 7,
                        "sum": 11,
                    },
                ],
            }),
        },
        ProfileCase {
            case: "a repeated row and a column holding fractional numbers",
            key: "in/prices.csv",
            format: Some("CSV"),
            body: "item,price\nrope,1.5\nrope,1.5\nchain,2\n",
            prefix: "nested/under/here/",
            expected: json!({
                "sampleSize": 3,
                "duplicateRowsCount": 1,
                "columns": [
                    {
                        "name": "item",
                        "type": "string",
                        "missingValuesCount": 0,
                        "distinctValuesCount": 2,
                        "uniqueValuesCount": 1,
                    },
                    {
                        "name": "price",
                        "type": "double",
                        "missingValuesCount": 0,
                        "distinctValuesCount": 2,
                        "uniqueValuesCount": 1,
                        "min": 1.5,
                        "max": 2.0,
                        "sum": 5.0,
                    },
                ],
            }),
        },
        ProfileCase {
            case: "a JSON dataset one of whose records omits a member",
            key: "in/records.json",
            format: None,
            body: "{\"id\": 1, \"tag\": \"a\"}\n{\"id\": 2}\n",
            prefix: "",
            expected: json!({
                "sampleSize": 2,
                "duplicateRowsCount": 0,
                "columns": [
                    {
                        "name": "id",
                        "type": "int",
                        "missingValuesCount": 0,
                        "distinctValuesCount": 2,
                        "uniqueValuesCount": 2,
                        "min": 1,
                        "max": 2,
                        "sum": 3,
                    },
                    {
                        "name": "tag",
                        "type": "string",
                        "missingValuesCount": 1,
                        "distinctValuesCount": 1,
                        "uniqueValuesCount": 1,
                    },
                ],
            }),
        },
        ProfileCase {
            case: "a column no row holds a value for",
            key: "in/sparse.csv",
            format: Some("CSV"),
            body: "a,b\n1,\n2,\n",
            prefix: "sparse/",
            expected: json!({
                "sampleSize": 2,
                "duplicateRowsCount": 0,
                "columns": [
                    {
                        "name": "a",
                        "type": "int",
                        "missingValuesCount": 0,
                        "distinctValuesCount": 2,
                        "uniqueValuesCount": 2,
                        "min": 1,
                        "max": 2,
                        "sum": 3,
                    },
                    {
                        "name": "b",
                        "type": "string",
                        "missingValuesCount": 2,
                        "distinctValuesCount": 0,
                        "uniqueValuesCount": 0,
                    },
                ],
            }),
        },
        ProfileCase {
            case: "a dataset holding a header and no row at all",
            key: "in/empty.csv",
            format: Some("CSV"),
            body: "a,b\n",
            prefix: "empty/",
            expected: json!({
                "sampleSize": 0,
                "duplicateRowsCount": 0,
                "columns": [
                    {
                        "name": "a",
                        "type": "string",
                        "missingValuesCount": 0,
                        "distinctValuesCount": 0,
                        "uniqueValuesCount": 0,
                    },
                    {
                        "name": "b",
                        "type": "string",
                        "missingValuesCount": 0,
                        "distinctValuesCount": 0,
                        "uniqueValuesCount": 0,
                    },
                ],
            }),
        },
    ];

    for (nth, case) in cases.iter().enumerate() {
        let label_of_case = case.case;
        let emulator = Emulator::with_object_store_and_iam();
        emulator.given_bucket(BUCKET).await;
        emulator.given_object(BUCKET, case.key, case.body).await;

        let dataset = format!("profiled-ds-{nth}");
        let job = format!("profiled-job-{nth}");
        assert_eq!(
            create_dataset(&emulator, &dataset, case.key, case.format)
                .await
                .status,
            200,
            "case {label_of_case:?}: the dataset must be created"
        );
        let created = create_profile_job(
            &emulator,
            &job,
            &dataset,
            case.prefix,
            // The whole dataset is profiled, so the sample does not narrow these rows;
            // what a sample narrows is the next case's subject.
            &json!({"JobSample": {"Mode": "FULL_DATASET"}}),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {label_of_case:?}: expected CreateProfileJob to answer 200, got {} {:?}",
            created.status, created.body
        );

        let (run_id, settled) = run_to_completion(&emulator, &job).await;
        assert_eq!(
            settled.text("State"),
            "SUCCEEDED",
            "case {label_of_case:?}: expected SUCCEEDED, got {:?}",
            settled.body
        );
        assert!(
            settled.is_absent("ErrorMessage"),
            "case {label_of_case:?}: a run that profiled its dataset reports no ErrorMessage, \
             got {:?}",
            settled.body["ErrorMessage"]
        );

        // The success is BACKED: the run reports the object it wrote, under the job's own
        // output prefix, and that object is the profile document.
        let output = reported_output(&settled);
        let written_key = output["Location"]["Key"].as_str().unwrap_or_default();
        assert!(
            written_key.starts_with(case.prefix) && written_key.ends_with(".json"),
            "case {label_of_case:?}: expected the written key under {:?} and ending .json, \
             got {written_key:?}",
            case.prefix
        );
        assert_eq!(
            output["Location"]["Bucket"],
            json!(BUCKET),
            "case {label_of_case:?}: expected the output in the job's bucket, got {output:?}"
        );
        let listed = emulator.keys_under(BUCKET, case.prefix).await;
        if case.prefix.is_empty() {
            // A location naming no key writes at the bucket's root, so the listing carries
            // the dataset's own object too: what this case asserts is that the profile is
            // among them, under no prefix at all.
            assert!(
                listed.contains(&written_key.to_string()) && !written_key.contains('/'),
                "case {label_of_case:?}: expected the profile at the bucket's root, \
                 got {written_key:?} among {listed:?}"
            );
        } else {
            assert_eq!(
                listed,
                vec![written_key.to_string()],
                "case {label_of_case:?}: the output prefix must hold exactly the reported object"
            );
        }

        let document = written_profile(&emulator, written_key).await;
        assert_eq!(
            document["jobName"],
            json!(job),
            "case {label_of_case:?}: the profile must name the job that computed it, \
             got {document:?}"
        );
        assert_eq!(
            document["jobRunId"],
            json!(run_id),
            "case {label_of_case:?}: the profile must name the run that computed it, \
             got {document:?}"
        );
        for (member, expected) in case
            .expected
            .as_object()
            .expect("the expected members are an object")
        {
            assert_eq!(
                &document[member], expected,
                "case {label_of_case:?}: expected {member} {expected:?}, got {:?}",
                document[member]
            );
        }
    }
}

/// RULE TWO: the rows a profile is computed over are the ones the job's `JobSample` names,
/// so the sample decides `sampleSize` and every statistic computed from those rows.
#[tokio::test]
async fn a_profile_run_profiles_only_the_rows_its_job_sample_names() {
    /// Four rows, so a sample of two is neither all of them nor one.
    const INPUT: &str = "size\n1\n2\n3\n4\n";

    // (case, the JobSample the job is created with, the rows sampled, their sum)
    let cases = [
        ("the whole dataset", json!({"Mode": "FULL_DATASET"}), 4, 10),
        (
            "a row count smaller than the dataset",
            json!({"Mode": "CUSTOM_ROWS", "Size": 2}),
            2,
            3,
        ),
        (
            "a row count larger than the dataset",
            json!({"Mode": "CUSTOM_ROWS", "Size": 500}),
            4,
            10,
        ),
        (
            "a row count of one",
            json!({"Mode": "CUSTOM_ROWS", "Size": 1}),
            1,
            1,
        ),
    ];

    for (nth, (case, sample, sampled, sum)) in cases.iter().enumerate() {
        let emulator = Emulator::with_object_store_and_iam();
        emulator.given_bucket(BUCKET).await;
        emulator.given_object(BUCKET, "in/sizes.csv", INPUT).await;
        let dataset = format!("sampled-ds-{nth}");
        let job = format!("sampled-job-{nth}");
        assert_eq!(
            create_dataset(&emulator, &dataset, "in/sizes.csv", Some("CSV"))
                .await
                .status,
            200,
            "case {case:?}: the dataset must be created"
        );
        assert_eq!(
            create_profile_job(
                &emulator,
                &job,
                &dataset,
                "sampled/",
                &json!({"JobSample": sample}),
            )
            .await
            .status,
            200,
            "case {case:?}: the profile job must be created"
        );

        let (_, settled) = run_to_completion(&emulator, &job).await;
        assert_eq!(
            settled.text("State"),
            "SUCCEEDED",
            "case {case:?}: expected SUCCEEDED, got {:?}",
            settled.body
        );
        let output = reported_output(&settled);
        let key = output["Location"]["Key"].as_str().unwrap_or_default();
        let document = written_profile(&emulator, key).await;
        assert_eq!(
            document["sampleSize"],
            json!(sampled),
            "case {case:?}: expected {sampled} rows sampled, got {:?}",
            document["sampleSize"]
        );
        assert_eq!(
            document["columns"][0]["sum"],
            json!(sum),
            "case {case:?}: expected the sum over the sampled rows to be {sum}, got {:?}",
            document["columns"][0]
        );
    }
}

/// RULE ONE, over SUCCESSIVE runs: each run of a profile job writes a profile of its own,
/// and a job whose output location is replaced writes the next profile under the new
/// prefix only.
#[tokio::test]
async fn each_run_of_a_profile_job_leaves_its_own_profile_under_the_jobs_output_location() {
    let emulator = Emulator::with_object_store_and_iam();
    emulator.given_bucket(BUCKET).await;
    emulator
        .given_object(BUCKET, "in/two.csv", "size\n1\n2\n")
        .await;
    assert_eq!(
        create_dataset(&emulator, "rerun-ds", "in/two.csv", Some("CSV"))
            .await
            .status,
        200,
        "the dataset must be created"
    );
    assert_eq!(
        create_profile_job(&emulator, "rerun-job", "rerun-ds", "first/", &json!({}))
            .await
            .status,
        200,
        "the profile job must be created"
    );

    let mut keys = Vec::new();
    for case in ["the first run", "a second run of the same job"] {
        let (run_id, settled) = run_to_completion(&emulator, "rerun-job").await;
        assert_eq!(
            settled.text("State"),
            "SUCCEEDED",
            "case {case:?}: expected SUCCEEDED, got {:?}",
            settled.body
        );
        let output = reported_output(&settled);
        let key = output["Location"]["Key"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let document = written_profile(&emulator, &key).await;
        assert_eq!(
            document["jobRunId"],
            json!(run_id),
            "case {case:?}: each profile must name the run that wrote it, got {document:?}"
        );
        keys.push(key);
    }
    assert_eq!(
        keys.iter().collect::<BTreeSet<_>>().len(),
        2,
        "two runs must leave two profiles, got {keys:?}"
    );
    let under_first = emulator.keys_under(BUCKET, "first/").await;
    assert_eq!(
        under_first.len(),
        2,
        "the output prefix must hold one profile per run, got {under_first:?}"
    );

    // The job's output location is the one its NEXT run writes to: an update that moves it
    // moves what the run writes, and leaves what the earlier runs wrote where it is.
    let moved = emulator
        .call(
            "PUT",
            "/profileJobs/rerun-job",
            Some(json!({
                "RoleArn": ROLE_ARN,
                "OutputLocation": {"Bucket": BUCKET, "Key": "moved/"},
            })),
        )
        .await;
    assert_eq!(
        moved.status, 200,
        "expected UpdateProfileJob to answer 200, got {} {:?}",
        moved.status, moved.body
    );
    let (_, settled) = run_to_completion(&emulator, "rerun-job").await;
    assert_eq!(
        settled.text("State"),
        "SUCCEEDED",
        "case \"a run after the output location moved\": expected SUCCEEDED, got {:?}",
        settled.body
    );
    let under_moved = emulator.keys_under(BUCKET, "moved/").await;
    assert_eq!(
        under_moved.len(),
        1,
        "the moved output prefix must hold the profile of the run after the update, \
         got {under_moved:?}"
    );
    assert_eq!(
        emulator.keys_under(BUCKET, "first/").await.len(),
        2,
        "the earlier runs' profiles must stay where they were written"
    );
}

/// RULE THREE: every minted `RunId` is `db_` and 64 lowercase hexadecimal characters,
/// opaque and distinct — and an id of that form that was never minted resolves nothing.
#[tokio::test]
async fn every_minted_run_id_is_the_opaque_form_a_databrew_run_id_has() {
    /// How many characters the variable part of a run id carries.
    const HEX_WIDTH: usize = 64;

    let emulator = Emulator::with_object_store_and_iam();
    emulator.given_bucket(BUCKET).await;
    emulator
        .given_object(BUCKET, "in/ids.csv", "size\n1\n")
        .await;
    assert_eq!(
        create_dataset(&emulator, "ids-ds", "in/ids.csv", Some("CSV"))
            .await
            .status,
        200,
        "the dataset must be created"
    );
    // Two jobs, so the ids of one job's runs cannot be told from another's either.
    for job in ["ids-job-one", "ids-job-two"] {
        assert_eq!(
            create_profile_job(&emulator, job, "ids-ds", "ids/", &json!({}))
                .await
                .status,
            200,
            "the profile job {job} must be created"
        );
    }

    let mut minted: Vec<String> = Vec::new();
    for case in ["first run", "second run", "third run"] {
        for job in ["ids-job-one", "ids-job-two"] {
            let (run_id, _) = run_to_completion(&emulator, job).await;
            let variable = run_id.strip_prefix("db_").unwrap_or_default();
            assert_eq!(
                variable.len(),
                HEX_WIDTH,
                "case {case:?} of {job}: expected db_ and {HEX_WIDTH} characters, got {run_id:?}"
            );
            assert!(
                variable
                    .chars()
                    .all(|character| character.is_ascii_hexdigit()
                        && !character.is_ascii_uppercase()),
                "case {case:?} of {job}: expected lowercase hexadecimal, got {run_id:?}"
            );
            assert!(
                !variable.chars().all(|character| character.is_ascii_digit()),
                "case {case:?} of {job}: a run id is opaque, not a decimal counter, \
                 got {run_id:?}"
            );
            assert!(
                !minted.contains(&run_id),
                "case {case:?} of {job}: each run carries an id of its own, got {run_id:?} again"
            );
            minted.push(run_id);
        }
    }

    // An id OF THAT FORM that was never minted addresses no run: the form is what a client
    // codes against, and resolving it is still a lookup against what was started.
    let never_started = format!("db_{}", "a".repeat(HEX_WIDTH));
    let absent = emulator
        .call(
            "GET",
            &format!("/jobs/ids-job-one/jobRun/{never_started}"),
            None,
        )
        .await;
    assert_eq!(
        absent.status, 404,
        "case \"an id of the right form nothing minted\": expected 404, got {} {:?}",
        absent.status, absent.body
    );
    assert_eq!(
        absent.error_type.as_deref(),
        Some("ResourceNotFoundException"),
        "case \"an id of the right form nothing minted\": expected ResourceNotFoundException, \
         got {:?}",
        absent.error_type
    );
    assert!(
        absent.error_message().contains(&never_started),
        "case \"an id of the right form nothing minted\": the refusal must name the run id \
         asked for, got {:?}",
        absent.error_message()
    );
}

/// RULE FOUR: a job runs at most one run at a time, so a start while its run is in flight
/// is refused 409 and records nothing — whichever kind of job it is.
#[tokio::test]
async fn a_start_while_the_jobs_run_is_in_flight_is_refused() {
    let emulator = Emulator::with_object_store_and_iam();
    emulator.given_bucket(BUCKET).await;
    emulator
        .given_object(BUCKET, "in/one.csv", "name,size\nhalyard,2\n")
        .await;
    assert_eq!(
        create_dataset(&emulator, "busy-ds", "in/one.csv", Some("CSV"))
            .await
            .status,
        200,
        "the dataset must be created"
    );
    assert_eq!(
        create_profile_job(&emulator, "busy-profile-job", "busy-ds", "busy/", &json!({}))
            .await
            .status,
        200,
        "the profile job must be created"
    );
    // The rule is the JOB's, not a job type's, so a recipe job is a row of this table too.
    assert_eq!(
        emulator
            .call(
                "POST",
                "/recipeJobs",
                Some(json!({
                    "Name": "busy-recipe-job",
                    "DatasetName": "busy-ds",
                    "RoleArn": ROLE_ARN,
                    "Outputs": [{"Location": {"Bucket": BUCKET, "Key": "busy-out/"}}],
                })),
            )
            .await
            .status,
        200,
        "the recipe job must be created"
    );

    for job in ["busy-profile-job", "busy-recipe-job"] {
        // The job has a run IN FLIGHT: seeded rather than raced, so what is asserted is
        // the admission rule and not how fast the host finished the first run.
        let first_id = emulator.given_run_in_flight(job);

        let refused = start_job_run(&emulator, job).await;
        assert_eq!(
            refused.status, 409,
            "case {job:?}: expected 409 while the run is in flight, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_type.as_deref(),
            Some("ConflictException"),
            "case {job:?}: expected ConflictException, got {:?}",
            refused.error_type
        );
        assert_eq!(
            refused.error_message(),
            "Job is already running.",
            "case {job:?}: unexpected refusal message, got {:?}",
            refused.error_message()
        );

        // The refusal created nothing: the job still has the one run it had.
        let listed = emulator
            .call("GET", &format!("/jobs/{job}/jobRuns"), None)
            .await;
        assert_eq!(
            listed.body["JobRuns"]
                .as_array()
                .map(Vec::len)
                .unwrap_or_default(),
            1,
            "case {job:?}: a refused start must record no run, got {:?}",
            listed.body["JobRuns"]
        );

        // Once that run is terminal the same call is accepted again, under a NEW id. The
        // run in flight is ended by stopping it, which is what a caller has to do.
        let stopped = emulator
            .call(
                "POST",
                &format!("/jobs/{job}/jobRun/{first_id}/stopJobRun"),
                None,
            )
            .await;
        assert_eq!(
            stopped.status, 200,
            "case {job:?}: expected StopJobRun to answer 200, got {} {:?}",
            stopped.status, stopped.body
        );
        poll_until_terminal(&emulator, &format!("/jobs/{job}/jobRun/{first_id}")).await;
        let again = start_job_run(&emulator, job).await;
        assert_eq!(
            again.status, 200,
            "case {job:?}: a start after the run is terminal must be served, got {} {:?}",
            again.status, again.body
        );
        assert_ne!(
            again.text("RunId"),
            first_id,
            "case {job:?}: the accepted start must mint a new id, got {first_id:?} twice"
        );
        let listed = emulator
            .call("GET", &format!("/jobs/{job}/jobRuns"), None)
            .await;
        assert_eq!(
            listed.body["JobRuns"]
                .as_array()
                .map(Vec::len)
                .unwrap_or_default(),
            2,
            "case {job:?}: the accepted start must record its run, got {:?}",
            listed.body["JobRuns"]
        );
    }
}

/// RULE FIVE: a job whose `Timeout` is shorter than a run takes ends `TIMEOUT`, having
/// consumed the period it was given and written nothing; a job given a period a run fits
/// inside reaches its work's outcome and writes its profile.
#[tokio::test]
async fn a_run_that_outlasts_its_jobs_timeout_ends_timeout() {
    /// The seconds one minute of a job's `Timeout` is.
    const SECONDS_PER_MINUTE: f64 = 60.0;

    // (case, the Timeout the job is created with, the state its run must reach)
    let cases = [
        ("the shortest timeout a client can ask for", json!(1), "TIMEOUT"),
        ("no timeout asked for at all", json!(0), "SUCCEEDED"),
        ("a timeout longer than a run takes", json!(20), "SUCCEEDED"),
        ("a timeout of many hours", json!(2880), "SUCCEEDED"),
    ];

    for (nth, (case, timeout, expected)) in cases.iter().enumerate() {
        let emulator = Emulator::with_object_store_and_iam();
        emulator.given_bucket(BUCKET).await;
        emulator
            .given_object(BUCKET, "in/timeout.csv", "size\n1\n2\n")
            .await;
        let dataset = format!("timeout-ds-{nth}");
        let job = format!("timeout-job-{nth}");
        let prefix = format!("timeout-{nth}/");
        assert_eq!(
            create_dataset(&emulator, &dataset, "in/timeout.csv", Some("CSV"))
                .await
                .status,
            200,
            "case {case:?}: the dataset must be created"
        );
        assert_eq!(
            create_profile_job(
                &emulator,
                &job,
                &dataset,
                &prefix,
                &json!({"Timeout": timeout}),
            )
            .await
            .status,
            200,
            "case {case:?}: the profile job must be created"
        );

        let (_, settled) = run_to_completion(&emulator, &job).await;
        assert_eq!(
            settled.text("State"),
            *expected,
            "case {case:?}: expected {expected}, got {:?}",
            settled.body
        );

        let started_on = settled.body["StartedOn"].as_f64().unwrap_or_default();
        let completed_on = settled.body["CompletedOn"].as_f64().unwrap_or_default();
        assert!(
            completed_on >= started_on && started_on > 0.0,
            "case {case:?}: expected CompletedOn at or after StartedOn, \
             got {started_on} -> {completed_on}"
        );
        let allowed = timeout.as_f64().unwrap_or_default() * SECONDS_PER_MINUTE;
        if *expected == "TIMEOUT" {
            // The run consumed the period the job gave it: the timeout is the job's own
            // documented duration, so a run cut off by it reports that duration.
            assert!(
                completed_on - started_on >= allowed,
                "case {case:?}: a timed-out run must have consumed its whole {allowed}s \
                 timeout, got {}s",
                completed_on - started_on
            );
            assert!(
                settled.is_absent("ErrorMessage"),
                "case {case:?}: a timed-out run reports no ErrorMessage, got {:?}",
                settled.body["ErrorMessage"]
            );
            // Nothing was written: the work the timeout cut off produced no artifact.
            assert!(
                emulator.keys_under(BUCKET, &prefix).await.is_empty(),
                "case {case:?}: a timed-out run must have written nothing, got {:?}",
                emulator.keys_under(BUCKET, &prefix).await
            );
        } else {
            assert_eq!(
                emulator.keys_under(BUCKET, &prefix).await.len(),
                1,
                "case {case:?}: a run inside its timeout must have written its profile"
            );
        }
    }
}

/// RULE SIX: `StopJobRun` stops a particular run — the stop of a run still in flight is
/// reported as `STOPPING` and reaches `STOPPED`, while the stop of a finished run changes
/// nothing. A run neither the job nor the id resolves is refused 404.
#[tokio::test]
async fn stopping_a_run_stops_one_in_flight_and_leaves_a_finished_one_alone() {
    let emulator = Emulator::with_object_store_and_iam();
    emulator.given_bucket(BUCKET).await;
    emulator
        .given_object(BUCKET, "in/stop.csv", "size\n1\n2\n")
        .await;
    assert_eq!(
        create_dataset(&emulator, "stop-ds", "in/stop.csv", Some("CSV"))
            .await
            .status,
        200,
        "the dataset must be created"
    );
    assert_eq!(
        create_profile_job(&emulator, "stop-job", "stop-ds", "stopped/", &json!({}))
            .await
            .status,
        200,
        "the profile job must be created"
    );

    // Case 1: a run still in flight is stopped. The run is seeded rather than raced: a
    // run started over the wire finishes a fraction of a second later, and what this case
    // is about is the stop of a run that has NOT finished.
    let in_flight = emulator.given_run_in_flight("stop-job");
    let stopped = emulator
        .call(
            "POST",
            &format!("/jobs/stop-job/jobRun/{in_flight}/stopJobRun"),
            None,
        )
        .await;
    assert_eq!(
        stopped.status, 200,
        "case \"a run in flight\": expected StopJobRun to answer 200, got {} {:?}",
        stopped.status, stopped.body
    );
    assert_eq!(
        stopped.text("RunId"),
        in_flight,
        "case \"a run in flight\": StopJobRun must answer the run it stopped, got {:?}",
        stopped.body
    );
    let stopping = emulator
        .call(
            "GET",
            &format!("/jobs/stop-job/jobRun/{in_flight}"),
            None,
        )
        .await;
    assert_eq!(
        stopping.text("State"),
        "STOPPING",
        "case \"a run in flight\": a stopped run is reported stopping, got {:?}",
        stopping.body
    );
    let settled = poll_until_terminal(&emulator, &format!("/jobs/stop-job/jobRun/{in_flight}"))
        .await;
    assert_eq!(
        settled.text("State"),
        "STOPPED",
        "case \"a run in flight\": a stopped run reaches STOPPED, got {:?}",
        settled.body
    );
    assert!(
        settled.body["CompletedOn"].as_f64().unwrap_or_default() > 0.0,
        "case \"a run in flight\": a stopped run reports when it completed, got {:?}",
        settled.body["CompletedOn"]
    );

    // Case 2: the stop of a run that has already finished is a no-op.
    let (finished, before) = run_to_completion(&emulator, "stop-job").await;
    assert_eq!(
        before.text("State"),
        "SUCCEEDED",
        "case \"a finished run\": the run must have finished first, got {:?}",
        before.body
    );
    let stopped_again = emulator
        .call(
            "POST",
            &format!("/jobs/stop-job/jobRun/{finished}/stopJobRun"),
            None,
        )
        .await;
    assert_eq!(
        stopped_again.status, 200,
        "case \"a finished run\": expected StopJobRun to answer 200, got {} {:?}",
        stopped_again.status, stopped_again.body
    );
    let after = emulator
        .call("GET", &format!("/jobs/stop-job/jobRun/{finished}"), None)
        .await;
    for member in ["State", "CompletedOn", "ExecutionTime"] {
        assert_eq!(
            after.body[member], before.body[member],
            "case \"a finished run\": the stop must leave {member} as the run's work left it, \
             got {:?}",
            after.body[member]
        );
    }

    // Case 3: the pair has to resolve.
    let absent_run = emulator
        .call(
            "POST",
            &format!("/jobs/stop-job/jobRun/db_{}/stopJobRun", "b".repeat(64)),
            None,
        )
        .await;
    assert_eq!(
        absent_run.status, 404,
        "case \"an id nothing minted\": expected 404, got {} {:?}",
        absent_run.status, absent_run.body
    );
    let absent_job = emulator
        .call(
            "POST",
            &format!("/jobs/no-such-job/jobRun/{finished}/stopJobRun"),
            None,
        )
        .await;
    assert_eq!(
        absent_job.status, 404,
        "case \"a job nothing created\": expected 404, got {} {:?}",
        absent_job.status, absent_job.body
    );
    assert!(
        absent_job.error_message().contains("no-such-job"),
        "case \"a job nothing created\": the refusal must name the job asked for, got {:?}",
        absent_job.error_message()
    );
}
