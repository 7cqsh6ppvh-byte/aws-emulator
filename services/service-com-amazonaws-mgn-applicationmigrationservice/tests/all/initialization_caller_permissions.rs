// SPDX-License-Identifier: CC0-1.0

//! WHOSE permissions decide what an account initialization establishes, end to end over
//! HTTP with the IAM service that owns those resources mounted beside this one.
//!
//! THE RULE UNDER TEST: the resources an initialization brings into the account — this
//! service's service-linked role, and the instance profiles its replication and conversion
//! servers run under — are created in the account's IAM FOR the caller, so IAM decides each
//! of those creates against the identity-based policies in force on the principal the
//! request signed with, exactly as it would decide the same create made directly. A
//! principal whose policies do not allow one of them establishes nothing through this
//! operation either: the initialization concludes with the modelled `ValidationException`
//! whose sentence names which kinds of resource could not be created, records nothing, and
//! leaves the account's gated operations refused. A create the policies DO allow is made,
//! and a resource the account already holds needs no permission at all, there being nothing
//! left to create.
//!
//! The rows differ along what the rule generalises over: WHICH of the IAM writes the
//! caller's documents cover (all of them, none of them, the service-linked role alone, the
//! three profile writes alone, everything but the binding), the FORM of the grant (the
//! whole IAM namespace, named actions, an action scoped to exactly the role addressed, the
//! same action scoped to another service's role, an explicit deny beside an allow) and the
//! PRINCIPAL form (an IAM user's long-term key, and the account's own published credential,
//! which holds no identity-based policies at all). Every row asserts the answer, the
//! resources IAM reports afterwards, and whether the account ended up initialized.
//!
//! The user, its access key and its policy document are written through IAM's OWN awsQuery
//! operations on the SAME shared engine (`iam:CreateUser`, `iam:CreateAccessKey`,
//! `iam:PutUserPolicy`), so the documents under test are the ones a client wrote and the
//! principal the decision is taken for is the one IAM minted the signing key for.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam;
use service_com_amazonaws_mgn_applicationmigrationservice::state::{
    self as mgn, SERVER_INSTANCE_PROFILES, SERVICE_PRINCIPAL,
};
use service_com_amazonaws_mgn_applicationmigrationservice::{
    ComAmazonawsMgnApplicationmigrationserviceState as MgnState, EmulatedService,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::account_initialization::{elements, form_encode};
use crate::application_lifecycle::{error_code, REGION};

/// IAM's awsQuery API version, which every fixture call names (`iam:Version`).
const IAM_VERSION: &str = "2010-05-08";

/// The access key id the FIXTURE calls sign with: a key neither STS nor IAM holds a record
/// for, which is the position the account's own published credential is in.
const ACCOUNT_KEY_ID: &str = "AKIAEXAMPLEEXAMPLE";

/// The IAM user the restricted rows drive their initialization as, and the name its inline
/// policy is written under. One name is enough: every row runs against an engine of its own.
const USER_NAME: &str = "migration-operator";
const POLICY_NAME: &str = "inline";

/// The modelled error an initialization that could not establish what it needs is answered
/// with, and the status the model states for it
/// (`smithy_query(query="shape",shape="ValidationException")`: `errorKind` client,
/// `httpError` 400).
const VALIDATION: &str = "ValidationException";
const VALIDATION_STATUS: u16 = 400;

/// The `ValidationExceptionReason` such a failure carries. Source:
/// `smithy_query(query="shape",shape="ValidationExceptionReason")`, whose declared values
/// are `unknownOperation`, `cannotParse`, `fieldValidationFailed` and this one — the value
/// for a failure that is about neither the operation, nor parsing, nor a field.
const REASON_OTHER: &str = "other";

/// The status the model states for this operation's success
/// (`smithy_query(query="operation",operation="InitializeService")`: `http` code 204).
const NO_CONTENT_STATUS: u16 = 204;

/// The account gate every other operation answers while the account is not initialized.
const UNINITIALIZED: &str = "UninitializedAccountException";

/// One answer, as the wire carries it.
#[derive(Debug)]
struct Answer {
    status: u16,
    error_type: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    /// The body as JSON (`Value::Null` for an empty one).
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|error| panic!("the answer's body is not JSON ({error}): {:?}", self.text()))
    }

    /// The body as text, for a message naming what actually arrived.
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }
}

