// SPDX-License-Identifier: CC0-1.0

//! What the ADDRESS an Amazon OpenSearch Service domain publishes answers a client that DIALS
//! it over a real TLS socket on an emulator that VERIFIES every signature — the one
//! configuration a client of a deployed domain is ever in.
//!
//! RULE: a request that arrives on the listener a domain publishes is admitted as the
//! principal its credential speaks for exactly when the emulator's own authenticator verifies
//! that signature against the credentials THAT emulator holds — the key pair it published and
//! every credential its operations created, a session `sts:AssumeRole` vended among them — so
//! a signed request from the principal the domain's `AdvancedSecurityOptions` name as its
//! master user is SERVED, whichever kind of credential it is signed with, whether it carries a
//! body, and whatever unsigned headers a stock client adds beside the signed ones.
//!
//! The rows span what the rule generalises over:
//!
//! * the KIND of credential the request is signed with — the account's own published key
//!   pair, whose principal is an IAM user, and the temporary credential `sts:AssumeRole`
//!   vends for a role, which carries a session token beside its secret and whose principal is
//!   an assumed-role session;
//! * the SHAPE of the request a client sends — the signed minimum an SDK sends, and the same
//!   request carrying the unsigned headers a stock HTTP client adds to every request it makes
//!   (`accept`, `accept-encoding`, `user-agent`), which are no part of the signature;
//! * the ROUTE and whether the request carries a BODY — the whole sequence a client walks on a
//!   freshly deployed audited domain: the cluster banner at the root of the address, the
//!   cluster-health document it polls for readiness, the security plugin's audit
//!   configuration read and then PATCHED, an index created, a document written, that document
//!   read back and an id the index does not hold read.
//!
//! Three crates have to agree for any of it to hold — AWS IAM holds the role and its identity
//! policy, AWS STS vends the session and resolves its principal, and Amazon OpenSearch Service
//! judges the create, publishes the address and serves the data plane — so the suite lives in
//! the cross-service target. Every call travels the wire: the control plane through the
//! router's front door, each with a real SigV4 signature, and the data plane through a real
//! TLS connection to the published `host:port`, which is the one thing calling the handler
//! directly cannot show.
//!
//! Every wait is for a CONDITION and never for a span: the domain is read again until it
//! publishes an address it is done processing or a generous deadline passes, so nothing here
//! is decided by how fast or how loaded the host is.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::bedrock_knowledge_base_over_an_aoss_collection::at;
use crate::query_wire::{form_encode, opt_element};

/// The Region every request here is signed for, and so the Region every resource belongs to.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which every ARN below names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The API version of each awsQuery service this suite drives.
const IAM_API_VERSION: &str = "2010-05-08";
const STS_API_VERSION: &str = "2011-06-15";

/// The path prefix every modelled route of the OpenSearch Service control plane carries.
const OPENSEARCH_PREFIX: &str = "/2021-01-01";

/// The role the second row's domain names as its master user, and the session name its
/// temporary credential carries.
const MASTER_ROLE: &str = "published-endpoint-master";
const SESSION_NAME: &str = "published-endpoint-session";

/// How long a wait on a CONDITION may take, and how often it looks again. Generous: what is
/// under test is which answer a credential earns, never how fast a domain is provisioned.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How long one dial of the published address waits for its answer. Generous for the same
/// reason: nothing here measures the wait, only what came back.
const DIAL_DEADLINE: Duration = Duration::from_secs(60);

/// The unsigned headers a stock HTTP client adds to every request it makes, which are no part
/// of any signature: a request carrying them must verify exactly as the signed minimum does.
const STOCK_CLIENT_HEADERS: [(&str, &str); 3] = [
    ("accept", "*/*"),
    ("accept-encoding", "identity"),
    ("user-agent", "stock-http-client/1.0"),
];

/// The emulator as it is ASSEMBLED, on one engine, with request authentication ON — the
/// configuration a client starts it in, where a signature is checked rather than taken as
/// presented.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(true);
    router
}

/// A credential a request is signed with: the id it presents, the secret it is signed with and
/// the session token that travels beside a temporary one.
///
/// No `Debug`, on purpose: a value holding a secret must not be renderable into a panic
/// message. What an assertion quotes is the access key id, the half that names it.
#[derive(Clone)]
struct Credential {
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
}

