// SPDX-License-Identifier: CC0-1.0

//! What a STARTED user import job REPORTS about each line of its file, read back where a
//! client reads it: the pool's import log group in CloudWatch Logs.
//!
//! RULE: a user import job logs through the role it names
//! (`UserImportJobType.CloudWatchLogsRoleArn` is "the role ARN for the Amazon CloudWatch
//! Logging role for the user import job"), and what it logs is the result of each DATA LINE
//! of the uploaded file: one log event per line, in the order the file carries them, each
//! naming the line of the client's own file (the header row is line 1) and the outcome that
//! line earned — imported, skipped because the pool already holds that user, or failed with
//! the reason it could not be placed. Every job of one pool reports into one group, named
//! for the pool, in a stream named for the job. A start that does not run reports no line, so
//! a second `StartUserImportJob` on a finished job is refused `PreconditionNotMetException`
//! (HTTP 400) and leaves the group exactly as the first run left it.
//!
//! The rows of the table below differ along what the rule generalises over — how many data
//! lines the file carries and which outcome each line earns, including a file whose header
//! the pool cannot read at all — rather than along one recorded file.
//!
//! Every service is mounted on ONE engine, exactly as the assembled emulator mounts them:
//! the role is IAM's own record, the uploaded file is the object store's, and the log events
//! are read back through CloudWatch Logs' own `FilterLogEvents`, so what this suite asserts
//! is what a client of the assembled emulator reads.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use crate::iam_authorization::{form_encode, xml_element};
use crate::log_delivery_destinations::json_rpc;

/// The endpoint host this suite's user-pool requests address.
const ENDPOINT_HOST: &str = "cognito-idp.us-east-1.amazonaws.com";

/// A request's SigV4 credential scope is what routes it to this service. Nothing is signed
/// here: the suite turns request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/us-east-1/cognito-idp/aws4_request, \
     SignedHeaders=host;x-amz-target, Signature=0000";

/// CloudWatch Logs' own wire, which the delivered events are read back over.
const LOGS_SERVICE: &str = "logs";
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// The service principal Amazon Cognito takes a user import job's logging role on as.
const COGNITO_PRINCIPAL: &str = "cognito-idp.amazonaws.com";

/// The terminal `Status` a run that read its file settles in, and the one a job whose file
/// the pool could not read settles in (`UserImportJobType.Status`).
const SUCCEEDED: &str = "Succeeded";
const FAILED_STATUS: &str = "Failed";

/// The markers a reported line opens with.
const IMPORTED: &str = "SUCCEEDED";
const SKIPPED: &str = "SKIPPED";
const FAILED: &str = "FAILED";

/// How long a poll for a status the clock owes keeps looking before it gives up. Generous:
/// the span it waits out is a few seconds, and the loop stops as soon as the status holds.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long one look at the stored job waits before the next one.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One emulator with this service, the object store its upload addresses name, the IAM that
/// holds the logging role, and the CloudWatch Logs the reports are delivered into — all on
/// one engine.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(cognito_idp::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// Call `operation` of this service with `body` and return its status and JSON body.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", ENDPOINT_HOST)
        .header("content-type", "application/x-amz-json-1.1")
        .header(
            "x-amz-target",
            format!("AWSCognitoIdentityProviderService.{operation}"),
        )
        .header("authorization", AUTHORIZATION)
        .body(Bytes::from(body.to_string()))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, payload)
}

/// Call `operation`, requiring success, and return its response body.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, payload) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "{operation} must succeed, got {status} with {payload}"
    );
    payload
}

/// The `__type` of an error body, which is the wire error code.
fn error_code(payload: &Value) -> &str {
    payload
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
}

/// Create a pool named `name` and return its minted `UserPoolId`.
async fn pool(router: &MultiServiceRouter, name: &str) -> String {
    let created = ok(router, "CreateUserPool", &json!({ "PoolName": name })).await;
    created["UserPool"]["Id"]
        .as_str()
        .unwrap_or_else(|| panic!("a minted pool id, got {created}"))
        .to_string()
}

/// A trust policy letting Amazon Cognito take the role on.
fn cognito_trust() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": COGNITO_PRINCIPAL },
            "Action": "sts:AssumeRole",
        }],
    })
}

