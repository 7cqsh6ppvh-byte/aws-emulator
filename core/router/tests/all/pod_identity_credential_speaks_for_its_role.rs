// SPDX-License-Identifier: CC0-1.0

//! The credential `AssumeRoleForPodIdentity` hands a pod is one the emulator ACCEPTS, and it
//! goes with the principal the mint recorded for it.
//!
//! RULE: a mint of a role session records the id the account's IAM holds the role under
//! (`Role$RoleId`, "the stable and unique string identifying the role"), and a temporary
//! credential's principal is withdrawn only when the account's record of THAT id has changed —
//! the account holds no role at the ARN any more, or holds one under another id. A session
//! whose mint read no id, because the account's IAM holds no record of the role the exchange
//! vended a session of, names no principal of the account that could be taken away, so it
//! stands until it expires.
//!
//! Only a cross-service suite can pin it: EKS Auth vends the session, STS records what it was
//! minted from, IAM holds (or does not hold) the role, and the service PRESENTED the credential
//! is the one that resolves it — so no crate-local suite can drive the exchange and then read
//! how a signed request is answered.
//!
//! The rows differ along what the rule generalises over: whether the account's IAM holds a
//! record of the association's role, the path that role sits under (IAM addresses a role by its
//! name, so the path is no part of the principal) and the partition its ARN names. Beside the
//! table, the two boundaries the recorded id is carried for: the role a session WAS minted from
//! being deleted, and being created again under the same name — a new id behind the same ARN —
//! both withdraw that session, while a role appearing at the ARN of a session that recorded no
//! id withdraws nothing.

use std::sync::Arc;
use std::time::SystemTime;

use aws_credential_types::Credentials;
use aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
use aws_sigv4::sign::v4::SigningParams;
use service_com_amazonaws_eksauth_eksauthfrontend::state as eks_auth_store;
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element};

/// The Region every call below is signed for, and the one the cluster is registered in.
const REGION: &str = "us-east-1";

/// The cluster whose pod identity associations every row is exchanged against.
const CLUSTER: &str = "pod-identity-credential-cluster";

/// The Kubernetes namespace every row's service account lives in.
const NAMESPACE: &str = "default";

/// The sentence the credential-resolution stage carries for a credential that resolves to no
/// principal at all, which is what both endpoints below answer such a request with.
const SECURITY_TOKEN_INVALID: &str = "The security token included in the request is invalid.";

/// The error class that stage answers with on an awsJson surface.
const UNKNOWN_CREDENTIAL: &str = "UnrecognizedClientException";

/// The document the held rows' roles carry, so a request their session signs is decided by
/// having the role's permissions rather than by missing one.
const ALLOW_EVERY_ACTION: &str =
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":"*","Resource":"*"}]}"#;

/// The name of the inline document above, as the IAM calls that write and remove it name it.
const ALLOW_POLICY_NAME: &str = "allow-every-action";

/// The trust policy a role EKS Pod Identity vends sessions of carries: the pod identity
/// service principal, which is what AWS documents such a role as trusting.
const PODS_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"pods.eks.amazonaws.com"},"Action":["sts:AssumeRole","sts:TagSession"]}]}"#;

/// The credential one request presents: the access key id its credential scope names, the
/// secret it is signed with, and — for a temporary credential — the security token it carries.
///
/// Deliberately not `Debug`: the secret half of a minted pair must not be formattable into a
/// test's output by an assertion that happens to name the whole credential.
struct Presented {
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
}

/// One endpoint the vended credential is presented to: both resolve a temporary credential's
/// principal before they read any policy, and both speak awsJson.
#[derive(Clone, Copy, Debug)]
struct Endpoint {
    signing_name: &'static str,
    host: &'static str,
    target: &'static str,
}

/// The two endpoints every row's credential is presented to.
const ENDPOINTS: [Endpoint; 2] = [
    Endpoint {
        signing_name: "kms",
        host: "kms.us-east-1.amazonaws.com",
        target: "TrentService.ListKeys",
    },
    Endpoint {
        signing_name: "secretsmanager",
        host: "secretsmanager.us-east-1.amazonaws.com",
        target: "secretsmanager.ListSecrets",
    },
];

