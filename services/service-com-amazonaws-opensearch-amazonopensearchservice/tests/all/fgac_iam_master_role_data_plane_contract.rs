// SPDX-License-Identifier: CC0-1.0

//! The contract a client of an IAM-delegated fine-grained-access-control domain walks on the
//! address that domain publishes: its own MASTER USER is served, the master configures the
//! security plugin, and an IAM principal the plugin maps to no role is refused the cluster's
//! own JSON refusal until a mapping binds it.
//!
//! RULE: on a domain whose fine-grained access control is delegated to IAM
//! (`AdvancedSecurityOptions` with `InternalUserDatabaseEnabled` false and
//! `MasterUserOptions$MasterUserARN` naming an AWS principal), a request on the published
//! address that presents an AWS credential this emulator accepts is decided for the principal
//! that credential speaks for — the IAM identity policies in force on it and the domain's own
//! `AccessPolicies` first, then the cluster — so the principal the create named as master is
//! SERVED, on the cluster's own routes and on the security plugin's API, and a principal both
//! policies allow but no role mapping binds is refused `403` carrying the plugin's
//! `security_exception`, never the `401` reserved for a request presenting no credential
//! material at all. A principal a mapping does bind is served what its role permits.
//!
//! The rows span what the rule generalises over, none of which the sibling suites vary:
//!
//! * WHICH SPELLING of the principal the create names as master — the IAM ROLE's own ARN,
//!   which is what a client that created the role writes, and the ARN of the assumed-role
//!   SESSION that reaches the domain. A session speaks for the role it is a session of, so
//!   both name the same master;
//! * WHICH SPELLING the grants in force are written in — the resource ARNs an identity policy
//!   and an access policy name, taken from the domain's OWN `ARN` as the control plane
//!   reports it: that domain exactly, a wildcard over the account's domains of a name prefix,
//!   and the whole-resource wildcard; and the action named as a wildcard family or as the
//!   individual `ESHttp*` actions;
//! * WHICH ROUTE of the domain the master walks — the cluster health a client polls for
//!   readiness, the security plugin's role and role-mapping API, an index create, a document
//!   write and a search.
//!
//! Every call travels this plane's own entry: the control plane through the router's front
//! door, each with a real SigV4 signature over an emulator that VERIFIES signatures, and each
//! data-plane request through the function the core hands every request accepted on the
//! domain's own listener.
//!
//! Every wait is for a CONDITION and never for a span, so nothing here is decided by how fast
//! or how loaded the host is.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aws_credential_types::Credentials;
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam;
use service_com_amazonaws_opensearch_amazonopensearchservice::service::domain_rest::serve_published;
use service_com_amazonaws_opensearch_amazonopensearchservice::EmulatedService;
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts;
use smithy_server_runtime::{
    EmbeddedEmulator, MultiServiceRouter, OperationContext, ServiceIdentity,
};

use super::domain_lifecycle::{PREFIX, REGION};

/// This service's own identity, as its model publishes it
/// (`smithy_query(query="service_info")`: the service shape and its `sigv4Name`). It names the
/// context this suite builds to reach the credential store a session is minted into — what
/// `sts:AssumeRole` reaches through its own request's context.
const SERVICE_SHAPE_ID: &str = "com.amazonaws.opensearch#AmazonOpenSearchService";
const SIGNING_NAME: &str = "es";

/// The host the control-plane calls are addressed to.
const CONTROL_PLANE_HOST: &str = "es.us-east-1.amazonaws.com";

/// The session name every temporary credential of this suite carries.
const SESSION_NAME: &str = "fgac-contract-session";

/// How long a minted session lasts: an hour, `sts:AssumeRole`'s own default.
const SESSION_SECONDS: i32 = 3_600;

