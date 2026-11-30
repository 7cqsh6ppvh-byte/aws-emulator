// SPDX-License-Identifier: CC0-1.0

//! The identity context an MWAA Serverless workflow version and workflow run carry
//! beside the execution role, over the assembled emulator.
//!
//! `OnBehalfOf` "specifies whether scheduled runs of a workflow carry identity context in
//! addition to the execution role": `EXECUTION_ROLE` (the default) "specifies that
//! scheduled runs use only the execution role of the workflow", and `ORIGIN_IDENTITY`
//! that they "use the execution role of the workflow, with the identity context from the
//! request that created the workflow version attached"
//! (`smithy_query(query="shape", shape="OnBehalfOfIdentity",
//! model_path="services/service-com-amazonaws-mwaaserverless-amazonmwaaserverless/smithy-model/com-amazonaws-mwaaserverless-amazonmwaaserverless.json")`).
//!
//! The rules asserted here, each over a TABLE rather than against one request:
//!
//! 1. A version freezes the identity context of the request that created it exactly when
//!    that request asked for `ORIGIN_IDENTITY` and carried one; `GetWorkflow` reports
//!    that context (`OnBehalfOf.Subject`) and its lifetime (`IdentityContextStatus`) only
//!    for such a version, whichever version a read names. Asking for the value at all
//!    requires what the member documents — "to use this value, the workflow definition
//!    must include a schedule. The credentials that you sign the request with must also
//!    include identity context" — and a request that cannot satisfy it is refused with
//!    the modelled `ValidationException` rather than served a version whose scheduled runs
//!    carry nothing.
//! 2. A version is immutable, so each version reports the context of ITS own create or
//!    update and nothing a later call carries.
//! 3. `IdentityContextStatus` is `ACTIVE` while scheduled runs can still carry the
//!    context and `EXPIRED` once they cannot — with the reason the member documents and
//!    the instant past which it cannot be renewed — and an expired context's scheduled
//!    runs "can't carry the identity context, and they fail".
//! 4. A run reports the context it EXECUTES with: a run the workflow's trigger fired
//!    carries the one its version froze, and a run a caller started carries the one that
//!    caller's own request carried, "whatever the `OnBehalfOf` value of the workflow is".
//! 5. A value outside the `OnBehalfOfIdentity` set is the modelled `ValidationException`
//!    on both operations that carry the member.
//!
//! This is a cross-service suite because an identity context is an IAM Identity Center
//! identity: it exists in this emulator only as a sign-in the Identity Center portal
//! issued a role credential to, so the portal is mounted beside MWAA Serverless and
//! Amazon S3 (where a definition object lives) on ONE engine, exactly the way
//! `core/router/src/lib.rs` mounts every service.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use service_com_amazonaws_mwaaserverless_amazonmwaaserverless::state::origin_identity::{
    EXPIRED_REASON, EXPIRED_SCHEDULED_RUN_MESSAGE, IDENTITY_CONTEXT_ACTIVE,
    IDENTITY_CONTEXT_EXPIRED, ON_BEHALF_OF_EXECUTION_ROLE, ON_BEHALF_OF_MEMBER,
    ON_BEHALF_OF_ORIGIN_IDENTITY,
};
use service_com_amazonaws_mwaaserverless_amazonmwaaserverless::state::{
    Workflow, RUN_STATUS_FAILED, RUN_TYPE_ON_DEMAND, RUN_TYPE_SCHEDULED,
};
use service_com_amazonaws_mwaaserverless_amazonmwaaserverless::ComAmazonawsMwaaserverlessAmazonmwaaserverlessState;
use service_com_amazonaws_sso_swbportalservice::state::{
    self as identity_center_portal, RoleCredentialRecord,
};
use smithy_server_runtime::MultiServiceRouter;

/// The regional endpoint every request here is signed for.
const REGION: &str = "us-west-2";

/// The bucket every definition below is staged in.
const BUCKET: &str = "mwaa-serverless-origin-identity";

/// An IAM role ARN of this account, as the modelled `RoleARN` writes one
/// (`smithy_query(query="shape", shape="RoleARN")`).
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/mwaa-serverless-exec";

/// A definition that DECLARES a schedule, so the service configures a trigger for the
/// version that snapshots it and that trigger produces runs of its own.
const DECLARES_A_SCHEDULE: &str = "name: nightly\nschedule: \"0 3 * * *\"\ntasks:\n  - id: extract\n";

/// A definition declaring NO schedule at all, so the version that snapshots it is left to
/// be started by a caller: the case `ORIGIN_IDENTITY` may not be asked for.
const DECLARES_NO_SCHEDULE: &str = "name: nightly\ntasks:\n  - id: extract\n";

/// The object key that definition is staged at.
const UNSCHEDULED_KEY: &str = "dags/unscheduled.yaml";

/// How long a seeded sign-in lasts where no test may see it lapse. The sign-in session
/// length is a directory setting in IAM Identity Center, so a fixture picks one.
const LONG_SESSION: Duration = Duration::from_secs(8 * 60 * 60);