/// One association the exchange is driven through: where the pod runs, and which role the
/// association binds it to.
#[derive(Clone, Copy, Debug)]
struct Row {
    case: &'static str,
    service_account: &'static str,
    /// The partition the role's ARN names.
    partition: &'static str,
    /// The path the role sits under, `""` for a role at the root of the account.
    path: &'static str,
    role_name: &'static str,
    /// Whether the account's IAM is given a record of the role before the exchange.
    held_by_iam: bool,
}

/// The rows span what the rule generalises over: whether IAM holds the role at all, the path
/// it sits under, and the partition its ARN names.
const ROWS: &[Row] = &[
    Row {
        case: "a role the account's IAM holds",
        service_account: "held-sa",
        partition: "aws",
        path: "",
        role_name: "pod-identity-held-role",
        held_by_iam: true,
    },
    Row {
        case: "a role the account's IAM holds under a path",
        service_account: "held-path-sa",
        partition: "aws",
        path: "team/",
        role_name: "pod-identity-held-path-role",
        held_by_iam: true,
    },
    Row {
        case: "a role the account's IAM holds no record of",
        service_account: "unheld-sa",
        partition: "aws",
        path: "",
        role_name: "pod-identity-unheld-role",
        held_by_iam: false,
    },
    Row {
        case: "a role under a path the account's IAM holds no record of",
        service_account: "unheld-path-sa",
        partition: "aws",
        path: "team/",
        role_name: "pod-identity-unheld-path-role",
        held_by_iam: false,
    },
    Row {
        case: "a role of another partition",
        service_account: "unheld-gov-sa",
        partition: "aws-us-gov",
        path: "",
        role_name: "pod-identity-gov-role",
        held_by_iam: false,
    },
];

impl Row {
    /// The ARN the association names the role by.
    fn role_arn(&self) -> String {
        format!(
            "arn:{}:iam::{}:role/{}{}",
            self.partition,
            engine::emulator_account_id(),
            self.path,
            self.role_name
        )
    }

    /// The pod the row's token is projected into, which the session name carries.
    fn pod(&self) -> String {
        format!("{}-pod", self.service_account)
    }
}

/// The emulator with the five services this rule spans mounted on ONE engine and request
/// authentication ON — the only configuration in which a credential is resolved at all —
/// together with this process's published key pair, which the fixture calls are signed with.
fn authenticating_emulator() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter, Presented) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(true);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_eksauth_eksauthfrontend::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_kms_trentservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_secretsmanager_secretsmanager::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    let published = ::emulator_server::SigV4Authenticator::minted_credentials()
        .expect("turning request authentication on publishes this process's keys");
    let account = Presented {
        access_key_id: published.access_key_id.clone(),
        secret_access_key: published.secret_access_key.clone(),
        session_token: None,
    };
    (engine, router, account)
}

/// Sign `request` for `signing_name` in [`REGION`] with `credential`, with the library's own
/// signer — so what the emulator verifies is a real SigV4 signature rather than one written
/// here. A temporary credential's security token travels with it, as an SDK sends one.
fn signed(
    mut request: http::Request<Vec<u8>>,
    signing_name: &str,
    credential: &Presented,
) -> http::Request<Vec<u8>> {
    let identity = Credentials::new(
        &credential.access_key_id,
        &credential.secret_access_key,
        credential.session_token.clone(),
        None,
        "test",
    )
    .into();
    let params = SigningParams::builder()
        .identity(&identity)
        .region(REGION)
        .name(signing_name)
        .time(SystemTime::now())
        .settings(SigningSettings::default())
        .build()
        .expect("the signing parameters are complete")
        .into();
    let (method, uri) = (request.method().to_string(), request.uri().to_string());
    let headers: Vec<(String, String)> = request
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
        headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
        SignableBody::Bytes(request.body()),
    )
    .expect("the request is signable");
    let (instructions, _) = sign(signable, &params)
        .expect("the request signs")
        .into_parts();
    instructions.apply_to_request_http1x(&mut request);
    request
}

