// SPDX-License-Identifier: CC0-1.0

//! The `ResourceNotFoundException` message every DataBrew lookup miss answers with.
//!
//! The rule pinned here: the message is built FROM THE REQUEST — it names the kind of
//! resource the lookup addressed and the identifier the request carried for it
//! (`<Kind> <identifier> wasn't found.`), so two misses of two different resources
//! answer two different messages. The predicate belongs to the resource KIND: a
//! schedule's miss is stated in DataBrew's short form (`Schedule <Name> not found`),
//! which `tests/all/schedule_refusal_wording.rs` spans over the schedule operations. The sentence the model documents on the error shape
//! ("One or more resources can't be found.", `smithy_query(query="shape",
//! shape="ResourceNotFoundException")`) describes the error CLASS; it is not the
//! message a particular lookup answers with.
//!
//! A project's miss carries DataBrew's project sentence (`The project <Name> wasn't
//! found.`), which `tests/all/project_not_found_wording.rs` spans over the project
//! operations.
//!
//! A lookup that addresses a (recipe, VERSION) pair has DataBrew's own sentence for
//! that pair (`The recipe <Name> for version <RecipeVersion> wasn't found.`), which
//! `tests/all/recipe_version_resolution.rs` is where the version forms are spanned. A run
//! is addressed by the (job name, run id) pair the same way, and that lookup names the
//! identifier that did not resolve: the job when the job is missing, and the pair — both
//! halves — when an existing job minted no such run, which
//! [`a_job_run_miss_names_the_identifier_that_did_not_resolve`] spans.
//!
//! The table is two-dimensional: every operation that answers the error (across every
//! resource kind this service stores) crossed with the forms a DataBrew resource name
//! takes — one character, the modelled maximum length of that operation's name shape,
//! a name carrying a space, and a name whose characters a create would refuse but a
//! lookup still simply misses.
//! Status (404) and error code are asserted on every row too, so a message fix cannot
//! quietly change either.

use serde_json::{json, Value};

use crate::databrew_harness::{label, Emulator, Reply};

/// The `RoleArn` `CreateRecipeJob` requires; the role itself is not what these cases
/// are about.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/brew";

/// The job name the `CreateRecipeJob` row creates under. Every row of that case is
/// refused by the dataset lookup, so no job is ever stored and the name never
/// conflicts.
const PENDING_JOB: &str = "job-awaiting-its-dataset";

/// A run id of the shape this service mints, for the row that addresses a (job, run)
/// pair. No run is ever started in that row, so the id names no run.
const PROBE_RUN_ID: &str = "db_000000000000000000000001";

