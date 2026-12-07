// SPDX-License-Identifier: CC0-1.0

//! One organization, two services: reading WHICH account administers the organization in
//! Firewall Manager is the organization's management account's read, and the account that
//! refusal names is the one AWS Organizations reports.
//!
//! RULE: the set of Firewall Manager administrator accounts of an organization, and the
//! `AdminScope` each of them manages, is administration the organization's management
//! account owns — `PutAdminAccount` writes it ("Only the organization's management account
//! can create an Firewall Manager administrator account") and `GetAdminScope` reads it
//! back — so a caller that belongs to an organization it does NOT manage is refused a read
//! of another account's administrative scope with the modelled `InvalidOperationException`
//! (HTTP 400), whose message names the calling account and the account
//! `organizations:DescribeOrganization` reports as `Organization$MasterAccountId`. Two
//! callers are not refused: the organization's own management account, and an account
//! reading ITS OWN scope — neither is performing an action only the management account can
//! perform — and both are answered from the read's own lookup of the account the request
//! names, which for an account that is no administrator is the modelled
//! `ResourceNotFoundException`.
//!
//! Only a cross-service suite can pin this: WHICH organization the caller belongs to, and
//! which account manages it, is the AWS Organizations store's state, and the refusal is
//! Firewall Manager's — so both services are mounted on ONE engine, exactly as
//! `core/router/src/lib.rs` mounts them, and every assertion goes over the awsJson1_1 wire
//! each service publishes.
//!
//! The rows span what the rule generalises over: the account the request names (several
//! forms of the modelled `AWSAccountId` `^[0-9]+$`, length 1..1024 — a 12-digit id, the
//! shortest well-formed id, a long one — plus the caller's own account), the Region the
//! request is signed for, and WHICH organization the caller belongs to (one another
//! account manages, and one the caller created and therefore manages).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The `X-Amz-Target` prefixes the two control planes route on (each crate's
/// `OPERATIONS.md`).
const FMS_TARGET_PREFIX: &str = "AWSFMS_20180101";
const ORGANIZATIONS_TARGET_PREFIX: &str = "AWSOrganizationsV20161128";

/// The Regions every row is driven in: Firewall Manager's administration is the
/// organization's, so which Region a request is signed for selects nothing here.
///
/// `pub(crate)` here and below so a sibling suite of this test target drives the same two
/// control planes through this harness rather than keeping a second copy of it.
pub(crate) const REGIONS: [&str; 2] = ["us-west-2", "eu-central-1"];

/// Account ids the scope read is driven for, spanning the forms the model's `AWSAccountId`
/// admits (`^[0-9]+$`, length 1..1024): a 12-digit id, the shortest well-formed id, and one
/// longer than an account id ever is.
const OTHER_ACCOUNTS: [&str; 3] = ["123456789012", "7", "999999999999999999"];

/// A SigV4 `Authorization` header whose credential scope names `service` in `region` — what
/// routes a request here. The signature is never checked: this router runs with request
/// authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0"
    )
}

/// Firewall Manager and Organizations mounted on ONE engine, as `core/router/src/lib.rs`
/// mounts them: the account this emulator presents, belonging to no organization at all —
/// Organizations is opt-in per account, so mounting its control plane records no
/// membership.
fn build_router() -> MultiServiceRouter {
    build_router_with_engine().0
}

/// [`build_router`], with the shared engine handed back too, for a suite that changes the
/// organization the caller BELONGS to through the store of the service that owns that fact.
pub(crate) fn build_router_with_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_fms_awsfms_20180101::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_organizations_awsorganizationsv20161128::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// [`build_router_with_engine`], with the caller made a MEMBER of an organization another
/// account manages — the topology every management-account-only refusal is served in.
///
/// `pub(crate)` so the sibling suites of this test target reach that topology through this
/// harness rather than keeping a second copy of it.
pub(crate) fn build_member_router() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let (router, engine) = build_router_with_engine();
    join_an_organization_managed_by_another_account(&engine);
    (router, engine)
}

