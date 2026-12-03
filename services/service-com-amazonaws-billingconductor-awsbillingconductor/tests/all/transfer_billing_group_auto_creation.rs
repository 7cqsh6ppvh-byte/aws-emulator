// SPDX-License-Identifier: CC0-1.0

//! The billing groups an enabled auto billing group creation preference brings into being,
//! end to end over the service's real `restJson1` wire through
//! [`MultiServiceRouter::dispatch`] — the same path the production router serves.
//!
//! RULE under test: while a billing transfer's auto billing group creation preference is
//! enabled, Billing Conductor holds one billing group — computing with the pricing plan
//! the preference names and billing through that transfer, so it is reported as a
//! `TRANSFER_BILLING` group carrying the transfer's ARN — for EACH account that transfers
//! its bill to the transfer's bill source account
//! (`smithy_query(query="doc",shape="AutoTransferBillingGroupCreationPreference")`). The
//! accounts that do so are the consolidated billing family's, other than the management
//! account the transfer's ARN names, which is that bill source account and bills directly;
//! an account joins a family in AWS Organizations with no request of this service
//! involved, so the group such an account is owed comes into being whichever operation
//! looks first, exactly as the sibling `AccountGrouping.AutoAssociate` membership does
//! (`tests/all/auto_associate_new_family_accounts.rs`). Around that core rule:
//!
//! * a DISABLED preference — never set, set disabled, or enabled and then disabled —
//!   creates no group, and the groups an enabled preference already created stay where they
//!   are: "the preference applies only to billing groups that are created after you enable
//!   it";
//! * an account belongs to at most one billing group, so an account a caller's own group
//!   already holds is left where it is and the preference stays owed: the group is created
//!   once that account is in no billing group again;
//! * the groups are created exactly once per account and transfer, so reading twice
//!   reports the same groups rather than a growing pile of them.
//!
//! The rows differ along what the rule generalises over: how many accounts the family holds
//! (one, two, three), whether an account joined before or after the preference was enabled,
//! how the preference spells its pricing plan (full ARN, bare id), and whether the family's
//! accounts are free or already in a caller's billing group.
//!
//! Every result is read back out of state through a SECOND call rather than taken from the
//! response of the call under test: `ListBillingGroups` (unfiltered, filtered by
//! `ResponsibilityTransferArns`, and filtered by `BillingGroupTypes`) and
//! `ListAccountAssociations` are the readers, and the billing transfer every row addresses
//! is minted by AWS Organizations' own
//! `InviteOrganizationToTransferResponsibility` on the shared engine.

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_billingconductor_awsbillingconductor::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;
use std::collections::BTreeSet;
use std::sync::Arc;

/// The Region every request is signed for; neither service's resources are regional, so no
/// assertion depends on it — the credential scope is only what routes a request.
const REGION: &str = "us-east-1";

/// The `X-Amz-Target` prefix the Organizations emulator routes on (that crate's
/// `OPERATIONS.md`, "Wire protocol").
const ORGANIZATIONS_TARGET_PREFIX: &str = "AWSOrganizationsV20161128";

/// The routes these rows drive, at the paths their modelled HTTP bindings name.
const CREATE_PLAN_PATH: &str = "/create-pricing-plan";
const CREATE_GROUP_PATH: &str = "/create-billing-group";
const UPDATE_PREFERENCE_PATH: &str = "/update-billing-transfer-preference";
const LIST_GROUPS_PATH: &str = "/list-billing-groups";
const LIST_ASSOCIATIONS_PATH: &str = "/list-account-associations";
const DISASSOCIATE_PATH: &str = "/disassociate-accounts";

/// The two values `BillingGroupType` enumerates
/// (`smithy_query(query="shape",shape="BillingGroupType")`), spelled out here rather than
/// imported so a wrong value in the implementation cannot make this suite pass.
const TRANSFER_BILLING: &str = "TRANSFER_BILLING";
const STANDARD: &str = "STANDARD";

