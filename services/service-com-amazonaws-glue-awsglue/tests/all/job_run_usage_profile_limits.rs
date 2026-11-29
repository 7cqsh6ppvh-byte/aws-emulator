// SPDX-License-Identifier: CC0-1.0

//! Whether the usage profile the CALLER of a `StartJobRun` is bound to admits the run it asks
//! for, end to end over the wire.
//!
//! RULE: a Glue usage profile states, per job parameter, the range an admin allows
//! (`ConfigurationObject`'s `MinValue`/`MaxValue` — "the values that an admin sets for each job
//! or session parameter configured in a Glue usage profile"), and an identity is bound to a
//! profile by the `glue:UsageProfile` tag it carries — so a `StartJobRun` whose value for a
//! parameter that profile BOUNDS falls outside its range is refused `InvalidInputException`
//! naming the range the profile configures and the profile the caller is bound to, no run is
//! created, and the identical start made by a caller that profile does not bind is served.
//!
//! IAM and STS are mounted beside this service on ONE engine, because the tag that binds an
//! identity is the record `iam:CreateRole` wrote and the principal a request speaks for is the
//! session `sts:AssumeRole` minted: what a row is judged against is what those services
//! persisted, never anything this suite handed Glue. That three-service harness is the one
//! [`crate::catalog_identity_authorization`] already drives, reused rather than stood up again.
//!
//! The rows differ along what the rule generalises over: WHICH parameter the profile bounds (a
//! timeout in minutes, a worker count, a fractional capacity), WHICH side of the range the
//! value breaks (above the maximum, below the minimum, exactly at either bound, inside),
//! WHICH profile the caller is bound to (one bounding three parameters, one bounding a single
//! parameter, and none at all) and WHOSE credential makes the call (a session of a tagged role,
//! a session of an untagged role, and the account's own published credential).

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::catalog_identity_authorization::{
    account_id, emulator, glue_as, query, xml_element, ACCOUNT_KEY,
};

/// The job every row starts a run of.
const JOB: &str = "profiled-nightly";

/// The role ARN the job definition is created with. Nothing resolves it here: what this suite
/// is about is the CALLER's identity, not the job's.
const JOB_ROLE: &str = "arn:aws:iam::000000000000:role/sim2real-glue-job-role";

/// The profile bounding three of a run's parameters.
const CAPPED_PROFILE: &str = "capped";

/// The profile bounding ONE of them, so a parameter a profile does not configure is shown to be
/// bounded by nothing.
const TIMEOUT_ONLY_PROFILE: &str = "timeout-only";

/// One Glue call that must be served, answering its body.
async fn glue_ok(
    router: &MultiServiceRouter,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answered) = glue_as(router, access_key_id, operation, body).await;
    assert_eq!(
        status, 200,
        "setup {operation} must answer 200, got {status} with {answered}"
    );
    answered
}

/// Create the role `name`, tagged with `glue:UsageProfile` = `profile` when one is given, open
/// a session of it, and answer that session's access key id — the credential a row then signs
/// its `StartJobRun` with.
async fn session_of(router: &MultiServiceRouter, name: &str, profile: Option<&str>) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": format!("arn:aws:iam::{}:root", account_id()) },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let mut params = vec![
        ("RoleName", name.to_string()),
        ("AssumeRolePolicyDocument", trust),
    ];
    if let Some(profile) = profile {
        params.push(("Tags.member.1.Key", "glue:UsageProfile".to_string()));
        params.push(("Tags.member.1.Value", profile.to_string()));
    }
    query(router, "iam", "2010-05-08", "CreateRole", &params).await;
    let assumed = query(
        router,
        "sts",
        "2011-06-15",
        "AssumeRole",
        &[
            (
                "RoleArn",
                format!("arn:aws:iam::{}:role/{name}", account_id()),
            ),
            ("RoleSessionName", "probe".to_string()),
        ],
    )
    .await;
    xml_element(&assumed, "AccessKeyId")
        .unwrap_or_else(|| panic!("sts:AssumeRole must answer an AccessKeyId, got {assumed}"))
}

/// A `ConfigurationObject` bounding one parameter between `minimum` and `maximum`, as an admin
/// configures one (`smithy_query(query="shape",shape="ConfigurationObject")`: `MinValue`,
/// `MaxValue`, both `ConfigValueString`).
fn bounded(minimum: &str, maximum: &str) -> Value {
    json!({ "MinValue": minimum, "MaxValue": maximum })
}