/// The account the portal assigns a role in: this emulator's own, which is the account
/// every ARN it mints carries.
const ACCOUNT: &str = "000000000000";

/// The role a signed-in user holds in that account.
const ROLE: &str = "MWAAServerlessUser";

/// An access key id the Identity Center portal did NOT issue, so a request signed with it
/// carries no identity context at all.
const UNFEDERATED_KEY_ID: &str = "AKIDEMULATOR";

/// How closely two polls of a condition are taken, and how many times. The budget is
/// deliberately generous: it bounds a condition that has to HOLD, not how fast the host
/// runs, and each wait returns as soon as the condition does hold.
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const POLLS: usize = 1_200;

/// MWAA Serverless, Amazon S3 (a definition is an object a version snapshots) and the IAM
/// Identity Center portal (where an identity context lives) on ONE shared engine.
fn emulator_on(engine: Arc<engine::InMemoryEngine>) -> MultiServiceRouter {
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_mwaaserverless_amazonmwaaserverless::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_sso_swbportalservice::EmulatedService::new(engine),
    );
    router
}

/// One emulator with the definition bucket created and one definition staged, so nothing
/// one test stored can answer another's read.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    /// A fresh emulator holding [`DEFINITION_KEY`] as [`DECLARES_A_SCHEDULE`] and
    /// [`UNSCHEDULED_KEY`] as [`DECLARES_NO_SCHEDULE`].
    async fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let router = emulator_on(Arc::clone(&engine));
        create_bucket(&router).await;
        stage(&router, DEFINITION_KEY, DECLARES_A_SCHEDULE).await;
        stage(&router, UNSCHEDULED_KEY, DECLARES_NO_SCHEDULE).await;
        Self { router, engine }
    }

    /// Call one MWAA Serverless operation, signed with `access_key_id`.
    async fn call(&self, access_key_id: &str, operation: &str, body: Value) -> (u16, Value) {
        call(&self.router, access_key_id, operation, body).await
    }

    /// Create a workflow from the staged schedule-declaring definition and answer its ARN.
    async fn create(&self, access_key_id: &str, name: &str, on_behalf_of: Option<&str>) -> String {
        let (status, created) = self
            .call(
                access_key_id,
                "CreateWorkflow",
                create_body(name, DEFINITION_KEY, on_behalf_of),
            )
            .await;
        assert_eq!(
            status, 200,
            "setup {name:?}: expected CreateWorkflow to succeed, got {status} {created:?}"
        );
        created["WorkflowArn"]
            .as_str()
            .expect("a created workflow has an ARN")
            .to_string()
    }

    /// `GetWorkflow` for `arn`, naming `version` when a row reads one version in
    /// particular rather than the workflow's latest.
    async fn get_workflow(&self, access_key_id: &str, arn: &str, version: Option<&str>) -> Value {
        let mut body = json!({"WorkflowArn": arn});
        if let Some(version) = version {
            body["WorkflowVersion"] = json!(version);
        }
        let (status, fetched) = self.call(access_key_id, "GetWorkflow", body).await;
        assert_eq!(
            status, 200,
            "expected GetWorkflow to succeed, got {status} {fetched:?}"
        );
        fetched
    }
}

/// The object key every workflow here takes its definition from.
const DEFINITION_KEY: &str = "dags/nightly.yaml";

/// The `CreateWorkflow` body for a workflow of the definition staged at `key`, carrying
/// `OnBehalfOf` only when the row names one.
fn create_body(name: &str, key: &str, on_behalf_of: Option<&str>) -> Value {
    let mut body = json!({
        "Name": name,
        "DefinitionS3Location": {"Bucket": BUCKET, "ObjectKey": key},
        "RoleArn": ROLE_ARN,
    });
    if let Some(value) = on_behalf_of {
        body["OnBehalfOf"] = json!(value);
    }
    body
}

/// The `UpdateWorkflow` body for the same configuration, carrying `OnBehalfOf` only when
/// the row names one.
fn update_body(arn: &str, on_behalf_of: Option<&str>) -> Value {
    let mut body = json!({
        "WorkflowArn": arn,
        "DefinitionS3Location": {"Bucket": BUCKET, "ObjectKey": DEFINITION_KEY},
        "RoleArn": ROLE_ARN,
    });
    if let Some(value) = on_behalf_of {
        body["OnBehalfOf"] = json!(value);
    }
    body
}

/// A SigV4 `Authorization` header naming `access_key_id` and the service that routes the
/// request. The signature is never checked: request authentication is off.
fn authorization(service: &str, access_key_id: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20240101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=00"
    )
}

