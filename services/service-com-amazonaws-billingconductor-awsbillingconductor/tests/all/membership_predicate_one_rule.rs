// SPDX-License-Identifier: CC0-1.0

//! "Does this billing group hold this account right now?" across the operations that gate
//! on it, end to end over the service's real `restJson1` wire through
//! [`MultiServiceRouter::dispatch`] — the same path the production router serves.
//!
//! RULE: a billing group's membership is recorded WHOLE by ONE write — the account's
//! per-billing-period membership and the group's own roster of the accounts it holds are
//! the two sides of the same fact, so one write records both — and every operation that
//! gates on membership therefore answers the same about one account: the account gate of
//! `CreateCustomLineItem` ("The Amazon Web Services account in which this custom line item
//! will be applied to"), the `ACCOUNTS_NOT_ASSOCIATED` refusal of `DisassociateAccounts`,
//! which accounts an `AssociateAccounts` actually adds, and the `Size` and the association
//! listing a membership is reported through.
//!
//! The rows differ along HOW the membership came about, which is what the rule generalises
//! over: listed at create, brought in by a later association, released again, released and
//! associated once more, held by another billing group, and never seen by the service at
//! all.
//!
//! `tests/all/disassociate_accounts.rs` owns the refusal's own wire shape,
//! `tests/all/custom_line_item_billing_group_scope.rs` the custom line item's and
//! `tests/all/auto_associate_new_family_accounts.rs` the membership written without a
//! caller asking; this suite is about every reader of one membership agreeing, whichever
//! operation wrote it.

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_billingconductor_awsbillingconductor::{
    ComAmazonawsBillingconductorAwsbillingconductorState as BillingConductorState, EmulatedService,
};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

/// An AWS-managed pricing plan every billing group here computes with: the
/// `PricingPlanFullArn` pattern enumerates it, so no plan has to be created first
/// (`smithy_query(query="shape",shape="PricingPlanFullArn")`).
const MANAGED_PRICING_PLAN: &str = "arn:aws:billingconductor::aws:pricingplan/BasicPricingPlan";

/// The home billing group, whose membership every row asks about.
const HOME_GROUP: &str = "MembershipPredicateHome";

/// A second billing group, so a row can ask about an account that belongs to another one.
const OTHER_GROUP: &str = "MembershipPredicateOther";

/// The accounts the rows ask about, as the modelled `AccountId` pattern spells one
/// (`smithy_query(query="shape",shape="AccountId")`: `^[0-9]{12}$`). One per row, because
/// an account belongs to at most one billing group.
const CREATED_MEMBER: &str = "100000000001";
const LATE_MEMBER: &str = "100000000002";
const RELEASED_ACCOUNT: &str = "100000000003";
const REJOINED_ACCOUNT: &str = "100000000004";
const FOREIGN_ACCOUNT: &str = "100000000005";
const UNKNOWN_ACCOUNT: &str = "100000000006";

