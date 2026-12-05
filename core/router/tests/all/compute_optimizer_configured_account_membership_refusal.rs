// SPDX-License-Identifier: CC0-1.0

//! Compute Optimizer Automation's MEMBERSHIP operations against a configuration an
//! account INHERITS from the organization hierarchy AWS Organizations owns.
//!
//! RULE: `AssociateAccounts` and `DisassociateAccounts` refuse a request that names an
//! account an organization enrollment configuration applies to — "Requests that include an
//! account to which an organization enrollment configuration applies are rejected"
//! (`smithy_query(query="doc",shape="AssociateAccounts")` and the same sentence on
//! `DisassociateAccounts`) — and a configuration applies to an account whether it sits on
//! the account itself or is inherited from the organizational unit (OU) or the organization
//! root above it, whichever rule mode it names.
//!
//! Only a cross-service suite can pin the INHERITED half: the organization root, the OUs
//! under it and the node each account sits under are records the Organizations control
//! plane owns, so a configuration is inherited only through that service's store. Both
//! services are mounted on ONE engine, exactly as `core/router/src/lib.rs` mounts them, and
//! every call goes over the wire each service publishes (`awsJson1_1` with an `X-Amz-Target`
//! for Organizations, `awsJson1_0` with one for Compute Optimizer Automation).
//!
//! The rows span what the rule generalises over: both membership operations, both
//! `OrganizationRuleMode` values, a configuration on the root above the account and one on
//! an OU the account does not sit under, an account the organization holds and one it has no
//! record of, the organization's management account — the one account no configuration
//! applies to — and the life cycle put → refused → delete → served.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations_state;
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

/// The two operations the rejection is documented on (`smithy_query(query="digest")`).
const MEMBERSHIP_OPERATIONS: [&str; 2] = ["AssociateAccounts", "DisassociateAccounts"];

/// The `OrganizationRuleMode` values, from
/// `smithy_query(query="shape",shape="OrganizationRuleMode")` — a configuration APPLIES
/// whichever of them it names.
const RULE_MODES: [&str; 2] = ["AnyAllowed", "NoneAllowed"];

/// The one `OrganizationEnrollmentConfigurationType` the model declares
/// (`smithy_query(query="shape",shape="OrganizationEnrollmentConfigurationType")`), spelled
/// out here rather than imported so a wrong value in the implementation cannot make this
/// suite pass.
const CONFIGURATION_TYPE: &str = "OrganizationRuleMode";

/// An account id in the modelled `AccountId` form (`^[0-9]{12}$`) this organization holds no
/// record of, so nothing above it can hand it a configuration.
const OUTSIDE_ACCOUNT: &str = "444444444444";