/// This service mounted beside IAM — which holds the user, its access key and its policy
/// document, and owns the resources an initialization establishes — and STS, where the
/// assembled emulator resolves a request's access key id first, all over ONE shared engine.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Nothing is signed here: the `Authorization` header carries only the credential
        // scope, which is where a service reads the caller's access key id from.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        Self { router, engine }
    }

    /// One call to this service at `path`, signed with `access_key_id` — what names the
    /// principal the request speaks for.
    async fn call_as(&self, access_key_id: &str, path: &str, body: &Value) -> Answer {
        let payload = serde_json::to_vec(body).expect("the request body serializes");
        let request = ::http::Request::builder()
            .method("POST")
            .uri(format!("https://mgn.{REGION}.amazonaws.com{path}"))
            .header("host", format!("mgn.{REGION}.amazonaws.com"))
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential={access_key_id}/20260101/{REGION}/mgn/aws4_request, \
                     SignedHeaders=host, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(ToString::to_string);
        Answer {
            status,
            error_type,
            body: response.into_body().to_vec(),
        }
    }

    /// `InitializeService` as `access_key_id`.
    async fn initialize_as(&self, access_key_id: &str) -> Answer {
        self.call_as(access_key_id, "/InitializeService", &json!({}))
            .await
    }

    /// One awsQuery call to IAM, answered with the HTTP status and the XML body. Signed with
    /// the account's own credential — the caller that may administer its own identities.
    async fn iam(&self, action: &str, params: &[(&str, &str)]) -> (u16, String) {
        let mut body = format!("Action={action}&Version={IAM_VERSION}");
        for (name, value) in params {
            body.push('&');
            body.push_str(&form_encode(name));
            body.push('=');
            body.push_str(&form_encode(value));
        }
        let request = ::http::Request::builder()
            .method("POST")
            .uri("https://iam.amazonaws.com/")
            .header("host", "iam.amazonaws.com")
            .header("content-type", "application/x-www-form-urlencoded")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential={ACCOUNT_KEY_ID}/20260101/{REGION}/iam/aws4_request, \
                     SignedHeaders=host, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(body))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let body = String::from_utf8(response.body().to_vec()).expect("a UTF-8 response body");
        (status, body)
    }

    /// Create the IAM user, mint it a long-term access key and write `document` on it as its
    /// inline policy, all through IAM's own operations. Answers the access key id to sign
    /// this service's calls with.
    async fn given_user_allowed(&self, case: &str, document: &Value) -> String {
        let (status, created) = self.iam("CreateUser", &[("UserName", USER_NAME)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the fixture CreateUser must succeed, got {status}: {created}"
        );
        let (status, key) = self.iam("CreateAccessKey", &[("UserName", USER_NAME)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the fixture CreateAccessKey must succeed, got {status}: {key}"
        );
        let access_key_id = elements(&key, "AccessKeyId")
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("case {case:?}: CreateAccessKey answers an id, got {key}"));
        let (status, put) = self
            .iam(
                "PutUserPolicy",
                &[
                    ("UserName", USER_NAME),
                    ("PolicyName", POLICY_NAME),
                    ("PolicyDocument", &document.to_string()),
                ],
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the fixture PutUserPolicy must succeed, got {status}: {put}"
        );
        access_key_id
    }

    /// The roles IAM reports under the path it files this service's service-linked role
    /// under, by ARN.
    async fn service_linked_roles(&self) -> Vec<String> {
        let path = iam::service_linked_role_path(SERVICE_PRINCIPAL);
        let (status, body) = self.iam("ListRoles", &[("PathPrefix", &path)]).await;
        assert_eq!(
            status, 200,
            "ListRoles under {path:?} expected 200, got {status} with {body}"
        );
        elements(&body, "Arn")
    }

    /// The roles IAM reports the instance profile `name` as holding, by name — empty when it
    /// holds none, and `None` when IAM holds no such profile.
    async fn instance_profile_roles(&self, name: &str) -> Option<Vec<String>> {
        let (status, body) = self
            .iam("GetInstanceProfile", &[("InstanceProfileName", name)])
            .await;
        if status == 404 {
            return None;
        }
        assert_eq!(
            status, 200,
            "GetInstanceProfile {name:?} expected 200 or 404, got {status} with {body}"
        );
        Some(elements(&body, "RoleName"))
    }

    /// This service's own store, for withdrawing the served account's initialization.
    fn store(&self) -> engine::ServiceState<MgnState> {
        mgn::service_state(&*self.engine).expect("this service has a store in this engine")
    }

    /// Take the emulator account's initialization back out of this service's store, so the
    /// attempt under test is a FIRST initialization — through the one seam this test target
    /// holds for it ([`crate::application_lifecycle::withdraw_initialization`]).
    fn withdraw_initialization(&self) {
        crate::application_lifecycle::withdraw_initialization(&self.store());
    }

    /// Whether the account the requests act on is initialized, as the account gate answers
    /// it: a gated operation serves an initialized account and refuses an uninitialized one.
    async fn account_is_initialized(&self, case: &str, name: &str) -> bool {
        let answer = self
            .call_as(ACCOUNT_KEY_ID, "/CreateApplication", &json!({"name": name}))
            .await;
        match answer.status {
            201 => true,
            VALIDATION_STATUS if error_code(&answer.json()) == UNINITIALIZED => false,
            _ => panic!(
                "case {case:?}: the account gate answers a create or its refusal, got {} with \
                 {:?}",
                answer.status,
                answer.text()
            ),
        }
    }
}

