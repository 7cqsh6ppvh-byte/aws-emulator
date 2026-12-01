// SPDX-License-Identifier: CC0-1.0

//! The RESUME half of the paging rule every OFFSET-paged reader of Compute Optimizer shares,
//! driven over the wire of the assembled emulator.
//!
//! RULE: a reader of this service that walks its selection by OFFSET starts at the beginning
//! of that selection for a request carrying no `nextToken`, resumes at the offset a token this
//! service minted for the SAME operation and selection carries, and refuses any other value —
//! one no walk of this service minted, or one minted for another walk — with
//! `InvalidParameterValueException` and the one sentence this service words for a `nextToken`
//! it cannot resume, rather than answering it with a page of a different result set or an empty
//! final page a client would read as "the walk is finished".
//!
//! That rule lives in ONE place (`crate::state::resume_offset`, beside `offset_page`, which
//! states which items a page carries and the token that follows it), as its boundary-paged twin
//! does (`crate::state::decode_resource_page_token`, pinned by
//! `tests/all/compute_optimizer_boundary_paged_page_tail.rs`). What this suite pins is that
//! every reader that used to spell the resume check out for itself answers by that one rule.
//!
//! A cross-service suite is what can drive all five at once: the export-job reader reports the
//! jobs an `Export*Recommendations` created, and a job's destination is a bucket of the one
//! object store Amazon S3 holds — "Compute Optimizer does not create the S3 bucket for you" —
//! so both services are mounted on ONE engine, exactly as `core/router/src/lib.rs` mounts them,
//! and the destination is created over S3's own wire before any job names it.
//!
//! The rows span what the rule generalises over: the five readers, each walked at the page
//! sizes that split its sequence differently (one item at a time, two at a time, and the whole
//! sequence in one page), and the token forms a reader cannot resume (another reader's token,
//! and values no walk of this service minted).

use std::sync::Arc;

use aws_smithy_types::DateTime;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_computeoptimizer_computeoptimizerservice::state as compute_optimizer;

/// The Region every request below is signed for: the SigV4 credential scope is what routes a
/// request and names the regional endpoint it addressed.
const REGION: &str = "us-east-1";

/// The one account this emulator presents, and so the account that owns every resource here.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The sentence this service answers a `nextToken` it cannot resume with, spelled out here
/// rather than imported from the implementation so a wrong wording cannot make this suite
/// pass.
const INVALID_NEXT_TOKEN_MESSAGE: &str = "The value supplied for parameter nextToken is not valid.";

/// The destination bucket the export jobs below are created against, created over Amazon S3
/// before any job names it.
const BUCKET: &str = "offset-paged-resume";

/// The endpoint the Amazon S3 request below is addressed to (its `Host`), which is what makes
/// it a PATH-STYLE request: `PUT /<bucket>`.
const OBJECT_ENDPOINT_HOST: &str = "127.0.0.1:9297";

/// One offset-paged reader of Compute Optimizer: how to call it, where its page is reported,
/// and the member of an item that identifies it, so two reads can be compared item by item
/// without depending on anything a clock derives.
struct Reader {
    /// The operation name, as `X-Amz-Target` carries it.
    operation: &'static str,
    /// The request members other than `maxResults` and `nextToken`.
    request: Value,
    /// The output member the page is reported in.
    items: &'static str,
    /// The member of an item that identifies it.
    identity: &'static str,
}

/// Every reader of this service that resolves a `nextToken` into an OFFSET into its selected
/// sequence: the export-job reader, the organization enrollment reader, and the idle, license
/// and database recommendation readers.
///
/// The rows select over five unrelated kinds of record — jobs created at a regional endpoint,
/// the enrollment of an organization's member accounts, and three analyses of observed
/// workloads — because the rule is about the token a walk hands out, not about what a reader
/// reports.
fn readers() -> Vec<Reader> {
    vec![
        Reader {
            operation: "DescribeRecommendationExportJobs",
            request: json!({}),
            items: "recommendationExportJobs",
            identity: "jobId",
        },
        Reader {
            operation: "GetEnrollmentStatusesForOrganization",
            request: json!({}),
            items: "accountEnrollmentStatuses",
            identity: "accountId",
        },
        Reader {
            operation: "GetIdleRecommendations",
            request: json!({}),
            items: "idleRecommendations",
            identity: "resourceArn",
        },
        Reader {
            operation: "GetLicenseRecommendations",
            request: json!({}),
            items: "licenseRecommendations",
            identity: "resourceArn",
        },
        Reader {
            operation: "GetRDSDatabaseRecommendations",
            request: json!({}),
            items: "rdsDBRecommendations",
            identity: "resourceArn",
        },
    ]
}