/// Register the two usage profiles the rows are bound to, through the service's own
/// `CreateUsageProfile`.
async fn given_profiles(router: &MultiServiceRouter) {
    glue_ok(
        router,
        ACCOUNT_KEY,
        "CreateUsageProfile",
        &json!({
            "Name": CAPPED_PROFILE,
            "Configuration": {
                "JobConfiguration": {
                    // The recorded profile's own timeout configuration.
                    "timeout": { "DefaultValue": "5", "MinValue": "1", "MaxValue": "10" },
                    "numberOfWorkers": bounded("2", "4"),
                    // A Python shell job's own DPU figures, so the bounds of this row are
                    // fractions rather than counts.
                    "maxCapacity": bounded("0.0625", "1"),
                },
            },
        }),
    )
    .await;
    glue_ok(
        router,
        ACCOUNT_KEY,
        "CreateUsageProfile",
        &json!({
            "Name": TIMEOUT_ONLY_PROFILE,
            "Configuration": {
                "JobConfiguration": {
                    "timeout": { "MinValue": "1", "MaxValue": "10" },
                },
            },
        }),
    )
    .await;
}

/// Register the job every row starts a run of. Its `MaxConcurrentRuns` admits every run this
/// suite starts, so a served row is never refused for concurrency instead.
async fn given_job(router: &MultiServiceRouter) {
    glue_ok(
        router,
        ACCOUNT_KEY,
        "CreateJob",
        &json!({
            "Name": JOB,
            "Role": JOB_ROLE,
            "Command": { "Name": "glueetl", "ScriptLocation": "s3://etl-scripts/etl.py" },
            "ExecutionProperty": { "MaxConcurrentRuns": 50 },
        }),
    )
    .await;
}

/// How many runs the job holds, as `GetJobRuns` reports them.
async fn runs_held(router: &MultiServiceRouter) -> usize {
    let page = glue_ok(router, ACCOUNT_KEY, "GetJobRuns", &json!({ "JobName": JOB })).await;
    page["JobRuns"]
        .as_array()
        .unwrap_or_else(|| panic!("GetJobRuns must answer a JobRuns list, got {page}"))
        .len()
}