impl Credential {
    /// The key pair this process publishes, which no session token travels with: the
    /// credential a client of a started emulator finds in its credentials file.
    fn published() -> Self {
        let minted = ::emulator_server::SigV4Authenticator::for_this_process();
        Self {
            access_key_id: minted.access_key_id.clone(),
            secret_access_key: minted.secret_access_key.clone(),
            session_token: None,
        }
    }

    fn identity(&self) -> ::aws_credential_types::Credentials {
        ::aws_credential_types::Credentials::new(
            &self.access_key_id,
            &self.secret_access_key,
            self.session_token.clone(),
            None,
            "the credential under test",
        )
    }
}

/// `request` SIGNED with `credential` for `signing_name`, the way an SDK signs it: the signer
/// writes the `Authorization` header, the `x-amz-date` and — for a temporary credential — the
/// `x-amz-security-token` that travels beside the signature.
///
/// The ONE signing site of this suite, so a control-plane call and a dialled data-plane
/// request cannot differ in how they are signed.
fn signed(
    mut request: ::http::Request<Vec<u8>>,
    credential: &Credential,
    signing_name: &str,
) -> ::http::Request<Vec<u8>> {
    use ::aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
    use ::aws_sigv4::sign::v4::SigningParams;

    let identity = credential.identity().into();
    let params: ::aws_sigv4::http_request::SigningParams<'_> = SigningParams::builder()
        .identity(&identity)
        .region(REGION)
        .name(signing_name)
        .time(SystemTime::now())
        .settings(SigningSettings::default())
        .build()
        .expect("the signing parameters are complete")
        .into();
    let (method, uri) = (request.method().to_string(), request.uri().to_string());
    let fields: Vec<(String, String)> = request
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().expect("a text header").to_string(),
            )
        })
        .collect();
    let signable = SignableRequest::new(
        &method,
        &uri,
        fields
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
        SignableBody::Bytes(request.body()),
    )
    .expect("the request is signable");
    let (instructions, _signature) = sign(signable, &params)
        .expect("the request signs")
        .into_parts();
    instructions.apply_to_request_http1x(&mut request);
    request
}

/// One SIGNED call through the router's FRONT DOOR, where the signature is verified, answered
/// as its status and the body text.
async fn front_door(
    router: &MultiServiceRouter,
    credential: &Credential,
    signing_name: &str,
    method: &str,
    path: &str,
    content_type: &str,
    body: Vec<u8>,
) -> (u16, String) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let request = ::http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", &host)
        .header("content-type", content_type)
        .body(body)
        .expect("the test request is well formed");
    let (parts, body) = signed(request, credential, signing_name).into_parts();
    let answered = router
        .dispatch(::http::Request::from_parts(parts, Bytes::from(body)))
        .await;
    let status = answered.status().as_u16();
    let text = String::from_utf8_lossy(answered.body()).into_owned();
    (status, text)
}

/// One awsQuery call of `signing_name`, signed with `credential`.
async fn query(
    router: &MultiServiceRouter,
    credential: &Credential,
    signing_name: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    front_door(
        router,
        credential,
        signing_name,
        "POST",
        "/",
        "application/x-www-form-urlencoded",
        body.into_bytes(),
    )
    .await
}