/// A request carrying no `nextToken` starts the walk at the beginning of the selected sequence,
/// and a token the reader minted resumes it at exactly the item the page that handed it out
/// stopped before — the same way at every offset-paged reader.
#[tokio::test]
async fn every_offset_paged_reader_resumes_the_walk_its_token_minted() {
    let (router, _engine) = analysed_emulator().await;

    for reader in readers() {
        let unpaged = read(&router, &reader, "the unpaged read", None, None).await;
        let whole = page_of(&unpaged, &reader);
        let count = whole.len();
        assert!(
            count >= 2,
            "case {:?}: this fixture must hold at least two items for a resume to be observable, \
             got {whole:?}",
            reader.operation
        );
        assert!(
            unpaged["nextToken"].is_null(),
            "case {:?}: the whole sequence fits one default-sized page, got {unpaged}",
            reader.operation
        );

        for page_size in [1, 2, count] {
            let case = format!("{} / maxResults={page_size}", reader.operation);
            let mut walked: Vec<String> = Vec::new();
            let mut pages = 0_usize;
            let mut token: Option<String> = None;
            loop {
                let body = read(&router, &reader, &case, Some(page_size), token.as_deref()).await;
                let page = page_of(&body, &reader);
                let expected: Vec<String> = whole
                    .iter()
                    .skip(walked.len())
                    .take(page_size)
                    .cloned()
                    .collect();
                assert_eq!(
                    page, expected,
                    "case {case:?}: a page resuming at offset {} must hold {expected:?}, got \
                     {page:?}",
                    walked.len()
                );
                pages += 1;
                walked.extend(page);
                token = body["nextToken"].as_str().map(ToString::to_string);
                let remaining = count - walked.len();
                assert_eq!(
                    token.is_some(),
                    remaining > 0,
                    "case {case:?}: with {remaining} item(s) left, expected a nextToken: {}, got \
                     {body}",
                    remaining > 0
                );
                if token.is_none() {
                    break;
                }
                assert!(
                    pages <= count,
                    "case {case:?}: the walk must terminate, reached {walked:?} in {pages} pages"
                );
            }
            assert_eq!(
                walked, whole,
                "case {case:?}: a paged walk must report the unpaged sequence exactly once, got \
                 {walked:?}"
            );
        }
    }
}

/// The forms a value that is no token of the walk it was handed to arrives in: not a token at
/// all, the empty value (`NextToken` carries no length constraint —
/// `smithy_query(query="shape",shape="NextToken")`), a value this service's own hex encoding
/// decodes but that carries no cursor (`7b7d`, the empty JSON object), one that decodes to bytes
/// that are no cursor of this service (`deadbeef`), and one hex decoding itself refuses because
/// its length is odd (`0`).
const UNRESUMABLE_TOKENS: &[&str] = &["not-a-token", "", "7b7d", "deadbeef", "0"];

