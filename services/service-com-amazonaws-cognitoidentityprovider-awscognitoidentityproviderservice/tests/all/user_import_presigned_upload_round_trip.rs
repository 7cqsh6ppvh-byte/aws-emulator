// SPDX-License-Identifier: CC0-1.0

//! The documented user-import procedure, end to end, on an emulator that VERIFIES every
//! request signature — the `--auth on` path a developer runs the emulator on, and the only
//! one on which a published pre-signed address has to be redeemable.
//!
//! RULE: `UserImportJobType.PreSignedUrl` is "the Amazon S3 pre-signed URL for CSV upload",
//! so a plain `PUT` of the CSV bytes to the address exactly as published — carrying the
//! server-side-encryption header that address signs and no credential of the caller's own —
//! is TAKEN (HTTP 200) and the object it wrote is the file the job imports: the start then
//! places one user of the pool per data row, `DescribeUserImportJob` settles on `Succeeded`
//! with `ImportedUsers` equal to the number of rows and `SkippedUsers`/`FailedUsers` zero,
//! every imported user is readable through `AdminGetUser` in the status that requires a
//! password reset, and a second start of the finished job is refused.
//!
//! The rows differ along what the rule generalises over: the columns the file carries (the
//! username alone, the attributes a client sets, and the pool's whole `GetCSVHeader`
//! template minus the password hash the job declares no algorithm for) and the number of
//! data rows it holds. Each row drives a job of its OWN, so no row's answer rests on how far
//! an earlier row's job had been moved.
//!
//! Every status the clock owes is waited for by POLLING for the condition, never by sleeping
//! for a span.

use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cognitoidentityprovider_awscognitoidentityproviderservice as cognito_idp;

use crate::user_import_csv_presigned_target::{
    authenticating_router, signed_call, signed_job, upload_object_path, ENCRYPTION_HEADER,
};

/// How long a poll for a status the clock owes keeps looking before it gives up. Generous:
/// the spans it waits out are a few seconds, and the loop stops as soon as the status holds.
const POLL_DEADLINE: Duration = Duration::from_secs(60);

/// How long one look at the stored job waits before the next one.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// The status an imported user is created in: "the user is confirmed, but the user must
/// request a code and reset their password before they can sign in" (`UserStatusType`).
const IMPORTED_USER_STATUS: &str = "RESET_REQUIRED";

/// The column of the import format that names the user a row creates (Amazon Cognito
/// Developer Guide, "Importing users into user pools from a CSV file").
const USERNAME_COLUMN: &str = "cognito:username";

/// The column of that format a row states the user's MFA state in.
const MFA_COLUMN: &str = "cognito:mfa_enabled";

/// The column of the pool's own template a row carries a password HASH in, which a job
/// declaring no `PasswordHashingAlgorithm` has nothing to put in — so a file built from the
/// template drops it.
const PASSWORD_HASH_COLUMN: &str = "password_hash";

/// One row of the table: the columns its file carries and the users it names.
struct Upload {
    case: &'static str,
    /// The columns of the file, or `None` for the pool's whole `GetCSVHeader` template with
    /// [`PASSWORD_HASH_COLUMN`] dropped.
    columns: Option<Vec<&'static str>>,
    /// One entry per data row: the username, and the value of every column after the first.
    users: Vec<(&'static str, Vec<&'static str>)>,
}

/// The table.
fn uploads() -> Vec<Upload> {
    vec![
        Upload {
            case: "a file naming one user by the username column alone",
            columns: Some(vec![USERNAME_COLUMN]),
            users: vec![("alice", Vec::new())],
        },
        Upload {
            case: "a file naming two users with the attributes a client sets",
            columns: Some(vec![USERNAME_COLUMN, "email", "email_verified", MFA_COLUMN]),
            users: vec![
                ("bob", vec!["bob@example.com", "true", "false"]),
                ("carol", vec!["carol@example.com", "false", "false"]),
            ],
        },
        Upload {
            case: "a file built from the pool's whole template",
            columns: None,
            users: vec![("dave", Vec::new())],
        },
    ]
}

/// The CSV file `row` describes, for a pool whose template is `template`: the header row,
/// then one record per user — the username under the column that names it, and the row's
/// remaining values under the other columns in the order they appear.
fn csv_of(row: &Upload, template: &[String]) -> (Vec<String>, String) {
    let columns: Vec<String> = match &row.columns {
        Some(columns) => columns.iter().map(|column| (*column).to_string()).collect(),
        None => template
            .iter()
            .filter(|column| *column != PASSWORD_HASH_COLUMN)
            .cloned()
            .collect(),
    };
    let mut file = columns.join(",");
    file.push('\n');
    for (username, values) in &row.users {
        let mut record: Vec<String> = Vec::with_capacity(columns.len());
        let mut next = values.iter();
        for column in &columns {
            let value = match column.as_str() {
                USERNAME_COLUMN => (*username).to_string(),
                _ => next.next().copied().unwrap_or("").to_string(),
            };
            record.push(value);
        }
        file.push_str(&record.join(","));
        file.push('\n');
    }
    (columns, file)
}

