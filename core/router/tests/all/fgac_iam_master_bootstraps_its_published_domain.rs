// SPDX-License-Identifier: CC0-1.0

//! BOOTSTRAPPING fine-grained access control on an Amazon OpenSearch Service domain whose
//! master user is an IAM ROLE, over the address that domain publishes, on an emulator that
//! VERIFIES every signature — the only configuration a client of a deployed FGAC domain is
//! ever in, and the sequence a producer's operator walks before any delivery into such a
//! domain can be observed at all.
//!
//! RULE: a request that arrives on the address a domain published presenting an AWS credential
//! this emulator VERIFIES is authenticated as the principal that credential speaks for — a
//! session speaks for the role it is a session of — and is then decided by the policies in
//! force on it and by the cluster's own records. So on a domain with fine-grained access
//! control switched on and no internal user database, the principal
//! `AdvancedSecurityOptions.MasterUserOptions$MasterUserARN` names is the cluster's all-access
//! user and is SERVED every route, the security plugin's own role and role-mapping API
//! included — which is what makes the plugin configurable at all; a principal one of those
//! mappings binds is served exactly what its role permits and refused everything else; and a
//! principal nothing binds is refused `403` carrying the plugin's own `security_exception`
//! document. The bare-text `401` the plugin answers states that NOBODY was authenticated, and
//! is reserved for a request presenting no credential material at all.
//!
//! The rows span what the rule generalises over, beside the sibling suites:
//!
//! * HOW THE GRANTS IN FORCE ARE SPELLED — the resource a principal's identity policy and the
//!   domain's own `AccessPolicies` name: that domain's own ARN exactly, and a wildcard over
//!   the account's domains of one name prefix; and the action named as the `ESHttp*` family or
//!   as the individual actions one per HTTP method;
//! * WHICH ROUTE of the domain the master walks — the cluster health a client polls for
//!   readiness, the strict index template it installs, the security plugin's role and
//!   role-mapping records it writes and reads back, the index that template applies to, a
//!   document the mappings take, one they refuse, the document read back and the search that
//!   finds it;
//! * WHO ASKS — the master's own session, a producer's role the master's mapping binds, a role
//!   no mapping binds at all, and a request presenting no credential.
//!
//! Three crates have to agree for any of it to hold — AWS IAM holds the roles and their
//! identity policies, AWS STS vends each session and names the principal it speaks for, and
//! Amazon OpenSearch Service judges the create, publishes the address and serves the data
//! plane — so the suite lives in the cross-service target. Every control-plane call travels the
//! router's front door with a real SigV4 signature, and every data-plane request is a real TLS
//! connection to the published `host:port`.
//!
//! Every wait is for a CONDITION — the domain reporting itself done processing with an address
//! to dial — and never for a span, so nothing here is decided by how fast or how loaded the
//! host is.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::bedrock_knowledge_base_over_an_aoss_collection::at;
use crate::query_wire::{form_encode, opt_element};

/// The Region every request here is signed for, and so the Region of every ARN below.
const REGION: &str = "us-west-2";

/// The account this emulator serves, which every ARN below names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The API version each awsQuery service this suite drives is called at.
const IAM_API_VERSION: &str = "2010-05-08";
const STS_API_VERSION: &str = "2011-06-15";

/// The path prefix every modelled route of the OpenSearch Service control plane carries.
const OPENSEARCH_PREFIX: &str = "/2021-01-01";

/// The engine release every domain here runs, from this service's own catalogue.
const ENGINE_VERSION: &str = "OpenSearch_2.11";

/// The name prefix every domain of this suite carries, which is what the wildcard spelling of
/// the grants names.
const DOMAIN_PREFIX: &str = "fgacboot";

/// The session name every temporary credential minted here carries.
const SESSION_NAME: &str = "fgac-bootstrap-session";

/// The index the master creates, the template it installs over it, and the security role it
/// writes for a producer.
const INDEX: &str = "deliveries";
const TEMPLATE: &str = "strict-deliveries";
const SECURITY_ROLE: &str = "delivery-writer";

/// The index of the same cluster the security role above does NOT permit.
const OTHER_INDEX: &str = "ledger";