/// A MEMBER account id in the same form, which the organization places under the node each
/// case configures. A member account is what inherits a configuration: the management
/// account does not, one "can't be created for the management account" and one on a parent
/// does not reach it through the hierarchy.
const MEMBER_ACCOUNT: &str = "111111111111";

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

    /// The `message` an error body carries.
    fn message(&self) -> &str {
        self.body["message"]
            .as_str()
            .or_else(|| self.body["Message"].as_str())
            .unwrap_or_default()
    }

    /// The `accountIds` a membership response reports.
    fn reported_account_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.body["accountIds"]
            .as_array()
            .map(|ids| {
                ids.iter()
                    .map(|id| id.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        ids.sort();
        ids
    }
}

/// Compute Optimizer Automation and AWS Organizations on one engine.
struct Emulator {
    router: MultiServiceRouter,
    /// The engine both services are mounted on, for the one PRECONDITION this suite
    /// cannot establish over the wire ([`Emulator::record_member_account`]).
    engine: Arc<engine::InMemoryEngine>,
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
                Arc::clone(&engine),
            ),
        );
        let emulator = Self { router, engine };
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
    /// `DescribeOrganization` — the one account this organization places under its root.
    async fn management_account_id(&self, case: &str) -> String {
        let described = self
            .organizations_ok("DescribeOrganization", &json!({}), case)
            .await;
        let id = described["Organization"]["MasterAccountId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            id.len() == 12,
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

    /// Store `mode` on the OU or root `target_id`.
    async fn put_on_node(&self, target_id: &str, mode: &str, case: &str) {
        self.automation_ok(
            "PutOrganizationEnrollmentConfiguration",
            &json!({
                "target": {"organizationalUnitId": target_id},
                "organizationRuleMode": mode,
            }),
            case,
        )
        .await;
    }

    /// Remove the configuration from the OU or root `target_id`.
    async fn delete_on_node(&self, target_id: &str, case: &str) {
        self.automation_ok(
            "DeleteOrganizationEnrollmentConfiguration",
            &json!({
                "target": {"organizationalUnitId": target_id},
                "configurationTypes": [CONFIGURATION_TYPE],
            }),
            case,
        )
        .await;
    }

    /// Record `account_id` as a member account the organization places under `parent_id`.
    ///
    /// A test PRECONDITION, written where the Organizations control plane writes it: the
    /// operations that put an account under a node (`CreateAccount`, `MoveAccount`,
    /// `InviteAccountToOrganization`) are not implemented yet, and the only account
    /// `CreateOrganization` places in the hierarchy over the wire is the MANAGEMENT account,
    /// which is exactly the account the rule under test does not reach. Everything the rule
    /// is asserted on still goes over each service's own wire.
    fn record_member_account(&self, parent_id: &str, account_id: &str) {
        let organizations = organizations_state::service_state(&*self.engine)
            .expect("the engine bears the Organizations store");
        let mut guard = organizations.lock();
        let organization_id = guard
            .organization
            .as_ref()
            .expect("the organization has been created")
            .id
            .clone();
        guard.accounts.insert(
            account_id.to_string(),
            organizations_state::AccountRecord {
                arn: engine::emulator_arn(
                    organizations_state::ARN_SERVICE,
                    organizations_state::ARN_REGION,
                    &format!("account/{organization_id}/{account_id}"),
                ),
                id: account_id.to_string(),
                email: format!("{account_id}@example.com"),
                name: format!("member-{account_id}"),
                status: organizations_state::ACCOUNT_STATUS_ACTIVE.to_string(),
                joined_method: organizations_state::ACCOUNT_JOINED_METHOD_CREATED.to_string(),
                joined_timestamp: ::aws_smithy_types::DateTime::from(
                    ::std::time::SystemTime::now(),
                ),
            },
        );
        guard
            .children
            .entry(parent_id.to_string())
            .or_default()
            .push(organizations_state::ChildRef {
                id: account_id.to_string(),
                child_type: organizations_state::CHILD_TYPE_ACCOUNT.to_string(),
            });
    }

    /// Associate `account_ids`, which is how a case reaches the state a disassociation acts
    /// on. Done before any configuration is stored, the only order in which an association
    /// can be recorded at all.
    async fn associate(&self, account_ids: &[&str], case: &str) {
        self.automation_ok(
            "AssociateAccounts",
            &json!({"accountIds": account_ids}),
            case,
        )
        .await;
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

/// A configuration on the organization root is INHERITED by the member account beneath it,
/// so a membership request naming that account is refused with
/// `InvalidParameterValueException` (400) naming it — whichever membership operation it is
/// and whichever rule mode the configuration carries — while an account this organization
/// holds no record of inherits nothing and is acted on, and so is the management account,
/// which no organization enrollment configuration applies to. Once the configuration is
/// deleted, nothing applies to the member account any more and the same request is served.
#[tokio::test]
async fn an_inherited_configuration_refuses_a_membership_request_for_the_account_beneath_it() {
    for operation in MEMBERSHIP_OPERATIONS {
        for mode in RULE_MODES {
            let case = format!("{operation}/{mode}/inherited-from-the-root");
            let emulator = Emulator::mounted().await;
            emulator
                .organizations_ok("CreateOrganization", &json!({"FeatureSet": "ALL"}), &case)
                .await;
            let root = emulator.root_id(&case).await;
            let management = emulator.management_account_id(&case).await;
            let account = MEMBER_ACCOUNT.to_string();
            emulator.record_member_account(&root, &account);

            if operation == "DisassociateAccounts" {
                emulator
                    .associate(&[account.as_str(), OUTSIDE_ACCOUNT], &case)
                    .await;
            }
            emulator.put_on_node(&root, mode, &case).await;

            let refused = emulator
                .automation(operation, &json!({"accountIds": [account.clone()]}))
                .await;
            assert_eq!(
                refused.status, 400,
                "case {case:?}: a configuration above the account applies to it, so the request \
                 is refused, got {} with {}",
                refused.status, refused.body
            );
            assert_eq!(
                refused.error_code(),
                "InvalidParameterValueException",
                "case {case:?}: expected the service's client-input error, got {}",
                refused.body
            );
            assert!(
                refused.message().contains(&account),
                "case {case:?}: the refusal must name the account it is about, got {:?}",
                refused.message()
            );

            // An account the organization has no record of sits under no node, so no
            // configuration reaches it.
            let served = emulator
                .automation(operation, &json!({"accountIds": [OUTSIDE_ACCOUNT]}))
                .await;
            assert_eq!(
                served.status, 200,
                "case {case:?}: an account outside this organization inherits nothing, got {} \
                 with {}",
                served.status, served.body
            );
            assert_eq!(
                served.reported_account_ids(),
                vec![OUTSIDE_ACCOUNT.to_string()],
                "case {case:?}: the account outside the organization must be reported, got {}",
                served.body
            );

            // The management account sits under the same root, and no organization
            // enrollment configuration applies to it — one "can't be created for the
            // management account", and one on a parent does not reach it through the
            // hierarchy — so the same request for that account is served.
            let served_management = emulator
                .automation(operation, &json!({"accountIds": [management.clone()]}))
                .await;
            assert_eq!(
                served_management.status, 200,
                "case {case:?}: no configuration applies to the management account, got {} with \
                 {}",
                served_management.status, served_management.body
            );
            assert_eq!(
                served_management.reported_account_ids(),
                vec![management.clone()],
                "case {case:?}: the management account must be reported acted on, got {}",
                served_management.body
            );

            // Judged per call: with the configuration gone the account is acted on.
            emulator.delete_on_node(&root, &case).await;
            if operation == "DisassociateAccounts" {
                emulator.associate(&[account.as_str()], &case).await;
            }
            let after = emulator
                .automation(operation, &json!({"accountIds": [account.clone()]}))
                .await;
            assert_eq!(
                after.status, 200,
                "case {case:?}: nothing applies to the account once the configuration is \
                 deleted, got {} with {}",
                after.status, after.body
            );
            assert_eq!(
                after.reported_account_ids(),
                vec![account.clone()],
                "case {case:?}: the account must be reported acted on, got {}",
                after.body
            );
        }
    }
}

/// A configuration on an OU the account does not sit under applies to nothing it names, so
/// a membership request for an account outside that OU is served — the refusal follows the
/// hierarchy, not the mere existence of a configuration somewhere in the organization.
#[tokio::test]
async fn a_configuration_on_a_node_the_account_is_not_under_refuses_nothing() {
    for operation in MEMBERSHIP_OPERATIONS {
        let case = format!("{operation}/a-configuration-elsewhere");
        let emulator = Emulator::mounted().await;
        emulator
            .organizations_ok("CreateOrganization", &json!({"FeatureSet": "ALL"}), &case)
            .await;
        let root = emulator.root_id(&case).await;
        let account = MEMBER_ACCOUNT.to_string();
        emulator.record_member_account(&root, &account);
        let sibling = emulator.create_organizational_unit(&root, "Sandbox").await;

        if operation == "DisassociateAccounts" {
            emulator.associate(&[account.as_str()], &case).await;
        }
        emulator.put_on_node(&sibling, RULE_MODES[0], &case).await;

        let answer = emulator
            .automation(operation, &json!({"accountIds": [account.clone()]}))
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: the account sits under no configured node, so the request is \
             served, got {} with {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.reported_account_ids(),
            vec![account],
            "case {case:?}: the account must be reported acted on, got {}",
            answer.body
        );
    }
}