/// Dispatch one built request through the emulator, signed with `credential`, and read its
/// status and body.
async fn dispatched(
    router: &MultiServiceRouter,
    built: http::Request<Vec<u8>>,
    signing_name: &str,
    credential: &Presented,
) -> (u16, String) {
    let (parts, payload) = signed(built, signing_name, credential).into_parts();
    let response = router
        .dispatch(http::Request::from_parts(
            parts,
            bytes::Bytes::from(payload),
        ))
        .await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).into_owned(),
    )
}

/// One IAM action, signed with the account's own published credential.
async fn iam(
    router: &MultiServiceRouter,
    account: &Presented,
    action: &str,
    members: &[(&str, String)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (name, value) in members {
        body.push('&');
        body.push_str(name);
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let built = http::Request::builder()
        .method("POST")
        .uri("https://iam.amazonaws.com/")
        .header("host", "iam.amazonaws.com")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(body.into_bytes())
        .expect("a well-formed awsQuery request");
    dispatched(router, built, "iam", account).await
}

/// Create the role `name` under `path` with the pod identity trust policy and the allow-all
/// inline document, and answer the `RoleId` the account minted for it.
async fn given_a_role(
    router: &MultiServiceRouter,
    account: &Presented,
    case: &str,
    path: &str,
    name: &str,
) -> String {
    let mut members = vec![
        ("RoleName", name.to_string()),
        ("AssumeRolePolicyDocument", PODS_TRUST_POLICY.to_string()),
    ];
    if !path.is_empty() {
        members.push(("Path", format!("/{path}")));
    }
    let (status, body) = iam(router, account, "CreateRole", &members).await;
    assert_eq!(
        status, 200,
        "case {case:?}: setup CreateRole {name:?} must answer 200, got {status} {body}"
    );
    let role_id = opt_element(&body, "RoleId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateRole answered no <RoleId>: {body}"));
    let (status, body) = iam(
        router,
        account,
        "PutRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyName", ALLOW_POLICY_NAME.to_string()),
            ("PolicyDocument", ALLOW_EVERY_ACTION.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: setup PutRolePolicy on {name:?} must answer 200, got {status} {body}"
    );
    role_id
}

/// Take `name` out of the account: its inline document first, as an administrator must, and
/// then the role itself.
async fn withdraw_the_role(
    router: &MultiServiceRouter,
    account: &Presented,
    case: &str,
    name: &str,
) {
    let (status, body) = iam(
        router,
        account,
        "DeleteRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyName", ALLOW_POLICY_NAME.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: setup DeleteRolePolicy on {name:?} must answer 200, got {status} {body}"
    );
    let (status, body) = iam(
        router,
        account,
        "DeleteRole",
        &[("RoleName", name.to_string())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: setup DeleteRole {name:?} must answer 200, got {status} {body}"
    );
}

/// Register [`CLUSTER`] and every row's association through the state seam, exactly as the EKS
/// control plane would create them — naming the role and nothing else, since an association is
/// registrable whether or not IAM holds the role it names.
fn given_the_cluster(engine: &engine::InMemoryEngine) {
    let state = eks_auth_store::service_state(engine).expect("the EKS Auth store");
    let mut guard = state.lock();
    guard
        .register_cluster(CLUSTER, REGION)
        .expect("the cluster name is one EKS accepts");
    for row in ROWS {
        guard
            .associate_pod_identity(CLUSTER, NAMESPACE, row.service_account, &row.role_arn())
            .unwrap_or_else(|refusal| {
                panic!("case {:?}: the association is registrable, got {refusal:?}", row.case)
            });
    }
}

/// Exchange a token [`CLUSTER`] issues for `row`'s pod, and answer the status, the body and the
/// credential the answer carried.
async fn exchanged(
    engine: &engine::InMemoryEngine,
    router: &MultiServiceRouter,
    account: &Presented,
    row: &Row,
) -> (u16, String, Option<Presented>) {
    let token = {
        let state = eks_auth_store::service_state(engine).expect("the EKS Auth store");
        let mut guard = state.lock();
        guard
            .cluster_mut(CLUSTER)
            .expect("the registered cluster")
            .issue_service_account_token(&eks_auth_store::ServiceAccountTokenRequest::for_pod(
                NAMESPACE,
                row.service_account,
                &row.pod(),
            ))
            .expect("the cluster issues a token for a service account it was asked about")
    };
    let built = http::Request::builder()
        .method("POST")
        .uri(format!(
            "https://eks-auth.{REGION}.amazonaws.com/clusters/{CLUSTER}/assume-role-for-pod-identity"
        ))
        .header("host", format!("eks-auth.{REGION}.amazonaws.com"))
        .header("content-type", "application/json")
        .body(
            serde_json::json!({ "token": token })
                .to_string()
                .into_bytes(),
        )
        .expect("a well-formed restJson1 request");
    let (status, body) = dispatched(router, built, "eks-auth", account).await;
    let document: serde_json::Value = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
    let credentials = &document["credentials"];
    let presented = match (
        credentials["accessKeyId"].as_str(),
        credentials["secretAccessKey"].as_str(),
        credentials["sessionToken"].as_str(),
    ) {
        (Some(access_key_id), Some(secret_access_key), Some(session_token)) => Some(Presented {
            access_key_id: access_key_id.to_string(),
            secret_access_key: secret_access_key.to_string(),
            session_token: Some(session_token.to_string()),
        }),
        _ => None,
    };
    (status, body, presented)
}

/// Present `credential` to `endpoint` and answer the status with the error class and sentence
/// the answer carried, or `None` for a body that is no error document.
async fn presented_to(
    router: &MultiServiceRouter,
    endpoint: Endpoint,
    credential: &Presented,
) -> (u16, Option<(String, String)>) {
    let built = http::Request::builder()
        .method("POST")
        .uri(format!("https://{}/", endpoint.host))
        .header("host", endpoint.host)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", endpoint.target)
        .body(b"{}".to_vec())
        .expect("a well-formed awsJson request");
    let (status, body) = dispatched(router, built, endpoint.signing_name, credential).await;
    (status, refusal(&body))
}

/// The error class and sentence an awsJson error document carries, with the namespace an SDK
/// drops dropped.
fn refusal(body: &str) -> Option<(String, String)> {
    let document: serde_json::Value = serde_json::from_str(body).ok()?;
    let class = document.get("__type")?.as_str()?;
    let class = class.split('#').next_back()?;
    let message = document
        .get("message")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    Some((class.to_string(), message.to_string()))
}

/// Insist that every endpoint RESOLVED `credential`: whatever it then answered, it did not
/// refuse the request as a credential that speaks for nobody.
async fn assert_resolves(router: &MultiServiceRouter, case: &str, credential: &Presented) {
    for endpoint in ENDPOINTS {
        let (status, refusal) = presented_to(router, endpoint, credential).await;
        assert_ne!(
            refusal.as_ref().map(|(class, _)| class.as_str()),
            Some(UNKNOWN_CREDENTIAL),
            "case {case:?}: {} must resolve the vended credential, got {status} {refusal:?}",
            endpoint.target
        );
    }
}

/// Insist that every endpoint refused `credential` as one that resolves to NO principal, in the
/// class and the fixed sentence that stage carries.
async fn assert_withdrawn(router: &MultiServiceRouter, case: &str, credential: &Presented) {
    for endpoint in ENDPOINTS {
        let (status, refusal) = presented_to(router, endpoint, credential).await;
        assert_eq!(
            refusal,
            Some((
                UNKNOWN_CREDENTIAL.to_string(),
                SECURITY_TOKEN_INVALID.to_string()
            )),
            "case {case:?}: {} must refuse the credential as one that resolves to nobody, got \
             {status} {refusal:?}",
            endpoint.target
        );
    }
}

/// THE RULE on the serving side: every association the cluster holds exchanges its token for a
/// credential the emulator RESOLVES — including an association naming a role the account's IAM
/// holds no record of, which is a session this emulator vends rather than refuses — and a
/// session of a role the account DOES hold carries that role's permissions.
#[tokio::test]
async fn every_vended_pod_identity_credential_resolves_to_its_role() {
    let (engine, router, account) = authenticating_emulator();
    for row in ROWS.iter().filter(|row| row.held_by_iam) {
        given_a_role(&router, &account, row.case, row.path, row.role_name).await;
    }
    given_the_cluster(&engine);

    for row in ROWS {
        let (status, body, credential) = exchanged(&engine, &router, &account, row).await;
        assert_eq!(
            status, 200,
            "case {:?}: expected the exchange to be served, got {status} {body}",
            row.case
        );
        let credential = credential.unwrap_or_else(|| {
            panic!(
                "case {:?}: a served exchange carries all three credential members, got {body}",
                row.case
            )
        });
        assert_resolves(&router, row.case, &credential).await;
        if row.held_by_iam {
            // The session speaks for the role, so the role's own allow-all document decides
            // what the pod may do: the call is served rather than denied.
            for endpoint in ENDPOINTS {
                let (status, refusal) = presented_to(&router, endpoint, &credential).await;
                assert_eq!(
                    (status, refusal.as_ref()),
                    (200, None),
                    "case {:?}: {} must serve a session of a role whose document allows every \
                     action",
                    row.case,
                    endpoint.target
                );
            }
        }
    }
}

/// THE RULE on the withdrawing side: the id the mint recorded is what the credential goes with.
/// A session minted from a role the account held is withdrawn when that role is deleted, and
/// stays withdrawn when a role is created again under the same name — a new id behind the same
/// ARN — while a fresh exchange against the recreated role is served again.
#[tokio::test]
async fn deleting_the_role_a_pod_identity_session_was_minted_from_withdraws_it() {
    let (engine, router, account) = authenticating_emulator();
    let row = ROWS
        .iter()
        .find(|row| row.held_by_iam)
        .expect("one row names a role the account holds");
    let first_role_id = given_a_role(&router, &account, row.case, row.path, row.role_name).await;
    given_the_cluster(&engine);

    let (status, body, credential) = exchanged(&engine, &router, &account, row).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected the exchange to be served, got {status} {body}",
        row.case
    );
    let credential = credential.unwrap_or_else(|| {
        panic!(
            "case {:?}: a served exchange carries all three credential members, got {body}",
            row.case
        )
    });
    assert_resolves(&router, "before the role is deleted", &credential).await;

    withdraw_the_role(&router, &account, row.case, row.role_name).await;
    assert_withdrawn(&router, "the role was deleted", &credential).await;

    let second_role_id = given_a_role(&router, &account, row.case, row.path, row.role_name).await;
    assert_ne!(
        second_role_id, first_role_id,
        "case {:?}: a role created again under the same name carries a new id, got \
         {second_role_id:?}",
        row.case
    );
    assert_withdrawn(
        &router,
        "the role was created again under the same name",
        &credential,
    )
    .await;

    // The association still names the ARN, so a new exchange mints a session of the role the
    // account holds NOW: what the deletion withdrew is the session, not the association.
    let (status, body, fresh) = exchanged(&engine, &router, &account, row).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected the exchange against the recreated role to be served, got {status} \
         {body}",
        row.case
    );
    let fresh = fresh.unwrap_or_else(|| {
        panic!(
            "case {:?}: a served exchange carries all three credential members, got {body}",
            row.case
        )
    });
    assert_resolves(&router, "a session of the recreated role", &fresh).await;
}

/// THE OTHER SIDE of the same rule: a session whose mint read no id — the account's IAM held no
/// record of the association's role — records no principal of the account, so a role appearing
/// at that ARN afterwards is not evidence that the pod's principal changed, and the credential
/// keeps resolving until it expires.
#[tokio::test]
async fn a_role_appearing_later_does_not_withdraw_a_session_minted_without_an_id() {
    let (engine, router, account) = authenticating_emulator();
    let row = ROWS
        .iter()
        .find(|row| !row.held_by_iam && row.partition == "aws" && row.path.is_empty())
        .expect("one row names a role at the root of this account that IAM does not hold");
    given_the_cluster(&engine);

    let (status, body, credential) = exchanged(&engine, &router, &account, row).await;
    assert_eq!(
        status, 200,
        "case {:?}: expected the exchange to be served, got {status} {body}",
        row.case
    );
    let credential = credential.unwrap_or_else(|| {
        panic!(
            "case {:?}: a served exchange carries all three credential members, got {body}",
            row.case
        )
    });
    assert_resolves(&router, "no record of the role anywhere", &credential).await;

    given_a_role(&router, &account, row.case, row.path, row.role_name).await;
    assert_resolves(&router, "a role created at that ARN afterwards", &credential).await;
}