/// The roles of this account the rows sign as: the master of each domain, the producer's role
/// the master's mapping binds, and a role no mapping binds.
const MASTER_ROLE_EXACT: &str = "fgacboot-master-exact";
const MASTER_ROLE_PREFIX: &str = "fgacboot-master-prefix";
const BOUNDARY_MASTER_ROLE: &str = "fgacboot-master-boundary";
const WRITER_ROLE: &str = "fgacboot-writer";
const OUTSIDER_ROLE: &str = "fgacboot-outsider";

/// How long a wait on a CONDITION may take, and how often it looks again. Generous: what is
/// under test is which answer a principal earns, never how fast a domain is provisioned.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How long one dial of the published address waits for its answer. Generous for the same
/// reason: nothing here measures the wait, only what came back.
const DIAL_DEADLINE: Duration = Duration::from_secs(60);

/// The error type the security plugin's own refusal document carries.
const SECURITY_EXCEPTION: &str = "security_exception";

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
    /// The key pair this process publishes, which no session token travels with: the credential
    /// a client of a started emulator finds in its credentials file.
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
/// The ONE signing site of this suite, so a control-plane call and a dialled data-plane request
/// cannot differ in how they are signed.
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

/// One SIGNED call through the router's FRONT DOOR, where the signature is verified, answered as
/// its status and the body text.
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

/// One awsQuery form call of `signing_name`, signed with `credential`.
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
    (status, parsed(&text))
}

/// The ARN of one of this account's roles.
fn role_arn(role: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/{role}")
}

/// The ARN of one of this account's domains in this Region, as the control plane reports it.
fn domain_arn(domain: &str) -> String {
    format!("arn:aws:es:{REGION}:{ACCOUNT}:domain/{domain}")
}

/// The resource a grant names by a wildcard over the account's domains of this suite's name
/// prefix — the spelling a client writes before it knows which domain it will create.
fn prefixed_resource() -> String {
    format!("arn:aws:es:{REGION}:{ACCOUNT}:domain/{DOMAIN_PREFIX}-*/*")
}

/// Create `role` in AWS IAM, trusting this account's own identities to assume it, and give it
/// the identity policy allowing `action` on `resource` — the grant a principal reaching a
/// domain carries, so what is left to decide is the domain's and the cluster's part.
async fn created_role(
    router: &MultiServiceRouter,
    credential: &Credential,
    role: &str,
    action: &Value,
    resource: &str,
) {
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
            "Action": action,
            "Resource": resource,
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
async fn assumed(router: &MultiServiceRouter, credential: &Credential, role: &str) -> Credential {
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

/// The `CreateDomain` body of a domain whose fine-grained access control is delegated to IAM
/// with `master` as its master user, and whose own access policy delegates to this account's
/// identity policies for `resource`.
fn create_body(domain: &str, master: &str, resource: &str) -> Value {
    json!({
        "DomainName": domain,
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
            "MasterUserOptions": { "MasterUserARN": master },
        },
        "AccessPolicies": json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "AWS": format!("arn:aws:iam::{ACCOUNT}:root") },
                "Action": "es:*",
                "Resource": resource,
            }],
        })
        .to_string(),
    })
}

/// Create `domain` and WAIT for the address it publishes, polling the condition a client polls
/// for: `Processing` false with an `Endpoint` to dial. Answers that endpoint.
async fn published_domain(
    router: &MultiServiceRouter,
    credential: &Credential,
    domain: &str,
    master: &str,
    resource: &str,
) -> String {
    let (status, created) = opensearch(
        router,
        credential,
        "POST",
        &format!("{OPENSEARCH_PREFIX}/opensearch/domain"),
        Some(create_body(domain, master, resource)),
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
            // The address a client is handed is one it can DIAL: a host:port of this emulator,
            // never a host of AWS's that resolves nowhere near this process.
            assert!(
                !endpoint.contains("amazonaws.com") && endpoint.contains(':'),
                "case DescribeDomain({domain:?}): expected an address this emulator serves, got \
                 {endpoint:?}"
            );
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
/// connection to that `host:port`, signed with `credential` where it presents one.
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
    let sent: Vec<(String, String)> = presented
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().expect("a text header").to_string(),
            )
        })
        .collect();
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

