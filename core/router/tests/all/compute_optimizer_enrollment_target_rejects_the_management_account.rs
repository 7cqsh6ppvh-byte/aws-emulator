// SPDX-License-Identifier: CC0-1.0

//! The ORGANIZATION TARGET of Compute Optimizer Automation's organization enrollment
//! configurations, against the management account AWS Organizations records.
//!
//! RULE: a request whose `OrganizationTarget` names the organization's management account
//! is refused with the modelled 400 `InvalidParameterValueException` naming that target, on
//! EVERY operation that carries one — "The management account can't be specified as an
//! account target", and its `accountId` member adds "You can't specify the management
//! account" (`smithy_query(query="shape",shape="OrganizationTarget")`) — and the refusal
//! happens before anything is read or written, so it stores no configuration, removes none
//! and consumes no client token. The account this emulator serves is that management
//! account, which `CreateOrganization` makes the master account of the organization it
//! creates, so recording the organization does not change which target is refused; the
//! master account Organizations records is refused whichever account it names, and every
//! other target is served.
//!
//! Only a cross-service suite can pin the Organizations half of that: the master account is
//! a record the Organizations control plane owns
//! (`DescribeOrganization$Organization$MasterAccountId`), while the target validation and
//! the configuration store are Compute Optimizer Automation's. Both services are mounted on
//! ONE engine, exactly as `core/router/src/lib.rs` mounts them, and every assertion goes
//! over the wire each service publishes. The refusal with that control plane absent is the
//! Compute Optimizer Automation crate's own suite
//! (`management_account_enrollment_target`).
//!
//! The rows span what the rule generalises over: both operations that carry an
//! `OrganizationTarget` (the put and the delete), both union members (`accountId` and
//! `organizationalUnitId`), targets at every level of the hierarchy (the organization root,
//! an OU under it, an OU nested under that one, member accounts), both
//! `OrganizationRuleMode` values the put stores, a request with and without a client token,
//! and the organization absent and present.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region both control planes are addressed in. Organizations is global and the
/// configurations are organization-wide, so the Region selects nothing; one is needed
/// because the credential scope is what routes a request.
const REGION: &str = "us-east-1";

/// The `X-Amz-Target` prefix AWS Organizations routes on (that crate's `OPERATIONS.md`).
const ORGANIZATIONS_TARGET_PREFIX: &str = "AWSOrganizationsV20161128";

/// The `X-Amz-Target` prefix Compute Optimizer Automation routes on, and the signing name
/// its credential scope carries (that crate's `OPERATIONS.md`).
const AUTOMATION_TARGET_PREFIX: &str = "ComputeOptimizerAutomationService";
const AUTOMATION_SIGNING_NAME: &str = "aco-automation";

/// The one `OrganizationEnrollmentConfigurationType` the model declares
/// (`smithy_query(query="shape",shape="OrganizationEnrollmentConfigurationType")`), spelled
/// out here rather than imported so a wrong value in the implementation cannot make this
/// suite pass.
const CONFIGURATION_TYPE: &str = "OrganizationRuleMode";

/// The `OrganizationRuleMode` values, from
/// `smithy_query(query="shape",shape="OrganizationRuleMode")`.
const ANY_ALLOWED: &str = "AnyAllowed";
const NONE_ALLOWED: &str = "NoneAllowed";

/// The two operations whose input carries an `OrganizationTarget`
/// (`smithy_query(query="shape",shape="OrganizationTarget")` is reached from
/// `PutOrganizationEnrollmentConfiguration$target` and
/// `DeleteOrganizationEnrollmentConfiguration$target`, and from nothing else).
const PUT: &str = "PutOrganizationEnrollmentConfiguration";
const DELETE: &str = "DeleteOrganizationEnrollmentConfiguration";

/// The modelled client-input error both of those operations declare, at HTTP 400.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValueException";

/// What the emulator answered: the HTTP status and the parsed body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code, taken off `__type`, or the empty string on a success.
    fn error_code(&self) -> &str {
        let code = self.body["__type"].as_str().unwrap_or_default();
        code.rsplit('#').next().unwrap_or_default()
    }

    /// One string member of the body, or the empty string when it is absent.
    fn member(&self, name: &str) -> &str {
        self.body[name].as_str().unwrap_or_default()
    }
}