/// Create the role `name` through IAM's own `CreateRole` and answer the ARN IAM persisted.
async fn given_role(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let body = format!(
        "Action=CreateRole&Version=2010-05-08&RoleName={}&AssumeRolePolicyDocument={}",
        form_encode(name),
        form_encode(&cognito_trust().to_string()),
    );
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", "iam.amazonaws.com")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Bytes::from(body))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let xml = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole must succeed, got {status} {xml}"
    );
    xml_element(&xml, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: CreateRole answers the role's Arn, got {xml}"))
}

/// Create a job of `user_pool_id` naming `role_arn`, upload `file` to its `PreSignedUrl`,
/// and answer the job's `JobId`.
async fn given_uploaded_job(
    router: &MultiServiceRouter,
    case: &str,
    user_pool_id: &str,
    job_name: &str,
    role_arn: &str,
    file: &str,
) -> String {
    let created = ok(
        router,
        "CreateUserImportJob",
        &json!({
            "UserPoolId": user_pool_id,
            "JobName": job_name,
            "CloudWatchLogsRoleArn": role_arn,
        }),
    )
    .await;
    let job = created["UserImportJob"].clone();
    let job_id = job["JobId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a minted job id, got {job}"))
        .to_string();
    let url = job["PreSignedUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the job carries a PreSignedUrl, got {job}"));
    let path = crate::user_import_csv_presigned_target::locator_target(case, url);
    let (encryption_header, encryption) =
        crate::user_import_csv_presigned_target::ENCRYPTION_HEADER;
    let request = http::Request::builder()
        .method("PUT")
        .uri(&path)
        .header("host", ENDPOINT_HOST)
        .header("content-type", "text/csv")
        .header(encryption_header, encryption)
        .body(Bytes::from(file.as_bytes().to_vec()))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    assert_eq!(
        status,
        200,
        "case {case:?}: the upload target must accept the CSV, got {status} with {}",
        String::from_utf8_lossy(response.body())
    );
    job_id
}