/// A `nextToken` that names no page of the walk it was handed to is refused by every
/// offset-paged reader with the same refusal, whether no walk of this service minted it or
/// ANOTHER reader did — never with a page of a different result set, and never with an empty
/// final page.
///
/// The control for each row is the reader's OWN token, which still resumes its walk, so what is
/// pinned is the refusal of a value this walk cannot resume rather than a reader that refuses
/// every token.
#[tokio::test]
async fn an_offset_token_this_walk_cannot_resume_is_refused_by_every_reader() {
    let (router, _engine) = analysed_emulator().await;

    // One token per reader, minted by a one-item page of its own walk: every row of the fixture
    // reports more than one item, so each hands one out.
    let mut minted: Vec<(&'static str, String)> = Vec::new();
    for reader in readers() {
        let body = read(&router, &reader, "minting a token", Some(1), None).await;
        let token = body["nextToken"].as_str().unwrap_or_else(|| {
            panic!(
                "case {:?}: a one-item page of a longer sequence must hand out a nextToken, got \
                 {body}",
                reader.operation
            )
        });
        minted.push((reader.operation, token.to_string()));
    }

    for reader in readers() {
        let foreign = minted
            .iter()
            .filter(|(operation, _)| *operation != reader.operation)
            .map(|(operation, token)| ((*operation).to_string(), token.clone()));
        let unresumable = UNRESUMABLE_TOKENS
            .iter()
            .map(|token| ("no walk of this service".to_string(), (*token).to_string()));
        for (minted_by, token) in foreign.chain(unresumable) {
            let case = format!("{} handed a token {minted_by} minted", reader.operation);
            let mut request = reader.request.clone();
            request["nextToken"] = json!(token);
            let (status, body) = call(&router, reader.operation, request.clone()).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected {request} to be refused with 400, got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidParameterValueException",
                "case {case:?}: expected InvalidParameterValueException, got {body}"
            );
            assert_eq!(
                body["message"].as_str().unwrap_or_default(),
                INVALID_NEXT_TOKEN_MESSAGE,
                "case {case:?}: expected the one sentence this service refuses such a value \
                 with, got {body}"
            );
            assert!(
                body[reader.items].is_null(),
                "case {case:?}: a refused read reports no page at all, got {body}"
            );
        }

        let own = minted
            .iter()
            .find(|(operation, _)| *operation == reader.operation)
            .map(|(_, token)| token.clone())
            .expect("every reader of the table minted a token");
        let case = format!("{} resuming its own token", reader.operation);
        let whole = page_of(&read(&router, &reader, &case, None, None).await, &reader);
        let resumed = page_of(
            &read(&router, &reader, &case, Some(1), Some(&own)).await,
            &reader,
        );
        assert_eq!(
            resumed,
            whole[1..2].to_vec(),
            "case {case:?}: the token must resume at the item the page that minted it stopped \
             before, expected {:?}, got {resumed:?}",
            &whole[1..2]
        );
    }
}

/// One page of `reader`'s response, as the identities of the items it carries.
fn page_of(body: &Value, reader: &Reader) -> Vec<String> {
    body[reader.items]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: expected a list of {}, got {body}",
                reader.operation, reader.items
            )
        })
        .iter()
        .map(|item| {
            item[reader.identity]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?}: expected every item to carry {:?}, got {item}",
                        reader.operation, reader.identity
                    )
                })
                .to_string()
        })
        .collect()
}

/// Read one page from `reader`, asserting the call was accepted.
async fn read(
    router: &MultiServiceRouter,
    reader: &Reader,
    case: &str,
    max_results: Option<usize>,
    token: Option<&str>,
) -> Value {
    let mut request = reader.request.clone();
    if let Some(max_results) = max_results {
        request["maxResults"] = json!(max_results);
    }
    if let Some(token) = token {
        request["nextToken"] = json!(token);
    }
    let (status, body) = call(router, reader.operation, request.clone()).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from {request}, got {status}: {body}"
    );
    body
}

/// The emulator every reader above has more than one item to report from: Compute Optimizer and
/// Amazon S3 on ONE engine, with the account enrolled, its analysis due, three member accounts
/// recorded for its organization, two analysed databases recorded, and three export jobs
/// created against a bucket of the object store. The idle resource and license analyses are part
/// of the store's initial value, as the analysis Compute Optimizer performs over an observed
/// workload is.
async fn analysed_emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These callers sign nothing, so they must not be refused for it; the credential scope on
    // each request is what routes it and names its Region.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_computeoptimizer_computeoptimizerservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));

    opt_in(&router).await;
    // The analysis an enrollment starts is the gate every recommendation reader applies, so the
    // fixture moves the stored enrollment instant back instead of waiting for the clock to reach
    // the instant it comes due.
    make_analysis_due(&engine);
    record_organization(&engine);
    record_analysed_databases(&engine);
    create_bucket(&router, BUCKET).await;
    create_export_jobs(&router).await;
    (router, engine)
}

/// Opt the account in, which every reader above requires.
async fn opt_in(router: &MultiServiceRouter) {
    let (status, body) = call(
        router,
        "UpdateEnrollmentStatus",
        json!({"status": "Active", "includeMemberAccounts": false}),
    )
    .await;
    assert_eq!(status, 200, "opting in: expected 200, got {status}: {body}");
}

/// Make the analysis the account's enrollment started DUE, by moving the stored enrollment
/// instant back a span rather than sleeping for one: the condition is then true however fast or
/// loaded the host is, and nothing here depends on elapsed time.
fn make_analysis_due(engine: &Arc<engine::InMemoryEngine>) {
    let state = compute_optimizer::service_state(&**engine)
        .expect("the engine bears Compute Optimizer's state");
    let mut store = state.lock();
    let written = store
        .enrollment
        .last_updated_timestamp
        .as_ref()
        .map(DateTime::as_secs_f64)
        .expect("the account must be opted in before its analysis can be made due");
    store.enrollment.last_updated_timestamp = Some(DateTime::from_secs_f64(
        written - compute_optimizer::ANALYSIS_DELAY.as_secs_f64(),
    ));
}