/// A one-statement identity-based policy document: `effect` on `action` over `resource`.
fn statement(effect: &str, action: Value, resource: Value) -> Value {
    json!({"Effect": effect, "Action": action, "Resource": resource})
}

/// A policy document carrying `statements`, in the policy language's own version.
fn document(statements: Vec<Value>) -> Value {
    json!({"Version": "2012-10-17", "Statement": statements})
}

/// Every operation of THIS service allowed, over every resource: what each row grants
/// beside the IAM writes under test, so no row is refused on this service's own action.
fn this_service_allowed() -> Value {
    statement("Allow", json!("mgn:*"), json!("*"))
}

/// The ARN of the service-linked role an initialization of THIS service establishes: the
/// role IAM files for this service's principal — under the path IAM reserves for a
/// service-linked role, with the name IAM publishes for that principal
/// (`iam::service_linked_role_path`, `iam::published_service_linked_role_name`).
fn service_linked_role_arn(service_principal: &str) -> String {
    let path = iam::service_linked_role_path(service_principal);
    let name = iam::published_service_linked_role_name(service_principal)
        .unwrap_or_else(|| panic!("IAM publishes a role name for {service_principal:?}"));
    iam::role_arn(&path, name)
}

/// What the rows expect of one initialization: the answer, and which kinds of resource IAM
/// must report afterwards.
#[derive(Debug)]
struct Expected {
    /// The sentence the modelled refusal carries, or `None` for the success.
    message: Option<&'static str>,
    /// Whether IAM must report the account's service-linked role.
    service_linked_role: bool,
    /// Whether IAM must report each server instance profile holding its role.
    instance_profiles: bool,
}

/// One row: the case, the policy document in force on the caller (`None` for the account's
/// own published credential, which holds none) and what the initialization must answer.
struct Row {
    case: &'static str,
    policy: Option<Value>,
    expected: Expected,
}