/// Call one MWAA Serverless operation over its `awsJson1_0` wire.
async fn call(
    router: &MultiServiceRouter,
    access_key_id: &str,
    operation: &str,
    body: Value,
) -> (u16, Value) {
    let payload = serde_json::to_vec(&body).expect("serialize the request body");
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("airflow-serverless.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("AmazonMWAAServerless.{operation}"))
        .header(
            "authorization",
            authorization("airflow-serverless", access_key_id),
        )
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// Create [`BUCKET`], naming its location constraint, because Amazon S3 serves a create
/// that names none only at the endpoint the unspecified constraint stands for.
async fn create_bucket(router: &MultiServiceRouter) {
    let status = s3(
        router,
        &format!("/{BUCKET}"),
        format!(
            "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             <LocationConstraint>{REGION}</LocationConstraint>\
             </CreateBucketConfiguration>"
        )
        .as_bytes(),
    )
    .await;
    assert_eq!(status, 200, "setup: the bucket must be created, got {status}");
}

/// Store `content` at `key` in [`BUCKET`].
async fn stage(router: &MultiServiceRouter, key: &str, content: &str) {
    let status = s3(router, &format!("/{BUCKET}/{key}"), content.as_bytes()).await;
    assert_eq!(
        status, 200,
        "setup {key:?}: the definition must be stored, got {status}"
    );
}

/// One path-style request to the emulator's Amazon S3 front door.
async fn s3(router: &MultiServiceRouter, path: &str, body: &[u8]) -> u16 {
    let request = http::Request::builder()
        .method("PUT")
        .uri(format!("https://s3.{REGION}.amazonaws.com{path}"))
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3", UNFEDERATED_KEY_ID))
        .body(bytes::Bytes::copy_from_slice(body))
        .expect("a well-formed request");
    router.dispatch(request).await.status().as_u16()
}

/// Federate `access_key_id`: record the Identity Center sign-in of `subject` that issued
/// it, lasting `session`, and answer the instant that sign-in ends.
///
/// What it seeds is what a `GetRoleCredentials` call leaves behind — an account with a
/// role assigned in it, a sign-in session, and the role credential issued to it — through
/// the portal's own public seeding accessors, on the SAME engine MWAA Serverless reads.
fn federate(
    engine: &Arc<engine::InMemoryEngine>,
    access_key_id: &str,
    subject: &str,
    session: Duration,
) -> SystemTime {
    let state = identity_center_portal::service_state(&**engine).expect("the portal store");
    let mut store = state.lock();
    let access_token = format!("sso-access-token-{access_key_id}");
    store.put_account(ACCOUNT, "Emulator", "mwaa-serverless@example.com");
    store.put_session(
        &access_token,
        subject.to_string(),
        [(ACCOUNT, [ROLE])],
        session,
    );
    // The credential itself outlasts the sign-in it was issued to, because a credential
    // already minted "goes on working for the rest of its own duration": the limit under
    // test is the SIGN-IN's, so nothing here can end earlier than it.
    store.issued_credentials.insert(
        (access_token.clone(), ACCOUNT.to_string(), ROLE.to_string()),
        RoleCredentialRecord {
            access_key_id: access_key_id.to_string(),
            // The portal mints both secrets from the emulator's credential store; a
            // fixture that seeds the record names them, and nothing here signs with them.
            secret_access_key: format!("secret-for-{access_key_id}"),
            session_token: format!("session-token-for-{access_key_id}"),
            expiration_millis: identity_center_portal::epoch_millis(
                SystemTime::now() + LONG_SESSION,
            ),
        },
    );
    store
        .sessions
        .get(&access_token)
        .expect("the seeded sign-in")
        .expires_at
}

/// Federate `access_key_id` whose sign-in has ALREADY run out: the record the clock leaves
/// behind once a sign-in's own duration is past, while the credential issued to it goes on
/// working — which is the state an identity context is in once it "reached its maximum
/// lifetime".
fn federate_with_a_lapsed_sign_in(
    engine: &Arc<engine::InMemoryEngine>,
    access_key_id: &str,
    subject: &str,
) {
    federate(engine, access_key_id, subject, LONG_SESSION);
    let state = identity_center_portal::service_state(&**engine).expect("the portal store");
    let mut store = state.lock();
    store
        .sessions
        .get_mut(&format!("sso-access-token-{access_key_id}"))
        .expect("the seeded sign-in")
        .expires_at = SystemTime::now() - Duration::from_secs(1);
}

/// The lifetime the version `version` of `arn` froze for its identity context, and `None`
/// for a version that froze none.
///
/// Read out of the store because no modelled reader reports the stored instant itself:
/// what a reader reports is the date-time it renders and the status derived from it.
fn frozen_identity_expiry(
    engine: &Arc<engine::InMemoryEngine>,
    arn: &str,
    version: &str,
) -> Option<SystemTime> {
    let state = engine.state::<ComAmazonawsMwaaserverlessAmazonmwaaserverlessState>();
    let store = state.lock();
    store
        .workflows
        .get(arn)?
        .versions
        .iter()
        .find(|record| record.version == version)?
        .snapshot
        .identity_context
        .as_ref()
        .map(|context| context.expires_at)
}

/// Park the trigger of `arn` beyond the horizon of a test, so a firing happens only where
/// a row asks for one ([`owe_a_firing`]) rather than whenever a period elapses.
fn park_trigger(engine: &Arc<engine::InMemoryEngine>, arn: &str) {
    let state = engine.state::<ComAmazonawsMwaaserverlessAmazonmwaaserverlessState>();
    let mut store = state.lock();
    let workflow: &mut Workflow = store.workflows.get_mut(arn).expect("the created workflow");
    assert!(
        workflow.next_scheduled_run_at.is_some(),
        "setup: the definition declares a schedule, so the workflow has a trigger"
    );
    workflow.next_scheduled_run_at = Some(SystemTime::now() + Duration::from_secs(3_600));
}

/// Make the trigger of `arn` owe a firing at once, so the automated run it produces is
/// materialised by the next call instead of a test waiting a period for it.
fn owe_a_firing(engine: &Arc<engine::InMemoryEngine>, arn: &str) {
    let state = engine.state::<ComAmazonawsMwaaserverlessAmazonmwaaserverlessState>();
    let mut store = state.lock();
    let workflow: &mut Workflow = store.workflows.get_mut(arn).expect("the created workflow");
    assert!(
        workflow.next_scheduled_run_at.is_some(),
        "setup: the definition declares a schedule, so the workflow has a trigger"
    );
    workflow.next_scheduled_run_at = Some(SystemTime::now() - Duration::from_millis(1));
}

/// The runs a listing reports for `arn`, over the wire.
async fn listed_runs(emulator: &Emulator, access_key_id: &str, arn: &str) -> Vec<Value> {
    let (status, listed) = emulator
        .call(access_key_id, "ListWorkflowRuns", json!({"WorkflowArn": arn}))
        .await;
    assert_eq!(
        status, 200,
        "expected ListWorkflowRuns to succeed, got {status} {listed:?}"
    );
    listed["WorkflowRuns"].as_array().cloned().unwrap_or_default()
}

/// `GetWorkflowRun` for one run.
async fn get_run(emulator: &Emulator, access_key_id: &str, arn: &str, run_id: &str) -> Value {
    let (status, run) = emulator
        .call(
            access_key_id,
            "GetWorkflowRun",
            json!({"WorkflowArn": arn, "RunId": run_id}),
        )
        .await;
    assert_eq!(
        status, 200,
        "expected GetWorkflowRun to succeed, got {status} {run:?}"
    );
    run
}

/// The first run of `arn` the trigger produced, waiting for the CONDITION that one is
/// reported rather than for a fixed time.
async fn scheduled_run_id(emulator: &Emulator, access_key_id: &str, arn: &str, case: &str) -> String {
    for _ in 0..POLLS {
        let runs = listed_runs(emulator, access_key_id, arn).await;
        if let Some(run) = runs
            .iter()
            .find(|run| run["RunType"].as_str() == Some(RUN_TYPE_SCHEDULED))
        {
            return run["RunId"]
                .as_str()
                .expect("a reported run has an id")
                .to_string();
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: expected the trigger to produce a scheduled run");
}

/// The run `run_id` once it reports the status it never leaves, waiting for that CONDITION
/// rather than for a fixed time.
async fn run_in_status(
    emulator: &Emulator,
    access_key_id: &str,
    arn: &str,
    run_id: &str,
    status: &str,
    case: &str,
) -> Value {
    let mut last = Value::Null;
    for _ in 0..POLLS {
        last = get_run(emulator, access_key_id, arn, run_id).await;
        if last["RunDetail"]["RunState"].as_str() == Some(status) {
            return last;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case {case:?}: expected the run to reach {status}, got {last:?}");
}

/// The `Subject` a reported `OnBehalfOf` carries, and `None` where the member is absent.
fn reported_subject(reported: &Value) -> Option<&str> {
    reported["OnBehalfOf"]["Subject"].as_str()
}

#[tokio::test]
async fn a_version_freezes_the_identity_context_its_request_asked_for_and_carried() {
    // The rule generalises over BOTH halves of "the request asked for it and carried
    // one": which `OnBehalfOf` value the request named (absent, each value of the
    // modelled set) and whether the credential it was signed with carries an identity
    // context at all. Rows: (case, OnBehalfOf, the signing key id, the subject it speaks
    // for, whether a context is reported).
    let rows: [(&str, Option<&str>, &str, Option<&str>); 5] = [
        (
            "ORIGIN_IDENTITY signed by a federated caller",
            Some(ON_BEHALF_OF_ORIGIN_IDENTITY),
            "AKIDFEDERATED0001",
            Some("analyst@example.com"),
        ),
        (
            "ORIGIN_IDENTITY signed by another federated caller, so the subject is that \
             caller's own",
            Some(ON_BEHALF_OF_ORIGIN_IDENTITY),
            "AKIDFEDERATED0002",
            Some("operator@example.com"),
        ),
        (
            "the modelled default, named explicitly, by a federated caller",
            Some(ON_BEHALF_OF_EXECUTION_ROLE),
            "AKIDFEDERATED0003",
            None,
        ),
        (
            "no OnBehalfOf member at all, by a federated caller",
            None,
            "AKIDFEDERATED0004",
            None,
        ),
        (
            "no OnBehalfOf member at all, by a caller carrying no identity context",
            None,
            UNFEDERATED_KEY_ID,
            None,
        ),
    ];

    for (case, on_behalf_of, access_key_id, expected) in rows {
        let emulator = Emulator::new().await;
        // Every caller but the unfederated one signs in through the portal first, under
        // the subject the row expects its context to carry (a row that expects none still
        // signs in: what decides the answer is then the `OnBehalfOf` value alone).
        let signed_in = (access_key_id != UNFEDERATED_KEY_ID).then(|| {
            federate(
                &emulator.engine,
                access_key_id,
                expected.unwrap_or("signed-in@example.com"),
                LONG_SESSION,
            )
        });
        let arn = emulator
            .create(access_key_id, "identityContext", on_behalf_of)
            .await;
        park_trigger(&emulator.engine, &arn);

        // Read both ways a caller can address a version: the workflow's latest, and the
        // version named outright.
        let latest = emulator.get_workflow(access_key_id, &arn, None).await;
        let version = latest["WorkflowVersion"]
            .as_str()
            .expect("a workflow reports its version")
            .to_string();
        let named = emulator
            .get_workflow(access_key_id, &arn, Some(&version))
            .await;

        for (how, reported) in [("the latest version", &latest), ("the version named", &named)] {
            assert_eq!(
                reported_subject(reported),
                expected,
                "case {case:?} / {how}: expected OnBehalfOf.Subject {expected:?}, got {:?}",
                reported["OnBehalfOf"]
            );
            match expected {
                Some(_) => {
                    assert_eq!(
                        reported["IdentityContextStatus"]["Status"].as_str(),
                        Some(IDENTITY_CONTEXT_ACTIVE),
                        "case {case:?} / {how}: a context inside its lifetime is ACTIVE, got {:?}",
                        reported["IdentityContextStatus"]
                    );
                    assert!(
                        reported["IdentityContextStatus"]["Reason"].is_null(),
                        "case {case:?} / {how}: a reason is reported only for EXPIRED, got {:?}",
                        reported["IdentityContextStatus"]["Reason"]
                    );
                    assert!(
                        reported["IdentityContextStatus"]["ExpiresAt"]
                            .as_str()
                            .is_some_and(|at| at.contains('T')),
                        "case {case:?} / {how}: expected an ISO 8601 date-time ExpiresAt, got {:?}",
                        reported["IdentityContextStatus"]["ExpiresAt"]
                    );
                }
                None => assert!(
                    reported["IdentityContextStatus"].is_null(),
                    "case {case:?} / {how}: a version carrying no context reports no status, \
                     got {:?}",
                    reported["IdentityContextStatus"]
                ),
            }
        }

        // The lifetime a reported context carries is the SIGN-IN's own, which is the
        // limit IAM Identity Center configures for it.
        if expected.is_some() {
            let frozen = frozen_identity_expiry(&emulator.engine, &arn, &version);
            assert_eq!(
                frozen, signed_in,
                "case {case:?}: expected the context's lifetime to be the sign-in's own \
                 {signed_in:?}, got {frozen:?}"
            );
        }
    }
}

#[tokio::test]
async fn each_version_reports_the_identity_context_of_the_request_that_created_it() {
    let emulator = Emulator::new().await;
    let first_key = "AKIDFEDERATED0101";
    let second_key = "AKIDFEDERATED0102";
    federate(&emulator.engine, first_key, "first@example.com", LONG_SESSION);
    federate(
        &emulator.engine,
        second_key,
        "second@example.com",
        LONG_SESSION,
    );

    let arn = emulator
        .create(first_key, "perVersion", Some(ON_BEHALF_OF_ORIGIN_IDENTITY))
        .await;
    park_trigger(&emulator.engine, &arn);
    let first_version = emulator
        .get_workflow(first_key, &arn, None)
        .await["WorkflowVersion"]
        .as_str()
        .expect("a workflow reports its version")
        .to_string();

    // Rows: each update, by whom, with which `OnBehalfOf`, and the subject the version it
    // appends must report. A version is immutable, so the first version's own answer is
    // re-read after every one of them.
    let rows: [(&str, &str, Option<&str>, Option<&str>); 3] = [
        (
            "an update by another federated caller freezes ITS identity",
            second_key,
            Some(ON_BEHALF_OF_ORIGIN_IDENTITY),
            Some("second@example.com"),
        ),
        (
            "an update that asks for the default freezes no context",
            second_key,
            Some(ON_BEHALF_OF_EXECUTION_ROLE),
            None,
        ),
        (
            "an update that asks for the identity again freezes the caller's own",
            first_key,
            Some(ON_BEHALF_OF_ORIGIN_IDENTITY),
            Some("first@example.com"),
        ),
    ];

    for (case, access_key_id, on_behalf_of, expected) in rows {
        let (status, updated) = emulator
            .call(
                access_key_id,
                "UpdateWorkflow",
                update_body(&arn, on_behalf_of),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected UpdateWorkflow to succeed, got {status} {updated:?}"
        );

        let latest = emulator.get_workflow(access_key_id, &arn, None).await;
        assert_eq!(
            reported_subject(&latest),
            expected,
            "case {case:?}: expected the appended version to report {expected:?}, got {:?}",
            latest["OnBehalfOf"]
        );

        let first = emulator
            .get_workflow(access_key_id, &arn, Some(&first_version))
            .await;
        assert_eq!(
            reported_subject(&first),
            Some("first@example.com"),
            "case {case:?}: the first version is immutable and keeps its own context, got {:?}",
            first["OnBehalfOf"]
        );
    }
}

#[tokio::test]
async fn an_identity_context_past_its_lifetime_is_expired_and_its_scheduled_runs_fail() {
    let emulator = Emulator::new().await;
    let access_key_id = "AKIDFEDERATED0201";
    federate_with_a_lapsed_sign_in(&emulator.engine, access_key_id, "lapsing@example.com");
    let arn = emulator
        .create(access_key_id, "lapsing", Some(ON_BEHALF_OF_ORIGIN_IDENTITY))
        .await;
    park_trigger(&emulator.engine, &arn);

    let reported = emulator.get_workflow(access_key_id, &arn, None).await;
    let status = &reported["IdentityContextStatus"];
    assert_eq!(
        status["Status"].as_str(),
        Some(IDENTITY_CONTEXT_EXPIRED),
        "case the lapsed context: expected EXPIRED, got {status:?}"
    );
    assert_eq!(
        status["Reason"].as_str(),
        Some(EXPIRED_REASON),
        "case the lapsed context: expected the reason the member documents, got {status:?}"
    );
    assert!(
        status["ExpiresAt"].as_str().is_some_and(|at| at.contains('T')),
        "case the lapsed context: an expired context still reports the limit it reached, \
         got {status:?}"
    );
    // The context itself is still the one the version froze: what lapsed is its lifetime.
    assert_eq!(
        reported_subject(&reported),
        Some("lapsing@example.com"),
        "case the lapsed context: expected the frozen subject, got {:?}",
        reported["OnBehalfOf"]
    );

    owe_a_firing(&emulator.engine, &arn);
    let run_id = scheduled_run_id(&emulator, access_key_id, &arn, "the lapsed context").await;
    let run = run_in_status(
        &emulator,
        access_key_id,
        &arn,
        &run_id,
        RUN_STATUS_FAILED,
        "the lapsed context",
    )
    .await;
    assert!(
        run["OnBehalfOf"].is_null(),
        "case the lapsed context: a run that could not carry the context reports none, got {:?}",
        run["OnBehalfOf"]
    );
    assert_eq!(
        run["RunDetail"]["ErrorMessage"].as_str(),
        Some(EXPIRED_SCHEDULED_RUN_MESSAGE),
        "case the lapsed context: expected the run to fail on the expired context, got {:?}",
        run["RunDetail"]
    );
}

#[tokio::test]
async fn a_run_carries_the_identity_context_it_executes_with() {
    // Rows: (case, the OnBehalfOf the workflow was created with, who starts the run and
    // whether a caller or the trigger does, the subject the run must report).
    enum Started {
        /// The caller signing with this key id calls `StartWorkflowRun`.
        ByCaller(&'static str),
        /// The workflow's own trigger fires the run.
        ByTrigger,
    }

    let rows: [(&str, Option<&str>, Started, Option<&str>); 4] = [
        (
            "a caller's run carries that caller's identity whatever OnBehalfOf the \
             workflow has",
            None,
            Started::ByCaller("AKIDFEDERATED0301"),
            Some("starter@example.com"),
        ),
        (
            "a caller carrying no identity context starts a run that carries none",
            Some(ON_BEHALF_OF_ORIGIN_IDENTITY),
            Started::ByCaller(UNFEDERATED_KEY_ID),
            None,
        ),
        (
            "a scheduled run of a version that froze a context carries it",
            Some(ON_BEHALF_OF_ORIGIN_IDENTITY),
            Started::ByTrigger,
            Some("scheduler@example.com"),
        ),
        (
            "a scheduled run of a version on the modelled default carries none",
            Some(ON_BEHALF_OF_EXECUTION_ROLE),
            Started::ByTrigger,
            None,
        ),
    ];

    for (case, on_behalf_of, started, expected) in rows {
        let emulator = Emulator::new().await;
        let creator = "AKIDFEDERATED0300";
        federate(
            &emulator.engine,
            creator,
            "scheduler@example.com",
            LONG_SESSION,
        );
        if let Started::ByCaller(key_id) = &started {
            if *key_id != UNFEDERATED_KEY_ID {
                federate(&emulator.engine, key_id, "starter@example.com", LONG_SESSION);
            }
        }
        let arn = emulator.create(creator, "runIdentity", on_behalf_of).await;
        park_trigger(&emulator.engine, &arn);

        let (run_id, expected_type) = match &started {
            Started::ByCaller(key_id) => {
                let (status, run) = emulator
                    .call(key_id, "StartWorkflowRun", json!({"WorkflowArn": arn}))
                    .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected StartWorkflowRun to succeed, got {status} {run:?}"
                );
                (
                    run["RunId"]
                        .as_str()
                        .expect("a started run has an id")
                        .to_string(),
                    RUN_TYPE_ON_DEMAND,
                )
            }
            Started::ByTrigger => {
                owe_a_firing(&emulator.engine, &arn);
                (
                    scheduled_run_id(&emulator, creator, &arn, case).await,
                    RUN_TYPE_SCHEDULED,
                )
            }
        };

        let run = get_run(&emulator, creator, &arn, &run_id).await;
        assert_eq!(
            run["RunType"].as_str(),
            Some(expected_type),
            "case {case:?}: expected a {expected_type} run, got {:?}",
            run["RunType"]
        );
        assert_eq!(
            reported_subject(&run),
            expected,
            "case {case:?}: expected the run to report OnBehalfOf.Subject {expected:?}, got {:?}",
            run["OnBehalfOf"]
        );

        // A run reports the context it was recorded with however often it is read, and
        // whoever reads it.
        let again = get_run(&emulator, UNFEDERATED_KEY_ID, &arn, &run_id).await;
        assert_eq!(
            reported_subject(&again),
            expected,
            "case {case:?}: a second read by another caller answers the same, got {:?}",
            again["OnBehalfOf"]
        );
    }
}

#[tokio::test]
async fn a_value_outside_the_on_behalf_of_set_is_refused_by_both_operations() {
    // The values rows differ along: a value of another enum of this model, a lower-case
    // spelling of a value that IS in the set, and the empty string — none of them a
    // member of `OnBehalfOfIdentity`
    // (`smithy_query(query="shape", shape="OnBehalfOfIdentity")`: EXECUTION_ROLE,
    // ORIGIN_IDENTITY).
    let refused = [
        "AWS_MANAGED_KEY",
        "origin_identity",
        "ORIGIN_IDENTITY ",
        "",
    ];
    let emulator = Emulator::new().await;
    let access_key_id = "AKIDFEDERATED0401";
    federate(
        &emulator.engine,
        access_key_id,
        "refused@example.com",
        LONG_SESSION,
    );
    let arn = emulator.create(access_key_id, "refusals", None).await;
    park_trigger(&emulator.engine, &arn);

    for value in refused {
        for (operation, body) in [
            (
                "CreateWorkflow",
                create_body("refusedCreate", DEFINITION_KEY, Some(value)),
            ),
            ("UpdateWorkflow", update_body(&arn, Some(value))),
        ] {
            let case = format!("{operation} OnBehalfOf={value:?}");
            let (status, refusal) = emulator.call(access_key_id, operation, body).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected the modelled ValidationException status, got \
                 {status} {refusal:?}"
            );
            assert!(
                refusal["__type"]
                    .as_str()
                    .is_some_and(|shape| shape.ends_with("ValidationException")),
                "case {case:?}: expected a ValidationException, got {refusal:?}"
            );
            let named: Vec<&str> = refusal["FieldList"]
                .as_array()
                .map(|fields| {
                    fields
                        .iter()
                        .filter_map(|field| field["Name"].as_str())
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                named,
                vec!["OnBehalfOf"],
                "case {case:?}: expected the FieldList to name the offending member, got \
                 {refusal:?}"
            );
        }
    }

    // Nothing was written by any of them: the workflow still holds the one version its
    // create made, and it carries no identity context.
    let reported = emulator.get_workflow(access_key_id, &arn, None).await;
    assert!(
        reported["OnBehalfOf"].is_null() && reported["IdentityContextStatus"].is_null(),
        "case the refused values: the workflow must be unchanged, got {reported:?}"
    );
}

#[tokio::test]
async fn origin_identity_is_refused_by_a_request_that_cannot_satisfy_it() {
    // "To use this value, the workflow definition must include a schedule. The credentials
    // that you sign the request with must also include identity context"
    // (`smithy_query(query="doc", shape="CreateWorkflowRequest", member="OnBehalfOf")`, and
    // the same two sentences on `UpdateWorkflowRequest$OnBehalfOf`). The rows span the two
    // requirements independently and together, and the modelled default against the same
    // inputs — the requirements are that one value's, so a request leaving the default in
    // force is served whatever they are. Rows: (case, OnBehalfOf, the definition the
    // version would snapshot, the signing key id, whether that credential is federated,
    // the status both operations must answer).
    // One row: what the request asks for, the definition its version would snapshot, who
    // signs it, and the status both operations must answer.
    struct Asked {
        case: &'static str,
        on_behalf_of: Option<&'static str>,
        key: &'static str,
        access_key_id: &'static str,
        federated: bool,
        expected: u16,
    }

    let rows = [
        Asked {
            case: "ORIGIN_IDENTITY against a definition that declares no schedule",
            on_behalf_of: Some(ON_BEHALF_OF_ORIGIN_IDENTITY),
            key: UNSCHEDULED_KEY,
            access_key_id: "AKIDFEDERATED0501",
            federated: true,
            expected: 400,
        },
        Asked {
            case: "ORIGIN_IDENTITY signed by a caller carrying no identity context",
            on_behalf_of: Some(ON_BEHALF_OF_ORIGIN_IDENTITY),
            key: DEFINITION_KEY,
            access_key_id: UNFEDERATED_KEY_ID,
            federated: false,
            expected: 400,
        },
        Asked {
            case: "ORIGIN_IDENTITY with neither requirement met",
            on_behalf_of: Some(ON_BEHALF_OF_ORIGIN_IDENTITY),
            key: UNSCHEDULED_KEY,
            access_key_id: UNFEDERATED_KEY_ID,
            federated: false,
            expected: 400,
        },
        Asked {
            case: "ORIGIN_IDENTITY with both requirements met",
            on_behalf_of: Some(ON_BEHALF_OF_ORIGIN_IDENTITY),
            key: DEFINITION_KEY,
            access_key_id: "AKIDFEDERATED0502",
            federated: true,
            expected: 200,
        },
        Asked {
            case: "the modelled default against the same definition and credential",
            on_behalf_of: Some(ON_BEHALF_OF_EXECUTION_ROLE),
            key: UNSCHEDULED_KEY,
            access_key_id: UNFEDERATED_KEY_ID,
            federated: false,
            expected: 200,
        },
        Asked {
            case: "no OnBehalfOf member at all against the same definition and credential",
            on_behalf_of: None,
            key: UNSCHEDULED_KEY,
            access_key_id: UNFEDERATED_KEY_ID,
            federated: false,
            expected: 200,
        },
    ];

    for row in rows {
        let Asked {
            case,
            on_behalf_of,
            key,
            access_key_id,
            federated,
            expected,
        } = row;
        let emulator = Emulator::new().await;
        if federated {
            federate(
                &emulator.engine,
                access_key_id,
                "asking@example.com",
                LONG_SESSION,
            );
        }

        // Both operations that carry the member judge it the same way: the create, and an
        // update appending a version of the same definition to a workflow that already
        // exists.
        let standing = emulator.create(access_key_id, "standing", None).await;
        park_trigger(&emulator.engine, &standing);
        let mut update = update_body(&standing, on_behalf_of);
        update["DefinitionS3Location"] = json!({"Bucket": BUCKET, "ObjectKey": key});

        for (operation, body) in [
            (
                "CreateWorkflow",
                create_body("asked", key, on_behalf_of),
            ),
            ("UpdateWorkflow", update),
        ] {
            let case = format!("{case} / {operation}");
            let (status, answered) = emulator.call(access_key_id, operation, body).await;
            assert_eq!(
                status, expected,
                "case {case:?}: expected HTTP {expected}, got {status} {answered:?}"
            );
            if expected == 200 {
                continue;
            }
            assert!(
                answered["__type"]
                    .as_str()
                    .is_some_and(|shape| shape.ends_with("ValidationException")),
                "case {case:?}: expected the modelled ValidationException, got {answered:?}"
            );
            let named: Vec<&str> = answered["FieldList"]
                .as_array()
                .map(|fields| {
                    fields
                        .iter()
                        .filter_map(|field| field["Name"].as_str())
                        .collect()
                })
                .unwrap_or_default();
            assert_eq!(
                named,
                vec![ON_BEHALF_OF_MEMBER],
                "case {case:?}: expected the FieldList to name the offending member, got \
                 {answered:?}"
            );
        }

        if expected != 200 {
            // A refused request wrote nothing: the workflow the update addressed still
            // holds exactly the version its create made, and the name the create asked for
            // is still free.
            let versions = listed_versions(&emulator, access_key_id, &standing).await;
            assert_eq!(
                versions, 1,
                "case {case:?}: a refused update must append no version, got {versions}"
            );
            let (status, created) = emulator
                .call(
                    access_key_id,
                    "CreateWorkflow",
                    create_body("asked", key, None),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: a refused create must leave the name free, got {status} \
                 {created:?}"
            );
        }
    }
}

/// How many versions a listing reports for `arn`.
async fn listed_versions(emulator: &Emulator, access_key_id: &str, arn: &str) -> usize {
    let (status, listed) = emulator
        .call(
            access_key_id,
            "ListWorkflowVersions",
            json!({"WorkflowArn": arn}),
        )
        .await;
    assert_eq!(
        status, 200,
        "expected ListWorkflowVersions to succeed, got {status} {listed:?}"
    );
    listed["WorkflowVersions"]
        .as_array()
        .map_or(0, Vec::len)
}