/// Follow `url` with a plain `PUT` of `file`, exactly as a client follows a pre-signed
/// address: at the address as published, carrying the header its signature binds and no
/// credential of the caller's own.
async fn put_to_published_address(
    router: &MultiServiceRouter,
    url: &str,
    file: &str,
) -> (u16, String) {
    let authority = url
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or_default()
        .to_string();
    let request = http::Request::builder()
        .method("PUT")
        .uri(url)
        .header("host", authority)
        .header(ENCRYPTION_HEADER.0, ENCRYPTION_HEADER.1)
        .body(Bytes::from(file.to_string()))
        .expect("the request is well formed");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// Read the stored job until its `Status` is one the clock no longer owes a move from, and
/// answer it as it read then.
///
/// The CONDITION is what this waits for, not a span of time.
async fn settled_job(
    router: &MultiServiceRouter,
    case: &str,
    user_pool_id: &str,
    job_id: &str,
) -> Value {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let (status, payload) = signed_call(
            router,
            "DescribeUserImportJob",
            &json!({ "UserPoolId": user_pool_id, "JobId": job_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the job must be readable, got {status} with {payload}"
        );
        let job = payload["UserImportJob"].clone();
        let reported = job["Status"].as_str().unwrap_or_default().to_string();
        if reported == cognito_idp::state::JOB_STATUS_SUCCEEDED
            || reported == cognito_idp::state::JOB_STATUS_FAILED
        {
            return job;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the job to settle, last read {job}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The whole documented procedure: create the job, write its CSV to the address the create
/// published, start the import, and read back what it placed.
#[tokio::test]
async fn the_published_address_takes_the_csv_the_job_then_imports() {
    let router = authenticating_router();
    let (status, created_pool) = signed_call(
        &router,
        "CreateUserPool",
        &json!({ "PoolName": "presigned-import-pool" }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the pool must be created, got {status} with {created_pool}"
    );
    let user_pool_id = created_pool["UserPool"]["Id"]
        .as_str()
        .expect("a minted pool id")
        .to_string();

    // The columns a client builds its file from are the pool's own
    // (`GetCSVHeader` answers "the header information of the CSV file for the user import
    // job"), read through the operation that publishes them.
    let (status, header) = signed_call(
        &router,
        "GetCSVHeader",
        &json!({ "UserPoolId": user_pool_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the pool must publish its CSV header, got {status} with {header}"
    );
    let template: Vec<String> = header["CSVHeader"]
        .as_array()
        .unwrap_or_else(|| panic!("the header is a list of columns, got {header}"))
        .iter()
        .filter_map(|column| column.as_str().map(str::to_string))
        .collect();
    assert!(
        template.iter().any(|column| column == USERNAME_COLUMN),
        "the template names the username column, got {template:?}"
    );

    for (index, row) in uploads().into_iter().enumerate() {
        let case = row.case;
        let job = signed_job(&router, &user_pool_id, &format!("import-job-{index}")).await;

        // The address the create published addresses THIS job's object in the store.
        assert!(
            job.url
                .contains(&upload_object_path(&user_pool_id, &job.job_id)),
            "case {case:?}: the published address must name this job's upload object, got {}",
            job.url
        );

        // The upload: a plain `PUT` of the file to the address exactly as published.
        let (columns, file) = csv_of(&row, &template);
        let (status, body) = put_to_published_address(&router, &job.url, &file).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the published address must take the CSV over columns {columns:?}, \
             got {status} with {body:?}"
        );

        // The start reads the object that write left behind.
        let (status, started) = signed_call(
            &router,
            "StartUserImportJob",
            &json!({ "UserPoolId": user_pool_id, "JobId": job.job_id }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the job whose file arrived must start, got {status} with {started}"
        );

        // The run placed one user per data row, and the job reports that run.
        let settled = settled_job(&router, case, &user_pool_id, &job.job_id).await;
        let expected = i64::try_from(row.users.len()).expect("a row count");
        assert_eq!(
            (
                settled["Status"].as_str(),
                settled["ImportedUsers"].as_i64(),
                settled["SkippedUsers"].as_i64(),
                settled["FailedUsers"].as_i64(),
            ),
            (
                Some(cognito_idp::state::JOB_STATUS_SUCCEEDED),
                Some(expected),
                Some(0),
                Some(0),
            ),
            "case {case:?}: expected a Succeeded job reporting {expected} imported users, got \
             {settled}"
        );

        // Every user the file named is a user of the pool now, in the status an imported
        // user is created in.
        for (username, _) in &row.users {
            let (status, user) = signed_call(
                &router,
                "AdminGetUser",
                &json!({ "UserPoolId": user_pool_id, "Username": username }),
            )
            .await;
            assert_eq!(
                (status, user["UserStatus"].as_str()),
                (200, Some(IMPORTED_USER_STATUS)),
                "case {case:?}: the imported user {username:?} must be readable in \
                 {IMPORTED_USER_STATUS}, got {status} with {user}"
            );
        }

        // And the finished job cannot be started again: only a job still waiting to be
        // started has an import to begin.
        let (status, refused) = signed_call(
            &router,
            "StartUserImportJob",
            &json!({ "UserPoolId": user_pool_id, "JobId": job.job_id }),
        )
        .await;
        assert_eq!(
            (
                status,
                refused["__type"].as_str(),
                refused["message"].as_str(),
            ),
            (
                400,
                Some("PreconditionNotMetException"),
                Some(
                    cognito_idp::state::job_not_in_created_state_message(&job.job_id).as_str()
                ),
            ),
            "case {case:?}: a finished job must refuse a second start, got {status} with \
             {refused}"
        );
    }
}