/// One Amazon OpenSearch Service control-plane call over its `restJson1` wire, answered as its
/// status and the parsed document.
async fn opensearch(
    router: &MultiServiceRouter,
    credential: &Credential,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let (status, text) = front_door(
        router,
        credential,
        "es",
        method,
        path,
        "application/json",
        payload.into_bytes(),
    )
    .await;
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// The ARN `sts:GetCallerIdentity` reports for `credential` — the principal that credential
/// speaks for, which is what a template or a create names as a domain's master user.
async fn caller_arn(router: &MultiServiceRouter, credential: &Credential, case: &str) -> String {
    let (status, body) = query(
        router,
        credential,
        "sts",
        STS_API_VERSION,
        "GetCallerIdentity",
        &[],
    )
    .await;
    let arn = opt_element(&body, "Arn").unwrap_or_default();
    assert!(
        status == 200 && arn.starts_with("arn:"),
        "case {case:?}: GetCallerIdentity must report the signing identity, got {status} with \
         {body}"
    );
    arn
}

/// The ARN of one of this account's roles.
fn role_arn(role: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/{role}")
}

/// Create `role` in AWS IAM, trusting this account's own identities to assume it, and give it
/// the identity policy that lets it perform this service's data-plane actions — the grant a
/// principal reaching a domain carries, so what is left to decide is the cluster's part.
async fn created_role(router: &MultiServiceRouter, credential: &Credential, role: &str) {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "AWS": format!("arn:aws:iam::{ACCOUNT}:root") },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string();
    let (status, body) = query(
        router,
        credential,
        "iam",
        IAM_API_VERSION,
        "CreateRole",
        &[
            ("RoleName", role),
            ("AssumeRolePolicyDocument", trust.as_str()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateRole({role:?}) must be served, got {status} with {body}"
    );
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": "es:ESHttp*",
            "Resource": "*",
        }],
    })
    .to_string();
    let (status, body) = query(
        router,
        credential,
        "iam",
        IAM_API_VERSION,
        "PutRolePolicy",
        &[
            ("RoleName", role),
            ("PolicyName", "data-plane"),
            ("PolicyDocument", document.as_str()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: PutRolePolicy({role:?}) must be served, got {status} with {body}"
    );
}

/// The temporary credential `sts:AssumeRole` vends for `role`, read off that operation's own
/// answer — a secret with the session token that travels beside it.
async fn assumed(
    router: &MultiServiceRouter,
    credential: &Credential,
    role: &str,
) -> Credential {
    let (status, body) = query(
        router,
        credential,
        "sts",
        STS_API_VERSION,
        "AssumeRole",
        &[
            ("RoleArn", role_arn(role).as_str()),
            ("RoleSessionName", SESSION_NAME),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: AssumeRole({role:?}) must be served, got {status} with {body}"
    );
    let field = |name: &str| {
        opt_element(&body, name)
            .unwrap_or_else(|| panic!("setup: AssumeRole({role:?}) reported no <{name}>: {body}"))
    };
    Credential {
        access_key_id: field("AccessKeyId"),
        secret_access_key: field("SecretAccessKey"),
        session_token: Some(field("SessionToken")),
    }
}

/// The `CreateDomain` body of a domain whose fine-grained access control names `master` as its
/// master user: the three prerequisites that configuration needs, and an access policy that
/// delegates to this account's own identity policies.
fn create_body(domain: &str, master: &str) -> Value {
    json!({
        "DomainName": domain,
        "EngineVersion": "OpenSearch_2.11",
        "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
        "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
        "EncryptionAtRestOptions": { "Enabled": true },
        "NodeToNodeEncryptionOptions": { "Enabled": true },
        "DomainEndpointOptions": { "EnforceHTTPS": true },
        "AdvancedSecurityOptions": {
            "Enabled": true,
            "InternalUserDatabaseEnabled": false,
            "MasterUserOptions": { "MasterUserARN": master },
        },
        "AccessPolicies": json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "AWS": format!("arn:aws:iam::{ACCOUNT}:root") },
                "Action": "es:*",
                "Resource": "*",
            }],
        })
        .to_string(),
    })
}