/// The rows: which IAM writes the caller may make, in every form of grant.
fn rows() -> Vec<Row> {
    let slr_of_this_service = service_linked_role_arn(SERVICE_PRINCIPAL);
    // Another AWS service's service-linked role, which IAM files under ITS principal's
    // path: a grant scoped to it says nothing about the role this service needs.
    let slr_of_another_service = service_linked_role_arn("ecs.amazonaws.com");
    let profile_writes = json!([
        "iam:CreateRole",
        "iam:CreateInstanceProfile",
        "iam:AddRoleToInstanceProfile",
    ]);
    vec![
        Row {
            case: "a caller allowed every IAM write",
            policy: Some(document(vec![
                this_service_allowed(),
                statement("Allow", json!("iam:*"), json!("*")),
            ])),
            expected: Expected {
                message: None,
                service_linked_role: true,
                instance_profiles: true,
            },
        },
        Row {
            case: "a caller allowed nothing of IAM",
            policy: Some(document(vec![this_service_allowed()])),
            expected: Expected {
                message: Some("Failed to create SLR or instance profiles"),
                service_linked_role: false,
                instance_profiles: false,
            },
        },
        Row {
            case: "a caller allowed the service-linked role create alone",
            policy: Some(document(vec![
                this_service_allowed(),
                statement("Allow", json!("iam:CreateServiceLinkedRole"), json!("*")),
            ])),
            expected: Expected {
                message: Some("Failed to create instance profiles"),
                service_linked_role: true,
                instance_profiles: false,
            },
        },
        Row {
            case: "a caller allowed the profile writes alone",
            policy: Some(document(vec![
                this_service_allowed(),
                statement("Allow", profile_writes.clone(), json!("*")),
            ])),
            expected: Expected {
                message: Some("Failed to create SLR"),
                service_linked_role: false,
                instance_profiles: true,
            },
        },
        Row {
            case: "a caller allowed every IAM write but the binding",
            policy: Some(document(vec![
                this_service_allowed(),
                statement("Allow", json!("iam:*"), json!("*")),
                statement("Deny", json!("iam:AddRoleToInstanceProfile"), json!("*")),
            ])),
            expected: Expected {
                message: Some("Failed to create instance profiles"),
                service_linked_role: true,
                instance_profiles: false,
            },
        },
        Row {
            case: "a caller allowed that create on exactly this service's role",
            policy: Some(document(vec![
                this_service_allowed(),
                statement(
                    "Allow",
                    json!("iam:CreateServiceLinkedRole"),
                    json!(slr_of_this_service),
                ),
            ])),
            expected: Expected {
                message: Some("Failed to create instance profiles"),
                service_linked_role: true,
                instance_profiles: false,
            },
        },
        Row {
            case: "a caller allowed that create on another service's role only",
            policy: Some(document(vec![
                this_service_allowed(),
                statement(
                    "Allow",
                    json!("iam:CreateServiceLinkedRole"),
                    json!(slr_of_another_service),
                ),
                statement("Allow", profile_writes, json!("*")),
            ])),
            expected: Expected {
                message: Some("Failed to create SLR"),
                service_linked_role: false,
                instance_profiles: true,
            },
        },
        Row {
            case: "the account's own published credential",
            policy: None,
            expected: Expected {
                message: None,
                service_linked_role: true,
                instance_profiles: true,
            },
        },
    ]
}