/// How long a wait on a CONDITION may take, and how often this suite looks again. Generous:
/// what is under test is which answer a principal earns, never how fast a domain is
/// provisioned.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// One emulator with this service mounted on a fresh shared engine, VERIFYING the signature of
/// every request that reaches its front door — the configuration a client of a deployed domain
/// is in, where a credential has to check out rather than be taken as presented.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(true);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// The handle onto this emulator a domain's listener is opened with, which is also what the
    /// credential a request presents there is verified against.
    fn callback(&self) -> EmbeddedEmulator {
        EmbeddedEmulator::from_router(self.router.clone())
    }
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
    /// The key pair this process publishes once request authentication is on, which every
    /// control-plane call of this suite is signed with.
    fn published() -> Self {
        let minted = ::emulator_server::SigV4Authenticator::minted_credentials()
            .expect("turning request authentication on publishes this process's keys");
        Self {
            access_key_id: minted.access_key_id.clone(),
            secret_access_key: minted.secret_access_key.clone(),
            session_token: None,
        }
    }

    fn identity(&self) -> Credentials {
        Credentials::new(
            &self.access_key_id,
            &self.secret_access_key,
            self.session_token.clone(),
            None,
            "the credential under test",
        )
    }
}

/// The ARN of one of this account's roles.
fn role_arn(role: &str) -> String {
    format!(
        "arn:aws:iam::{}:role/{role}",
        ::engine::emulator_account_id()
    )
}

/// The ARN of the SESSION a credential of `role` speaks for — the principal
/// `sts:GetCallerIdentity` reports for it, which is the name the cluster knows the caller by.
fn session_arn(role: &str) -> String {
    format!(
        "arn:aws:sts::{}:assumed-role/{role}/{SESSION_NAME}",
        ::engine::emulator_account_id()
    )
}

/// Mint a session of `role` the way `sts:AssumeRole` mints one: through the token service's own
/// mint, into the credential store of the emulator serving this suite — so the credential it
/// answers is one this emulator holds, and a request signed with it verifies exactly as one
/// signed with an assumed role's credentials does.
fn assumed(emulator: &Emulator, role: &str) -> Credential {
    let callback = emulator.callback();
    let parts = ::http::Request::new(()).into_parts().0;
    let identity = ServiceIdentity::new(SERVICE_SHAPE_ID, SIGNING_NAME);
    let ctx = OperationContext::new(&parts, &identity, callback);
    let registry = sts::service_state(&*emulator.engine).expect("the STS store");
    let arn = role_arn(role);
    let request = sts::NewSession {
        role_arn: Some(arn.clone()),
        ..sts::NewSession::new(
            sts::Identity {
                user_id: sts::role_id(&arn),
                account: ::engine::emulator_account_id().to_string(),
                arn: session_arn(role),
            },
            sts::SessionKind::AssumedRole,
            SESSION_SECONDS,
        )
    };
    let minted = sts::mint_role_session(
        &*emulator.engine,
        ctx.credential_store(),
        &registry,
        SystemTime::now(),
        request,
    )
    .expect("the session is minted");
    Credential {
        access_key_id: minted.credentials.access_key_id,
        secret_access_key: minted.credentials.secret_access_key,
        session_token: Some(minted.credentials.session_token),
    }
}

/// `request` SIGNED with `credential` the way an SDK signs it: the signer writes the
/// `Authorization` header, the `x-amz-date` and — for a temporary credential — the
/// `x-amz-security-token` that travels beside the signature.
///
/// The ONE signing site of this suite, so a control-plane call and a call on a domain's own
/// listener cannot differ in how they are signed.
fn signed(
    mut request: ::http::Request<Vec<u8>>,
    credential: &Credential,
) -> ::http::Request<Vec<u8>> {
    let identity = credential.identity().into();
    let params: ::aws_sigv4::http_request::SigningParams<'_> = SigningParams::builder()
        .identity(&identity)
        .region(REGION)
        .name(SIGNING_NAME)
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

/// One SIGNED control-plane call through the router's front door, where the signature is
/// verified, answered as its status and document.
async fn control_plane(
    emulator: &Emulator,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{CONTROL_PLANE_HOST}{path}"))
        .header("host", CONTROL_PLANE_HOST)
        .header("content-type", "application/json")
        .body(payload.into_bytes())
        .expect("the test request is well formed");
    let (parts, body) = signed(request, &Credential::published()).into_parts();
    let answered = emulator
        .router
        .dispatch(::http::Request::from_parts(parts, Bytes::from(body)))
        .await;
    let status = answered.status().as_u16();
    let bytes = answered.into_body();
    let document = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, document)
}