/// `text` as JSON, and `Value::Null` for a body that is not JSON at all — which is what the
/// authentication layer's own plain-text refusal is.
fn parsed(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// The `error.type` an engine refusal document states, empty for an answer that is not one.
fn error_type(text: &str) -> String {
    at(&parsed(text), "error.type")
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The strict index template the master installs over the index every row writes into: three
/// mapped fields and nothing else admitted.
fn template_body() -> Value {
    json!({
        "index_patterns": [format!("{INDEX}*")],
        "priority": 100,
        "template": {
            "mappings": {
                "dynamic": "strict",
                "properties": {
                    "seq": { "type": "integer" },
                    "label": { "type": "keyword" },
                },
            },
        },
    })
}

/// The security role the master writes for a producer: the index this role permits, and the
/// security plugin's own default action groups over it.
fn security_role_body() -> Value {
    json!({
        "index_permissions": [{
            "index_patterns": [format!("{INDEX}*")],
            "allowed_actions": ["crud", "create_index", "manage"],
        }],
    })
}

/// A document the template's strict mappings TAKE.
fn conforming(seq: i64) -> Value {
    json!({ "seq": seq, "label": "delivered" })
}

/// One step of the sequence the master walks on the address its domain published: what it
/// sends, the status it must be answered, and a `(member path, value)` the answer has to carry
/// where the step asserts one.
struct Step {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    status: u16,
    expected: Option<(String, Value)>,
}

/// The whole bootstrap, for the domain `domain`: the health a client polls, the strict template,
/// the security plugin's role and mapping written and read back, the index the template applies
/// to, a document it takes, one it refuses, that document read back and the search that finds
/// it.
fn bootstrap_steps(domain: &str) -> Vec<Step> {
    let mapped = role_arn(WRITER_ROLE);
    vec![
        Step {
            case: "the cluster health a client polls for readiness",
            method: "GET",
            path: "/_cluster/health".to_string(),
            body: None,
            status: 200,
            // The health document is the domain's OWN cluster, which is what names it; the
            // status itself is computed from the shards the cluster holds at the time, so it is
            // no part of what admission means and is not pinned here.
            expected: Some((
                "cluster_name".to_string(),
                json!(format!("{ACCOUNT}:{domain}")),
            )),
        },
        Step {
            case: "the strict index template the master installs",
            method: "PUT",
            path: format!("/_index_template/{TEMPLATE}"),
            body: Some(template_body()),
            status: 200,
            expected: Some(("acknowledged".to_string(), json!(true))),
        },
        Step {
            case: "that template read back",
            method: "GET",
            path: format!("/_index_template/{TEMPLATE}"),
            body: None,
            status: 200,
            expected: None,
        },
        Step {
            case: "the security role the master writes for a producer",
            method: "PUT",
            path: format!("/_plugins/_security/api/roles/{SECURITY_ROLE}"),
            body: Some(security_role_body()),
            status: 201,
            expected: Some(("status".to_string(), json!("CREATED"))),
        },
        Step {
            case: "the role mapping that binds the producer's role to it",
            method: "PUT",
            path: format!("/_plugins/_security/api/rolesmapping/{SECURITY_ROLE}"),
            body: Some(json!({ "backend_roles": [mapped.clone()] })),
            status: 201,
            expected: Some(("status".to_string(), json!("CREATED"))),
        },
        Step {
            case: "that mapping read back",
            method: "GET",
            path: format!("/_plugins/_security/api/rolesmapping/{SECURITY_ROLE}"),
            body: None,
            status: 200,
            expected: Some((
                format!("{SECURITY_ROLE}.backend_roles"),
                json!([mapped.clone()]),
            )),
        },
        Step {
            case: "the index the template applies to, created by the master",
            method: "PUT",
            path: format!("/{INDEX}"),
            body: None,
            status: 200,
            expected: Some(("acknowledged".to_string(), json!(true))),
        },
        Step {
            case: "a document the template's strict mappings take",
            method: "PUT",
            path: format!("/{INDEX}/_doc/1?refresh=true"),
            body: Some(conforming(1)),
            status: 201,
            expected: Some(("result".to_string(), json!("created"))),
        },
        Step {
            case: "a document the template's strict mappings refuse",
            method: "PUT",
            path: format!("/{INDEX}/_doc/2?refresh=true"),
            body: Some(json!({ "seq": 2, "label": "refused", "unmapped": "x" })),
            status: 400,
            expected: Some((
                "error.type".to_string(),
                json!("strict_dynamic_mapping_exception"),
            )),
        },
        Step {
            case: "the document the cluster took, read back",
            method: "GET",
            path: format!("/{INDEX}/_doc/1"),
            body: None,
            status: 200,
            expected: Some(("found".to_string(), json!(true))),
        },
        Step {
            case: "the search that finds exactly the document it took",
            method: "POST",
            path: format!("/{INDEX}/_search"),
            body: Some(json!({})),
            status: 200,
            expected: Some(("hits.total.value".to_string(), json!(1))),
        },
    ]
}

/// Walk the bootstrap as `master` on the address `endpoint`, asserting every step.
async fn walked_as_master(
    endpoint: &str,
    master: &Credential,
    domain: &str,
    case_prefix: &str,
) {
    for step in bootstrap_steps(domain) {
        let case = format!("{case_prefix} / {}", step.case);
        let (status, body) = dial(
            &case,
            endpoint,
            Some(master),
            step.method,
            &step.path,
            step.body.clone(),
        )
        .await;
        assert_eq!(
            status, step.status,
            "case {case:?}: expected the domain's own master user to be answered HTTP {} on the \
             address the domain published, got {status} with {body:?}",
            step.status
        );
        if let Some((member, expected)) = &step.expected {
            let document = parsed(&body);
            assert_eq!(
                &at(&document, member),
                expected,
                "case {case:?}: expected {member} to be {expected}, got {document}"
            );
        }
    }
}

/// One spelling of the grants in force: the resource a principal's identity policy and the
/// domain's access policy name, and the action the identity policy names.
struct Spelling {
    case: &'static str,
    domain: &'static str,
    master_role: &'static str,
    resource: String,
    action: Value,
}

/// RULE: the master user of an IAM-delegated fine-grained-access-control domain is served
/// every route of the address that domain published — the security plugin's own role and
/// role-mapping API included, which is what makes the plugin configurable — whichever way the
/// grants in force on it are spelled, on an emulator that verifies the signature it presents.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_iam_master_configures_its_domains_security_plugin_over_the_published_address() {
    let router = build_router();
    let published = Credential::published();
    let spellings = vec![
        Spelling {
            case: "grants naming the domain's own ARN and the ESHttp action family",
            domain: "fgacboot-exact",
            master_role: MASTER_ROLE_EXACT,
            resource: format!("{}/*", domain_arn("fgacboot-exact")),
            action: json!("es:ESHttp*"),
        },
        Spelling {
            case: "grants naming a wildcard over the account's domains of this name prefix, and \
                   one action per HTTP method",
            domain: "fgacboot-prefix",
            master_role: MASTER_ROLE_PREFIX,
            resource: prefixed_resource(),
            action: json!([
                "es:ESHttpGet",
                "es:ESHttpHead",
                "es:ESHttpPut",
                "es:ESHttpPost",
                "es:ESHttpPatch",
                "es:ESHttpDelete",
            ]),
        },
    ];

    for spelling in &spellings {
        created_role(
            &router,
            &published,
            spelling.master_role,
            &spelling.action,
            &spelling.resource,
        )
        .await;
        // The credential that reaches the domain is a SESSION of the role the create names as
        // master, which is the spelling a client provisioning such a domain has.
        let master = assumed(&router, &published, spelling.master_role).await;
        let endpoint = published_domain(
            &router,
            &published,
            spelling.domain,
            &role_arn(spelling.master_role),
            &spelling.resource,
        )
        .await;
        walked_as_master(&endpoint, &master, spelling.domain, spelling.case).await;
    }
}

/// One principal asking one thing of the domain the master configured: what names it, the
/// credential it signs with where it presents one, the request, and the answer it must earn.
struct Asked<'c> {
    case: &'static str,
    credential: Option<&'c Credential>,
    method: &'static str,
    path: String,
    body: Option<Value>,
    status: u16,
    /// The `error.type` the answer must carry, empty for an answer that is not a refusal
    /// document — a served answer, or the authentication layer's own plain text.
    error: &'static str,
}

