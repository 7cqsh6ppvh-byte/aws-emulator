// SPDX-License-Identifier: CC0-1.0

//! Compute Optimizer Automation's RULE PREVIEW over the organizational units AWS
//! Organizations owns.
//!
//! RULE: an organization-wide selection reaches an account it covers only through an
//! INCLUDED organizational unit (OU) or organization root whose effective organization rule
//! mode is `AnyAllowed` — "Each included OU or organization root must have an effective
//! organization rule mode of `AnyAllowed`"
//! (`smithy_query(query="shape",shape="OrganizationConfiguration")`) — whether that mode is
//! stored on the node itself, inherited from the closest configured parent, or absent, in
//! which case the node is None allowed. An account the selection names DIRECTLY, and a
//! selection naming no inclusion at all, stands on the account's own effective mode
//! instead, because no included node is between them. So the two preview operations report
//! an account's analysed inventory exactly when a rule carrying that same single target may
//! be created, and nothing of it when that write is refused: a preview is what the rule
//! would act on.
//!
//! Only a cross-service suite can pin this: the organization root, the OUs under it and the
//! node each member account sits under are records the Organizations control plane owns,
//! while the configurations, the inventory and the preview are Compute Optimizer
//! Automation's. Both services are mounted on ONE engine, exactly as `core/router/src/lib.rs`
//! mounts them, and every assertion goes over the wire each service publishes (`awsJson1_1`
//! with an `X-Amz-Target` for Organizations, `awsJson1_0` with one for Compute Optimizer
//! Automation).
//!
//! The rows span what the rule generalises over: the three sources an included node's mode
//! comes from (stored on it, inherited from a parent, absent) and both
//! `OrganizationRuleMode` values, a node one and two levels under the root and the root
//! itself, an account reached through the node and one reached through a child of it, an
//! account named directly instead of reached, a scope naming no inclusion at all, the two
//! exclusion members, and a scope naming one not-`AnyAllowed` node beside an `AnyAllowed`
//! one.

use std::collections::BTreeSet;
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

/// The `OrganizationRuleMode` values, from
/// `smithy_query(query="shape",shape="OrganizationRuleMode")`, spelled out here rather than
/// imported so a wrong value in the implementation cannot make this suite pass.
const ANY_ALLOWED: &str = "AnyAllowed";
const NONE_ALLOWED: &str = "NoneAllowed";

/// Every `RecommendedActionType` the model declares
/// (`smithy_query(query="shape",shape="RecommendedActionType")`), so a preview over them
/// selects an enrolled account's whole analysed inventory.
const RECOMMENDED_ACTION_TYPES: [&str; 2] =
    ["SnapshotAndDeleteUnattachedEbsVolume", "UpgradeEbsVolumeType"];

/// The rule type the organization-wide members belong to
/// (`smithy_query(query="shape",shape="RuleType")`).
const ORGANIZATION_RULE: &str = "OrganizationRule";

/// Member account ids in the modelled `AccountId` form (`^[0-9]{12}$`), one per place in the
/// hierarchy a case reads: under the `AnyAllowed` OU, under a CHILD of it, under the
/// `NoneAllowed` OU, under an OU no configuration applies to, and under a child of that one.
const MEMBER_UNDER_OPEN: &str = "111111111111";
const MEMBER_UNDER_OPEN_CHILD: &str = "222222222222";
const MEMBER_UNDER_CLOSED: &str = "333333333333";
const MEMBER_UNDER_UNCONFIGURED: &str = "444444444444";
const MEMBER_UNDER_UNCONFIGURED_CHILD: &str = "555555555555";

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
}

/// Compute Optimizer Automation and AWS Organizations on one engine.
struct Emulator {
    router: MultiServiceRouter,
    /// The engine both services are mounted on, for the one PRECONDITION this suite cannot
    /// establish over the wire ([`Emulator::record_member_account`]).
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

    /// Record `account_id` as a member account the organization places under `parent_id`.
    ///
    /// A test PRECONDITION, written where the Organizations control plane writes it: the
    /// operations that put an account under a node (`CreateAccount`, `MoveAccount`,
    /// `InviteAccountToOrganization`) are not implemented yet, and the only account
    /// `CreateOrganization` places in the hierarchy over the wire is the MANAGEMENT account,
    /// which is exactly the account no rule reaches through an OU. Everything the rule is
    /// asserted on still goes over each service's own wire.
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
                joined_timestamp: ::aws_smithy_types::DateTime::from(::std::time::SystemTime::now()),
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