/// The message a refusal carries, whatever member the envelope spells it in.
fn refusal_message(answered: &Value) -> String {
    answered["Message"]
        .as_str()
        .or_else(|| answered["message"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// The sentence the service refuses a value outside a profile's range with, written out here
/// rather than read from the crate's own helper so this suite pins the wording.
fn outside_the_range(parameter: &str, minimum: &str, maximum: &str, profile: &str) -> String {
    format!("Provided {parameter} is not within the range [{minimum},{maximum}] in {profile} profile.")
}

/// One row: who starts the run, what the start overrides, and the refusal the profile that
/// caller is bound to states for it (`None` for a start nothing bounds).
struct Row {
    case: &'static str,
    /// Which of the three callers the row signs as, named by the profile it is bound to.
    caller: Caller,
    /// The members the `StartJobRun` carries beside `JobName`.
    overrides: Value,
    /// The refusal expected, as `(parameter, minimum, maximum, profile)`.
    refused: Option<(&'static str, &'static str, &'static str, &'static str)>,
}

/// Which credential a row signs with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Caller {
    /// A session of the role tagged with [`CAPPED_PROFILE`].
    Capped,
    /// A session of the role tagged with [`TIMEOUT_ONLY_PROFILE`].
    TimeoutOnly,
    /// A session of a role carrying no binding tag at all.
    Untagged,
    /// The account's own published credential.
    Account,
}

/// RULE: a start whose value for a parameter the caller's usage profile bounds falls outside
/// that parameter's range is refused with the range the profile configures and the profile's own
/// name, and creates no run; one inside it — or made by a caller no profile binds — is served.
#[tokio::test]
async fn a_job_run_is_held_to_the_ranges_of_the_callers_usage_profile() {
    let router = emulator();
    given_profiles(&router).await;
    given_job(&router).await;
    let capped = session_of(&router, "profiled-capped", Some(CAPPED_PROFILE)).await;
    let timeout_only = session_of(&router, "profiled-timeout", Some(TIMEOUT_ONLY_PROFILE)).await;
    let untagged = session_of(&router, "profiled-untagged", None).await;

    let rows: &[Row] = &[
        Row {
            case: "a timeout one minute above the profile maximum",
            caller: Caller::Capped,
            overrides: json!({ "Timeout": 11 }),
            refused: Some(("timeout", "1", "10", CAPPED_PROFILE)),
        },
        Row {
            case: "a timeout at the profile maximum",
            caller: Caller::Capped,
            overrides: json!({ "Timeout": 10 }),
            refused: None,
        },
        Row {
            case: "a timeout at the profile minimum",
            caller: Caller::Capped,
            overrides: json!({ "Timeout": 1 }),
            refused: None,
        },
        Row {
            case: "a timeout inside the range",
            caller: Caller::Capped,
            overrides: json!({ "Timeout": 5 }),
            refused: None,
        },
        Row {
            case: "a timeout far above the maximum",
            caller: Caller::Capped,
            overrides: json!({ "Timeout": 2_880 }),
            refused: Some(("timeout", "1", "10", CAPPED_PROFILE)),
        },
        Row {
            case: "one worker below the profile minimum",
            caller: Caller::Capped,
            overrides: json!({ "NumberOfWorkers": 1 }),
            refused: Some(("numberOfWorkers", "2", "4", CAPPED_PROFILE)),
        },
        Row {
            case: "one worker above the profile maximum",
            caller: Caller::Capped,
            overrides: json!({ "NumberOfWorkers": 5 }),
            refused: Some(("numberOfWorkers", "2", "4", CAPPED_PROFILE)),
        },
        Row {
            case: "workers at the profile maximum",
            caller: Caller::Capped,
            overrides: json!({ "NumberOfWorkers": 4 }),
            refused: None,
        },
        Row {
            case: "a capacity above the fractional profile maximum",
            caller: Caller::Capped,
            overrides: json!({ "MaxCapacity": 2.0 }),
            refused: Some(("maxCapacity", "0.0625", "1", CAPPED_PROFILE)),
        },
        Row {
            case: "a capacity below the fractional profile minimum",
            caller: Caller::Capped,
            overrides: json!({ "MaxCapacity": 0.03125 }),
            refused: Some(("maxCapacity", "0.0625", "1", CAPPED_PROFILE)),
        },
        Row {
            case: "a capacity at the fractional profile minimum",
            caller: Caller::Capped,
            overrides: json!({ "MaxCapacity": 0.0625 }),
            refused: None,
        },
        Row {
            case: "a timeout above the maximum of ANOTHER profile",
            caller: Caller::TimeoutOnly,
            overrides: json!({ "Timeout": 11 }),
            refused: Some(("timeout", "1", "10", TIMEOUT_ONLY_PROFILE)),
        },
        Row {
            case: "a parameter that profile does not configure",
            caller: Caller::TimeoutOnly,
            overrides: json!({ "NumberOfWorkers": 500 }),
            refused: None,
        },
        Row {
            case: "the same over-limit timeout from an untagged role",
            caller: Caller::Untagged,
            overrides: json!({ "Timeout": 11 }),
            refused: None,
        },
        Row {
            case: "the same over-limit timeout from the account's own credential",
            caller: Caller::Account,
            overrides: json!({ "Timeout": 11 }),
            refused: None,
        },
    ];

    for row in rows {
        let case = row.case;
        let key = match row.caller {
            Caller::Capped => capped.as_str(),
            Caller::TimeoutOnly => timeout_only.as_str(),
            Caller::Untagged => untagged.as_str(),
            Caller::Account => ACCOUNT_KEY,
        };
        let mut body = json!({ "JobName": JOB });
        for (member, value) in row
            .overrides
            .as_object()
            .expect("a row's overrides are an object")
        {
            body[member] = value.clone();
        }
        let before = runs_held(&router).await;
        let (status, answered) = glue_as(&router, key, "StartJobRun", &body).await;
        match row.refused {
            Some((parameter, minimum, maximum, profile)) => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: expected the start to be refused, got {status} with \
                     {answered}"
                );
                assert_eq!(
                    answered["__type"].as_str(),
                    Some("InvalidInputException"),
                    "case {case:?}: expected the modelled refusal, got {answered}"
                );
                let expected = outside_the_range(parameter, minimum, maximum, profile);
                let message = refusal_message(&answered);
                assert_eq!(
                    message, expected,
                    "case {case:?}: expected {expected:?}, got {message:?}"
                );
                // A refused start creates NOTHING: the job holds exactly the runs it held.
                let after = runs_held(&router).await;
                assert_eq!(
                    after, before,
                    "case {case:?}: a refused start must create no run, got {after} runs where \
                     {before} were held"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the start to be served, got {status} with \
                     {answered}"
                );
                let run_id = answered["JobRunId"].as_str().unwrap_or_default();
                assert!(
                    !run_id.is_empty(),
                    "case {case:?}: a served start must answer a JobRunId, got {answered}"
                );
                // ... and the run it answered an id for is a run the job holds.
                let read = glue_ok(
                    &router,
                    ACCOUNT_KEY,
                    "GetJobRun",
                    &json!({ "JobName": JOB, "RunId": run_id }),
                )
                .await;
                assert_eq!(
                    read["JobRun"]["Id"].as_str(),
                    Some(run_id),
                    "case {case:?}: GetJobRun must report the run the start minted, got {read}"
                );
                let after = runs_held(&router).await;
                assert_eq!(
                    after,
                    before + 1,
                    "case {case:?}: a served start adds one run, got {after} where {before} were \
                     held"
                );
            }
        }
    }
}