/// Make the caller a MEMBER of an organization another account manages, through the store
/// of the service that OWNS that fact: membership is Organizations' per-account state, and
/// an account belongs to at most one organization, so the membership it holds is replaced
/// rather than added to.
///
/// Written into that store rather than sent as a request, because no request this emulator
/// can be sent establishes it: an account joins an organization it did not create by
/// accepting an invitation, and only that organization's own management account can issue
/// one, while the emulator presents a single account (`engine::emulator_account_id`).
pub(crate) fn join_an_organization_managed_by_another_account(
    engine: &Arc<engine::InMemoryEngine>,
) {
    use service_com_amazonaws_organizations_awsorganizationsv20161128::state;
    let handle = state::service_state(&**engine).expect("the AWS Organizations store");
    let mut store = handle.lock();
    store.clear_membership();
    store.join_member_organization(state::DEFAULT_FEATURE_SET);
}

/// Record that the caller belongs to NO organization, so the organization it manages can be
/// created over the Organizations wire again.
pub(crate) fn leave_every_organization(engine: &Arc<engine::InMemoryEngine>) {
    use service_com_amazonaws_organizations_awsorganizationsv20161128::state;
    let handle = state::service_state(&**engine).expect("the AWS Organizations store");
    handle.lock().clear_membership();
}

/// Record `account` as a member account of the organization the caller manages, through the
/// store of the service that OWNS that fact — the roster Firewall Manager resolves an
/// account against when a request member is documented to name one of the organization's
/// accounts (`PutAdminAccountRequest$AdminAccount`: "The account must be a member of the
/// organization that was onboarded to Firewall Manager by AssociateAdminAccount").
///
/// Written into that store rather than sent as a request for the same reason
/// [`join_an_organization_managed_by_another_account`] is: an account joins an organization
/// by being created in it or by accepting an invitation, and neither `CreateAccount` nor
/// `InviteAccountToOrganization` is implemented yet (each is tracked by its own stub issue),
/// while the emulator presents a single account.
///
/// `pub(crate)` so the sibling suites of this test target put an account in the
/// organization through this one helper rather than keeping a second copy of it.
pub(crate) fn record_member_account(engine: &Arc<engine::InMemoryEngine>, account: &str) {
    use service_com_amazonaws_organizations_awsorganizationsv20161128::state;
    let handle = state::service_state(&**engine).expect("the AWS Organizations store");
    let mut store = handle.lock();
    let organization = store
        .organization
        .as_ref()
        .expect("the caller manages an organization")
        .id
        .clone();
    store.accounts.insert(
        account.to_string(),
        state::AccountRecord {
            id: account.to_string(),
            // The ARN form Organizations itself records, built from that crate's own
            // constants rather than spelled out a second time here.
            arn: engine::emulator_arn(
                state::ARN_SERVICE,
                state::ARN_REGION,
                &format!("account/{organization}/{account}"),
            ),
            email: format!("{account}@example.com"),
            name: format!("Member {account}"),
            status: state::ACCOUNT_STATUS_ACTIVE.to_string(),
            joined_method: state::ACCOUNT_JOINED_METHOD_CREATED.to_string(),
            joined_timestamp: ::aws_smithy_types::DateTime::from(std::time::SystemTime::now()),
        },
    );
}