    /// Associate `account_ids`, which is what enrolls each of them and records the
    /// inventory the analysis of its resources produces.
    async fn associate(&self, account_ids: &[&str], case: &str) {
        self.automation_ok("AssociateAccounts", &json!({"accountIds": account_ids}), case)
            .await;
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

    /// Every row a paginated listing reports for `request`, walked to the end so no case
    /// depends on a page size.
    async fn walk(&self, operation: &str, member: &str, request: &Value, case: &str) -> Vec<Value> {
        let mut walked: Vec<Value> = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut page_request = request.clone();
            if let Some(token) = &token {
                page_request["nextToken"] = json!(token);
            }
            let page = self.automation_ok(operation, &page_request, case).await;
            walked.extend(page[member].as_array().cloned().unwrap_or_default());
            token = page["nextToken"].as_str().map(ToString::to_string);
            if token.is_none() {
                return walked;
            }
            assert!(
                walked.len() <= 1024,
                "case {case:?}: the walk must terminate, walked {} rows",
                walked.len()
            );
        }
    }

    /// How many analysed actions `ListRecommendedActions` reports for `account_id` — the
    /// inventory a preview that reaches that account must report, read through the listing
    /// that selects by account and not through the preview under test.
    async fn inventory_of(&self, account_id: &str, case: &str) -> usize {
        self.walk(
            "ListRecommendedActions",
            "recommendedActions",
            &json!({"filters": [{"name": "AccountId", "values": [account_id]}]}),
            case,
        )
        .await
        .len()
    }

    /// The accounts the preview of `scope` reports rows for, and how many rows in all.
    async fn previewed(&self, scope: &Value, case: &str) -> (BTreeSet<String>, usize) {
        let rows = self
            .walk(
                "ListAutomationRulePreview",
                "previewResults",
                &preview_request(scope),
                case,
            )
            .await;
        let accounts = rows
            .iter()
            .map(|row| row["accountId"].as_str().unwrap_or_default().to_string())
            .collect();
        (accounts, rows.len())
    }

    /// The one aggregate row `ListAutomationRulePreviewSummaries` totals the same selection
    /// up to.
    async fn previewed_total(&self, scope: &Value, case: &str) -> i64 {
        let page = self
            .automation_ok(
                "ListAutomationRulePreviewSummaries",
                &preview_request(scope),
                case,
            )
            .await;
        page["previewResultSummaries"]
            .as_array()
            .and_then(|rows| rows.first().cloned())
            .and_then(|row| row["total"]["recommendedActionCount"].as_i64())
            .unwrap_or_default()
    }