/// Compute Optimizer Automation and AWS Organizations on one engine.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    /// Both services mounted on one fresh engine, with the caller opted in to Compute
    /// Optimizer Automation — the one enrollment status under which that service performs
    /// an action — established over its own wire.
    async fn mounted() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These callers sign nothing, so they must not be refused for it; the credential
        // scope below is what routes each request and names its Region.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(
            service_com_amazonaws_organizations_awsorganizationsv20161128::EmulatedService::new(
                engine,
            ),
        );
        let emulator = Self { router };
        emulator
            .automation_ok(
                "UpdateEnrollmentConfiguration",
                &json!({"status": "Active"}),
                "opt-in",
            )
            .await;
        emulator
    }

    /// Dispatch `request` and read the answer off it.
    async fn dispatch(&self, called: &str, request: ::http::Request<Bytes>) -> Answer {
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                panic!(
                    "case {called:?}: the answer is not JSON ({error}): {:?}",
                    String::from_utf8_lossy(&bytes)
                )
            })
        };
        Answer { status, body }
    }

    /// One AWS Organizations `awsJson1_1` call, routed by its `X-Amz-Target`.
    async fn organizations(&self, operation: &str, body: &Value) -> Answer {
        let request = ::http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("organizations.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.1")
            .header(
                "x-amz-target",
                format!("{ORGANIZATIONS_TARGET_PREFIX}.{operation}"),
            )
            .header("authorization", credential_scope("organizations"))
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        self.dispatch(operation, request).await
    }

    /// One AWS Organizations call, required to succeed.
    async fn organizations_ok(&self, operation: &str, body: &Value, case: &str) -> Value {
        let answer = self.organizations(operation, body).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected {operation} to be served, got {} with {}",
            answer.status, answer.body
        );
        answer.body
    }

    /// One Compute Optimizer Automation `awsJson1_0` call, routed by its `X-Amz-Target`.
    async fn automation(&self, operation: &str, body: &Value) -> Answer {
        let request = ::http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("aco-automation.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.0")
            .header(
                "x-amz-target",
                format!("{AUTOMATION_TARGET_PREFIX}.{operation}"),
            )
            .header("authorization", credential_scope(AUTOMATION_SIGNING_NAME))
            .body(Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        self.dispatch(operation, request).await
    }

    /// One Compute Optimizer Automation call, required to succeed.
    async fn automation_ok(&self, operation: &str, body: &Value, case: &str) -> Value {
        let answer = self.automation(operation, body).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected {operation} to be served, got {} with {}",
            answer.status, answer.body
        );
        answer.body
    }

    /// The organization root's id, read off Organizations' own `ListRoots`.
    async fn root_id(&self, case: &str) -> String {
        let roots = self.organizations_ok("ListRoots", &json!({}), case).await;
        let id = roots["Roots"][0]["Id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            id.starts_with("r-"),
            "case {case:?}: expected a RootId matching ^r-[0-9a-z]{{4,32}}$, got {roots}"
        );
        id
    }

    /// The organization's management account id, read off Organizations' own
    /// `DescribeOrganization`.
    async fn management_account_id(&self, case: &str) -> String {
        let described = self
            .organizations_ok("DescribeOrganization", &json!({}), case)
            .await;
        let id = described["Organization"]["MasterAccountId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert_eq!(
            id.len(),
            12,
            "case {case:?}: expected the management account id, got {described}"
        );
        id
    }

    /// Create an OU named `name` under `parent_id` and answer its id.
    async fn create_organizational_unit(&self, parent_id: &str, name: &str) -> String {
        let created = self
            .organizations_ok(
                "CreateOrganizationalUnit",
                &json!({"ParentId": parent_id, "Name": name}),
                name,
            )
            .await;
        let id = created["OrganizationalUnit"]["Id"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            id.starts_with("ou-"),
            "case {name:?}: expected an OrganizationalUnitId, got {created}"
        );
        id
    }

    /// `PutOrganizationEnrollmentConfiguration` for `target`, storing `mode` on it.
    async fn put(&self, target: &Value, mode: &str) -> Answer {
        self.automation(
            PUT,
            &json!({"target": target.clone(), "organizationRuleMode": mode}),
        )
        .await
    }

    /// `DeleteOrganizationEnrollmentConfiguration` for `target`, removing the one
    /// configuration type the model declares, under `client_token` when one is given.
    async fn delete(&self, target: &Value, client_token: Option<&str>) -> Answer {
        let mut body = json!({
            "target": target.clone(),
            "configurationTypes": [CONFIGURATION_TYPE],
        });
        if let Some(token) = client_token {
            body["clientToken"] = json!(token);
        }
        self.automation(DELETE, &body).await
    }

    /// The target ids `ListOrganizationEnrollmentConfigurations` reports as STORED, in
    /// ascending order so no case depends on the store's iteration order.
    async fn stored_target_ids(&self, case: &str) -> Vec<String> {
        let listed = self
            .automation_ok(
                "ListOrganizationEnrollmentConfigurations",
                &json!({"maxResults": 1000}),
                case,
            )
            .await;
        let mut ids: Vec<String> = listed["organizationEnrollmentConfigurations"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|row| row["targetId"].as_str().unwrap_or_default().to_string())
            .collect();
        ids.sort();
        ids
    }
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` in [`REGION`]
/// — the signal the router resolves a request's service from. The signature is never
/// checked: this suite runs with request authentication off.
fn credential_scope(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0"
    )
}

/// The answer must be the modelled refusal of a target: HTTP 400,
/// `InvalidParameterValueException`, and a message naming the target the caller has to
/// replace.
fn assert_target_refused(answer: &Answer, target_id: &str, case: &str) {
    assert_eq!(
        (answer.status, answer.error_code()),
        (400, INVALID_PARAMETER_VALUE),
        "case {case:?}: expected the modelled 400 {INVALID_PARAMETER_VALUE}, got {} with {}",
        answer.status,
        answer.body
    );
    assert!(
        answer.member("message").contains(target_id),
        "case {case:?}: the refusal must name the target {target_id} it is about, got {:?}",
        answer.body["message"]
    );
}

/// The answer must be the served 200 the operation models.
fn assert_served(answer: &Answer, case: &str) {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected the call to be served, got {} with {}",
        answer.status, answer.body
    );
}

/// Every operation that carries an `OrganizationTarget` refuses the management account and
/// serves every other target, at every level of the hierarchy and through both union
/// members.
#[tokio::test]
async fn a_management_account_target_is_refused_by_every_operation_that_carries_one() {
    let emulator = Emulator::mounted().await;
    emulator
        .organizations_ok("CreateOrganization", &json!({}), "create")
        .await;
    let root = emulator.root_id("create").await;
    let outer = emulator.create_organizational_unit(&root, "Outer").await;
    let inner = emulator.create_organizational_unit(&outer, "Inner").await;
    let management = emulator.management_account_id("create").await;

    // The rows: the target, the id inside it, and whether the rule refuses it.
    let cases: Vec<(&str, Value, String, bool)> = vec![
        (
            "the management account",
            json!({"accountId": management.clone()}),
            management.clone(),
            true,
        ),
        (
            "a member account",
            json!({"accountId": "111111111111"}),
            "111111111111".to_string(),
            false,
        ),
        (
            "another member account",
            json!({"accountId": "222222222222"}),
            "222222222222".to_string(),
            false,
        ),
        (
            "the organization root",
            json!({"organizationalUnitId": root.clone()}),
            root.clone(),
            false,
        ),
        (
            "an OU under the root",
            json!({"organizationalUnitId": outer.clone()}),
            outer.clone(),
            false,
        ),
        (
            "an OU nested under that OU",
            json!({"organizationalUnitId": inner.clone()}),
            inner.clone(),
            false,
        ),
    ];

    for (index, (what, target, target_id, refused)) in cases.iter().enumerate() {
        // Both `OrganizationRuleMode` values are exercised across the rows: the mode is
        // not what the rule keys on.
        let mode = if index % 2 == 0 {
            ANY_ALLOWED
        } else {
            NONE_ALLOWED
        };
        let answers = [
            (PUT, emulator.put(target, mode).await),
            (DELETE, emulator.delete(target, None).await),
        ];
        for (operation, answer) in &answers {
            let case = format!("{operation} for {what}");
            if *refused {
                assert_target_refused(answer, target_id, &case);
            } else {
                assert_served(answer, &case);
            }
        }
    }

    // Nothing the refused calls named was stored, and nothing they named was removed: the
    // store holds exactly the targets the SERVED puts named, less the ones their deletes
    // removed — which is all of them.
    assert!(
        emulator
            .stored_target_ids("after-the-rows")
            .await
            .is_empty(),
        "case \"after-the-rows\": every served put was followed by its delete, and the \
         refused put stored nothing"
    );
}

/// The refusal comes BEFORE the client-token ledger and before the store: the token the
/// refused delete carried is still unused afterwards, and the configuration it did not
/// name is still stored.
#[tokio::test]
async fn a_refused_delete_consumes_no_client_token_and_removes_no_configuration() {
    let emulator = Emulator::mounted().await;
    emulator
        .organizations_ok("CreateOrganization", &json!({}), "create")
        .await;
    let root = emulator.root_id("create").await;
    let management = emulator.management_account_id("create").await;
    let token = "shared-client-token";

    let stored = emulator
        .put(&json!({"organizationalUnitId": root.clone()}), ANY_ALLOWED)
        .await;
    assert_served(&stored, "put-on-the-root");

    let refused = emulator
        .delete(&json!({"accountId": management.clone()}), Some(token))
        .await;
    assert_target_refused(&refused, &management, "delete-for-the-management-account");
    assert_eq!(
        emulator.stored_target_ids("after-the-refusal").await,
        vec![root.clone()],
        "case \"after-the-refusal\": a refused delete removes no configuration"
    );

    // The SAME client token, now on a delete with different parameters: were the refusal
    // to have recorded the token, this would come back as the modelled 409
    // `IdempotentParameterMismatchException` instead of being served.
    let served = emulator
        .delete(&json!({"organizationalUnitId": root.clone()}), Some(token))
        .await;
    assert_served(&served, "the-token-is-still-free");
    assert!(
        emulator
            .stored_target_ids("after-the-served-delete")
            .await
            .is_empty(),
        "case \"after-the-served-delete\": the delete the token did serve removed the \
         root's configuration"
    );
}

/// The account this emulator serves is the organization's management account whether or not
/// Organizations records the organization yet: both operations refuse that target before the
/// organization exists and after it does, while another account's is served either way.
///
/// Every operation of Compute Optimizer Automation is served as that account's own
/// management-account call — none of them refuses a caller for not being the management
/// account — and `CreateOrganization` makes exactly that account the master account of the
/// organization it creates, which is read back off Organizations here rather than assumed.
#[tokio::test]
async fn the_account_this_emulator_serves_is_the_management_account_before_the_organization_exists()
{
    let emulator = Emulator::mounted().await;
    let account = engine::emulator_account_id().to_string();
    let target = json!({"accountId": account.clone()});
    // An `AccountId` (`^[0-9]{12}$`) that is not the account the emulator serves, so no
    // record anywhere makes it a management account.
    let other = "111111111111";

    assert_target_refused(
        &emulator.delete(&target, Some("before-the-organization")).await,
        &account,
        "delete-before-the-organization",
    );
    assert_target_refused(
        &emulator.put(&target, NONE_ALLOWED).await,
        &account,
        "put-before-the-organization",
    );
    assert!(
        emulator
            .stored_target_ids("before-the-organization")
            .await
            .is_empty(),
        "case \"before-the-organization\": the refused put stored no configuration"
    );

    // Another account is no organization's management account, so the same request naming
    // it is served and its configuration is stored.
    assert_served(
        &emulator.put(&json!({"accountId": other}), ANY_ALLOWED).await,
        "put-for-another-account",
    );
    assert_eq!(
        emulator.stored_target_ids("put-for-another-account").await,
        vec![other.to_string()],
        "case \"put-for-another-account\": the served put stored the configuration"
    );

    emulator
        .organizations_ok("CreateOrganization", &json!({}), "create")
        .await;
    assert_eq!(
        emulator.management_account_id("create").await,
        account,
        "case \"create\": the account that creates the organization is its management \
         account"
    );

    // Recording the organization changes nothing: the same target is still refused, and the
    // configuration stored earlier survives the refused delete.
    assert_target_refused(
        &emulator.put(&target, ANY_ALLOWED).await,
        &account,
        "put-after-the-organization",
    );
    assert_target_refused(
        &emulator.delete(&target, Some("after-the-organization")).await,
        &account,
        "delete-after-the-organization",
    );
    assert_eq!(
        emulator.stored_target_ids("after-the-organization").await,
        vec![other.to_string()],
        "case \"after-the-organization\": the refused delete removed nothing and the \
         refused put stored nothing"
    );
}
