// SPDX-License-Identifier: CC0-1.0

//! The CREDENTIAL a request presents on the address a domain PUBLISHES, on an emulator that
//! VERIFIES signatures: who it is admitted as, and what a signature it does not accept counts
//! for.
//!
//! RULE: a request that arrives on the listener a domain publishes is admitted as the
//! principal its credential speaks for exactly when the emulator's own authenticator verifies
//! that signature against the credentials THAT emulator holds — the key pair it published and
//! every credential its operations created, a session `sts:AssumeRole` vended among them — and
//! credential material it does not accept admits nobody: such a request is refused by the
//! layer that owns credentials, `403` with the refusal in a JSON body, while the cluster's
//! `401` is reserved for a request presenting no credential material at all. So on a domain
//! whose fine-grained access control names an IAM role as its master user, a request signed
//! with a session of that role is the master's and is served, one signed with a session of a
//! role no mapping binds is refused `403` carrying the security plugin's own
//! `security_exception`, one whose signature is not the signature that credential's secret
//! produces is refused `403` naming the credential, and one carrying no credential at all is
//! answered `401` by the cluster's authentication layer — the four answers a client has to be
//! able to tell apart.
//!
//! This is the axis the sibling suites do not cover: [`super::fgac_master_role_probe`] and
//! [`super::domain_rest_data_plane`] pin the same boundary on a router with request
//! authentication OFF, where a credential scope stands in for a signature, so neither of them
//! observes a request whose signature is actually CHECKED. Here the router verifies every
//! call: the control-plane calls that create and read the domain are signed with the key pair
//! this process publishes, and the data-plane calls with the real secret of a session minted
//! the way `sts:AssumeRole` mints one — into the credential store of the very emulator the
//! domain's listener was opened with.
//!
//! The requests are handed to the function the core hands every request accepted on that
//! listener ([`serve_published`]), which is where the credential is verified; the socket
//! itself is the core's and carries no decision of its own.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use aws_credential_types::Credentials;
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use bytes::Bytes;
use serde_json::{json, Value};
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

/// The role the domain names as its fine-grained-access-control master user, and a role of the
/// same account that no role mapping binds.
const MASTER_ROLE: &str = "signed-plane-master";
const UNMAPPED_ROLE: &str = "signed-plane-reader";

/// The session name the credentials of either role carry.
const SESSION_NAME: &str = "signed-plane-session";

/// How long a minted session lasts: an hour, `sts:AssumeRole`'s own default.
const SESSION_SECONDS: i32 = 3_600;

/// How long a wait on a CONDITION may take, and how often this suite looks again. Generous:
/// what is under test is which answer a credential earns, never how fast the host provisions a
/// domain.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// One emulator with this service mounted on a fresh shared engine, VERIFYING the signature of
/// every request that reaches its front door — which is what makes the credential a request to
/// a domain's own listener presents something that has to check out.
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

/// The key pair this process publishes once request authentication is on, which every
/// control-plane call of this suite is signed with.
fn published() -> (String, String) {
    let minted = ::emulator_server::SigV4Authenticator::minted_credentials()
        .expect("turning request authentication on publishes this process's keys");
    (
        minted.access_key_id.clone(),
        minted.secret_access_key.clone(),
    )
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
    /// The published key pair, which no session token travels with.
    fn published() -> Self {
        let (access_key_id, secret_access_key) = published();
        Self {
            access_key_id,
            secret_access_key,
            session_token: None,
        }
    }

    /// The same credential with another secret — a caller that holds the id of a real
    /// credential but not the secret that signs for it.
    fn with_another_secret(&self) -> Self {
        Self {
            access_key_id: self.access_key_id.clone(),
            secret_access_key: "0123456789abcdef0123456789abcdef01234567".to_string(),
            session_token: self.session_token.clone(),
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
fn signed(mut request: ::http::Request<Vec<u8>>, credential: &Credential) -> ::http::Request<Vec<u8>> {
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

/// The domain every case is created with: fine-grained access control switched on with its
/// three prerequisites met, the master user named by the ARN of an IAM ROLE, and an access
/// policy that delegates to this account's own identity policies.
fn create_body(domain: &str) -> Value {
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
            "MasterUserOptions": { "MasterUserARN": role_arn(MASTER_ROLE) }
        },
        "AccessPolicies": json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "AWS": format!("arn:aws:iam::{}:root", ::engine::emulator_account_id()) },
                "Action": "es:*",
                "Resource": "*"
            }]
        }).to_string(),
    })
}