/// One awsJson1_1 call, returning `(http status, parsed body)`.
async fn call(
    router: &MultiServiceRouter,
    service: &str,
    target_prefix: &str,
    operation: &str,
    region: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{region}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .header("authorization", authorization(service, region))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("build the request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// One Firewall Manager call.
pub(crate) async fn fms(
    router: &MultiServiceRouter,
    operation: &str,
    region: &str,
    body: &Value,
) -> (u16, Value) {
    call(router, "fms", FMS_TARGET_PREFIX, operation, region, body).await
}

/// One AWS Organizations call.
pub(crate) async fn organizations(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    call(
        router,
        "organizations",
        ORGANIZATIONS_TARGET_PREFIX,
        operation,
        "us-east-1",
        body,
    )
    .await
}

/// The account `organizations:DescribeOrganization` reports as the management account of
/// the organization the caller belongs to, read over the wire.
pub(crate) async fn reported_management_account(router: &MultiServiceRouter, case: &str) -> String {
    let (status, body) = organizations(router, "DescribeOrganization", &json!({})).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the caller belongs to an organization, so DescribeOrganization must be \
         served, got {status} with {body}"
    );
    let management = body["Organization"]["MasterAccountId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        management.len() == 12 && management.chars().all(|digit| digit.is_ascii_digit()),
        "case {case:?}: expected a MasterAccountId matching ^\\d{{12}}$, got {body}"
    );
    management
}

/// The modelled error code an awsJson1_1 error envelope carries in `__type`.
pub(crate) fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `Message` an error envelope carries.
pub(crate) fn error_message(body: &Value) -> String {
    body["Message"].as_str().unwrap_or_default().to_string()
}

/// The refusal the live service words for a caller performing an action only the
/// organization's management account can perform: fixed text, with the calling account and
/// the organization's management account taken from state.
pub(crate) fn management_account_refusal(caller: &str, management_account: &str) -> String {
    format!(
        "{caller} is not the management account of the Organization but is attempting to \
         perform an action that only the Organization management account can perform. The \
         Organization management account is {management_account}"
    )
}

/// The account the emulator presents as the caller.
pub(crate) fn caller() -> &'static str {
    engine::emulator_account_id()
}

/// A caller that belongs to an organization it does not manage is refused a read of ANOTHER
/// account's administrative scope with the modelled `InvalidOperationException`, naming
/// itself and the management account Organizations reports — whichever account the request
/// names and whichever Region it is signed for.
#[tokio::test]
async fn reading_another_accounts_admin_scope_is_refused_for_a_member_account() {
    let (router, _engine) = build_member_router();
    let management = reported_management_account(&router, "a member of another organization").await;
    assert_ne!(
        management,
        caller(),
        "the caller must belong to an organization it does not manage for this rule to be \
         about anything"
    );
    let expected = management_account_refusal(caller(), &management);

    for region in REGIONS {
        for account in OTHER_ACCOUNTS {
            let case = format!("GetAdminScope({account}) in {region}");
            // Twice: a refusal is not a one-shot that a repeat turns into an answer.
            for round in 1..=2 {
                let (status, body) =
                    fms(&router, "GetAdminScope", region, &json!({ "AdminAccount": account })).await;
                let code = error_code(&body);
                assert_eq!(
                    (status, code.as_str()),
                    (400, "InvalidOperationException"),
                    "case {case:?}, call {round}: expected the modelled InvalidOperationException, \
                     got {status} / {code:?} with {body}"
                );
                assert_eq!(
                    error_message(&body),
                    expected,
                    "case {case:?}, call {round}: expected the refusal to name the calling \
                     account and the management account Organizations reports, got {body}"
                );
            }
        }
    }

    // The enumeration of the organization's administrators is the same account's, and names
    // the same management account.
    for region in REGIONS {
        let (status, body) = fms(&router, "ListAdminAccountsForOrganization", region, &json!({})).await;
        let code = error_code(&body);
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidOperationException"),
            "case ListAdminAccountsForOrganization in {region}: expected the modelled \
             InvalidOperationException, got {status} / {code:?} with {body}"
        );
        assert_eq!(
            error_message(&body),
            expected,
            "case ListAdminAccountsForOrganization in {region}: expected the same refusal the \
             scope read gives, got {body}"
        );
    }
}

