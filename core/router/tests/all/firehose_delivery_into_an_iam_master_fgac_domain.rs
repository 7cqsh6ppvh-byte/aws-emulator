// SPDX-License-Identifier: CC0-1.0

//! A Firehose stream delivering into an Amazon OpenSearch Service domain whose fine-grained
//! access control is DELEGATED TO IAM — `AdvancedSecurityOptions` with `Enabled` true,
//! `InternalUserDatabaseEnabled` false and `MasterUserOptions$MasterUserARN` naming an AWS
//! principal — where every configuring write and every reading of the cluster is made with an
//! AWS credential alone, because such a domain keeps no user database to present a password
//! out of.
//!
//! RULE: on such a domain the principal `MasterUserOptions$MasterUserARN` names is the
//! cluster's all-access user, so a request on the address the domain published that presents an
//! AWS credential speaking for that principal is authenticated as that user and SERVED — the
//! cluster's own health document, the index template it installs, the security plugin's role and
//! role-mapping records it writes, the counts it reads — and never answered the `401` that
//! states nobody was authenticated, which is the answer to a request presenting no credential
//! material at all. What that master then installed is what decides a producer: a Firehose
//! destination into the domain indexes exactly the documents the cluster TOOK, and writes every
//! document it refused — the mappings' refusal or the security configuration's — to the
//! destination's Amazon S3 backup with `AmazonOpenSearchService-failed/` appended to the
//! backup's own key prefix (`S3BackupMode`), in Firehose's error output naming the index the
//! delivery used and a code of this destination kind's own namespace.
//!
//! The rows span what the rule generalises over on the producer's side — the cluster's verdict
//! on the destination's delivery role, which is the one thing the master's own records decide: a
//! role a mapping binds to a security role permitting the destination's index, and a role no
//! mapping binds at all — and, inside each row, the documents of one batch: three the index's
//! `dynamic: strict` mappings take and two disagreeing with them in a different way.
//!
//! Only a cross-service suite can pin it: AWS IAM holds the roles and their identity policies,
//! AWS STS mints the credential and names the principal it speaks for, Amazon OpenSearch Service
//! judges the create, publishes the address and serves the data plane, Firehose delivers, and
//! Amazon S3 holds what was parked — all on ONE engine, exactly as `core/router/src/lib.rs`
//! assembles them.
//!
//! Every wait is for a CONDITION — the domain reporting itself provisioned, the stream reporting
//! itself `ACTIVE`, the backup holding what the delivery parked — and never for a span, so
//! nothing here is decided by how fast or how loaded the host is.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode};

/// The Region every call here is signed for, and so the Region of every ARN below.
const REGION: &str = "us-west-2";

/// The path prefix this service binds its control plane under.
const CONTROL_PREFIX: &str = "/2021-01-01";

/// The API versions the awsQuery setup calls name.
const IAM_VERSION: &str = "2010-05-08";
const STS_VERSION: &str = "2011-06-15";

/// The engine release the domain runs, from this service's own catalogue.
const ENGINE_VERSION: &str = "OpenSearch_2.11";

/// The one domain every row delivers into, and the IAM role its fine-grained access control
/// names as master.
const DOMAIN: &str = "iam-master-delivery";
const MASTER_ROLE: &str = "os-iam-master-role";

/// The session name every credential minted here carries.
const SESSION_NAME: &str = "delivery-contract";

/// The account's own published credential, which the SETUP calls are made with.
const AMBIENT_KEY: &str = "AKIDEXAMPLE";

/// The bucket every destination's backup parks refused documents in.
const BUCKET: &str = "iam-master-delivery-backup";

/// The folder a document the domain did not index is written under, appended to the backup's
/// own `Prefix` (`S3BackupMode`).
const FAILED_FOLDER: &str = "AmazonOpenSearchService-failed/";

/// The namespace every error code of an `Amazonopensearchservice` destination's error output is
/// written in.
const ERROR_NAMESPACE: &str = "OS.";

/// The index template the master installs over both rows' indexes.
const TEMPLATE: &str = "iam-master-strict";

/// The statuses a cluster-health document may report, as the health API's own `status` member
/// spells them.
const HEALTH_STATUSES: [&str; 3] = ["green", "yellow", "red"];