/// Read the stored job until its `Status` is `wanted`, and answer the job as it read then.
///
/// The CONDITION is what this waits for, not a span of time: the clock owes the move, so the
/// loop looks again until the job reports it or [`POLL_DEADLINE`] passes.
async fn poll_until_status(
    router: &MultiServiceRouter,
    case: &str,
    user_pool_id: &str,
    job_id: &str,
    wanted: &str,
) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let read = ok(
            router,
            "DescribeUserImportJob",
            &json!({ "UserPoolId": user_pool_id, "JobId": job_id }),
        )
        .await;
        let job = read["UserImportJob"].clone();
        if job.get("Status").and_then(Value::as_str) == Some(wanted) {
            return job;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the job to reach {wanted}, last read {job}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Every event `log_group` holds, as `(stream, message)` pairs in the order
/// `FilterLogEvents` serves them — or `None` when CloudWatch Logs holds no such group.
async fn reported(router: &MultiServiceRouter, log_group: &str) -> Option<Vec<(String, String)>> {
    let (status, payload) = json_rpc(
        router,
        LOGS_SERVICE,
        LOGS_TARGET_PREFIX,
        "FilterLogEvents",
        &json!({ "logGroupName": log_group }),
    )
    .await;
    if status != 200 {
        return None;
    }
    Some(
        payload
            .get("events")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|event| {
                (
                    event
                        .get("logStreamName")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    event
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect(),
    )
}

/// The group a pool's import results are vended under, spelled out here rather than read
/// from the service: `/aws/cognito/userpools/<user pool id>/<user pool name>`.
fn import_log_group(user_pool_id: &str, user_pool_name: &str) -> String {
    format!("/aws/cognito/userpools/{user_pool_id}/{user_pool_name}")
}

/// The stream of that group one job reports into, spelled out here too:
/// `<job id>/<job name>`.
fn import_log_stream(job_id: &str, job_name: &str) -> String {
    format!("{job_id}/{job_name}")
}

/// One row of the table: a file, and what each of its data lines has to be reported as.
struct FileCase {
    case: &'static str,
    pool_name: &'static str,
    file: &'static str,
    /// `(the line of the file, the marker its report opens with)`, in file order.
    reports: Vec<(usize, &'static str)>,
    /// The terminal status the run earns the job.
    status: &'static str,
}

/// The rows, differing along how many data lines the file carries and which outcome each
/// line earns.
fn file_cases() -> Vec<FileCase> {
    vec![
        FileCase {
            case: "one user",
            pool_name: "import-log-one",
            file: "cognito:username,email\nalice,alice@example.com\n",
            reports: vec![(2, IMPORTED)],
            status: SUCCEEDED,
        },
        FileCase {
            case: "three users",
            pool_name: "import-log-three",
            file: "cognito:username,email\nalice,alice@example.com\nbob,bob@example.com\n\
                   carol,carol@example.com\n",
            reports: vec![(2, IMPORTED), (3, IMPORTED), (4, IMPORTED)],
            status: SUCCEEDED,
        },
        FileCase {
            case: "a line naming a user an earlier line already imported",
            pool_name: "import-log-repeat",
            file: "cognito:username,email\ndave,dave@example.com\ndave,dave@example.net\n",
            reports: vec![(2, IMPORTED), (3, SKIPPED)],
            status: SUCCEEDED,
        },
        FileCase {
            case: "a line carrying no username",
            pool_name: "import-log-nameless",
            file: "cognito:username,email\nerin,erin@example.com\n,frank@example.com\n",
            reports: vec![(2, IMPORTED), (3, FAILED)],
            status: SUCCEEDED,
        },
        FileCase {
            case: "a header this pool's import cannot read",
            pool_name: "import-log-header",
            file: "username,email\ngrace,grace@example.com\nheidi,heidi@example.com\n",
            reports: vec![(2, FAILED), (3, FAILED)],
            status: FAILED_STATUS,
        },
    ]
}

/// RULE: a started job writes one log event per DATA LINE of its file into the pool's import
/// log group, in the stream named for the job, each naming its line and the outcome that line
/// earned — and the job settles in the terminal status its run earned.
#[tokio::test]
async fn a_started_import_reports_every_line_of_its_file_to_the_pools_log_group() {
    for row in file_cases() {
        let case = row.case;
        let router = router();
        let user_pool_id = pool(&router, row.pool_name).await;
        let role_arn = given_role(&router, case, "cognito-import-logs").await;
        let job_name = "reported-job";
        let job_id = given_uploaded_job(
            &router,
            case,
            &user_pool_id,
            job_name,
            &role_arn,
            row.file,
        )
        .await;
        ok(
            &router,
            "StartUserImportJob",
            &json!({ "UserPoolId": user_pool_id, "JobId": job_id }),
        )
        .await;

        let log_group = import_log_group(&user_pool_id, row.pool_name);
        let events = reported(&router, &log_group).await.unwrap_or_else(|| {
            panic!("case {case:?}: CloudWatch Logs must hold the group {log_group:?}")
        });
        assert_eq!(
            events.len(),
            row.reports.len(),
            "case {case:?}: expected one event per data line of the file, got {events:?}"
        );
        let stream = import_log_stream(&job_id, job_name);
        for ((line, marker), (reported_stream, message)) in row.reports.iter().zip(&events) {
            assert_eq!(
                reported_stream, &stream,
                "case {case:?}: line {line} must be reported in the job's own stream, got \
                 {reported_stream:?}"
            );
            let opening = format!("[{marker}] Line Number {line} - ");
            assert!(
                message.starts_with(&opening),
                "case {case:?}: expected a report opening {opening:?}, got {message:?}"
            );
            // The report states WHAT happened to the line beside the outcome, so a client
            // reading the group learns more than the marker.
            assert!(
                message.len() > opening.len(),
                "case {case:?}: expected the report of line {line} to state what happened, \
                 got {message:?}"
            );
        }
        // The counters the job settles with and the lines it reported are the same reading
        // of the file.
        let completed = poll_until_status(&router, case, &user_pool_id, &job_id, row.status).await;
        let counted = |marker: &str| -> usize {
            row.reports
                .iter()
                .filter(|(_, reported)| *reported == marker)
                .count()
        };
        for (member, marker) in [
            ("ImportedUsers", IMPORTED),
            ("SkippedUsers", SKIPPED),
            ("FailedUsers", FAILED),
        ] {
            assert_eq!(
                completed[member],
                json!(counted(marker)),
                "case {case:?}: {member} must count the lines reported {marker}, got {completed}"
            );
        }
    }
}

/// RULE, on a start that does not run: a second `StartUserImportJob` on a finished job is
/// refused and reports nothing, so the group holds exactly what the one run that happened
/// put there.
#[tokio::test]
async fn a_restart_of_a_finished_job_is_refused_and_reports_nothing_more() {
    let case = "a restart of a finished job";
    let pool_name = "import-log-restart";
    let router = router();
    let user_pool_id = pool(&router, pool_name).await;
    let role_arn = given_role(&router, case, "cognito-import-logs").await;
    let job_id = given_uploaded_job(
        &router,
        case,
        &user_pool_id,
        "restarted-job",
        &role_arn,
        "cognito:username,email\nivan,ivan@example.com\njudy,judy@example.com\n",
    )
    .await;
    let start = json!({ "UserPoolId": user_pool_id, "JobId": job_id });
    ok(&router, "StartUserImportJob", &start).await;
    poll_until_status(&router, case, &user_pool_id, &job_id, SUCCEEDED).await;

    let log_group = import_log_group(&user_pool_id, pool_name);
    let after_the_run = reported(&router, &log_group)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the group {log_group:?} must be there"));
    assert_eq!(
        after_the_run.len(),
        2,
        "case {case:?}: the run reports its file's two lines, got {after_the_run:?}"
    );

    let (status, payload) = call(&router, "StartUserImportJob", &start).await;
    assert_eq!(
        status, 400,
        "case {case:?}: a finished job cannot be started again, got {status} with {payload}"
    );
    assert!(
        error_code(&payload).ends_with("PreconditionNotMetException"),
        "case {case:?}: expected PreconditionNotMetException, got {payload}"
    );
    let after_the_refusal = reported(&router, &log_group)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the group {log_group:?} must still be there"));
    assert_eq!(
        after_the_refusal, after_the_run,
        "case {case:?}: the refused start must report nothing, got {after_the_refusal:?}"
    );
}

/// RULE, on the group and the streams: every job of one pool reports into that pool's ONE
/// group, each in a stream named for itself, so two imports of a pool are read apart by name.
#[tokio::test]
async fn each_job_of_a_pool_reports_into_a_stream_of_its_own() {
    let case = "two jobs of one pool";
    let pool_name = "import-log-two-jobs";
    let router = router();
    let user_pool_id = pool(&router, pool_name).await;
    let role_arn = given_role(&router, case, "cognito-import-logs").await;
    let mut streams: Vec<String> = Vec::new();
    for (job_name, file) in [
        ("first-job", "cognito:username,email\nkarl,karl@example.com\n"),
        (
            "second-job",
            "cognito:username,email\nlena,lena@example.com\nmike,mike@example.com\n",
        ),
    ] {
        let job_id =
            given_uploaded_job(&router, case, &user_pool_id, job_name, &role_arn, file).await;
        ok(
            &router,
            "StartUserImportJob",
            &json!({ "UserPoolId": user_pool_id, "JobId": job_id }),
        )
        .await;
        streams.push(import_log_stream(&job_id, job_name));
    }
    let log_group = import_log_group(&user_pool_id, pool_name);
    let events = reported(&router, &log_group)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the group {log_group:?} must be there"));
    assert_eq!(
        events.len(),
        3,
        "case {case:?}: both runs report every line of their own file, got {events:?}"
    );
    for stream in &streams {
        let lines = events
            .iter()
            .filter(|(reported_stream, _)| reported_stream == stream)
            .count();
        assert!(
            lines > 0,
            "case {case:?}: the stream {stream:?} must hold its job's reports, got {events:?}"
        );
    }
    assert_ne!(
        streams.first(),
        streams.last(),
        "case {case:?}: two jobs of one pool report into two streams, got {streams:?}"
    );
}