/// The `BillingGroupStatus` a group with a billing owner holds until a caller asks for
/// another (`smithy_query(query="shape",shape="BillingGroupStatus")`).
const ACTIVE: &str = "ACTIVE";

/// The one value `ResponsibilityTransferType` admits
/// (`smithy_query(query="shape",shape="ResponsibilityTransferType")`).
const TRANSFER_TYPE: &str = "BILLING";

/// The `HandshakeResourceType` that carries the transfer a handshake arranges — how a
/// client learns from the invitation's own answer which transfer it created.
const RESPONSIBILITY_TRANSFER_RESOURCE: &str = "RESPONSIBILITY_TRANSFER";

/// Account ids: twelve digits, as `AccountId`'s modelled `^[0-9]{12}$` requires.
const MEMBER_A: &str = "111122223333";
const MEMBER_B: &str = "222233334444";
const MEMBER_C: &str = "333344445555";

/// The management account of the OTHER organization every row's transfer is arranged
/// with — an account outside this consolidated billing family, as the two sides of a
/// transfer are two organizations.
const INVITED_PARTY: &str = "999988887777";

/// A live emulator holding Billing Conductor and AWS Organizations on ONE engine, with the
/// organization created — which is what makes the emulated account its management account,
/// and so the payer account Billing Conductor's control plane is reserved to.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    async fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        router.register_service(
            service_com_amazonaws_organizations_awsorganizationsv20161128::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        // Mounting the Organizations control plane establishes a membership for the
        // emulated account, so that store is cleared and the organization these rows answer
        // for is created through its own `CreateOrganization`.
        *engine
            .state::<service_com_amazonaws_organizations_awsorganizationsv20161128::state::ComAmazonawsOrganizationsAwsorganizationsv20161128State>()
            .lock() = Default::default();
        let emulator = Self { router, engine };
        let (status, created) = emulator.organizations("CreateOrganization", &json!({})).await;
        assert_eq!(
            status, 200,
            "setup CreateOrganization: expected 200, got {status} with {created}"
        );
        emulator
    }

    /// The management account of the organization: the payer account of the consolidated
    /// billing family, and the bill source account of a transfer whose ARN names it.
    fn management_account(&self) -> &'static str {
        engine::emulator_account_id()
    }

    /// Drive one Billing Conductor request over its modelled `restJson1` binding.
    async fn call(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method(method)
            .uri(format!(
                "https://billingconductor.{REGION}.amazonaws.com{path}"
            ))
            .header("host", format!("billingconductor.{REGION}.amazonaws.com"))
            .header("content-type", "application/json")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIDEXAMPLE/20260101/{REGION}/billingconductor/aws4_request, \
                     SignedHeaders=host, Signature=00"
                ),
            )
            .body(Bytes::from(
                serde_json::to_vec(body).expect("serialize the request body"),
            ))
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    async fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        self.call("POST", path, body).await
    }

    /// Call one operation of the Organizations control plane mounted beside this service,
    /// over THAT service's wire protocol (`awsJson1_1`, routed by `X-Amz-Target`).
    async fn organizations(&self, operation: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("organizations.{REGION}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.1")
            .header(
                "x-amz-target",
                format!("{ORGANIZATIONS_TARGET_PREFIX}.{operation}"),
            )
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIDEXAMPLE/20260101/{REGION}/organizations/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=00"
                ),
            )
            .body(Bytes::from(
                serde_json::to_vec(body).expect("serialize the request body"),
            ))
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Mint a BILLING responsibility transfer through Organizations' own invitation and
    /// answer its full `ResponsibilityTransferArn`, read back through that service's
    /// `DescribeResponsibilityTransfer`.
    async fn mint_transfer(&self, party: &str, name: &str) -> String {
        let (status, invited) = self
            .organizations(
                "InviteOrganizationToTransferResponsibility",
                &json!({
                    "Type": TRANSFER_TYPE,
                    "Target": {"Id": party, "Type": "ACCOUNT"},
                    "SourceName": name,
                    "StartTimestamp": 1_800_000_000,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "setup InviteOrganizationToTransferResponsibility: expected 200, got {status} \
             with {invited}"
        );
        let transfer_id = invited["Handshake"]["Resources"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find(|resource| resource["Type"].as_str() == Some(RESPONSIBILITY_TRANSFER_RESOURCE))
            .and_then(|resource| resource["Value"].as_str().map(str::to_string))
            .unwrap_or_else(|| panic!("the handshake names the transfer it arranges: {invited}"));
        let (status, described) = self
            .organizations("DescribeResponsibilityTransfer", &json!({"Id": transfer_id}))
            .await;
        assert_eq!(
            status, 200,
            "setup DescribeResponsibilityTransfer: expected 200, got {status} with {described}"
        );
        described["ResponsibilityTransfer"]["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("the described transfer carries an Arn: {described}"))
            .to_string()
    }

    /// Put `accounts` IN the consolidated billing family — an account joins a family in AWS
    /// Organizations, so no request of this API can do it. The same seam the sibling
    /// materialisation suite arranges its family through.
    fn join(&self, accounts: &[&str]) {
        for account in accounts {
            crate::auto_associate_new_family_accounts::record_member_account(&self.engine, account);
        }
    }

    /// `CreatePricingPlan`: the created plan's full ARN.
    async fn create_plan(&self, name: &str) -> String {
        let (status, body) = self.post(CREATE_PLAN_PATH, &json!({"Name": name})).await;
        assert_eq!(
            status, 200,
            "setup CreatePricingPlan {name}: expected 200, got {status} with {body}"
        );
        body["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("the created plan carries an Arn: {body}"))
            .to_string()
    }

    /// `CreateBillingGroup` over `accounts`, computing with `plan`: the created group's ARN.
    async fn create_group(&self, name: &str, plan: &str, accounts: &[&str]) -> String {
        let (status, body) = self
            .post(
                CREATE_GROUP_PATH,
                &json!({
                    "Name": name,
                    "AccountGrouping": {"LinkedAccountIds": accounts},
                    "ComputationPreference": {"PricingPlanArn": plan},
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "setup CreateBillingGroup {name}: expected 200, got {status} with {body}"
        );
        body["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("the created group carries an Arn: {body}"))
            .to_string()
    }

    /// `UpdateBillingTransferPreference` with the preference `preference` describes.
    async fn set_preference(&self, case: &str, transfer: &str, preference: &Value) -> Value {
        let (status, body) = self
            .call(
                "PUT",
                UPDATE_PREFERENCE_PATH,
                &json!({
                    "ResponsibilityTransferArn": transfer,
                    "AutoBillingTransferBillingGroupCreation": preference,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the preference to be recorded, got {status} with {body}"
        );
        body
    }

    /// Every billing group `ListBillingGroups` reports for the filters `filters`.
    async fn list_groups(&self, case: &str, filters: Value) -> Vec<Value> {
        let body = if filters.is_null() {
            json!({})
        } else {
            json!({"Filters": filters})
        };
        let (status, listed) = self.post(LIST_GROUPS_PATH, &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the listing to be served, got {status} with {listed}"
        );
        listed["BillingGroups"].as_array().cloned().unwrap_or_default()
    }

    /// The billing group `ListAccountAssociations` reports for `account`, or `None` when it
    /// reports the account in no group.
    async fn group_of(&self, case: &str, account: &str) -> Option<String> {
        let (status, listed) = self
            .post(
                LIST_ASSOCIATIONS_PATH,
                &json!({"Filters": {"AccountId": account}}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the account listing to be served, got {status} with {listed}"
        );
        listed["LinkedAccounts"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find(|element| element["AccountId"].as_str() == Some(account))
            .and_then(|element| element["BillingGroupArn"].as_str().map(str::to_string))
    }

    /// `DisassociateAccounts`: take `accounts` out of the billing group `group`.
    async fn disassociate(&self, case: &str, group: &str, accounts: &[&str]) {
        let (status, body) = self
            .post(
                DISASSOCIATE_PATH,
                &json!({"Arn": group, "AccountIds": accounts}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the disassociation to be served, got {status} with {body}"
        );
    }
}

/// The ARNs of `groups`, sorted, so two listings are compared as sets.
fn arns(groups: &[Value]) -> Vec<String> {
    let mut found: Vec<String> = groups
        .iter()
        .map(|group| group["Arn"].as_str().unwrap_or_default().to_string())
        .collect();
    found.sort();
    found
}

/// Assert that `groups` are exactly the indirect billing transfer billing groups the
/// preference owes `accounts`: one per account, each billing through `transfer`, computing
/// with `plan`, reported as a `TRANSFER_BILLING` group of size one, and each carrying a
/// name of its own.
async fn assert_groups_for_accounts(
    case: &str,
    em: &Emulator,
    transfer: &str,
    plan: &str,
    accounts: &[&str],
) {
    let groups = em
        .list_groups(case, json!({"ResponsibilityTransferArns": [transfer]}))
        .await;
    assert_eq!(
        groups.len(),
        accounts.len(),
        "case {case:?}: expected one billing group per account billing through the transfer \
         ({} of them), got {groups:?}",
        accounts.len()
    );
    let names: BTreeSet<String> = groups
        .iter()
        .map(|group| group["Name"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        names.len(),
        groups.len(),
        "case {case:?}: a billing group name is unique, so each created group must carry one \
         of its own, got {groups:?}"
    );
    for group in &groups {
        assert_eq!(
            (
                group["BillingGroupType"].as_str(),
                group["AccountGrouping"]["ResponsibilityTransferArn"].as_str(),
                group["ComputationPreference"]["PricingPlanArn"].as_str(),
                group["Size"].as_i64(),
                group["Status"].as_str(),
            ),
            (
                Some(TRANSFER_BILLING),
                Some(transfer),
                Some(plan),
                Some(1),
                Some(ACTIVE),
            ),
            "case {case:?}: expected a TRANSFER_BILLING group of size one billing through \
             {transfer} with plan {plan}, got {group:?}"
        );
    }

    // The same groups, reached by the type filter the created groups are the only holders
    // of here — and by the unfiltered listing, which reports every stored group.
    let by_type = em
        .list_groups(case, json!({"BillingGroupTypes": [TRANSFER_BILLING]}))
        .await;
    assert_eq!(
        arns(&by_type),
        arns(&groups),
        "case {case:?}: expected the TRANSFER_BILLING filter to report exactly the created \
         groups, got {by_type:?}"
    );
    let unfiltered = arns(&em.list_groups(case, Value::Null).await);
    for arn in arns(&groups) {
        assert!(
            unfiltered.contains(&arn),
            "case {case:?}: expected the unfiltered listing to report the created group \
             {arn}, got {unfiltered:?}"
        );
    }

    // One group per account, and the account it was created for is the account it holds:
    // the membership index answers for an automatically created group exactly as it does
    // for one a request created.
    let mut held: Vec<String> = Vec::new();
    for account in accounts {
        let group = em.group_of(case, account).await;
        let group = group.unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected account {account} to be reported in the group the \
                 preference created for it, got none"
            )
        });
        assert!(
            arns(&groups).contains(&group),
            "case {case:?}: expected account {account} to be held by one of the transfer \
             billing groups {:?}, got {group}",
            arns(&groups)
        );
        held.push(group);
    }
    held.sort();
    held.dedup();
    assert_eq!(
        held.len(),
        accounts.len(),
        "case {case:?}: expected each account to have a group of its own, got {held:?}"
    );

    // The bill source account the transfer's ARN names does not transfer its bill to
    // itself, so the preference owes it no group.
    let bill_source = em.management_account();
    assert_eq!(
        em.group_of(case, bill_source).await,
        None,
        "case {case:?}: expected the bill source account {bill_source} to be in no billing \
         group"
    );
}

/// The bare id of a full pricing plan ARN — the other spelling the modelled
/// `PricingPlanArn` pattern admits.
fn bare_id(plan_arn: &str) -> String {
    plan_arn
        .rsplit('/')
        .next()
        .unwrap_or(plan_arn)
        .to_string()
}

/// One family whose accounts join on either side of the preference being enabled.
struct Row {
    case: &'static str,
    /// The accounts in the family BEFORE the preference is enabled.
    before: &'static [&'static str],
    /// The accounts that join AFTER it was enabled, with no write of this service in
    /// between — so only a READ can be what materialises their groups.
    after: &'static [&'static str],
    /// Whether the enabled preference names its pricing plan by full ARN or by bare id.
    by_full_arn: bool,
}

/// RULE: while the preference is enabled, each account that transfers its bill to the
/// transfer's bill source account has one billing group of its own, billing through that
/// transfer with the plan the preference names — whether the account was in the family when
/// the preference was enabled or joined afterwards, and however the preference spelled its
/// plan.
#[tokio::test]
async fn an_enabled_preference_holds_one_transfer_billing_group_per_billing_account() {
    let rows = [
        Row {
            case: "one account in the family, the plan named by full ARN",
            before: &[MEMBER_A],
            after: &[],
            by_full_arn: true,
        },
        Row {
            case: "three accounts in the family, the plan named by its bare id",
            before: &[MEMBER_A, MEMBER_B, MEMBER_C],
            after: &[],
            by_full_arn: false,
        },
        Row {
            case: "nobody but the bill source account, then two accounts join",
            before: &[],
            after: &[MEMBER_A, MEMBER_B],
            by_full_arn: true,
        },
        Row {
            case: "accounts on both sides of the enablement",
            before: &[MEMBER_A],
            after: &[MEMBER_B, MEMBER_C],
            by_full_arn: false,
        },
    ];

    for row in &rows {
        let case = row.case;
        let em = Emulator::new().await;
        let plan = em.create_plan("TransferPreferencePlan").await;
        let transfer = em.mint_transfer(INVITED_PARTY, case).await;
        em.join(row.before);

        let named = if row.by_full_arn {
            plan.clone()
        } else {
            bare_id(&plan)
        };
        em.set_preference(case, &transfer, &json!({"Enabled": true, "PricingPlanArn": named}))
            .await;

        // The accounts the family held when the preference was enabled: their groups are
        // the documented effect of that very call.
        assert_groups_for_accounts(case, &em, &transfer, &plan, row.before).await;

        // The accounts that join afterwards: the group each is owed is owed from the
        // instant it joined, so a READ of the listing reports it without any further write
        // of this service.
        em.join(row.after);
        let mut all: Vec<&str> = row.before.to_vec();
        all.extend_from_slice(row.after);
        assert_groups_for_accounts(case, &em, &transfer, &plan, &all).await;

        // Created exactly once per account and transfer: looking again reports the same
        // groups rather than a second one each time.
        let first = arns(
            &em.list_groups(case, json!({"ResponsibilityTransferArns": [&transfer]}))
                .await,
        );
        let again = arns(
            &em.list_groups(case, json!({"ResponsibilityTransferArns": [&transfer]}))
                .await,
        );
        assert_eq!(
            first, again,
            "case {case:?}: expected the groups to be created once, got {again:?} after \
             {first:?}"
        );
    }
}

/// RULE: a preference that is not enabled creates nothing — and disabling one leaves the
/// groups it created while enabled exactly where they are, because "the preference applies
/// only to billing groups that are created after you enable it".
#[tokio::test]
async fn a_preference_that_is_not_enabled_creates_no_billing_group() {
    // The rows differ in how the preference comes to be disabled, and in how many accounts
    // the family holds while it is.
    let rows: [(&str, Option<Value>, &[&str]); 3] = [
        ("the preference has never been set", None, &[MEMBER_A]),
        (
            "the preference is set disabled",
            Some(json!({"Enabled": false})),
            &[MEMBER_A, MEMBER_B],
        ),
        (
            "the preference is set disabled over three accounts",
            Some(json!({"Enabled": false})),
            &[MEMBER_A, MEMBER_B, MEMBER_C],
        ),
    ];

    for (case, preference, family) in rows {
        let em = Emulator::new().await;
        let plan = em.create_plan("DisabledPreferencePlan").await;
        let transfer = em.mint_transfer(INVITED_PARTY, case).await;
        em.join(family);
        if let Some(preference) = &preference {
            em.set_preference(case, &transfer, preference).await;
        }

        let groups = em.list_groups(case, Value::Null).await;
        assert!(
            groups.is_empty(),
            "case {case:?}: expected a preference that is not enabled to create no billing \
             group, got {groups:?}"
        );
        for account in family {
            assert_eq!(
                em.group_of(case, account).await,
                None,
                "case {case:?}: expected account {account} to be in no billing group"
            );
        }

        // Enabling it is what creates the groups; disabling it again creates nothing more
        // and takes nothing back.
        em.set_preference(
            case,
            &transfer,
            &json!({"Enabled": true, "PricingPlanArn": &plan}),
        )
        .await;
        assert_groups_for_accounts(case, &em, &transfer, &plan, family).await;
        em.set_preference(case, &transfer, &json!({"Enabled": false}))
            .await;
        assert_groups_for_accounts(case, &em, &transfer, &plan, family).await;

        // And no group for an account that joins while the preference is disabled.
        em.join(&[MEMBER_C]);
        let groups = em
            .list_groups(case, json!({"ResponsibilityTransferArns": [&transfer]}))
            .await;
        assert_eq!(
            groups.len(),
            family.len(),
            "case {case:?}: expected no group for an account that joined while the \
             preference was disabled, got {groups:?}"
        );
    }
}

/// RULE: an account belongs to at most one billing group, so an account a caller's own
/// group already holds is left where it is — and the preference stays owed: the group it
/// owes that account comes into being once the account is in no billing group again.
#[tokio::test]
async fn an_account_a_caller_s_billing_group_holds_is_left_where_it_is() {
    let case = "one account in a caller's group, one free";
    let em = Emulator::new().await;
    let plan = em.create_plan("HeldAccountPlan").await;
    let transfer = em.mint_transfer(INVITED_PARTY, case).await;
    em.join(&[MEMBER_A, MEMBER_B]);
    let caller_group = em.create_group("CallersOwnGroup", &plan, &[MEMBER_A]).await;

    em.set_preference(
        case,
        &transfer,
        &json!({"Enabled": true, "PricingPlanArn": &plan}),
    )
    .await;

    // The free account gets its group; the held one stays in the caller's group, which is
    // still a STANDARD group of its own.
    assert_groups_for_accounts(case, &em, &transfer, &plan, &[MEMBER_B]).await;
    assert_eq!(
        em.group_of(case, MEMBER_A).await.as_deref(),
        Some(caller_group.as_str()),
        "case {case:?}: expected account {MEMBER_A} to stay in the caller's own group"
    );
    let standard = em
        .list_groups(case, json!({"BillingGroupTypes": [STANDARD]}))
        .await;
    assert_eq!(
        arns(&standard),
        vec![caller_group.clone()],
        "case {case:?}: expected the caller's group to be the only STANDARD one, got \
         {standard:?}"
    );

    // Taken out of the caller's group, the account is one the preference still owes a
    // group — created by the next look, with no further write of the preference.
    em.disassociate(case, &caller_group, &[MEMBER_A]).await;
    assert_groups_for_accounts(case, &em, &transfer, &plan, &[MEMBER_A, MEMBER_B]).await;
}