/// The `CreateDomain` body of a domain whose fine-grained access control is delegated to IAM
/// with `master` named as its master user: the three prerequisites that configuration needs,
/// and the access policy `access_resource` scopes — a policy that names the ACCOUNT as its
/// principal, which delegates the decision to that account's own identity policies.
fn create_body(domain: &str, master: &str, access_resource: &str) -> Value {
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
            "MasterUserOptions": { "MasterUserARN": master }
        },
        "AccessPolicies": json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "AWS": format!("arn:aws:iam::{}:root", ::engine::emulator_account_id()) },
                "Action": "es:*",
                "Resource": access_resource
            }]
        }).to_string(),
    })
}

/// What the control plane published for a domain: the address a client dials, and the domain's
/// own `ARN` — which is what every policy resource below is built from, so the grants a test
/// writes name the resource this emulator really minted rather than one written here.
struct Published {
    endpoint: String,
    arn: String,
}

/// Create `domain` and WAIT for the address it publishes, polling the condition a client polls
/// for: `Processing` false with an `Endpoint` to dial.
async fn published_domain(
    emulator: &Emulator,
    domain: &str,
    master: &str,
    access_resource: &str,
) -> Published {
    let (status, created) = control_plane(
        emulator,
        "POST",
        &format!("{PREFIX}/opensearch/domain"),
        Some(create_body(domain, master, access_resource)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case CreateDomain({domain:?}): expected 200, got {status} with {created}"
    );
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, read) = control_plane(
            emulator,
            "GET",
            &format!("{PREFIX}/opensearch/domain/{domain}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case DescribeDomain({domain:?}): expected 200, got {status} with {read}"
        );
        let reported = read["DomainStatus"].clone();
        let endpoint = reported["Endpoint"].as_str().unwrap_or_default().to_string();
        let arn = reported["ARN"].as_str().unwrap_or_default().to_string();
        if reported["Processing"].as_bool() == Some(false) && !endpoint.is_empty() {
            assert!(
                arn.contains(":domain/"),
                "case DescribeDomain({domain:?}): expected the domain's own ARN, got {arn:?}"
            );
            return Published { endpoint, arn };
        }
        assert!(
            Instant::now() < giving_up_at,
            "case DescribeDomain({domain:?}): the domain never published an address it was done \
             processing, last read {reported}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// What a request on a domain's published listener was answered: the status, the error class
/// the answer names where it carries one, and the body as the bytes it was served as — a
/// refusal of the authentication layer is plain text, which a JSON-only reading could only
/// report as absent.
struct Answered {
    status: u16,
    /// `x-amzn-errortype`, the header a client reads an error class off, where the answer
    /// carries one.
    error_class: Option<String>,
    body: String,
}

impl Answered {
    /// The answer as a document, `Null` for a body that is not one.
    fn document(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }

    /// The `error.type` the cluster's own refusal document states, empty for an answer that is
    /// not one.
    fn error_type(&self) -> String {
        self.document()["error"]["type"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// The `error.reason` it states, empty for an answer that is not a refusal.
    fn error_reason(&self) -> String {
        self.document()["error"]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }
}

/// One request ON THE LISTENER the domain is published on, signed with `credential`: the core
/// hands every request accepted there to this one function, with the handle onto this emulator
/// the listener was opened with.
async fn on_the_listener(
    emulator: &Emulator,
    domain: &str,
    endpoint: &str,
    credential: &Credential,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answered {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let request = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{endpoint}{path}"))
        .header("host", endpoint)
        .header("content-type", "application/json")
        .body(payload.into_bytes())
        .expect("the test request is well formed");
    let request = signed(request, credential);
    let callback = emulator.callback();
    let answered = serve_published(&*emulator.engine, domain, &request, Some(&callback)).await;
    Answered {
        status: answered.status().as_u16(),
        error_class: error_class_of(&answered),
        body: String::from_utf8_lossy(answered.body()).into_owned(),
    }
}

/// The error class an answer names, where it carries one.
fn error_class_of(answered: &::http::Response<Vec<u8>>) -> Option<String> {
    answered
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

/// Give `role` the identity policy that allows it `actions` on `resources`, written into the
/// IAM store of the same shared engine — the grant a principal reaching a domain carries, so
/// what is left to decide is the domain's access policy and the cluster's part.
fn given_identity_policy(emulator: &Emulator, role: &str, actions: &[&str], resources: &[&str]) {
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Action": actions,
            "Resource": resources,
        }]
    })
    .to_string();
    let store = iam::service_state(&*emulator.engine).expect("the IAM store");
    store.lock().role_inline_policies.insert(
        iam::name_key(role),
        BTreeMap::from([(
            iam::name_key("data-plane"),
            iam::InlinePolicy {
                policy_name: "data-plane".to_string(),
                policy_document: document,
            },
        )]),
    );
}

/// The resource ARN a wildcard over the account's domains of this domain's name PREFIX names:
/// `arn:aws:es:<region>:<account>:domain/<prefix>-*/*`, built out of the domain's own ARN so
/// the account and the Region are the ones this emulator minted.
///
/// The spelling a client writes when it grants a family of domains it provisions by prefix.
fn prefix_wildcard_resource(domain_arn: &str, prefix: &str) -> String {
    let (before, _domain) = domain_arn
        .split_once(":domain/")
        .expect("a domain ARN names its resource");
    format!("{before}:domain/{prefix}-*/*")
}

/// The security role a mapped principal holds in the case below: a reader of the one index,
/// written in the form a client writes a role in — an action GROUP rather than an action.
fn reader_role_document(index: &str) -> Value {
    json!({
        "cluster_permissions": ["cluster_composite_ops_ro"],
        "index_permissions": [{
            "index_patterns": [index],
            "allowed_actions": ["read", "search"],
        }],
    })
}

/// RULE: the principal a domain's `MasterUserOptions$MasterUserARN` names is served on the
/// address that domain publishes — on the cluster's own routes AND on the security plugin's
/// API, which is the master's alone — whichever spelling names it and whichever spelling the
/// grants in force are written in.
#[tokio::test]
async fn the_master_user_of_an_iam_fgac_domain_is_served_on_its_published_address() {
    let emulator = Emulator::new();
    // (the case, the domain, the role the caller is a session of, whether the create names the
    // ROLE or the SESSION as master, the actions its identity policy allows, and how the
    // resources of both policies are spelled)
    struct Row {
        case: &'static str,
        domain: &'static str,
        role: &'static str,
        master_is_the_role: bool,
        actions: &'static [&'static str],
        /// How the resource of the identity policy and of the access policy is written, given
        /// the domain's own ARN.
        resources: fn(&str) -> (Vec<String>, String),
    }
    let rows: Vec<Row> = vec![
        Row {
            case: "the master named by the IAM role's own ARN, granted on that domain exactly",
            domain: "fgac-master-role-exact",
            role: "fgac-master-exact",
            master_is_the_role: true,
            actions: &["es:ESHttp*"],
            resources: |arn| (vec![format!("{arn}/*")], format!("{arn}/*")),
        },
        Row {
            case: "the master named by the IAM role's own ARN, granted on a name-prefix \
                   wildcard",
            domain: "fgac-master-role-prefix",
            role: "fgac-master-prefix",
            master_is_the_role: true,
            actions: &[
                "es:ESHttpGet",
                "es:ESHttpHead",
                "es:ESHttpPost",
                "es:ESHttpPut",
                "es:ESHttpPatch",
            ],
            resources: |arn| {
                (
                    vec![prefix_wildcard_resource(arn, "fgac")],
                    format!("{arn}/*"),
                )
            },
        },
        Row {
            case: "the master named by the assumed-role session's own ARN",
            domain: "fgac-master-session",
            role: "fgac-master-session-role",
            master_is_the_role: false,
            actions: &["es:ESHttp*"],
            resources: |arn| (vec![format!("{arn}/*")], "*".to_string()),
        },
    ];

    for row in rows {
        let master = if row.master_is_the_role {
            role_arn(row.role)
        } else {
            session_arn(row.role)
        };
        // The access policy is written against the domain's ARN, which only exists once the
        // domain does, so the create carries the whole-resource wildcard for the first read and
        // the row's own spelling is applied through an update below where it differs.
        let published = published_domain(&emulator, row.domain, &master, "*").await;
        let (identity_resources, access_resource) = (row.resources)(&published.arn);
        let identity_resources: Vec<&str> =
            identity_resources.iter().map(String::as_str).collect();
        given_identity_policy(&emulator, row.role, row.actions, &identity_resources);
        if access_resource != "*" {
            let (status, updated) = control_plane(
                &emulator,
                "POST",
                &format!("{PREFIX}/opensearch/domain/{}/config", row.domain),
                Some(json!({
                    "AccessPolicies": json!({
                        "Version": "2012-10-17",
                        "Statement": [{
                            "Effect": "Allow",
                            "Principal": {
                                "AWS": format!(
                                    "arn:aws:iam::{}:root",
                                    ::engine::emulator_account_id()
                                ),
                            },
                            "Action": "es:*",
                            "Resource": access_resource,
                        }]
                    })
                    .to_string(),
                })),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {:?}: UpdateDomainConfig must be served, got {status} with {updated}",
                row.case
            );
        }
        let credential = assumed(&emulator, row.role);

        // The sequence a client walks on a freshly provisioned FGAC domain: the readiness poll,
        // the security plugin's own API — the master's alone — and the index and document round
        // trip that follows it.
        let index = "catalogue";
        let steps: Vec<(&str, &str, String, Option<Value>, u16)> = vec![
            (
                "the cluster health a client polls for readiness",
                "GET",
                "/_cluster/health".to_string(),
                None,
                200,
            ),
            (
                "the security plugin's role API, written",
                "PUT",
                "/_plugins/_security/api/roles/catalogue-reader".to_string(),
                Some(reader_role_document(index)),
                201,
            ),
            (
                "the security plugin's role-mapping API, written",
                "PUT",
                "/_plugins/_security/api/rolesmapping/catalogue-reader".to_string(),
                Some(json!({ "backend_roles": [role_arn("fgac-unmapped-reader")] })),
                201,
            ),
            (
                "the security plugin's role-mapping API, read back",
                "GET",
                "/_plugins/_security/api/rolesmapping/catalogue-reader".to_string(),
                None,
                200,
            ),
            (
                "an index created",
                "PUT",
                format!("/{index}"),
                Some(json!({ "mappings": { "properties": { "title": { "type": "text" } } } })),
                200,
            ),
            (
                "a document written",
                "PUT",
                format!("/{index}/_doc/one?refresh=true"),
                Some(json!({ "title": "a catalogued thing" })),
                201,
            ),
            (
                "a search",
                "POST",
                format!("/{index}/_search"),
                Some(json!({})),
                200,
            ),
        ];
        for (step, method, path, body, expected) in steps {
            let answered = on_the_listener(
                &emulator,
                row.domain,
                &published.endpoint,
                &credential,
                method,
                &path,
                body,
            )
            .await;
            assert_eq!(
                answered.status, expected,
                "case {:?} / {step:?}: expected the master user to be served HTTP {expected}, \
                 got {} with {:?}",
                row.case, answered.status, answered.body
            );
        }
        // The readiness poll's own document is the domain's cluster, which is what makes the
        // 200 an answer about this domain rather than an empty success.
        let health = on_the_listener(
            &emulator,
            row.domain,
            &published.endpoint,
            &credential,
            "GET",
            "/_cluster/health",
            None,
        )
        .await;
        let reported = health.document()["cluster_name"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            reported.ends_with(row.domain),
            "case {:?}: expected the cluster health of {:?}, got {:?}",
            row.case,
            row.domain,
            health.body
        );
    }
}

/// RULE: a request on the published address that carries AWS credential material is NEVER
/// answered the cluster's `401` — that answer states that nobody was authenticated for a
/// request presenting no credential material at all, and a client treats it as "my credentials
/// are wrong" and re-signs. Whatever is wrong with a credential it does carry, or with what the
/// principal it speaks for may do, the answer is a `403` carrying a JSON body a client reads
/// the reason out of; only a request presenting nothing is answered `401`.
///
/// The rows span the ways a credentialed request fails to be served, each with the class and
/// the fixed sentence AWS words it with (the shared statement of that rule,
/// `service_common::authentication_refusal`): a credential this emulator no longer holds (what
/// an expired session's credential becomes), a key id it never minted, its own key id under a
/// secret that is not its, and a credential it accepts for a principal the domain binds to no
/// role — beside the master's own session, which is served.
#[tokio::test]
async fn credential_material_is_never_answered_the_unauthenticated_401() {
    use service_common::authentication_refusal::{
        SIGNATURE_MISMATCH_MESSAGE, UNRESOLVED_CREDENTIAL_MESSAGE,
    };
    let emulator = Emulator::new();
    let domain = "fgac-credential-classes";
    let master_role = "fgac-classes-master";
    let other_role = "fgac-classes-other";
    let published = published_domain(&emulator, domain, &role_arn(master_role), "*").await;
    let grant = format!("{}/*", published.arn);
    for role in [master_role, other_role] {
        given_identity_policy(&emulator, role, &["es:ESHttp*"], &[grant.as_str()]);
    }
    let master = assumed(&emulator, master_role);
    let unmapped = assumed(&emulator, other_role);
    // A session this emulator no longer holds the credential of, which is what an expired
    // session's credential becomes: minted like any other and then given up, through the token
    // service's own discard.
    let given_up = assumed(&emulator, other_role);
    {
        let callback = emulator.callback();
        let parts = ::http::Request::new(()).into_parts().0;
        let identity = ServiceIdentity::new(SERVICE_SHAPE_ID, SIGNING_NAME);
        let ctx = OperationContext::new(&parts, &identity, callback);
        let registry = sts::service_state(&*emulator.engine).expect("the STS store");
        registry
            .lock()
            .discard(&given_up.access_key_id, ctx.credential_store());
    }
    let never_minted = Credential {
        access_key_id: "ASIAEXAMPLENEVERMINTED".to_string(),
        secret_access_key: "0123456789abcdef0123456789abcdef01234567".to_string(),
        session_token: None,
    };
    let forged = Credential {
        access_key_id: master.access_key_id.clone(),
        secret_access_key: "0123456789abcdef0123456789abcdef01234567".to_string(),
        session_token: master.session_token.clone(),
    };
    // What a row expects of the answer BESIDE its status: which layer refused it, and in which
    // words.
    #[derive(Debug, PartialEq, Eq)]
    enum Stated {
        /// Served: the cluster's own document, which names the cluster.
        TheCluster,
        /// The CLUSTER refusing a principal it binds to no role: its `security_exception`.
        AnUnmappedPrincipal,
        /// The CREDENTIAL layer refusing material this emulator does not accept, in the class
        /// and with the fixed sentence AWS words that failure with.
        ACredential(&'static str, &'static str),
        /// Nobody authenticated, which is the one answer to a request presenting nothing.
        Nobody,
    }
    // (the case, the credential it presents — `None` for a request presenting nothing — the
    // status it earns, and what the answer states)
    let rows: Vec<(&str, Option<Credential>, u16, Stated)> = vec![
        (
            "the master user's own session",
            Some(master.clone()),
            200,
            Stated::TheCluster,
        ),
        (
            "a session of a role the domain binds to no role",
            Some(unmapped),
            403,
            Stated::AnUnmappedPrincipal,
        ),
        (
            "a session whose credential this emulator no longer holds",
            Some(given_up),
            403,
            Stated::ACredential("InvalidClientTokenId", UNRESOLVED_CREDENTIAL_MESSAGE),
        ),
        (
            "an access key id this emulator never minted",
            Some(never_minted),
            403,
            Stated::ACredential("InvalidClientTokenId", UNRESOLVED_CREDENTIAL_MESSAGE),
        ),
        (
            "the master's key id under a secret that is not its",
            Some(forged),
            403,
            Stated::ACredential("SignatureDoesNotMatch", SIGNATURE_MISMATCH_MESSAGE),
        ),
        ("no credential material at all", None, 401, Stated::Nobody),
    ];

    for (case, credential, expected, stated) in rows {
        let answered = match &credential {
            Some(credential) => {
                on_the_listener(
                    &emulator,
                    domain,
                    &published.endpoint,
                    credential,
                    "GET",
                    "/_cluster/health",
                    None,
                )
                .await
            }
            None => unsigned_on_the_listener(&emulator, domain, &published.endpoint).await,
        };
        assert_eq!(
            answered.status, expected,
            "case {case:?}: expected HTTP {expected}, got {} with {:?}",
            answered.status, answered.body
        );
        let document = answered.document();
        match stated {
            Stated::TheCluster => assert!(
                document["cluster_name"]
                    .as_str()
                    .is_some_and(|named| named.ends_with(domain)),
                "case {case:?}: expected the cluster's own health document, got {:?}",
                answered.body
            ),
            Stated::AnUnmappedPrincipal => assert_eq!(
                answered.error_type(),
                "security_exception",
                "case {case:?}: expected the cluster's own refusal, got {:?}",
                answered.body
            ),
            Stated::ACredential(class, sentence) => assert_eq!(
                (
                    answered.error_class.as_deref(),
                    document["message"].as_str()
                ),
                (Some(class), Some(sentence)),
                "case {case:?}: expected the credential layer's refusal {:?}, got {:?} with \
                 {:?}",
                (class, sentence),
                answered.error_class,
                answered.body
            ),
            Stated::Nobody => assert_eq!(
                answered.body.as_str(),
                "Unauthorized",
                "case {case:?}: expected the cluster to authenticate nobody for it, got {:?}",
                answered.body
            ),
        }
        if credential.is_some() {
            assert_ne!(
                answered.status, 401,
                "case {case:?}: a request carrying credential material must not be answered the \
                 unauthenticated 401, got {:?}",
                answered.body
            );
        }
    }
}

/// One request on that listener carrying NO credential at all, which is the one row above that
/// presents nothing to sign with.
async fn unsigned_on_the_listener(
    emulator: &Emulator,
    domain: &str,
    endpoint: &str,
) -> Answered {
    let request = ::http::Request::builder()
        .method("GET")
        .uri(format!("https://{endpoint}/_cluster/health"))
        .header("host", endpoint)
        .body(Vec::new())
        .expect("the test request is well formed");
    let callback = emulator.callback();
    let answered = serve_published(&*emulator.engine, domain, &request, Some(&callback)).await;
    Answered {
        status: answered.status().as_u16(),
        error_class: error_class_of(&answered),
        body: String::from_utf8_lossy(answered.body()).into_owned(),
    }
}

/// RULE: a principal both policies in force ALLOW is still refused by the cluster until a role
/// mapping binds it — the whole point of fine-grained access control — and that refusal is the
/// plugin's own `403` `security_exception` document naming the principal, never the `401`
/// reserved for a request presenting no credential material. Once the master maps it, the same
/// request is served what its role permits.
#[tokio::test]
async fn an_unmapped_iam_role_is_forbidden_on_a_search_until_the_master_maps_it() {
    let emulator = Emulator::new();
    let domain = "fgac-unmapped-reader-domain";
    let master_role = "fgac-contract-master";
    let reader_role = "fgac-contract-reader";
    let index = "catalogue";
    let published = published_domain(&emulator, domain, &role_arn(master_role), "*").await;
    // BOTH principals hold the same identity grant, written against the domain's own ARN, and
    // the domain's access policy delegates to those grants: so the only thing left to tell the
    // two apart is the security plugin's role mappings.
    let grant = format!("{}/*", published.arn);
    for role in [master_role, reader_role] {
        given_identity_policy(&emulator, role, &["es:ESHttp*"], &[grant.as_str()]);
    }
    let master = assumed(&emulator, master_role);
    let reader = assumed(&emulator, reader_role);

    // The master seeds the index and one document, so the search below has something to find.
    for (step, method, path, body, expected) in [
        (
            "the index created",
            "PUT",
            format!("/{index}"),
            Some(json!({ "mappings": { "properties": { "title": { "type": "text" } } } })),
            200,
        ),
        (
            "the document written",
            "PUT",
            format!("/{index}/_doc/one?refresh=true"),
            Some(json!({ "title": "a catalogued thing" })),
            201,
        ),
    ] {
        let answered = on_the_listener(
            &emulator,
            domain,
            &published.endpoint,
            &master,
            method,
            &path,
            body,
        )
        .await;
        assert_eq!(
            answered.status, expected,
            "setup {step:?}: expected the master to be served HTTP {expected}, got {} with {:?}",
            answered.status, answered.body
        );
    }

    // THE VERDICT UNDER TEST, before any mapping binds the reader: every request of a principal
    // the plugin maps to no role is refused, and refused as the CLUSTER refuses one.
    let unmapped: Vec<(&str, &str, String, Option<Value>)> = vec![
        ("a search", "POST", format!("/{index}/_search"), Some(json!({}))),
        (
            "a document read",
            "GET",
            format!("/{index}/_doc/one"),
            None,
        ),
        (
            "the cluster health",
            "GET",
            "/_cluster/health".to_string(),
            None,
        ),
        (
            "the security plugin's own API",
            "GET",
            "/_plugins/_security/api/rolesmapping/catalogue-reader".to_string(),
            None,
        ),
    ];
    for (case, method, path, body) in unmapped {
        let answered = on_the_listener(
            &emulator,
            domain,
            &published.endpoint,
            &reader,
            method,
            &path,
            body,
        )
        .await;
        assert_eq!(
            (answered.status, answered.error_type().as_str()),
            (403, "security_exception"),
            "case {case:?}: expected the cluster's own refusal of a principal no mapping binds, \
             got {} with {:?}",
            answered.status,
            answered.body
        );
        assert!(
            answered.error_reason().contains(&session_arn(reader_role)),
            "case {case:?}: expected the refusal to name the principal it refused, got {:?}",
            answered.body
        );
    }

    // The MASTER maps the reader's own role — the IAM identity its session speaks for, which is
    // what a `backend_roles` entry names — to a role that permits a read of that index.
    for (step, path, body) in [
        (
            "the role",
            "/_plugins/_security/api/roles/catalogue-reader",
            reader_role_document(index),
        ),
        (
            "the role mapping",
            "/_plugins/_security/api/rolesmapping/catalogue-reader",
            json!({ "backend_roles": [role_arn(reader_role)] }),
        ),
    ] {
        let answered = on_the_listener(
            &emulator,
            domain,
            &published.endpoint,
            &master,
            "PUT",
            path,
            Some(body),
        )
        .await;
        assert_eq!(
            answered.status, 201,
            "setup {step:?}: expected the master to write the security record, got {} with {:?}",
            answered.status, answered.body
        );
    }

    // ... and the very request that was refused is now served, with the document the index
    // holds.
    let answered = on_the_listener(
        &emulator,
        domain,
        &published.endpoint,
        &reader,
        "POST",
        &format!("/{index}/_search"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "case \"the mapped role's search\": expected it to be served, got {} with {:?}",
        answered.status, answered.body
    );
    let hits = answered.document()["hits"]["total"]["value"].as_u64();
    assert_eq!(
        hits,
        Some(1),
        "case \"the mapped role's search\": expected the one document the index holds, got {:?}",
        answered.body
    );
}