/// Record member accounts for the caller's organization, the way AWS Organizations would: no
/// operation of Compute Optimizer creates one, and `GetEnrollmentStatusesForOrganization`
/// reports one row per member account the store holds.
fn record_organization(engine: &Arc<engine::InMemoryEngine>) {
    let state = compute_optimizer::service_state(&**engine)
        .expect("the engine bears Compute Optimizer's state");
    let mut store = state.lock();
    for account_id in ["200000000001", "200000000002", "200000000003"] {
        store
            .organization_members
            .insert(compute_optimizer::MemberAccountEnrollment::new(account_id));
    }
}

/// Record two analysed Amazon Aurora or RDS databases into the findings catalog, the way
/// Compute Optimizer's own analysis of an observed workload would: a resume is only observable
/// over a sequence of more than one.
fn record_analysed_databases(engine: &Arc<engine::InMemoryEngine>) {
    let state = compute_optimizer::service_state(&**engine)
        .expect("the engine bears Compute Optimizer's state");
    let mut store = state.lock();
    for identifier in ["db:resume-primary", "db:resume-replica"] {
        store
            .analysed_resources
            .push(compute_optimizer::AnalysedResource {
                account_id: ACCOUNT.to_string(),
                resource_type: compute_optimizer::SOURCE_TYPE_RDS_DB_INSTANCE.to_string(),
                // The catalog records a resource's REGION-FREE identity; the ARN reported for it
                // names the region of the endpoint that reports it.
                arn_service: "rds".to_string(),
                arn_resource: identifier.to_string(),
                // An `RDSInstanceFinding` value with nothing to change, so the row needs no
                // recommendation option of its own.
                finding: "Optimized".to_string(),
                finding_reason_codes: Vec::new(),
                current_performance_risk: "VeryLow".to_string(),
                current_monthly_cost: 120.0,
                recommended_monthly_cost: 120.0,
                inferred_workload_types: Vec::new(),
                rds_database: None,
            });
    }
}

/// Create one export job per resource type, which is what `DescribeRecommendationExportJobs`
/// reports one row per. The resource types differ because only one job per resource type may be
/// in progress in a Region at a time.
async fn create_export_jobs(router: &MultiServiceRouter) {
    for operation in [
        "ExportIdleRecommendations",
        "ExportEC2InstanceRecommendations",
        "ExportEBSVolumeRecommendations",
    ] {
        let (status, body) = call(
            router,
            operation,
            json!({"s3DestinationConfig": {"bucket": BUCKET}}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {operation:?}: expected the export to be accepted, got {status}: {body}"
        );
    }
}

/// Create the export destination in the one object store this emulator holds, over Amazon S3's
/// own `CreateBucket`: "You must create the destination Amazon S3 bucket for your
/// recommendations export before you create the export job. Compute Optimizer does not create
/// the S3 bucket for you" (`S3DestinationConfig`).
async fn create_bucket(router: &MultiServiceRouter, bucket: &str) {
    let request = ::http::Request::builder()
        .method("PUT")
        .uri(format!("https://{OBJECT_ENDPOINT_HOST}/{bucket}"))
        .header("host", OBJECT_ENDPOINT_HOST)
        .header("authorization", credential_scope("s3"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    assert!(
        (200..300).contains(&status),
        "creating bucket {bucket}: expected 2xx, got {status}: {}",
        String::from_utf8_lossy(response.body())
    );
}

/// Call one Compute Optimizer operation, answering the HTTP status and the parsed JSON body.
async fn call(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = ::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("compute-optimizer.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("ComputeOptimizerService.{operation}"))
        .header("authorization", credential_scope("compute-optimizer"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, parse(response.body()))
}

/// The SigV4 credential scope that routes a request to `signing_name` at [`REGION`]: the scope
/// is what names the service and the regional endpoint a request addressed.
fn credential_scope(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=not-verified"
    )
}

/// The parsed body of an answer, or `Null` for one that carries none.
fn parse(body: &[u8]) -> Value {
    if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body).unwrap_or(Value::Null)
    }
}

/// The wire error code of an error answer, as `__type` carries it.
fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}