/// One request: its method, its URI and the body it carries.
type Request = (&'static str, String, Option<Value>);

/// One operation that answers `ResourceNotFoundException` for a resource it cannot
/// find, as a request built from the missing resource's name and the message that
/// lookup must answer with.
struct NotFoundCase {
    case: &'static str,
    request: fn(&str) -> Request,
    expected: fn(&str) -> String,
    /// The modelled maximum length of the name this case looks up, so the table's
    /// upper-bound row stays a lookup rather than a length violation (`smithy_query(
    /// query="shape", shape="DatasetName,JobName,RecipeName,ScheduleName")`:
    /// `JobName` is `len 1..240`, the other three `len 1..255`).
    name_max: usize,
}

/// The `Message` of a modelled DataBrew error, whichever casing the protocol put it on
/// the wire with.
fn error_message(reply: &Reply) -> String {
    reply
        .body
        .get("Message")
        .or_else(|| reply.body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Every operation whose miss of a named resource this service answers with the error,
/// with the method and URI the model binds it to (`smithy_query(query="digest")`).
fn not_found_cases() -> Vec<NotFoundCase> {
    vec![
        NotFoundCase {
            case: "DescribeDataset",
            request: |name| ("GET", format!("/datasets/{}", label(name)), None),
            expected: |name| format!("Dataset {name} wasn't found."),
            name_max: 255,
        },
        NotFoundCase {
            case: "UpdateDataset",
            request: |name| {
                (
                    "PUT",
                    format!("/datasets/{}", label(name)),
                    Some(json!({
                        "Input": {"S3InputDefinition": {"Bucket": "brew-bucket", "Key": "in/d.csv"}}
                    })),
                )
            },
            expected: |name| format!("Dataset {name} wasn't found."),
            name_max: 255,
        },
        NotFoundCase {
            case: "DeleteDataset",
            request: |name| ("DELETE", format!("/datasets/{}", label(name)), None),
            expected: |name| format!("Dataset {name} wasn't found."),
            name_max: 255,
        },
        NotFoundCase {
            case: "CreateRecipeJob over an absent dataset",
            request: |name| {
                (
                    "POST",
                    "/recipeJobs".to_string(),
                    Some(json!({
                        "Name": PENDING_JOB,
                        "RoleArn": ROLE_ARN,
                        "DatasetName": name,
                        "Outputs": [{"Location": {"Bucket": "brew-bucket", "Key": "out/"}}],
                    })),
                )
            },
            expected: |name| format!("Dataset {name} wasn't found."),
            name_max: 255,
        },
        NotFoundCase {
            case: "DescribeJob",
            request: |name| ("GET", format!("/jobs/{}", label(name)), None),
            expected: |name| format!("Job {name} wasn't found."),
            name_max: 240,
        },
        NotFoundCase {
            case: "StartJobRun",
            request: |name| (
                "POST",
                format!("/jobs/{}/startJobRun", label(name)),
                None,
            ),
            expected: |name| format!("Job {name} wasn't found."),
            name_max: 240,
        },
        NotFoundCase {
            case: "ListJobRuns",
            request: |name| ("GET", format!("/jobs/{}/jobRuns", label(name)), None),
            expected: |name| format!("Job {name} wasn't found."),
            name_max: 240,
        },
        NotFoundCase {
            case: "DescribeJobRun of a job nobody created",
            request: |name| {
                (
                    "GET",
                    format!("/jobs/{}/jobRun/{PROBE_RUN_ID}", label(name)),
                    None,
                )
            },
            // A run is addressed by the (job name, run id) PAIR, and this row's job does
            // not exist, so the identifier that did not resolve is the job's name — stated
            // in the form the run lookup words a job miss in; see
            // [`a_job_run_miss_names_the_identifier_that_did_not_resolve`].
            expected: |name| missing_job_message(name),
            name_max: 240,
        },
        NotFoundCase {
            case: "DescribeRecipe",
            request: |name| ("GET", format!("/recipes/{}", label(name)), None),
            // `DescribeRecipe` addresses a (recipe, version) pair, and an omitted
            // `RecipeVersion` asks for the latest published version, so the identifier
            // reported for a versionless request is that alias.
            expected: |name| format!("The recipe {name} for version LATEST_PUBLISHED wasn't found."),
            name_max: 255,
        },
        NotFoundCase {
            case: "DescribeSchedule",
            request: |name| ("GET", format!("/schedules/{}", label(name)), None),
            // A schedule's refusals are stated in DataBrew's short form, with no
            // terminating period; see `tests/all/schedule_refusal_wording.rs`.
            expected: |name| format!("Schedule {name} not found"),
            name_max: 255,
        },
    ]
}

/// Every form of resource name the rule must carry through to the message: the modelled
/// length bound at both ends, a name with a space in it (which the URI label has to
/// encode), and a name a create would refuse for its characters — a lookup of it is
/// still just a miss.
fn name_forms(name_max: usize) -> Vec<(String, String)> {
    vec![
        ("a plain name".to_string(), "absent-ds".to_string()),
        ("digits and hyphens".to_string(), "brew-2026-07-x9".to_string()),
        (
            "one character, the modelled minimum".to_string(),
            "x".to_string(),
        ),
        (
            format!("{name_max} characters, the modelled maximum"),
            "n".repeat(name_max),
        ),
        (
            "a name carrying a space".to_string(),
            "an absent resource".to_string(),
        ),
        (
            "characters a create would refuse, so nothing can hold it".to_string(),
            "bad_name".to_string(),
        ),
    ]
}

/// Every lookup miss answers 404 `ResourceNotFoundException` whose message names the
/// resource kind and the exact identifier the request asked for.
#[tokio::test]
async fn a_lookup_miss_names_the_resource_it_could_not_find() {
    let emulator = Emulator::new();

    for operation in not_found_cases() {
        for (form, name) in name_forms(operation.name_max) {
            let case = format!("{} / {form}", operation.case);
            let (method, uri, body) = (operation.request)(&name);
            let refused = emulator.call(method, &uri, body).await;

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
            let expected = (operation.expected)(&name);
            assert_eq!(
                error_message(&refused),
                expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                error_message(&refused)
            );
        }
    }
}

/// Two misses of two different resources answer two DIFFERENT messages: the message is
/// a function of the request, not a constant.
#[tokio::test]
async fn two_different_misses_answer_two_different_messages() {
    let emulator = Emulator::new();

    let first = emulator.call("GET", "/datasets/one-absent-ds", None).await;
    let second = emulator.call("GET", "/datasets/another-absent-ds", None).await;
    assert_ne!(
        error_message(&first),
        error_message(&second),
        "case \"two absent datasets\": each miss must name its own resource, got {:?} twice",
        error_message(&first)
    );

    // Nor can a caller confuse one resource KIND with another: the same name, missing
    // as a dataset and as a job, answers two different messages.
    let as_dataset = emulator.call("GET", "/datasets/shared-name", None).await;
    let as_job = emulator.call("GET", "/jobs/shared-name", None).await;
    assert_ne!(
        error_message(&as_dataset),
        error_message(&as_job),
        "case \"one name, two kinds\": each miss must name its resource kind, got {:?} twice",
        error_message(&as_dataset)
    );
}

/// A resource addressed by a PAIR of identifiers states BOTH halves of that pair: a run
/// is addressed by its job's name and the run id, and a recipe version by the recipe name
/// and the version asked for, so each miss names the whole identifier the request carried.
#[tokio::test]
async fn a_compound_identifier_names_both_halves_of_the_pair() {
    let emulator = Emulator::new();

    let job = "live-job";
    assert_eq!(
        emulator
            .call(
                "POST",
                "/recipeJobs",
                Some(json!({
                    "Name": job,
                    "RoleArn": ROLE_ARN,
                    "Outputs": [{"Location": {"Bucket": "brew-bucket", "Key": "out/"}}],
                })),
            )
            .await
            .status,
        200,
        "the job must be created"
    );

    // Run ids are minted by the service, so no id is held until a run is started.
    for run_id in [
        "db_000000000000000000000001",
        "db_000000000000000000009999",
        "not-an-id-this-service-mints",
    ] {
        let refused = emulator
            .call("GET", &format!("/jobs/{job}/jobRun/{run_id}"), None)
            .await;
        assert_eq!(
            refused.status, 404,
            "case {run_id:?}: expected 404, got {} {:?}",
            refused.status, refused.body
        );
        let expected = pair_message(job, run_id);
        assert_eq!(
            error_message(&refused),
            expected,
            "case {run_id:?}: expected {expected:?}, got {:?}",
            error_message(&refused)
        );
    }

    let recipe = "live-recipe";
    assert_eq!(
        emulator
            .call(
                "POST",
                "/recipes",
                Some(json!({
                    "Name": recipe,
                    "Steps": [{"Action": {"Operation": "UPPER_CASE"}}],
                })),
            )
            .await
            .status,
        200,
        "the recipe must be created"
    );

    // Every identifier here is well formed (model: `Recipe$RecipeVersion` — `X.Y` with
    // up to 6 digits each, or one of the two aliases) and still names no version this
    // freshly created recipe holds: nothing is published, and its working version is
    // the first minor of major 0.
    for version in ["LATEST_PUBLISHED", "1.0", "0.2", "999999.999999"] {
        let refused = emulator
            .call("GET", &format!("/recipes/{recipe}?recipeVersion={version}"), None)
            .await;
        assert_eq!(
            refused.status, 404,
            "case {version:?}: expected 404, got {} {:?}",
            refused.status, refused.body
        );
        let expected = format!("The recipe {recipe} for version {version} wasn't found.");
        assert_eq!(
            error_message(&refused),
            expected,
            "case {version:?}: expected {expected:?}, got {:?}",
            error_message(&refused)
        );
    }
}

/// The forms a job name takes, so both sentences are pinned over the class rather than
/// over one recorded name. `JobName` is `len 1..240` and its documented character set
/// admits a space (`smithy_query(query="shape", shape="JobName")`, and
/// `CreateRecipeJobRequest$Name`'s own documentation), so every form here is a name a
/// create accepts as well as one a lookup can address.
fn job_name_forms() -> Vec<(&'static str, String)> {
    vec![
        ("a plain name", "pair-job".to_string()),
        ("one character, the modelled minimum", "j".to_string()),
        (
            "240 characters, the modelled maximum",
            "j".repeat(240),
        ),
        ("a name carrying a space", "a job with a space".to_string()),
    ]
}

/// The forms a run id takes. `JobRunId` is `len 1..255` with no documented character set
/// (`smithy_query(query="shape", shape="JobRunId")`), so a caller can address a run by any
/// text of that length — including one shaped like the ids this service mints and one
/// shaped like nothing it mints.
fn run_id_forms() -> Vec<(&'static str, String)> {
    vec![
        (
            "an id of the shape this service mints",
            "db_000000000000000000000001".to_string(),
        ),
        (
            "an id of no shape this service mints",
            "not-an-id-this-service-mints".to_string(),
        ),
        ("one character, the modelled minimum", "r".to_string()),
        ("255 characters, the modelled maximum", "r".repeat(255)),
        ("an id carrying a space", "run 1".to_string()),
    ]
}

/// The sentence a (job, run) miss is worded with, from the two identifiers the request
/// carried: the fixed text around the job name and the run id.
fn pair_message(job: &str, run_id: &str) -> String {
    format!("Job Run with job name: {job} and runId: {run_id} was not found.")
}

/// The sentence a run lookup words a missing JOB with: the definite article and the kind in
/// lower case, around the name the request carried.
fn missing_job_message(job: &str) -> String {
    format!("The job {job} wasn't found.")
}

/// `DescribeJobRun` addresses a run by the (job name, run id) PAIR — both are required
/// path labels — so it resolves that pair in order and its 404 names the FIRST identifier
/// that failed to resolve: a job this account holds nothing under is stated as the job miss
/// it is, while a run id an existing job never minted is stated as the pair miss it is, in
/// the fixed text `Job Run with job name: ` / ` and runId: ` / ` was not found.` around both
/// identifiers the request carried — so a client polling a run keeps the run id it asked
/// for in the message.
#[tokio::test]
async fn a_job_run_miss_names_the_identifier_that_did_not_resolve() {
    let emulator = Emulator::new();

    for (name_form, job) in job_name_forms() {
        // The first world: this account holds no job under the name at all, so the job's
        // name is the identifier that did not resolve, whatever run id was asked for.
        for (id_form, run_id) in run_id_forms() {
            let case = format!("no such job / {name_form} / {id_form}");
            let refused = emulator
                .call(
                    "GET",
                    &format!("/jobs/{}/jobRun/{}", label(&job), label(&run_id)),
                    None,
                )
                .await;
            assert_eq!(
                (refused.status, refused.error_type.as_deref()),
                (404, Some("ResourceNotFoundException")),
                "case {case:?}: expected 404 ResourceNotFoundException, got {} {:?}",
                refused.status,
                refused.body
            );
            let expected = missing_job_message(&job);
            assert_eq!(
                error_message(&refused),
                expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                error_message(&refused)
            );
        }

        // The second world: the job exists and the run id names no run it minted, so the
        // PAIR is what did not resolve and both halves are named.
        let created = emulator
            .call(
                "POST",
                "/recipeJobs",
                Some(json!({
                    "Name": job,
                    "RoleArn": ROLE_ARN,
                    "Outputs": [{"Location": {"Bucket": "brew-bucket", "Key": "out/"}}],
                })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {name_form:?}: the job whose runs are addressed must be created, got {} {:?}",
            created.status, created.body
        );
        for (id_form, run_id) in run_id_forms() {
            let case = format!("the job exists / {name_form} / {id_form}");
            let refused = emulator
                .call(
                    "GET",
                    &format!("/jobs/{}/jobRun/{}", label(&job), label(&run_id)),
                    None,
                )
                .await;
            assert_eq!(
                (refused.status, refused.error_type.as_deref()),
                (404, Some("ResourceNotFoundException")),
                "case {case:?}: expected 404 ResourceNotFoundException, got {} {:?}",
                refused.status,
                refused.body
            );
            let expected = pair_message(&job, &run_id);
            assert_eq!(
                error_message(&refused),
                expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                error_message(&refused)
            );
        }
    }
}

/// Each sentence is a function of the REQUEST: two pair misses differing in one half
/// answer two different messages, and the job-only lookups beside the run lookup keep the
/// sentence their own kind is worded with.
#[tokio::test]
async fn each_sentence_varies_with_the_request_and_leaves_job_lookups_alone() {
    let emulator = Emulator::new();

    // One job, so the lookups below resolve the job and refuse the pair.
    let job = "varying-job";
    assert_eq!(
        emulator
            .call(
                "POST",
                "/recipeJobs",
                Some(json!({
                    "Name": job,
                    "RoleArn": ROLE_ARN,
                    "Outputs": [{"Location": {"Bucket": "brew-bucket", "Key": "out/"}}],
                })),
            )
            .await
            .status,
        200,
        "the job whose runs are addressed must be created"
    );
    let first = emulator
        .call("GET", &format!("/jobs/{job}/jobRun/run-a"), None)
        .await;
    let other_run = emulator
        .call("GET", &format!("/jobs/{job}/jobRun/run-b"), None)
        .await;
    let other_job = emulator
        .call("GET", "/jobs/another-job/jobRun/run-a", None)
        .await;
    assert_eq!(
        error_message(&first),
        pair_message(job, "run-a"),
        "case \"a run of an existing job\": expected the pair sentence, got {:?}",
        error_message(&first)
    );
    assert_ne!(
        error_message(&first),
        error_message(&other_run),
        "case \"the same job, another run id\": the message must name the run half, got {:?} twice",
        error_message(&first)
    );
    assert_eq!(
        error_message(&other_job),
        missing_job_message("another-job"),
        "case \"a run of a job nobody created\": expected the job sentence, got {:?}",
        error_message(&other_job)
    );

    // A lookup addressed by the job name ALONE is not a run lookup, so it keeps the
    // sentence the job kind's own lookups state: the run lookup's two sentences reach the
    // operation whose identifier is the pair, and no further.
    for (case, method, uri) in [
        ("DescribeJob", "GET", "/jobs/absent-job"),
        ("ListJobRuns", "GET", "/jobs/absent-job/jobRuns"),
        ("StartJobRun", "POST", "/jobs/absent-job/startJobRun"),
        ("DeleteJob", "DELETE", "/jobs/absent-job"),
    ] {
        let refused = emulator.call(method, uri, None).await;
        assert_eq!(
            error_message(&refused),
            "Job absent-job wasn't found.",
            "case {case:?}: a job-only lookup keeps the job kind's sentence, got {:?}",
            error_message(&refused)
        );
    }
}

/// Which of the two sentences a run lookup states is decided by the IDENTIFIER that did
/// not resolve and by nothing else — not by the kind of job the name holds: a run id a
/// stored PROFILE job never minted is refused with the same pair sentence a stored RECIPE
/// job's unminted run id is, and a name this account holds no job of either kind under is
/// refused with the job sentence.
///
/// Both job types are driven because the two creates mint a job through different
/// operations (`POST /profileJobs`, `POST /recipeJobs`) into the one name space every job
/// lookup resolves against.
#[tokio::test]
async fn the_run_lookup_states_one_sentence_per_identifier_whatever_job_type_holds_the_name() {
    let emulator = Emulator::new();

    let dataset = "profiled-ds";
    assert_eq!(
        emulator
            .call(
                "POST",
                "/datasets",
                Some(json!({
                    "Name": dataset,
                    "Input": {"S3InputDefinition": {"Bucket": "brew-bucket", "Key": "in.csv"}},
                    "Format": "CSV",
                })),
            )
            .await
            .status,
        200,
        "the dataset the profile job analyses must be created"
    );

    // (case, the create's URI, its body)
    let jobs: [(&str, &str, Value); 2] = [
        (
            "a stored PROFILE job",
            "/profileJobs",
            json!({
                "Name": "profile-job",
                "DatasetName": dataset,
                "RoleArn": ROLE_ARN,
                "OutputLocation": {"Bucket": "brew-bucket", "Key": "profile/"},
            }),
        ),
        (
            "a stored RECIPE job",
            "/recipeJobs",
            json!({
                "Name": "recipe-job",
                "RoleArn": ROLE_ARN,
                "Outputs": [{"Location": {"Bucket": "brew-bucket", "Key": "out/"}}],
            }),
        ),
    ];

    for (case, uri, body) in jobs {
        let job = body["Name"].as_str().expect("the create names its job").to_string();
        let created = emulator.call("POST", uri, Some(body)).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: the job whose runs are addressed must be created, got {} {:?}",
            created.status, created.body
        );
        // The job resolves, so the run id is the identifier that did not: the pair sentence.
        let refused = emulator
            .call("GET", &format!("/jobs/{job}/jobRun/{PROBE_RUN_ID}"), None)
            .await;
        assert_eq!(
            (refused.status, refused.error_type.as_deref()),
            (404, Some("ResourceNotFoundException")),
            "case {case:?}: expected 404 ResourceNotFoundException, got {} {:?}",
            refused.status,
            refused.body
        );
        let expected = pair_message(&job, PROBE_RUN_ID);
        assert_eq!(
            error_message(&refused),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            error_message(&refused)
        );
    }

    // No job of either kind holds this name, so the job's name is what did not resolve.
    let refused = emulator
        .call("GET", &format!("/jobs/no-such-job/jobRun/{PROBE_RUN_ID}"), None)
        .await;
    assert_eq!(
        error_message(&refused),
        "The job no-such-job wasn't found.",
        "case \"a name no job holds\": expected the job sentence, got {:?}",
        error_message(&refused)
    );
}