/// RULE: which profile is in force is a fact about the CALLER's identity at the instant of the
/// call — so untagging the role lifts the bound, and tagging it with another profile holds the
/// identical start to THAT profile's range.
#[tokio::test]
async fn the_profile_in_force_follows_the_identitys_tag() {
    let router = emulator();
    given_profiles(&router).await;
    given_job(&router).await;
    let role = "retagged-caller";
    let key = session_of(&router, role, Some(CAPPED_PROFILE)).await;
    let start = json!({ "JobName": JOB, "Timeout": 11 });

    // Bound by the profile the role is tagged with.
    let (status, answered) = glue_as(&router, &key, "StartJobRun", &start).await;
    assert_eq!(
        refusal_message(&answered),
        outside_the_range("timeout", "1", "10", CAPPED_PROFILE),
        "case \"tagged with the capping profile\": expected its range, got {status} with \
         {answered}"
    );

    // Tagged with a profile that bounds the timeout the same way but under another name: the
    // sentence names the profile the identity is bound to NOW.
    query(
        &router,
        "iam",
        "2010-05-08",
        "TagRole",
        &[
            ("RoleName", role.to_string()),
            ("Tags.member.1.Key", "glue:UsageProfile".to_string()),
            ("Tags.member.1.Value", TIMEOUT_ONLY_PROFILE.to_string()),
        ],
    )
    .await;
    let (status, answered) = glue_as(&router, &key, "StartJobRun", &start).await;
    assert_eq!(
        refusal_message(&answered),
        outside_the_range("timeout", "1", "10", TIMEOUT_ONLY_PROFILE),
        "case \"retagged with another profile\": expected that profile's range, got {status} \
         with {answered}"
    );

    // Untagged: nothing bounds the identity any more, so the same start is served.
    query(
        &router,
        "iam",
        "2010-05-08",
        "UntagRole",
        &[
            ("RoleName", role.to_string()),
            ("TagKeys.member.1", "glue:UsageProfile".to_string()),
        ],
    )
    .await;
    let (status, answered) = glue_as(&router, &key, "StartJobRun", &start).await;
    assert_eq!(
        status, 200,
        "case \"untagged\": expected the start to be served, got {status} with {answered}"
    );

    // A tag naming a profile this account does not hold bounds nothing either: the ranges it
    // would state are not a fact this emulator has.
    query(
        &router,
        "iam",
        "2010-05-08",
        "TagRole",
        &[
            ("RoleName", role.to_string()),
            ("Tags.member.1.Key", "glue:UsageProfile".to_string()),
            ("Tags.member.1.Value", "no-such-profile".to_string()),
        ],
    )
    .await;
    let (status, answered) = glue_as(&router, &key, "StartJobRun", &start).await;
    assert_eq!(
        status, 200,
        "case \"a tag naming no held profile\": expected the start to be served, got {status} \
         with {answered}"
    );
}