/// Create `domain` with `master` as its master user and WAIT for the address it publishes,
/// polling the condition a client polls for: `Processing` false with an `Endpoint` to dial.
/// Answers that endpoint.
async fn published_domain(
    router: &MultiServiceRouter,
    credential: &Credential,
    domain: &str,
    master: &str,
) -> String {
    let (status, created) = opensearch(
        router,
        credential,
        "POST",
        &format!("{OPENSEARCH_PREFIX}/opensearch/domain"),
        Some(create_body(domain, master)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case CreateDomain({domain:?}): expected 200, got {status} with {created}"
    );
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, read) = opensearch(
            router,
            credential,
            "GET",
            &format!("{OPENSEARCH_PREFIX}/opensearch/domain/{domain}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case DescribeDomain({domain:?}): expected 200, got {status} with {read}"
        );
        let reported = read["DomainStatus"].clone();
        let endpoint = reported["Endpoint"].as_str().unwrap_or_default().to_string();
        if reported["Processing"].as_bool() == Some(false) && !endpoint.is_empty() {
            return endpoint;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case DescribeDomain({domain:?}): the domain never published an address it was done \
             processing, last read {reported}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One request a client sends by DIALLING the address the domain published — a real TLS
/// connection to that `host:port`, signed with `credential` where it presents one, with `extra`
/// added AFTER the signature, so those headers are carried unsigned exactly as a stock HTTP
/// client's own are.
///
/// The exchange runs on a blocking thread, so the listener it addresses — a task of this same
/// runtime — is served while the call waits for the answer. The client does not verify this
/// emulator's self-signed certificate, which is what a client of a local emulator does.
async fn dial(
    case: &str,
    endpoint: &str,
    credential: Option<&Credential>,
    method: &str,
    path: &str,
    body: Option<Value>,
    extra: &[(&str, &str)],
) -> (u16, String) {
    let url = format!("https://{endpoint}{path}");
    let payload = body.map(|value| value.to_string().into_bytes());
    let mut building = ::http::Request::builder()
        .method(method)
        .uri(&url)
        .header("host", endpoint);
    if payload.is_some() {
        building = building.header("content-type", "application/json");
    }
    let request = building
        .body(payload.clone().unwrap_or_default())
        .expect("the test request is well formed");
    let presented = match credential {
        Some(credential) => signed(request, credential, "es"),
        None => request,
    };
    let mut sent: Vec<(String, String)> = presented
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().expect("a text header").to_string(),
            )
        })
        .collect();
    sent.extend(
        extra
            .iter()
            .map(|(name, value)| ((*name).to_string(), (*value).to_string())),
    );
    let verb = method.to_string();
    let named = case.to_string();
    let dialled = url.clone();
    ::tokio::task::spawn_blocking(move || {
        let client = ::reqwest::blocking::Client::builder()
            .danger_accept_invalid_certs(true)
            .timeout(DIAL_DEADLINE)
            .build()
            .expect("a TLS client");
        let verb = ::reqwest::Method::from_bytes(verb.as_bytes()).expect("a known HTTP method");
        let mut building = client.request(verb, &dialled);
        for (name, value) in &sent {
            building = building.header(name, value);
        }
        if let Some(payload) = payload {
            building = building.body(payload);
        }
        let answered = building.send().unwrap_or_else(|error| {
            panic!("case {named:?}: the published address {dialled} answered nothing: {error}")
        });
        let status = answered.status().as_u16();
        (status, answered.text().unwrap_or_default())
    })
    .await
    .unwrap_or_else(|error| panic!("case {case:?}: the dial of {url} did not finish: {error}"))
}

/// The JSON Patch a client applies to the security plugin's audit configuration to start
/// recording: the whole switch on, both layers on, no category excluded at either — a
/// body-carrying request on this same address, signed like every other.
fn enabling_patch() -> Value {
    json!([
        { "op": "replace", "path": "/config/enabled", "value": true },
        { "op": "replace", "path": "/config/audit/enable_rest", "value": true },
        { "op": "replace", "path": "/config/audit/enable_transport", "value": true },
        { "op": "replace", "path": "/config/audit/disabled_rest_categories", "value": [] },
        { "op": "replace", "path": "/config/audit/disabled_transport_categories", "value": [] },
    ])
}

/// The security plugin's audit-configuration resource, under the prefix a client's own setup
/// step addresses it by.
const AUDIT_PATH: &str = "/_opendistro/_security/api/audit";