/// A live emulator holding only this service.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    /// A router over ONE shared engine, with the emulated account designated the
    /// organization's PAYER account — Billing Conductor's control plane is authorized for
    /// the payer account alone, so a designated payer is what makes this surface reachable
    /// at all (the denial every other caller gets is asserted in
    /// `tests/all/payer_account_gate.rs`).
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        engine
            .state::<BillingConductorState>()
            .lock()
            .payer_account_id = Some(::engine::emulator_account_id().to_string());
        let mut router = MultiServiceRouter::new();
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// POST a JSON body to one of this service's routes and return the status plus the
    /// parsed response body.
    async fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!(
                "https://billingconductor.us-east-1.amazonaws.com{path}"
            ))
            .header("host", "billingconductor.us-east-1.amazonaws.com")
            .header("content-type", "application/json")
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/us-east-1/billingconductor/aws4_request, \
                 SignedHeaders=host, Signature=00",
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

    /// Create a billing group billing the accounts `linked` and answer the ARN the service
    /// minted.
    async fn create_group(&self, name: &str, linked: &[&str]) -> String {
        let (status, body) = self
            .post(
                "/create-billing-group",
                &json!({
                    "Name": name,
                    "AccountGrouping": {"LinkedAccountIds": linked},
                    "ComputationPreference": {"PricingPlanArn": MANAGED_PRICING_PLAN},
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "setup CreateBillingGroup {name:?}: expected 200, got {status} with {body:?}"
        );
        body["Arn"]
            .as_str()
            .unwrap_or_else(|| panic!("setup CreateBillingGroup {name:?}: no Arn in {body:?}"))
            .to_string()
    }

    /// A membership write asserted to be served: the setup every row's starting state is
    /// built out of.
    async fn membership_write(&self, case: &str, path: &str, group: &str, account_id: &str) {
        let (status, body) = self
            .post(path, &json!({"Arn": group, "AccountIds": [account_id]}))
            .await;
        assert_eq!(
            status, 200,
            "setup {path} for {case:?}: expected 200, got {status} with {body:?}"
        );
    }

    /// `CreateCustomLineItem` naming `account_id` as the account the charge lands on: the
    /// raw status and body, because half the rows are refusals.
    async fn create_item(&self, name: &str, group: &str, account_id: &str) -> (u16, Value) {
        self.post(
            "/create-custom-line-item",
            &json!({
                "Name": name,
                "Description": "a custom line item of the membership predicate suite",
                "BillingGroupArn": group,
                "AccountId": account_id,
                "ChargeDetails": {"Type": "FEE", "Flat": {"ChargeValue": 1.0}},
            }),
        )
        .await
    }

    /// `DisassociateAccounts` naming one account: the raw status and body, for the same
    /// reason.
    async fn disassociate(&self, group: &str, account_id: &str) -> (u16, Value) {
        self.post(
            "/disassociate-accounts",
            &json!({"Arn": group, "AccountIds": [account_id]}),
        )
        .await
    }

    /// `AssociateAccounts` naming the accounts `account_ids`: the raw status and body.
    async fn associate(&self, group: &str, account_ids: &[&str]) -> (u16, Value) {
        self.post(
            "/associate-accounts",
            &json!({"Arn": group, "AccountIds": account_ids}),
        )
        .await
    }

    /// Every account id one billing group holds, in account-id order, read back through the
    /// `Association` filter that selects a single group's members.
    async fn members_of(&self, case: &str, group: &str) -> Vec<String> {
        let (status, body) = self
            .post(
                "/list-account-associations",
                &json!({"Filters": {"Association": group}}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListAccountAssociations expected 200, got {status} with {body:?}"
        );
        let mut members: Vec<String> = body["LinkedAccounts"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|element| element["AccountId"].as_str().unwrap_or_default().to_string())
            .collect();
        members.sort();
        members
    }

    /// The `Size` `ListBillingGroups` reports for one group.
    async fn size_of(&self, case: &str, group: &str) -> i64 {
        let (status, body) = self
            .post("/list-billing-groups", &json!({"Filters": {"Arns": [group]}}))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListBillingGroups expected 200, got {status} with {body:?}"
        );
        let element = body["BillingGroups"]
            .as_array()
            .and_then(|groups| groups.first())
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the group is not reported at all in {body:?}"));
        element["Size"]
            .as_i64()
            .unwrap_or_else(|| panic!("case {case:?}: no Size in the listed element {element:?}"))
    }
}

/// The wire error code of a failure response (`__type`), without any namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `Fields[*].Name` values of a `ValidationException` body.
fn field_names(body: &Value) -> Vec<String> {
    body.get("Fields")
        .and_then(Value::as_array)
        .map(|fields| {
            fields
                .iter()
                .map(|field| {
                    field
                        .get("Name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One row: an account, how it came to its membership, and whether the home group bills it.
struct Row {
    label: &'static str,
    account_id: &'static str,
    billed: bool,
}

/// The table: the ways an account can come to be billed by the group, or not.
fn rows() -> Vec<Row> {
    vec![
        Row {
            label: "a member the create listed",
            account_id: CREATED_MEMBER,
            billed: true,
        },
        Row {
            label: "a member a later association brought in",
            account_id: LATE_MEMBER,
            billed: true,
        },
        Row {
            label: "an account released from this group again",
            account_id: RELEASED_ACCOUNT,
            billed: false,
        },
        Row {
            label: "an account released from this group and associated once more",
            account_id: REJOINED_ACCOUNT,
            billed: true,
        },
        Row {
            label: "an account another billing group bills",
            account_id: FOREIGN_ACCOUNT,
            billed: false,
        },
        Row {
            label: "an account the service has never seen",
            account_id: UNKNOWN_ACCOUNT,
            billed: false,
        },
    ]
}

/// Assert `CreateCustomLineItem`'s account gate answers `billed` for `account_id`.
async fn assert_item_gate(em: &Emulator, case: &str, name: &str, group: &str, account_id: &str, billed: bool) {
    let (status, body) = em.create_item(name, group, account_id).await;
    if billed {
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateCustomLineItem on an account the group bills to \
             be served with 200, got {status} with {body:?}"
        );
    } else {
        assert_eq!(
            status, 400,
            "case {case:?}: expected CreateCustomLineItem to refuse an account the group \
             does not bill with 400, got {status} with {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {body:?}"
        );
        assert_eq!(
            body["Reason"].as_str(),
            Some("ILLEGAL_ACCOUNT_ID"),
            "case {case:?}: expected the ILLEGAL_ACCOUNT_ID reason, got {body:?}"
        );
        assert_eq!(
            field_names(&body),
            vec!["AccountId".to_string()],
            "case {case:?}: expected AccountId named in Fields, got {body:?}"
        );
    }
}

/// RULE: the custom line item's account gate and `DisassociateAccounts`' membership gate
/// ask the SAME question of one membership, so they agree on every account however its
/// membership came about — whether the create listed it, an association brought it in or a
/// release took it out — and one release moves both at once.
#[tokio::test]
async fn the_item_gate_and_the_disassociation_gate_answer_from_one_membership() {
    let em = Emulator::new();
    let home = em
        .create_group(
            HOME_GROUP,
            &[CREATED_MEMBER, RELEASED_ACCOUNT, REJOINED_ACCOUNT],
        )
        .await;
    let other = em.create_group(OTHER_GROUP, &[FOREIGN_ACCOUNT]).await;

    // The starting state each row asks about, built through the wire alone.
    em.membership_write("setup of the late member", "/associate-accounts", &home, LATE_MEMBER)
        .await;
    em.membership_write(
        "setup of the released account",
        "/disassociate-accounts",
        &home,
        RELEASED_ACCOUNT,
    )
    .await;
    em.membership_write(
        "setup of the rejoined account",
        "/disassociate-accounts",
        &home,
        REJOINED_ACCOUNT,
    )
    .await;
    em.membership_write(
        "setup of the rejoined account",
        "/associate-accounts",
        &home,
        REJOINED_ACCOUNT,
    )
    .await;

    let mut expected_members: Vec<String> = vec![
        CREATED_MEMBER.to_string(),
        LATE_MEMBER.to_string(),
        REJOINED_ACCOUNT.to_string(),
    ];
    expected_members.sort();

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.label;

        // Reader one: the custom line item's "is this account one the group bills?".
        assert_item_gate(
            &em,
            case,
            &format!("MembershipPredicate-{index}-before"),
            &home,
            row.account_id,
            row.billed,
        )
        .await;

        // Reader two: the disassociation's membership gate, which must answer the same.
        let (status, body) = em.disassociate(&home, row.account_id).await;
        if row.billed {
            assert_eq!(
                status, 200,
                "case {case:?}: expected DisassociateAccounts to release an account the \
                 group bills with 200, got {status} with {body:?}"
            );
            assert_eq!(
                body["Arn"].as_str(),
                Some(home.as_str()),
                "case {case:?}: expected the group ARN echoed, got {body:?}"
            );
            expected_members.retain(|member| member != row.account_id);
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected DisassociateAccounts to refuse an account the \
                 group does not bill with 400, got {status} with {body:?}"
            );
            assert_eq!(
                error_code(&body),
                "ValidationException",
                "case {case:?}: expected a ValidationException, got {body:?}"
            );
            assert_eq!(
                body["Reason"].as_str(),
                Some("ACCOUNTS_NOT_ASSOCIATED"),
                "case {case:?}: expected the ACCOUNTS_NOT_ASSOCIATED reason, got {body:?}"
            );
            assert_eq!(
                field_names(&body),
                vec!["AccountIds".to_string()],
                "case {case:?}: expected AccountIds named in Fields, got {body:?}"
            );
        }

        // One membership, so the release the second reader performed is what the FIRST
        // reader now answers from too: an account just released is no longer one the group
        // bills, and a refused call left every reader where it was.
        assert_item_gate(
            &em,
            &format!("{case}, after the disassociation"),
            &format!("MembershipPredicate-{index}-after"),
            &home,
            row.account_id,
            false,
        )
        .await;

        let members = em.members_of(case, &home).await;
        assert_eq!(
            members, expected_members,
            "case {case:?}: expected the group to hold {expected_members:?}, got {members:?}"
        );
        let size = em.size_of(case, &home).await;
        let expected_size = i64::try_from(expected_members.len()).unwrap_or(i64::MAX);
        assert_eq!(
            size, expected_size,
            "case {case:?}: expected Size {expected_size}, got {size}"
        );
    }

    // The other group never moved: the rows asked about ITS member through the home
    // group, and membership is per group.
    let members = em.members_of("the other group keeps its member", &other).await;
    assert_eq!(
        members,
        vec![FOREIGN_ACCOUNT.to_string()],
        "expected the other group to keep its own member, got {members:?}"
    );
}

/// RULE: the accounts an `AssociateAccounts` adds are the named ones the group does not
/// bill yet, decided from that same membership — so naming an account the group already
/// bills adds nothing and counts it once, whatever else the call names.
#[tokio::test]
async fn associating_an_account_the_group_already_bills_adds_nothing() {
    let em = Emulator::new();
    let home = em
        .create_group("MembershipPredicateIdempotent", &[CREATED_MEMBER])
        .await;

    // Rows differ along what the call names beside the member already billed: the member
    // alone, the member twice over two calls, the member beside a newcomer, and the
    // newcomer again once it is a member too.
    let cases: Vec<(&str, Vec<&str>, Vec<&str>)> = vec![
        (
            "only an account the group already bills",
            vec![CREATED_MEMBER],
            vec![CREATED_MEMBER],
        ),
        (
            "the same account once more",
            vec![CREATED_MEMBER],
            vec![CREATED_MEMBER],
        ),
        (
            "an account already billed beside a newcomer",
            vec![CREATED_MEMBER, LATE_MEMBER],
            vec![CREATED_MEMBER, LATE_MEMBER],
        ),
        (
            "both accounts once more, now that both are billed",
            vec![LATE_MEMBER, CREATED_MEMBER],
            vec![CREATED_MEMBER, LATE_MEMBER],
        ),
    ];

    for (case, requested, expected) in cases {
        let (status, body) = em.associate(&home, &requested).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected AssociateAccounts to be served with 200, got {status} \
             with {body:?}"
        );

        let mut expected_members: Vec<String> =
            expected.iter().map(|member| (*member).to_string()).collect();
        expected_members.sort();
        let members = em.members_of(case, &home).await;
        assert_eq!(
            members, expected_members,
            "case {case:?}: expected the group to hold {expected_members:?} exactly once \
             each, got {members:?}"
        );
        let size = em.size_of(case, &home).await;
        let expected_size = i64::try_from(expected_members.len()).unwrap_or(i64::MAX);
        assert_eq!(
            size, expected_size,
            "case {case:?}: expected Size {expected_size}, got {size}"
        );
    }
}