/// RULE: an initialization establishes exactly the IAM resources the CALLER's policies let
/// it create, and concludes with the modelled refusal naming the kinds it could not.
#[tokio::test]
async fn an_initialization_establishes_what_the_callers_policies_allow() {
    for Row {
        case,
        policy,
        expected,
    } in rows()
    {
        let emulator = Emulator::new();
        // A FIRST initialization of an account nothing has initialized yet: the account this
        // emulator serves is initialized from the moment its store exists.
        emulator.withdraw_initialization();
        let access_key_id = match &policy {
            Some(policy) => emulator.given_user_allowed(case, policy).await,
            None => ACCOUNT_KEY_ID.to_string(),
        };

        let answer = emulator.initialize_as(&access_key_id).await;
        match expected.message {
            None => {
                assert_eq!(
                    answer.status, NO_CONTENT_STATUS,
                    "case {case:?}: expected {NO_CONTENT_STATUS}, got {} with {:?}",
                    answer.status,
                    answer.text()
                );
                assert!(
                    answer.body.is_empty(),
                    "case {case:?}: the modelled success carries no body, got {:?}",
                    answer.text()
                );
            }
            Some(message) => {
                let body = answer.json();
                assert_eq!(
                    answer.status, VALIDATION_STATUS,
                    "case {case:?}: expected {VALIDATION_STATUS}, got {} with {:?}",
                    answer.status,
                    answer.text()
                );
                assert_eq!(
                    answer.error_type.as_deref(),
                    Some(VALIDATION),
                    "case {case:?}: expected x-amzn-errortype {VALIDATION}, got {:?}",
                    answer.error_type
                );
                assert_eq!(
                    error_code(&body),
                    VALIDATION,
                    "case {case:?}: expected __type {VALIDATION}, got {body:?}"
                );
                assert_eq!(
                    body["message"].as_str(),
                    Some(message),
                    "case {case:?}: expected message {message:?}, got {:?}",
                    body["message"]
                );
                assert_eq!(
                    body["reason"].as_str(),
                    Some(REASON_OTHER),
                    "case {case:?}: expected reason {REASON_OTHER:?}, got {:?}",
                    body["reason"]
                );
            }
        }

        // What the attempt established is IAM's own record, read back through IAM's API.
        let roles = emulator.service_linked_roles().await;
        assert_eq!(
            !roles.is_empty(),
            expected.service_linked_role,
            "case {case:?}: expected the service-linked role established = {}, got {roles:?}",
            expected.service_linked_role
        );
        for name in SERVER_INSTANCE_PROFILES {
            let held = emulator.instance_profile_roles(name).await;
            let established = held
                .as_deref()
                .is_some_and(|held| held.contains(&(*name).to_string()));
            assert_eq!(
                established, expected.instance_profiles,
                "case {case:?}: expected instance profile {name:?} holding its role = {}, got \
                 {held:?}",
                expected.instance_profiles
            );
        }

        // A refused initialization records nothing, so the account's gated operations stay
        // refused; the success onboards it.
        let initialized = emulator
            .account_is_initialized(case, "after-the-initialization")
            .await;
        assert_eq!(
            initialized,
            expected.message.is_none(),
            "case {case:?}: expected the account initialized = {}, got {initialized}",
            expected.message.is_none()
        );
    }
}

/// RULE: a resource the account ALREADY holds needs no permission, there being nothing left
/// to create — so the caller whose policies allow no IAM write of its own still initializes
/// an account whose resources an earlier call established.
#[tokio::test]
async fn an_initialization_needs_no_permission_for_what_the_account_already_holds() {
    let emulator = Emulator::new();
    emulator.withdraw_initialization();

    // An earlier initialization, by a caller IAM allows everything.
    let established = emulator.initialize_as(ACCOUNT_KEY_ID).await;
    assert_eq!(
        established.status,
        NO_CONTENT_STATUS,
        "the first initialization expected {NO_CONTENT_STATUS}, got {} with {:?}",
        established.status,
        established.text()
    );
    emulator.withdraw_initialization();

    let case = "a caller allowed nothing of IAM, on an account that holds the resources";
    let access_key_id = emulator
        .given_user_allowed(case, &document(vec![this_service_allowed()]))
        .await;
    let answer = emulator.initialize_as(&access_key_id).await;
    assert_eq!(
        answer.status,
        NO_CONTENT_STATUS,
        "case {case:?}: expected {NO_CONTENT_STATUS}, got {} with {:?}",
        answer.status,
        answer.text()
    );
    assert!(
        emulator.account_is_initialized(case, "already-held").await,
        "case {case:?}: the account must end up initialized"
    );
}