/// How long a phase waits for the condition it is about, and how often it looks again.
/// Generous on purpose: nothing here asserts on how long anything took, so this is only the
/// point at which waiting is called a failure.
const PHASE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// One answered request: its status, its body as JSON (`Value::Null` when the body is not JSON)
/// and the raw text an assertion quotes.
struct Answer {
    status: u16,
    body: Value,
    text: String,
}

impl Answer {
    fn summary(&self) -> String {
        format!("{} {}", self.status, self.text)
    }
}

/// The emulator as it is ASSEMBLED, on one engine, with request authentication off: each
/// credential is presented as a credential SCOPE rather than a real signature, which is what
/// lets one router answer for every service this rule spans while the principal a request
/// speaks for is still resolved from the access key id it presents.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header naming `service` in its credential scope and `access_key_id`
/// as the credential, which is what the principal of the request is resolved from.
fn authorization(service: &str, access_key_id: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

async fn dispatch(router: &MultiServiceRouter, request: http::Request<Bytes>) -> Answer {
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).into_owned();
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    Answer { status, body, text }
}

/// One awsQuery form call of `service`, as the account's own credential.
async fn query(router: &MultiServiceRouter, service: &str, body: String) -> Answer {
    let host = format!("{service}.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", &host)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service, AMBIENT_KEY))
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    dispatch(router, request).await
}

/// One call of this service's own control plane, as the account's own credential.
async fn control(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    let host = format!("es.{REGION}.amazonaws.com");
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{CONTROL_PREFIX}{path}"))
        .header("host", &host)
        .header("content-type", "application/json")
        .header("authorization", authorization("es", AMBIENT_KEY))
        .body(Bytes::from(payload))
        .expect("the test request is well formed");
    dispatch(router, request).await
}

/// One Firehose operation over its `awsJson1_1` wire, as the account's own credential.
async fn firehose(router: &MultiServiceRouter, operation: &str, body: Value) -> Answer {
    let host = format!("firehose.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{host}/"))
        .header("host", &host)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("Firehose_20150804.{operation}"))
        .header("authorization", authorization("firehose", AMBIENT_KEY))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    dispatch(router, request).await
}

/// One Amazon S3 request over its path-style addressing, as the account's own credential.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: Vec<u8>) -> Answer {
    let host = format!("s3.{REGION}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", &host)
        .header("authorization", authorization("s3", AMBIENT_KEY))
        .body(Bytes::from(body))
        .expect("the test request is well formed");
    dispatch(router, request).await
}

/// One data-plane request to the ADDRESS the control plane published for the domain, presenting
/// `access_key_id` — the addressing and the credential a client of such a domain uses: it builds
/// `https://{address}{path}`, so the authority of the published value is the host the request
/// carries and whatever follows it is the prefix of the request path.
///
/// `access_key_id` is `None` for a request presenting NO credential material at all, which is
/// the one request the cluster authenticates nobody for.
async fn at_address(
    router: &MultiServiceRouter,
    address: &str,
    access_key_id: Option<&str>,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    let (authority, prefix) = match address.find('/') {
        Some(end) => (&address[..end], &address[end..]),
        None => (address, ""),
    };
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut building = http::Request::builder()
        .method(method)
        .uri(format!("https://{authority}{prefix}{path}"))
        .header("host", authority)
        .header("content-type", "application/json");
    if let Some(access_key_id) = access_key_id {
        building = building.header("authorization", authorization("es", access_key_id));
    }
    let request = building
        .body(Bytes::from(payload))
        .expect("the test request is well formed");
    dispatch(router, request).await
}

/// The ARN of one of this account's IAM roles.
fn role_arn(role: &str) -> String {
    format!(
        "arn:aws:iam::{}:role/{role}",
        engine::emulator_account_id()
    )
}

/// The resource pattern a policy scopes this service's data-plane actions to the domain's own
/// paths by.
fn domain_paths() -> String {
    format!(
        "arn:aws:es:{REGION}:{}:domain/{DOMAIN}/*",
        engine::emulator_account_id()
    )
}

/// The domain as the control plane reports it: the ARN a Firehose destination names as its
/// `DomainARN`, and the address the domain publishes for its own data plane.
struct Published {
    arn: String,
    address: String,
}