/// One step of the sequence a client walks on the address a freshly deployed domain published:
/// what it sends, the status it must be answered, and a `(member path, value)` the answer has
/// to carry where the step asserts one.
struct Step {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    status: u16,
    expected: Option<(&'static str, Value)>,
}

/// The whole sequence, for a domain named `domain` whose index and documents are `index`,
/// `document` and `absent`: the two reads a client polls a new domain with, the plugin's audit
/// configuration read and patched, and the index and document round trip the patched
/// configuration then records.
fn steps(domain: &str, index: &str, document: &str, absent: &str) -> Vec<Step> {
    vec![
        Step {
            case: "the cluster banner at the root of the address",
            method: "GET",
            path: "/".to_string(),
            body: None,
            status: 200,
            expected: Some(("name", json!(domain))),
        },
        Step {
            case: "the cluster health a client polls for readiness",
            method: "GET",
            path: "/_cluster/health".to_string(),
            body: None,
            status: 200,
            // The health document is the domain's own cluster, which is what names it; the
            // STATUS itself is computed from the shards the cluster holds at the time (a
            // one-node cluster carrying an index with an unassigned replica is `yellow`), so
            // it is no part of what admission means and is not pinned here.
            expected: Some((
                "cluster_name",
                json!(format!("{ACCOUNT}:{domain}")),
            )),
        },
        Step {
            case: "the audit configuration read before it is written",
            method: "GET",
            path: AUDIT_PATH.to_string(),
            body: None,
            status: 200,
            expected: None,
        },
        Step {
            case: "the patch that enables auditing, which carries a body",
            method: "PATCH",
            path: AUDIT_PATH.to_string(),
            body: Some(enabling_patch()),
            status: 200,
            expected: None,
        },
        Step {
            case: "the audit configuration read back",
            method: "GET",
            path: AUDIT_PATH.to_string(),
            body: None,
            status: 200,
            expected: Some(("config.enabled", json!(true))),
        },
        Step {
            case: "an index created, which carries a body",
            method: "PUT",
            path: format!("/{index}"),
            body: Some(json!({ "mappings": { "properties": { "title": { "type": "text" } } } })),
            status: 200,
            expected: Some(("acknowledged", json!(true))),
        },
        Step {
            case: "the seed document written",
            method: "PUT",
            path: format!("/{index}/_doc/{document}?refresh=true"),
            body: Some(json!({ "title": "an audited document" })),
            status: 201,
            expected: None,
        },
        Step {
            case: "the seed document read back",
            method: "GET",
            path: format!("/{index}/_doc/{document}"),
            body: None,
            status: 200,
            expected: Some(("found", json!(true))),
        },
        Step {
            case: "an id the index does not hold",
            method: "GET",
            path: format!("/{index}/_doc/{absent}"),
            body: None,
            status: 404,
            expected: Some(("found", json!(false))),
        },
    ]
}

/// One row: the credential a client of the domain signs with, and the domain whose master user
/// is that credential's own principal — with the index and documents its requests address.
struct Row {
    case: &'static str,
    domain: &'static str,
    index: &'static str,
    document: &'static str,
    absent: &'static str,
    credential: Credential,
    master: String,
}

/// One SHAPE a client sends the same request in: what names it, the suffix the indexes it
/// writes carry, and the headers added AFTER the signature.
///
/// The suffix is part of the shape rather than derived from the headers, so a shape that comes
/// to add one more unsigned header keeps writing the indexes it already wrote.
struct Shape {
    case: &'static str,
    suffix: &'static str,
    extra: &'static [(&'static str, &'static str)],
}

/// The two shapes every step below is driven in.
const REQUEST_SHAPES: [Shape; 2] = [
    Shape {
        case: "the signed minimum an SDK sends",
        suffix: "signed-minimum",
        extra: &[],
    },
    Shape {
        case: "a stock client's unsigned headers beside the signed ones",
        suffix: "stock-client",
        extra: &STOCK_CLIENT_HEADERS,
    },
];

/// The `error.type` the cluster's own refusal document states, empty for an answer that is not
/// one — a refusal of the authentication layer is plain text, which a JSON-only reading can
/// only report as absent.
fn error_type(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|document| document["error"]["type"].as_str().map(str::to_string))
        .unwrap_or_default()
}