/// Create the domain and WAIT for the address it publishes, polling the condition a client
/// polls for: `Processing` false with an `Endpoint` to dial. Answers that endpoint.
async fn published_domain(emulator: &Emulator, domain: &str) -> String {
    let (status, created) = control_plane(
        emulator,
        "POST",
        &format!("{PREFIX}/opensearch/domain"),
        Some(create_body(domain)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case CreateDomain({domain:?}): expected 200, got {status} with {created}"
    );
    let deadline = Instant::now() + SETTLE_DEADLINE;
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
        if reported["Processing"].as_bool() == Some(false) && !endpoint.is_empty() {
            return endpoint;
        }
        assert!(
            Instant::now() < deadline,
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
    /// The `error.type` the cluster's own refusal document states, empty for an answer that is
    /// not one.
    fn error_type(&self) -> String {
        serde_json::from_str::<Value>(&self.body)
            .ok()
            .and_then(|document| document["error"]["type"].as_str().map(str::to_string))
            .unwrap_or_default()
    }
}

/// One request ON THE LISTENER the domain is published on, signed with `credential` where it
/// presents one: the core hands every request accepted there to this one function, with the
/// handle onto this emulator the listener was opened with.
async fn on_the_listener(
    emulator: &Emulator,
    domain: &str,
    endpoint: &str,
    credential: Option<&Credential>,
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
    let request = match credential {
        Some(credential) => signed(request, credential),
        None => request,
    };
    let callback = emulator.callback();
    let answered = serve_published(&*emulator.engine, domain, &request, Some(&callback)).await;
    Answered {
        status: answered.status().as_u16(),
        error_class: answered
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
        body: String::from_utf8_lossy(answered.body()).into_owned(),
    }
}

/// The routes the boundary covers, as `(case, method, path, body)`: the cluster's own reads, an
/// index create, a document write and a search.
fn routes() -> Vec<(&'static str, &'static str, &'static str, Option<Value>)> {
    vec![
        ("the cluster health", "GET", "/_cluster/health", None),
        ("the cluster banner", "GET", "/", None),
        ("an index create", "PUT", "/catalog", None),
        (
            "a document write",
            "PUT",
            "/catalog/_doc/one",
            Some(json!({ "title": "a" })),
        ),
        ("a search", "POST", "/catalog/_search", Some(json!({}))),
    ]
}

/// RULE: a request signed with a session of the role the create named as master user verifies
/// against the credentials this emulator holds, so it is admitted as that master and every
/// route the boundary covers serves it.
#[tokio::test]
async fn the_master_roles_own_session_is_served_on_the_published_listener() {
    let emulator = Emulator::new();
    let domain = "signed-plane-master-served";
    let endpoint = published_domain(&emulator, domain).await;
    let master = assumed(&emulator, MASTER_ROLE);
    given_data_plane_policy_for(&emulator, MASTER_ROLE);

    for (case, method, path, body) in routes() {
        let answered =
            on_the_listener(&emulator, domain, &endpoint, Some(&master), method, path, body).await;
        assert!(
            (200..300).contains(&answered.status),
            "case {case:?}: expected the master role's session to be served, got {} with {:?}",
            answered.status,
            answered.body
        );
    }
}

/// RULE: a request signed with a session of a role no role mapping binds verifies too — so it
/// is decided for that principal, and the CLUSTER refuses it `403` with its own
/// `security_exception` rather than the authentication layer's `401`.
#[tokio::test]
async fn a_role_no_mapping_binds_is_refused_the_clusters_security_exception() {
    let emulator = Emulator::new();
    let domain = "signed-plane-unmapped";
    let endpoint = published_domain(&emulator, domain).await;
    let unmapped = assumed(&emulator, UNMAPPED_ROLE);
    given_data_plane_policy_for(&emulator, UNMAPPED_ROLE);

    for (case, method, path, body) in routes() {
        let answered = on_the_listener(
            &emulator,
            domain,
            &endpoint,
            Some(&unmapped),
            method,
            path,
            body,
        )
        .await;
        assert_eq!(
            (answered.status, answered.error_type()),
            (403, "security_exception".to_string()),
            "case {case:?}: expected the cluster's refusal of an unmapped principal, got {} with \
             {:?}",
            answered.status,
            answered.body
        );
    }
}

/// RULE: a credential the emulator's own authenticator does not accept admits nobody on this
/// address — it is never read as the principal its access key id names — and it is not read as
/// no credential at all either: the layer that owns credentials refuses it `403`, in the class
/// and with the fixed sentence AWS words that failure with (the shared statement of that rule,
/// `service_common::authentication_refusal`), while the cluster's `401` is what a request
/// presenting no credential material at all is answered.
///
/// The rows span the ways a credential fails to be one, and each names the class AWS answers
/// it in: the master's own key id under a signature its secret did not produce (the signature
/// class), an id this emulator never minted (the unknown-credential class, which is what sends
/// an SDK back to its credential chain rather than to its policies), and no credential at all.
/// None of them may be read as the master, whose own session the sibling case above has served
/// on the very same route.
#[tokio::test]
async fn a_credential_this_emulator_does_not_hold_admits_nobody() {
    use service_common::authentication_refusal::{
        SIGNATURE_MISMATCH_MESSAGE, UNRESOLVED_CREDENTIAL_MESSAGE,
    };

    let emulator = Emulator::new();
    let domain = "signed-plane-forged-refused";
    let endpoint = published_domain(&emulator, domain).await;
    let master = assumed(&emulator, MASTER_ROLE);
    given_data_plane_policy_for(&emulator, MASTER_ROLE);
    let never_minted = Credential {
        access_key_id: "ASIAEXAMPLENEVERMINTED".to_string(),
        secret_access_key: "0123456789abcdef0123456789abcdef01234567".to_string(),
        session_token: None,
    };
    // What one row states: the credential it presents (`None` for a request presenting
    // nothing), the status it earns, and the error class and sentence the answer carries — the
    // `x-amzn-errortype` and `message` of a refused credential, and nothing for the cluster's
    // own plain-text answer to a request presenting none.
    struct Row {
        case: &'static str,
        credential: Option<Credential>,
        status: u16,
        stated: Option<(&'static str, &'static str)>,
    }
    let rows: Vec<Row> = vec![
        Row {
            case: "the master's key id under another secret's signature",
            credential: Some(master.with_another_secret()),
            status: 403,
            stated: Some(("SignatureDoesNotMatch", SIGNATURE_MISMATCH_MESSAGE)),
        },
        Row {
            case: "an access key id this emulator never minted",
            credential: Some(never_minted),
            status: 403,
            stated: Some(("InvalidClientTokenId", UNRESOLVED_CREDENTIAL_MESSAGE)),
        },
        Row {
            case: "no credential at all",
            credential: None,
            status: 401,
            stated: None,
        },
    ];

    for row in rows {
        let case = row.case;
        let answered = on_the_listener(
            &emulator,
            domain,
            &endpoint,
            row.credential.as_ref(),
            "GET",
            "/_cluster/health",
            None,
        )
        .await;
        assert_eq!(
            answered.status, row.status,
            "case {case:?}: expected HTTP {}, got {} with {:?}",
            row.status, answered.status, answered.body
        );
        match row.stated {
            // A refused CREDENTIAL is the credential layer answering: a JSON body carrying the
            // sentence AWS words that class with, and the class a client branches on.
            Some((class, sentence)) => {
                let answered_class = answered.error_class.clone();
                let message = serde_json::from_str::<Value>(&answered.body)
                    .ok()
                    .and_then(|document| document["message"].as_str().map(str::to_string));
                assert_eq!(
                    (answered_class.as_deref(), message.as_deref()),
                    (Some(class), Some(sentence)),
                    "case {case:?}: expected the refusal {:?}, got {:?} with {:?}",
                    (class, sentence),
                    answered_class,
                    answered.body
                );
                assert!(
                    !answered.body.contains(domain),
                    "case {case:?}: expected the refusal to tell a caller nothing of the \
                     cluster, got {:?}",
                    answered.body
                );
            }
            // A request presenting NOTHING is the cluster authenticating nobody, which is the
            // security plugin's own one-word answer.
            None => assert_eq!(
                answered.body.as_str(),
                "Unauthorized",
                "case {case:?}: expected the cluster to authenticate nobody for it, got {} \
                 with {:?}",
                answered.status,
                answered.body
            ),
        }
    }
}

/// The inline policy that lets `role` perform this service's data-plane actions, written into
/// the IAM store of the same shared engine — the grant a role reaching a domain carries, so
/// what is left to decide is the cluster's part.
///
/// The same document [`super::domain_rest_data_plane`] seeds for the role ITS session speaks
/// for, written here for the roles of this suite because that helper names its own role.
fn given_data_plane_policy_for(emulator: &Emulator, role: &str) {
    use service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam;
    use std::collections::BTreeMap;

    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": "es:ESHttp*", "Resource": "*" }]
    })
    .to_string();
    let store = iam::service_state(&*emulator.engine).expect("the IAM store");
    store.lock().role_inline_policies.insert(
        iam::name_key(role),
        BTreeMap::from([(
            iam::name_key("inline"),
            iam::InlinePolicy {
                policy_name: "inline".to_string(),
                policy_document: document,
            },
        )]),
    );
}