/// Create `role` as a role this account's own identities and the delivery service may assume,
/// carrying the identity grants a principal of this pipeline holds — this service's data-plane
/// actions on the domain's own paths, and the object write a destination's backup needs — so
/// what is left to decide is the CLUSTER's part.
///
/// Both principals are trusted because one role shape serves both uses here: a client assumes
/// the master role through the token service, and Firehose assumes a destination's delivery role
/// to index with ("the IAM role to be assumed by Firehose … for indexing documents", `RoleARN`).
async fn given_role(router: &MultiServiceRouter, role: &str) {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Effect": "Allow",
                "Principal": {
                    "AWS": format!("arn:aws:iam::{}:root", engine::emulator_account_id()),
                },
                "Action": "sts:AssumeRole",
            },
            {
                "Effect": "Allow",
                "Principal": { "Service": "firehose.amazonaws.com" },
                "Action": "sts:AssumeRole",
            },
        ],
    })
    .to_string();
    let created = query(
        router,
        "iam",
        format!(
            "Action=CreateRole&Version={IAM_VERSION}&RoleName={role}&AssumeRolePolicyDocument={}",
            form_encode(&trust)
        ),
    )
    .await;
    assert_eq!(
        created.status,
        200,
        "setup CreateRole({role:?}): expected 200, got {}",
        created.summary()
    );
    let grant = json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Effect": "Allow",
                "Action": "es:ESHttp*",
                "Resource": domain_paths(),
            },
            // What a delivery role needs for the destination's own backup: the object write
            // Firehose makes into the bucket a destination parks records in.
            {
                "Effect": "Allow",
                "Action": "s3:PutObject",
                "Resource": format!("arn:aws:s3:::{BUCKET}/*"),
            },
        ],
    })
    .to_string();
    let attached = query(
        router,
        "iam",
        format!(
            "Action=PutRolePolicy&Version={IAM_VERSION}&RoleName={role}&PolicyName=data-plane\
             &PolicyDocument={}",
            form_encode(&grant)
        ),
    )
    .await;
    assert_eq!(
        attached.status,
        200,
        "setup PutRolePolicy({role:?}): expected 200, got {}",
        attached.summary()
    );
}

/// The access key id of a session of `role`, minted through the token service's own
/// `AssumeRole` — the credential a client of an IAM-delegated domain signs with.
async fn assumed(router: &MultiServiceRouter, role: &str) -> String {
    let answered = query(
        router,
        "sts",
        format!(
            "Action=AssumeRole&Version={STS_VERSION}&RoleArn={}&RoleSessionName={SESSION_NAME}",
            form_encode(&role_arn(role))
        ),
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "setup AssumeRole({role:?}): expected 200, got {}",
        answered.summary()
    );
    let access_key_id = element(&answered.text, "AccessKeyId");
    assert!(
        !access_key_id.is_empty(),
        "setup AssumeRole({role:?}): expected the credential it vended, got {}",
        answered.summary()
    );
    access_key_id
}