/// RULE: once the master has written them, the cluster's OWN records decide every other
/// principal on the published address: a role one of its mappings binds is served exactly what
/// that role permits and refused `403 security_exception` on everything else, a role no mapping
/// binds is refused the same way on every route, and the bare `401` is reserved for a request
/// presenting no credential material at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_masters_own_records_decide_every_other_principal_on_the_published_address() {
    let router = build_router();
    let published = Credential::published();
    let resource = prefixed_resource();
    // Every role here is allowed this service's data-plane actions on the domain by its own
    // identity policy, and the domain's access policy delegates to exactly those policies — so
    // the only thing left to decide about any of them is the cluster's part.
    for role in [BOUNDARY_MASTER_ROLE, WRITER_ROLE, OUTSIDER_ROLE] {
        created_role(
            &router,
            &published,
            role,
            &json!("es:ESHttp*"),
            &resource,
        )
        .await;
    }
    let master = assumed(&router, &published, BOUNDARY_MASTER_ROLE).await;
    let writer = assumed(&router, &published, WRITER_ROLE).await;
    let outsider = assumed(&router, &published, OUTSIDER_ROLE).await;
    let domain = "fgacboot-boundary";
    let endpoint = published_domain(
        &router,
        &published,
        domain,
        &role_arn(BOUNDARY_MASTER_ROLE),
        &resource,
    )
    .await;
    walked_as_master(&endpoint, &master, domain, "the master of this domain").await;
    // A second index of the same cluster, which the security role the master wrote does NOT
    // name — so a principal that role binds may do nothing with it.
    let (status, body) = dial(
        "the second index the master creates",
        &endpoint,
        Some(&master),
        "PUT",
        &format!("/{OTHER_INDEX}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the second index the master creates\": expected 200, got {status} with {body:?}"
    );

    let rows = vec![
        Asked {
            case: "the master, on the cluster's own health",
            credential: Some(&master),
            method: "GET",
            path: "/_cluster/health".to_string(),
            body: None,
            status: 200,
            error: "",
        },
        Asked {
            case: "the role the master's mapping binds, writing into the index its role permits",
            credential: Some(&writer),
            method: "PUT",
            path: format!("/{INDEX}/_doc/writer?refresh=true"),
            body: Some(conforming(3)),
            status: 201,
            error: "",
        },
        Asked {
            case: "the role the master's mapping binds, searching that same index",
            credential: Some(&writer),
            method: "POST",
            path: format!("/{INDEX}/_search"),
            body: Some(json!({})),
            status: 200,
            error: "",
        },
        Asked {
            case: "the same role on an index its role does not name",
            credential: Some(&writer),
            method: "POST",
            path: format!("/{OTHER_INDEX}/_search"),
            body: Some(json!({})),
            status: 403,
            error: SECURITY_EXCEPTION,
        },
        Asked {
            case: "the same role on the cluster's own health, which its role does not permit",
            credential: Some(&writer),
            method: "GET",
            path: "/_cluster/health".to_string(),
            body: None,
            status: 403,
            error: SECURITY_EXCEPTION,
        },
        Asked {
            case: "a role no mapping binds, searching the index",
            credential: Some(&outsider),
            method: "POST",
            path: format!("/{INDEX}/_search"),
            body: Some(json!({})),
            status: 403,
            error: SECURITY_EXCEPTION,
        },
        Asked {
            case: "a role no mapping binds, on the cluster's own health",
            credential: Some(&outsider),
            method: "GET",
            path: "/_cluster/health".to_string(),
            body: None,
            status: 403,
            error: SECURITY_EXCEPTION,
        },
        Asked {
            case: "a role no mapping binds, on the security plugin's own records",
            credential: Some(&outsider),
            method: "GET",
            path: format!("/_plugins/_security/api/rolesmapping/{SECURITY_ROLE}"),
            body: None,
            status: 403,
            error: SECURITY_EXCEPTION,
        },
        Asked {
            case: "a request presenting no credential material at all",
            credential: None,
            method: "GET",
            path: "/_cluster/health".to_string(),
            body: None,
            status: 401,
            error: "",
        },
    ];

    for row in &rows {
        let (status, body) = dial(
            row.case,
            &endpoint,
            row.credential,
            row.method,
            &row.path,
            row.body.clone(),
        )
        .await;
        assert_eq!(
            (status, error_type(&body).as_str()),
            (row.status, row.error),
            "case {:?}: expected HTTP {} with error type {:?}, got {status} with {body:?}",
            row.case,
            row.status,
            row.error
        );
        if !(200..300).contains(&row.status) {
            // A refusal says nothing OF the cluster: a client told it may not read the health
            // is not told the health anyway.
            assert_eq!(
                at(&parsed(&body), "cluster_name"),
                Value::Null,
                "case {:?}: expected the refusal to serve nothing of the cluster, got {body:?}",
                row.case
            );
        }
    }
}