/// The same caller reading ITS OWN administrative scope is not performing a
/// management-account-only action, so it is answered from the read's own lookup: the
/// modelled `ResourceNotFoundException`, naming no account, for an account that is no
/// Firewall Manager administrator.
#[tokio::test]
async fn reading_its_own_admin_scope_is_answered_from_the_reads_own_lookup() {
    let (router, _engine) = build_member_router();
    let management = reported_management_account(&router, "a member of another organization").await;

    for region in REGIONS {
        for round in 1..=2 {
            let (status, body) = fms(
                &router,
                "GetAdminScope",
                region,
                &json!({ "AdminAccount": caller() }),
            )
            .await;
            let code = error_code(&body);
            assert_eq!(
                (status, code.as_str()),
                (400, "ResourceNotFoundException"),
                "case GetAdminScope(the caller's own account) in {region}, call {round}: an \
                 account that is no administrator is this read's own not-found, got {status} / \
                 {code:?} with {body}"
            );
            let message = error_message(&body);
            assert!(
                !message.contains(&management) && !message.contains(caller()),
                "case GetAdminScope(the caller's own account) in {region}, call {round}: the \
                 not-found text names no account, got {message:?}"
            );
        }
    }
}

/// The control, on the other organization the caller can belong to: once it has created an
/// organization of its own it IS that organization's management account, so the same reads
/// of the same accounts are answered from the read's own lookup instead of refused.
#[tokio::test]
async fn the_management_account_reads_every_accounts_admin_scope_from_its_own_lookup() {
    let router = build_router();
    let (status, created) = organizations(&router, "CreateOrganization", &json!({})).await;
    assert_eq!(
        status, 200,
        "setup CreateOrganization: expected 200, got {status} with {created}"
    );
    let management = reported_management_account(&router, "an organization of the caller's own").await;
    assert_eq!(
        management,
        caller(),
        "the account that created the organization is its management account, got {created}"
    );

    for region in REGIONS {
        let mut accounts: Vec<&str> = OTHER_ACCOUNTS.to_vec();
        accounts.push(caller());
        for account in accounts {
            let (status, body) =
                fms(&router, "GetAdminScope", region, &json!({ "AdminAccount": account })).await;
            let code = error_code(&body);
            assert_eq!(
                (status, code.as_str()),
                (400, "ResourceNotFoundException"),
                "case GetAdminScope({account}) in {region} as the management account: expected \
                 this read's own not-found, got {status} / {code:?} with {body}"
            );
        }
    }
}

/// And the refusal is about the caller's standing, not about the request's form or about
/// what Firewall Manager holds: once the organization IS onboarded to Firewall Manager, a
/// member caller is refused the same way, and the administrator the organization does hold
/// is not disclosed to it.
#[tokio::test]
async fn an_onboarded_organization_still_refuses_a_member_accounts_scope_read() {
    let (router, _engine) = build_member_router();
    let management = reported_management_account(&router, "a member of another organization").await;
    let expected = management_account_refusal(caller(), &management);

    let (status, body) = fms(
        &router,
        "AssociateAdminAccount",
        REGIONS[0],
        &json!({ "AdminAccount": caller() }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup AssociateAdminAccount: expected the organization to be onboarded, got {status} \
         with {body}"
    );

    for account in OTHER_ACCOUNTS {
        let (status, body) = fms(
            &router,
            "GetAdminScope",
            REGIONS[0],
            &json!({ "AdminAccount": account }),
        )
        .await;
        let code = error_code(&body);
        assert_eq!(
            (status, code.as_str()),
            (400, "InvalidOperationException"),
            "case GetAdminScope({account}) on an onboarded organization: expected the modelled \
             InvalidOperationException, got {status} / {code:?} with {body}"
        );
        assert_eq!(
            error_message(&body),
            expected,
            "case GetAdminScope({account}) on an onboarded organization: expected the same \
             refusal, got {body}"
        );
    }

    // The administrator the organization holds is still read back by the account it is
    // about, so the refusal above is the admission test and not a missing record.
    let (status, body) = fms(
        &router,
        "GetAdminScope",
        REGIONS[0],
        &json!({ "AdminAccount": caller() }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case GetAdminScope(the caller's own account) on an onboarded organization: the \
         administrator it is about must be reported, got {status} with {body}"
    );
    assert_eq!(
        body["AdminScope"]["AccountScope"]["AllAccountsEnabled"].as_bool(),
        Some(true),
        "case GetAdminScope(the caller's own account) on an onboarded organization: the default \
         administrator's scope is the whole organization, got {body}"
    );
}