    /// `CreateAutomationRule` for an organization rule carrying `scope` as its
    /// `organizationConfiguration` — the write path the preview describes.
    async fn create_rule(&self, name: &str, scope: &Value) -> Answer {
        self.automation(
            "CreateAutomationRule",
            &json!({
                "name": name,
                "ruleType": ORGANIZATION_RULE,
                "recommendedActionTypes": RECOMMENDED_ACTION_TYPES,
                "schedule": {
                    "scheduleExpression": "30 12 * * ? *",
                    "scheduleExpressionTimezone": "UTC",
                    "executionWindowInMinutes": 60
                },
                "status": "Active",
                "organizationConfiguration": scope,
            }),
        )
        .await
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

/// The preview request both preview operations are asked with: the organization rule type,
/// every modelled action type, and the scope under test.
fn preview_request(scope: &Value) -> Value {
    json!({
        "ruleType": ORGANIZATION_RULE,
        "recommendedActionTypes": RECOMMENDED_ACTION_TYPES,
        "organizationScope": scope,
    })
}

/// The hierarchy every case reads, with one member account in each place the rule
/// distinguishes.
struct World {
    emulator: Emulator,
    /// The organization root — no configuration on it, so it is None allowed by default.
    root: String,
    /// The management account, which no rule reaches through an OU or the root.
    caller: String,
    /// An OU carrying an `AnyAllowed` configuration, and a child OU of it, which inherits
    /// that mode.
    open: String,
    open_child: String,
    /// An OU carrying a `NoneAllowed` configuration.
    closed: String,
    /// An OU no configuration applies to, and a child OU of it: both None allowed from the
    /// default, with no configuration anywhere above them.
    unconfigured: String,
    unconfigured_child: String,
}

impl World {
    /// Build the organization, place a member account under each node, associate every one
    /// of them — which is what enrolls it and gives it an inventory — and only then store
    /// the two configurations, the order in which an association can be recorded at all.
    async fn arrange() -> Self {
        let emulator = Emulator::mounted().await;
        emulator
            .organizations_ok("CreateOrganization", &json!({"FeatureSet": "ALL"}), "arrange")
            .await;
        let root = emulator.root_id("arrange").await;
        let caller = emulator.management_account_id("arrange").await;
        let open = emulator.create_organizational_unit(&root, "Open").await;
        let open_child = emulator.create_organizational_unit(&open, "OpenChild").await;
        let closed = emulator.create_organizational_unit(&root, "Closed").await;
        let unconfigured = emulator
            .create_organizational_unit(&root, "Unconfigured")
            .await;
        let unconfigured_child = emulator
            .create_organizational_unit(&unconfigured, "UnconfiguredChild")
            .await;

        emulator.record_member_account(&open, MEMBER_UNDER_OPEN);
        emulator.record_member_account(&open_child, MEMBER_UNDER_OPEN_CHILD);
        emulator.record_member_account(&closed, MEMBER_UNDER_CLOSED);
        emulator.record_member_account(&unconfigured, MEMBER_UNDER_UNCONFIGURED);
        emulator.record_member_account(&unconfigured_child, MEMBER_UNDER_UNCONFIGURED_CHILD);

        emulator
            .associate(
                &[
                    MEMBER_UNDER_OPEN,
                    MEMBER_UNDER_OPEN_CHILD,
                    MEMBER_UNDER_CLOSED,
                    MEMBER_UNDER_UNCONFIGURED,
                    MEMBER_UNDER_UNCONFIGURED_CHILD,
                ],
                "arrange",
            )
            .await;
        emulator.put_on_node(&open, ANY_ALLOWED, "arrange").await;
        emulator.put_on_node(&closed, NONE_ALLOWED, "arrange").await;

        Self {
            emulator,
            root,
            caller,
            open,
            open_child,
            closed,
            unconfigured,
            unconfigured_child,
        }
    }
}

/// A preview reaches an account through an included OU or organization root only while that
/// node's effective organization rule mode is `AnyAllowed`, whichever of the three sources
/// supplies it, and reports every analysed action of the accounts it does reach. An account
/// the scope names directly, and a scope naming no inclusion, are judged by the account's
/// own mode instead. The summary list totals exactly the rows the listing reports.
#[tokio::test]
async fn a_preview_reaches_an_account_through_an_included_node_only_while_it_is_any_allowed() {
    let world = World::arrange().await;
    let emulator = &world.emulator;

    // Every enrolled account holds the same analysed inventory, read off the listing that
    // selects by account id; an account the caller no longer reaches reports none of it.
    let per_account = emulator.inventory_of(MEMBER_UNDER_OPEN, "inventory").await;
    assert!(
        per_account > 0,
        "case \"inventory\": an associated member account has analysed actions to preview, got \
         {per_account}"
    );

    // (case, the organizationScope, the accounts whose inventory it must preview)
    let rows: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "a-scope-including-nothing",
            json!({}),
            vec![
                world.caller.as_str(),
                MEMBER_UNDER_OPEN,
                MEMBER_UNDER_OPEN_CHILD,
                MEMBER_UNDER_UNCONFIGURED,
                MEMBER_UNDER_UNCONFIGURED_CHILD,
            ],
        ),
        (
            "an-included-ou-with-an-any-allowed-configuration",
            json!({"organizationalUnitIds": [world.open]}),
            vec![MEMBER_UNDER_OPEN, MEMBER_UNDER_OPEN_CHILD],
        ),
        (
            "an-included-ou-inheriting-any-allowed",
            json!({"organizationalUnitIds": [world.open_child]}),
            vec![MEMBER_UNDER_OPEN_CHILD],
        ),
        (
            "an-included-ou-with-a-none-allowed-configuration",
            json!({"organizationalUnitIds": [world.closed]}),
            vec![],
        ),
        (
            "an-included-ou-no-configuration-applies-to",
            json!({"organizationalUnitIds": [world.unconfigured]}),
            vec![],
        ),
        (
            "an-included-child-ou-no-configuration-applies-to",
            json!({"organizationalUnitIds": [world.unconfigured_child]}),
            vec![],
        ),
        (
            "the-included-organization-root-no-configuration-applies-to",
            json!({"organizationalUnitIds": [world.root]}),
            vec![],
        ),
        (
            // Each included node is judged on its own: the accounts under the one that is
            // `AnyAllowed` are previewed, the accounts under the other are not.
            "an-included-ou-that-is-not-any-allowed-beside-one-that-is",
            json!({"organizationalUnitIds": [world.unconfigured, world.open]}),
            vec![MEMBER_UNDER_OPEN, MEMBER_UNDER_OPEN_CHILD],
        ),
        (
            // No included node stands between the scope and an account it NAMES, so the
            // account's own effective mode decides — here the one its association set.
            "an-account-named-directly-under-an-ou-that-is-not-any-allowed",
            json!({"accountIds": [MEMBER_UNDER_UNCONFIGURED]}),
            vec![MEMBER_UNDER_UNCONFIGURED],
        ),
        (
            // The same reading the other way: the account inherits `NoneAllowed` from the
            // OU above it, so naming it directly reaches nothing either.
            "an-account-named-directly-under-a-none-allowed-ou",
            json!({"accountIds": [MEMBER_UNDER_CLOSED]}),
            vec![],
        ),
        (
            // "Exclusions take precedence over inclusions."
            "an-any-allowed-ou-less-an-excluded-account",
            json!({
                "organizationalUnitIds": [world.open],
                "excludedAccountIds": [MEMBER_UNDER_OPEN],
            }),
            vec![MEMBER_UNDER_OPEN_CHILD],
        ),
        (
            "an-any-allowed-ou-less-an-excluded-child-ou",
            json!({
                "organizationalUnitIds": [world.open],
                "excludedOrganizationalUnitIds": [world.open_child],
            }),
            vec![MEMBER_UNDER_OPEN],
        ),
    ];