/// RULE: the address a domain publishes admits the principal its `AdvancedSecurityOptions`
/// name as master over a real socket on an emulator that verifies signatures — whichever kind
/// of credential the request is signed with, whether it carries a body, and whatever unsigned
/// headers a stock client adds beside the signed ones — and admits NOBODY else: a request
/// presenting no credential, or one this emulator cannot verify, is not served at all, and one
/// it does verify for a principal the domain's configuration does not bind is refused by the
/// cluster with its own `security_exception`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_published_endpoint_serves_its_master_whichever_credential_signs_the_request() {
    let router = build_router();
    let published = Credential::published();
    let user_arn = caller_arn(&router, &published, "the account's published key pair").await;
    created_role(&router, &published, MASTER_ROLE).await;
    let session = assumed(&router, &published, MASTER_ROLE).await;
    let session_arn = caller_arn(&router, &session, "a session of the master role").await;
    assert_ne!(
        session_arn, user_arn,
        "the rows' premise is that the two credentials speak for different principals, got \
         {session_arn:?} for both"
    );

    let rows = vec![
        Row {
            case: "the account's own published key pair, whose principal is an IAM user",
            domain: "pubep-user-master",
            index: "requests-user",
            document: "seeded",
            absent: "unseeded",
            credential: published.clone(),
            master: user_arn.clone(),
        },
        Row {
            case: "a temporary credential sts:AssumeRole vended for the master role",
            domain: "pubep-session-master",
            index: "requests-session",
            document: "0",
            absent: "nothing-here",
            credential: session.clone(),
            master: session_arn.clone(),
        },
    ];

    let mut published_addresses: Vec<String> = Vec::new();
    for row in &rows {
        let endpoint = published_domain(&router, &published, row.domain, &row.master).await;
        // The address a client is handed is one it can dial: a host:port of this emulator,
        // never a host of AWS's that resolves nowhere near this process.
        assert!(
            !endpoint.contains("amazonaws.com") && endpoint.contains(':'),
            "case {:?}: expected an address this emulator serves, got {endpoint:?}",
            row.case
        );
        for shape in &REQUEST_SHAPES {
            // A fresh index per request shape, so the writes of one shape are not the repeats
            // of another's: what is under test is the admission, not an index's own conflict.
            let index = format!("{}-{}", row.index, shape.suffix);
            for step in steps(row.domain, &index, row.document, row.absent) {
                let case = format!("{} / {} / {}", row.case, shape.case, step.case);
                let (status, body) = dial(
                    &case,
                    &endpoint,
                    Some(&row.credential),
                    step.method,
                    &step.path,
                    step.body.clone(),
                    shape.extra,
                )
                .await;
                assert_eq!(
                    status, step.status,
                    "case {case:?}: expected the domain's master user to be served HTTP {} at \
                     the address the domain published, got {status} with {body:?}",
                    step.status
                );
                if let Some((member, expected)) = step.expected {
                    let document: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    assert_eq!(
                        at(&document, member),
                        expected,
                        "case {case:?}: expected {member} to be {expected}, got {document}"
                    );
                }
            }
        }
        published_addresses.push(endpoint);
    }

    // THE OTHER DIRECTION, on the first row's address: what the rule admits is the master and
    // nothing else, so a request that is not the master's may not be served there. The rows
    // span the ways a request fails to be it — presenting no credential, presenting one this
    // emulator cannot verify (which is read as presenting none), and presenting one it DOES
    // verify for a principal this domain's configuration does not bind, which is the cluster's
    // own decision rather than the authentication layer's.
    let endpoint = published_addresses
        .first()
        .cloned()
        .expect("the rows above published an address");
    let never_minted = Credential {
        access_key_id: "ASIAEXAMPLENEVERMINTED".to_string(),
        secret_access_key: "0123456789abcdef0123456789abcdef01234567".to_string(),
        session_token: None,
    };
    for (case, credential, refusal) in [
        ("no credential at all", None, None),
        (
            "an access key id this emulator never minted",
            Some(&never_minted),
            None,
        ),
        (
            "a verified credential of a principal this domain does not bind",
            Some(&session),
            Some((403, "security_exception")),
        ),
    ] {
        let (status, body) = dial(
            case,
            &endpoint,
            credential,
            "GET",
            "/_cluster/health",
            None,
            &[],
        )
        .await;
        match refusal {
            Some((expected_status, expected_type)) => assert_eq!(
                (status, error_type(&body).as_str()),
                (expected_status, expected_type),
                "case {case:?}: expected the cluster's own refusal, got {status} with {body:?}"
            ),
            None => assert!(
                !(200..300).contains(&status)
                    && at(
                        &serde_json::from_str(&body).unwrap_or(Value::Null),
                        "cluster_name"
                    ) == Value::Null,
                "case {case:?}: expected the address to serve nothing of the cluster, got \
                 {status} with {body:?}"
            ),
        }
    }
}