/// Create the domain whose fine-grained access control is DELEGATED TO IAM — no internal user
/// database, the master named by `master_arn` — with an access policy that delegates to this
/// account's own identity policies, and answer what the control plane reports for it once it is
/// provisioned: its own ARN and the address it publishes.
async fn given_iam_master_domain(router: &MultiServiceRouter, master_arn: &str) -> Published {
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": format!("arn:aws:iam::{}:root", engine::emulator_account_id()) },
            "Action": "es:*",
            "Resource": domain_paths(),
        }],
    })
    .to_string();
    let created = control(
        router,
        "POST",
        "/opensearch/domain",
        Some(json!({
            "DomainName": DOMAIN,
            "EngineVersion": ENGINE_VERSION,
            "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
            "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
            "EncryptionAtRestOptions": { "Enabled": true },
            "NodeToNodeEncryptionOptions": { "Enabled": true },
            "DomainEndpointOptions": {
                "EnforceHTTPS": true,
                "TLSSecurityPolicy": "Policy-Min-TLS-1-2-2019-07",
            },
            "AdvancedSecurityOptions": {
                "Enabled": true,
                "InternalUserDatabaseEnabled": false,
                "MasterUserOptions": { "MasterUserARN": master_arn },
            },
            "AccessPolicies": policy,
        })),
    )
    .await;
    assert_eq!(
        created.status,
        200,
        "setup CreateDomain({DOMAIN:?}): expected 200, got {}",
        created.summary()
    );
    let arn = created.body["DomainStatus"]["ARN"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        arn.contains(DOMAIN),
        "setup CreateDomain({DOMAIN:?}): expected the ARN the control plane recorded, got {}",
        created.summary()
    );
    let deadline = Instant::now() + PHASE_DEADLINE;
    loop {
        let read = control(router, "GET", &format!("/opensearch/domain/{DOMAIN}"), None).await;
        let reported = &read.body["DomainStatus"];
        let address = reported["Endpoint"].as_str().unwrap_or_default().to_string();
        if reported["Processing"].as_bool() == Some(false) && !address.is_empty() {
            return Published { arn, address };
        }
        assert!(
            Instant::now() < deadline,
            "setup DescribeDomain({DOMAIN:?}): the domain never published an address it was done \
             processing, last read {}",
            read.summary()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// `PUT /<bucket>` — Amazon S3's `CreateBucket`, naming the Region it is created in.
async fn given_bucket(router: &MultiServiceRouter) {
    let created = s3(
        router,
        "PUT",
        &format!("/{BUCKET}"),
        format!(
            "<CreateBucketConfiguration xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">\
             <LocationConstraint>{REGION}</LocationConstraint></CreateBucketConfiguration>"
        )
        .into_bytes(),
    )
    .await;
    assert_eq!(
        created.status,
        200,
        "setup CreateBucket({BUCKET:?}): expected 200, got {}",
        created.summary()
    );
}

/// One row: the cluster's verdict on a destination's delivery role, and the destination
/// delivered through under it.
struct Row {
    case: &'static str,
    /// The delivery role the destination is configured with.
    role: &'static str,
    /// The stream the batch is put on.
    stream: &'static str,
    /// `IndexName`, which `NoRotation` leaves as the index the delivery writes.
    index: &'static str,
    /// The backup's own `Prefix`, which the failed folder is appended to.
    backup_prefix: &'static str,
    /// The security role the master binds the delivery role to, where it binds it at all.
    mapped_to: Option<&'static str>,
}

/// The two verdicts a destination's delivery role can meet on a domain whose master installed
/// the security configuration over its published address.
const ROWS: [Row; 2] = [
    Row {
        case: "a delivery role the master bound to a role permitting the destination's index",
        role: "firehose-iam-bound",
        stream: "iam-bound-stream",
        index: "iam-bound-docs",
        backup_prefix: "bound/",
        mapped_to: Some("iam-bound-writer"),
    },
    Row {
        case: "a delivery role no role mapping binds",
        role: "firehose-iam-unbound",
        stream: "iam-unbound-stream",
        index: "iam-unbound-docs",
        backup_prefix: "unbound/",
        mapped_to: None,
    },
];

/// One document of the batch every row delivers, and whether the index's own mappings take it.
struct Document {
    case: &'static str,
    source: Value,
    conforming: bool,
}

/// The batch: documents the strict mappings take, and one per way a document can disagree with
/// them.
fn documents() -> Vec<Document> {
    vec![
        Document {
            case: "a document of the mapped fields",
            source: json!({ "seq": 1, "label": "alpha", "qty": 3 }),
            conforming: true,
        },
        Document {
            case: "a document leaving a mapped field out",
            source: json!({ "seq": 2, "label": "beta" }),
            conforming: true,
        },
        Document {
            case: "a document whose whole-number field carries a whole number",
            source: json!({ "seq": 3, "label": "gamma", "qty": 0 }),
            conforming: true,
        },
        Document {
            case: "a numeric string for a field that does not coerce",
            source: json!({ "seq": 100, "label": "bad-coerce", "qty": "12" }),
            conforming: false,
        },
        Document {
            case: "a field the strict mappings do not map",
            source: json!({ "seq": 101, "label": "delta", "qty": 1, "unmapped": "x" }),
            conforming: false,
        },
    ]
}

/// What this suite reaches the domain's MASTER USER through: the address the domain published,
/// and the access key id of the session that speaks for the principal the create named as
/// master.
struct Master {
    address: String,
    key: String,
}

impl Master {
    /// One request of the master's on the published address, whatever it asks for.
    async fn request(
        &self,
        router: &MultiServiceRouter,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Answer {
        at_address(router, &self.address, Some(&self.key), method, path, body).await
    }
}

/// One configuring write the MASTER makes on the published address, and the status the cluster
/// answers it with.
async fn as_master(
    router: &MultiServiceRouter,
    master: &Master,
    step: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    expected: u16,
) -> Answer {
    let answered = master.request(router, method, path, body).await;
    assert_eq!(
        answered.status,
        expected,
        "setup {step:?}: expected the master user of an IAM-delegated domain to be served HTTP \
         {expected} at its published address, got {}",
        answered.summary()
    );
    answered
}

/// Create the row's stream. Every row's is created before any of them is waited on, so the
/// provisioning of the two runs alongside each other rather than one after the next.
async fn given_stream(router: &MultiServiceRouter, row: &Row, domain_arn: &str) {
    let role = role_arn(row.role);
    let created = firehose(
        router,
        "CreateDeliveryStream",
        json!({
            "DeliveryStreamName": row.stream,
            "DeliveryStreamType": "DirectPut",
            "AmazonopensearchserviceDestinationConfiguration": {
                "RoleARN": role,
                "DomainARN": domain_arn,
                "IndexName": row.index,
                // The index the configuration named, with nothing appended to it
                // (`IndexRotationPeriod`), so what a reading asserts is the delivery's own
                // verdict rather than a calendar.
                "IndexRotationPeriod": "NoRotation",
                "S3BackupMode": "FailedDocumentsOnly",
                // The shortest wait and the smallest buffer this destination's own ranges admit
                // (`IntervalInSeconds` 0..900, `SizeInMBs` 1..100): these rows are about which
                // documents are indexed, not about how long a buffer is held.
                "BufferingHints": { "SizeInMBs": 1, "IntervalInSeconds": 0 },
                // No retry window, which `DurationInSeconds`'s own range (0..7200) admits: a
                // buffer the cluster refused is parked on the first attempt.
                "RetryOptions": { "DurationInSeconds": 0 },
                "S3Configuration": {
                    "RoleARN": role,
                    "BucketARN": format!("arn:aws:s3:::{BUCKET}"),
                    "Prefix": row.backup_prefix,
                    "CompressionFormat": "UNCOMPRESSED",
                },
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        200,
        "case {:?}: setup CreateDeliveryStream expected 200, got {}",
        row.case,
        created.summary()
    );
}

/// Wait until the row's stream reports itself `ACTIVE` — the condition a producer waits for
/// rather than a span of time.
async fn active(router: &MultiServiceRouter, row: &Row) {
    let deadline = Instant::now() + PHASE_DEADLINE;
    loop {
        let described = firehose(
            router,
            "DescribeDeliveryStream",
            json!({ "DeliveryStreamName": row.stream }),
        )
        .await;
        if described.body["DeliveryStreamDescription"]["DeliveryStreamStatus"].as_str()
            == Some("ACTIVE")
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {:?}: the stream never reported itself ACTIVE, last read {}",
            row.case,
            described.summary()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// `PutRecordBatch` with the whole batch, asserting the producer is told nothing about what the
/// cluster will make of it.
async fn put_batch(router: &MultiServiceRouter, row: &Row, batch: &[Document]) {
    let records: Vec<Value> = batch
        .iter()
        .map(|document| {
            json!({ "Data": aws_smithy_types::base64::encode(document.source.to_string()) })
        })
        .collect();
    let put = firehose(
        router,
        "PutRecordBatch",
        json!({ "DeliveryStreamName": row.stream, "Records": records }),
    )
    .await;
    assert_eq!(
        (put.status, put.body["FailedPutCount"].as_i64()),
        (200, Some(0)),
        "case {:?}: every record of the batch must be accepted, got {}",
        row.case,
        put.summary()
    );
}

/// Every key the backup bucket holds under `prefix`, read through `ListObjectsV2`.
async fn keys_under(router: &MultiServiceRouter, prefix: &str) -> Vec<String> {
    let listed = s3(
        router,
        "GET",
        &format!("/{BUCKET}?list-type=2&prefix={prefix}"),
        Vec::new(),
    )
    .await;
    assert_eq!(
        listed.status,
        200,
        "listing {prefix:?}: expected 200, got {}",
        listed.summary()
    );
    let mut keys = elements(&listed.text, "Key");
    keys.sort();
    keys
}

/// The documents the backup holds under `prefix` right now, one per line of each object there.
async fn parked_now(router: &MultiServiceRouter, row: &Row, prefix: &str) -> Vec<Value> {
    let mut parked = Vec::new();
    for key in keys_under(router, prefix).await {
        let read = s3(router, "GET", &format!("/{BUCKET}/{key}"), Vec::new()).await;
        assert_eq!(
            read.status,
            200,
            "case {:?}: reading {key:?} must succeed, got {}",
            row.case,
            read.summary()
        );
        for line in read.text.lines().filter(|line| !line.trim().is_empty()) {
            parked.push(serde_json::from_str(line).unwrap_or_else(|error| {
                panic!(
                    "case {:?}: a parked document must be JSON: {error} in {line:?}",
                    row.case
                )
            }));
        }
    }
    parked
}

/// The documents the backup holds under the row's failed folder, once it holds at least `want`
/// of them AND a second look finds the same ones — so a reading of the delivery is a settled one
/// and not the first part of a write in flight.
async fn parked_documents(
    router: &MultiServiceRouter,
    master: &Master,
    row: &Row,
    want: usize,
) -> Vec<Value> {
    let prefix = format!("{}{FAILED_FOLDER}", row.backup_prefix);
    let deadline = Instant::now() + PHASE_DEADLINE;
    loop {
        let parked = parked_now(router, row, &prefix).await;
        if parked.len() >= want {
            tokio::time::sleep(LOOK_AGAIN).await;
            let again = parked_now(router, row, &prefix).await;
            if again == parked {
                return parked;
            }
            continue;
        }
        if Instant::now() >= deadline {
            // Where the batch DID go, so a failure here names that rather than only where it did
            // not: everything the backup holds, what the cluster holds, and what each of the two
            // control planes reports about the resources in play.
            let everywhere = keys_under(router, "").await;
            let held = master
                .request(router, "GET", "/_cat/indices?format=json", None)
                .await;
            let domain = control(router, "GET", &format!("/opensearch/domain/{DOMAIN}"), None)
                .await;
            let reported = &domain.body["DomainStatus"];
            panic!(
                "case {:?}: expected at least {want} parked document(s) under {prefix:?}, got \
                 {parked:?}; the backup holds {everywhere:?}; the cluster holds {}; the domain \
                 reports Created={:?} Processing={:?} ARN={:?}",
                row.case,
                held.summary(),
                reported["Created"],
                reported["Processing"],
                reported["ARN"],
            );
        }
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The indexes the domain holds whose name starts with the row's own `IndexName`, read as the
/// MASTER through the cluster's own `_cat/indices`. Empty where the cluster holds none, which it
/// reports as an index-not-found refusal.
async fn indexes_of(router: &MultiServiceRouter, master: &Master, row: &Row) -> Vec<String> {
    let listed = master
        .request(
            router,
            "GET",
            &format!("/_cat/indices/{}*?format=json", row.index),
            None,
        )
        .await;
    if listed.status == 404 {
        return Vec::new();
    }
    assert_eq!(
        listed.status,
        200,
        "case {:?}: expected the master's index listing to be served, got {}",
        row.case,
        listed.summary()
    );
    listed
        .body
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry["index"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// RULE: on a domain whose fine-grained access control is delegated to IAM, the principal
/// `MasterUserOptions$MasterUserARN` names is the cluster's all-access user — so its AWS
/// credential alone configures the domain and reads it at the published address, never earning
/// the `401` reserved for a request presenting no credential material — and what that master
/// installed is what decides a Firehose destination: the documents the cluster took are indexed,
/// and the ones it refused are parked in the destination's Amazon S3 backup under the failed
/// folder, with a code of this destination kind's namespace and the index the delivery used.
#[tokio::test]
async fn an_iam_master_configures_the_domain_a_firehose_destination_delivers_into() {
    let router = build_router();
    given_bucket(&router).await;

    // The principals: the master the create names, and one delivery role per row — every one of
    // them holding the SAME identity grant on the domain's own paths, so the only thing left to
    // tell them apart is the security configuration the master installs below.
    given_role(&router, MASTER_ROLE).await;
    for row in &ROWS {
        given_role(&router, row.role).await;
    }
    let master_key = assumed(&router, MASTER_ROLE).await;
    let Published {
        arn: domain_arn,
        address,
    } = given_iam_master_domain(&router, &role_arn(MASTER_ROLE)).await;
    let master = Master {
        address,
        key: master_key,
    };

    // THE CALL EVERYTHING ELSE RESTS ON: the readiness poll a client of a freshly provisioned
    // domain makes, signed with the master role's own session. It is served the cluster's health
    // document — and emphatically not the status that states nobody was authenticated, which
    // belongs to a request presenting no credential material at all.
    let health = master
        .request(&router, "GET", "/_cluster/health", None)
        .await;
    assert_eq!(
        health.status,
        200,
        "case \"the master role's own health poll\": expected the cluster health document, got {}",
        health.summary()
    );
    assert_ne!(
        health.status,
        401,
        "case \"the master role's own health poll\": a request carrying credential material must \
         never be answered the unauthenticated 401, got {}",
        health.summary()
    );
    // The members the health API answers with, each read for its own kind: the cluster's
    // generated name, the status it reports itself in, and the nodes it counts.
    assert!(
        health.body["cluster_name"]
            .as_str()
            .is_some_and(|named| named.contains(DOMAIN)),
        "case \"the master role's own health poll\": expected a cluster name naming the domain, \
         got {}",
        health.summary()
    );
    assert!(
        health.body["status"]
            .as_str()
            .is_some_and(|status| HEALTH_STATUSES.contains(&status)),
        "case \"the master role's own health poll\": expected one of {HEALTH_STATUSES:?}, got {}",
        health.summary()
    );
    assert!(
        health.body["number_of_nodes"].as_i64().unwrap_or_default() >= 1,
        "case \"the master role's own health poll\": expected the nodes the cluster counts, got {}",
        health.summary()
    );

    // ... and the same address answers a request presenting NOTHING with the one status that
    // states nobody was authenticated, which is what tells a client "you presented no
    // credential" apart from "this principal may not do that".
    let anonymous = at_address(
        &router,
        &master.address,
        None,
        "GET",
        "/_cluster/health",
        None,
    )
    .await;
    assert_eq!(
        anonymous.status,
        401,
        "case \"a request presenting no credential material\": expected the cluster to \
         authenticate nobody for it, got {}",
        anonymous.summary()
    );

    // The mappings every row's destination index is created with, installed BY THE MASTER over
    // the published address: three mapped fields, nothing else admitted (`dynamic: strict`), and
    // a whole-number field that reads no value it would have to clean up (`coerce: false`). A
    // template applies to an index as it is CREATED, which is why it is installed before any
    // producer starts.
    as_master(
        &router,
        &master,
        "the strict index template",
        "PUT",
        &format!("/_index_template/{TEMPLATE}"),
        Some(json!({
            "index_patterns": ROWS.iter().map(|row| format!("{}*", row.index)).collect::<Vec<_>>(),
            "priority": 100,
            "template": {
                "mappings": {
                    "dynamic": "strict",
                    "properties": {
                        "seq": { "type": "integer" },
                        "label": { "type": "keyword" },
                        "qty": { "type": "integer", "coerce": false },
                    },
                },
            },
        })),
        200,
    )
    .await;

    // The security configuration the rows are decided by, written BY THE MASTER through the
    // security plugin's own API: a role permitting the first row's index, bound to that row's
    // delivery role — and nothing at all for the second row's.
    for row in &ROWS {
        let Some(security_role) = row.mapped_to else {
            continue;
        };
        as_master(
            &router,
            &master,
            "the security role",
            "PUT",
            &format!("/_plugins/_security/api/roles/{security_role}"),
            Some(json!({
                "index_permissions": [{
                    "index_patterns": [format!("{}*", row.index)],
                    // The security plugin's own default action groups.
                    "allowed_actions": ["crud", "create_index", "manage"],
                }],
            })),
            201,
        )
        .await;
        as_master(
            &router,
            &master,
            "the role mapping",
            "PUT",
            &format!("/_plugins/_security/api/rolesmapping/{security_role}"),
            Some(json!({ "backend_roles": [role_arn(row.role)] })),
            201,
        )
        .await;
    }

    // One stream per row, every one created before any is waited on, and each taken to the
    // `ACTIVE` it reports before anything is put on it.
    for row in &ROWS {
        given_stream(&router, row, &domain_arn).await;
    }
    for row in &ROWS {
        active(&router, row).await;
    }

    let batch = documents();
    for row in &ROWS {
        put_batch(&router, row, &batch).await;
    }

    for row in &ROWS {
        // What the cluster refused: the documents its mappings would not take where the master's
        // records let the role write at all, and the WHOLE batch where they do not.
        let writes = row.mapped_to.is_some();
        let refused: Vec<&Document> = batch
            .iter()
            .filter(|document| !writes || !document.conforming)
            .collect();
        let parked = parked_documents(&router, &master, row, refused.len()).await;
        assert_eq!(
            parked.len(),
            refused.len(),
            "case {:?}: expected exactly the refused documents parked, got {parked:?}",
            row.case
        );

        // Each parked record is the record itself, in Firehose's own vocabulary: its bytes, the
        // index the delivery used, a code of this destination kind's namespace, and the
        // cluster's reason beside it.
        for document in &refused {
            let raw = aws_smithy_types::base64::encode(document.source.to_string());
            let found = parked
                .iter()
                .find(|parked| parked["rawData"].as_str() == Some(raw.as_str()))
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?}/{:?}: expected the refused record's own bytes parked, got \
                         {parked:?}",
                        row.case, document.case
                    )
                });
            assert_eq!(
                found["osIndexName"].as_str(),
                Some(row.index),
                "case {:?}/{:?}: expected the error output to name the index the delivery used, \
                 got {found}",
                row.case,
                document.case
            );
            assert!(
                found["errorCode"]
                    .as_str()
                    .is_some_and(|code| code.starts_with(ERROR_NAMESPACE)),
                "case {:?}/{:?}: expected a code in {ERROR_NAMESPACE:?}, got {found}",
                row.case,
                document.case
            );
            assert!(
                found["errorMessage"]
                    .as_str()
                    .is_some_and(|message| !message.is_empty()),
                "case {:?}/{:?}: expected the cluster's reason beside the code, got {found}",
                row.case,
                document.case
            );
        }

        // And what the domain HOLDS, read by the MASTER with its AWS credential: the index the
        // destination named carrying the documents the cluster took, where the role may write —
        // and no index at all where it may not, the backup being the only trace of the batch.
        // The parked objects are already settled, so the delivery is over and both readings are
        // of a finished one.
        let held = indexes_of(&router, &master, row).await;
        let taken = batch.iter().filter(|document| document.conforming).count();
        if writes {
            assert_eq!(
                held,
                vec![row.index.to_string()],
                "case {:?}: expected the one index the delivery wrote, got {held:?}",
                row.case
            );
            let counted = master
                .request(&router, "GET", &format!("/{}/_count", row.index), None)
                .await;
            assert_eq!(
                (counted.status, counted.body["count"].as_i64()),
                (200, i64::try_from(taken).ok()),
                "case {:?}: expected the master's count to report only the conforming documents, \
                 got {}",
                row.case,
                counted.summary()
            );
        } else {
            assert!(
                held.is_empty(),
                "case {:?}: expected the cluster to hold no index for a role its mappings bind to \
                 nothing, got {held:?}",
                row.case
            );
        }

        // Nothing of this delivery was written anywhere but the failed-document folder: the mode
        // parks the refused documents alone.
        let keys = keys_under(&router, row.backup_prefix).await;
        let folder = format!("{}{FAILED_FOLDER}", row.backup_prefix);
        assert!(
            keys.iter().all(|key| key.starts_with(&folder)),
            "case {:?}: expected the backup to hold only failed documents, got {keys:?}",
            row.case
        );
    }
}