    for (case, scope, expected_accounts) in rows {
        let wanted: BTreeSet<String> = expected_accounts
            .iter()
            .map(|account_id| (*account_id).to_string())
            .collect();
        let (reported, counted) = emulator.previewed(&scope, case).await;
        assert_eq!(
            reported, wanted,
            "case {case:?}: the preview reports the accounts the scope reaches, expected \
             {wanted:?}, got {reported:?}"
        );
        let expected_rows = wanted.len() * per_account;
        assert_eq!(
            counted, expected_rows,
            "case {case:?}: the preview reports the whole inventory of each account it \
             reaches, expected {expected_rows} rows, got {counted}"
        );
        let total = emulator.previewed_total(&scope, case).await;
        assert_eq!(
            total, expected_rows as i64,
            "case {case:?}: the preview summary covers exactly what the preview reports, \
             expected {expected_rows}, got {total}"
        );
    }
}

/// A preview is what the rule it describes would act on, so for a scope naming ONE target
/// the preview reports that target's inventory exactly when a `CreateAutomationRule`
/// carrying the identical configuration is served, and reports nothing of it exactly when
/// that write is refused with the modelled 403.
#[tokio::test]
async fn a_scope_previews_exactly_what_a_rule_carrying_it_may_be_scoped_to() {
    let world = World::arrange().await;
    let emulator = &world.emulator;

    // (case, the one target the scope names, whether a rule may be scoped to it)
    let rows: Vec<(&str, Value, bool)> = vec![
        ("a-scope-including-nothing", json!({}), true),
        (
            "an-any-allowed-ou",
            json!({"organizationalUnitIds": [world.open]}),
            true,
        ),
        (
            "an-ou-inheriting-any-allowed",
            json!({"organizationalUnitIds": [world.open_child]}),
            true,
        ),
        (
            "a-none-allowed-ou",
            json!({"organizationalUnitIds": [world.closed]}),
            false,
        ),
        (
            "an-ou-no-configuration-applies-to",
            json!({"organizationalUnitIds": [world.unconfigured]}),
            false,
        ),
        (
            "a-child-ou-no-configuration-applies-to",
            json!({"organizationalUnitIds": [world.unconfigured_child]}),
            false,
        ),
        (
            "the-organization-root-no-configuration-applies-to",
            json!({"organizationalUnitIds": [world.root]}),
            false,
        ),
        (
            "an-associated-account-named-directly",
            json!({"accountIds": [MEMBER_UNDER_UNCONFIGURED]}),
            true,
        ),
        (
            "an-account-named-directly-that-inherits-none-allowed",
            json!({"accountIds": [MEMBER_UNDER_CLOSED]}),
            false,
        ),
    ];

    for (index, (case, scope, scopable)) in rows.into_iter().enumerate() {
        let (_, counted) = emulator.previewed(&scope, case).await;
        let created = emulator
            .create_rule(&format!("preview-then-create-{index}"), &scope)
            .await;
        if scopable {
            assert_eq!(
                created.status, 200,
                "case {case:?}: a rule may be scoped to a target whose inventory is previewed, \
                 got {} with {}",
                created.status, created.body
            );
            assert!(
                counted > 0,
                "case {case:?}: a scope a rule may carry previews the inventory it would act \
                 on, got {counted} rows"
            );
        } else {
            assert_eq!(
                (created.status, created.error_code()),
                (403, "AccessDeniedException"),
                "case {case:?}: expected the modelled 403 for a scope no rule may carry, got {} \
                 with {}",
                created.status,
                created.body
            );
            assert_eq!(
                counted, 0,
                "case {case:?}: a scope no rule may carry previews nothing, got {counted} rows"
            );
        }
    }
}
