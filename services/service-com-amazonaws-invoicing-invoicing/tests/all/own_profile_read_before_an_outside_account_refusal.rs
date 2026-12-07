// SPDX-License-Identifier: CC0-1.0

//! The SEQUENCE a client performs when it reads its own invoice profile: resolve the
//! account it authenticates as, ask `BatchGetInvoiceProfile` about that account alone, then
//! ask about it again with another account id beside it. Driven end to end over this
//! service's wire protocol (`POST /` with
//! `X-Amz-Target: Invoicing.BatchGetInvoiceProfile` and an awsJson1_0 body, through the same
//! `MultiServiceRouter` the production router uses).
//!
//! The rule under test: an account is answered with an invoice profile exactly while this
//! service's state links it into the requester's organization — the operation is documented for
//! "the accounts \[that\] must be linked
//! accounts under the requester
//! management account organization"
//! (`smithy_query(query="doc", shape="BatchGetInvoiceProfile")`), and the management account a
//! request is signed for is not a LINKED account of the organization it manages, so
//! authenticating admits nothing by itself — while any account id the
//! organization does not contain refuses the request WHOLE with the modelled 403
//! `AccessDeniedException`, whose two variable parts are the account the caller
//! authenticates as and the FIRST id in request order that is not readable. Neither answer
//! writes anything: the same request answers the same way before and after the other one.
//!
//! What the rows span: the state the organization is in when the sequence runs (nothing
//! stored at all, which is how a client first meets the operation; unrelated units; a unit
//! that links the caller's own account), the id of the account beside the caller's own
//! (several well-formed `AccountIdString` values), how many such ids travel and in which
//! order, and the size of the batch they travel in, up to the modelled list maximum.
//!
//! This is the one shape the suites beside it do not drive as a sequence from a bare
//! organization: `own_account_and_request_derived_refusals.rs` mixes the caller's own
//! account with an outsider only after a unit has been written, and
//! `the_requester_reads_its_own_account.rs` asks about the caller's own account and about
//! outsiders in separate batches.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

/// The modelled maximum of `AccountIdList` (`@length(1..1000)`,
/// `smithy_query(query="operation", operation="BatchGetInvoiceProfile")`), so the sequence
/// is driven at the largest batch a request may carry as well as at a single id.
const MAX_ACCOUNT_IDS: usize = 1000;

/// A router carrying only this service, over one shared engine — the same assembly the
/// production router performs, minus the other services.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signing is the router's concern, not this slice's: drive the operations unsigned.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_invoicing_invoicing::EmulatedService::new(
        engine,
    ));
    router
}

/// One awsJson1_0 request, returning the HTTP status and the parsed body.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("x-amz-target", format!("Invoicing.{operation}"))
        .header("content-type", "application/x-amz-json-1.0")
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a valid request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The same call, asserting it succeeded.
async fn ok(router: &MultiServiceRouter, operation: &str, body: &Value) -> Value {
    let (status, parsed) = call(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {operation} {body}: expected HTTP 200, got {status} {parsed}"
    );
    parsed
}

/// The wire error code of a failure body (`__type` on the awsJson protocols), without the
/// shape's namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The explanatory text of a failure body, under either case of the message key.
fn error_text(body: &Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The account the caller authenticates as — what a client resolves before this sequence —
/// read from the one source of truth for the identity this emulator presents rather than
/// spelled as a literal.
fn own_account() -> String {
    engine::emulator_account_id().to_string()
}

/// Well-formed account ids of the modelled `AccountIdString` form (`@pattern ^\d{12}$`,
/// `smithy_query(query="shape", shape="AccountIdString")`) that no configuration of these
/// rows links, so each is an account the requester's organization does not contain. They
/// span the form: a repeated digit, the largest value, the smallest one that is not the
/// caller's own, and an ordinary mixed-digit id.
fn outside_accounts() -> [String; 4] {
    [
        "111111111111".to_string(),
        "999999999999".to_string(),
        "000000000001".to_string(),
        "123456789012".to_string(),
    ]
}

/// An account id this suite's stored configurations may name, derived from a row index. The
/// offset keeps every generated id distinct from the caller's own account (all zeroes) and
/// from every id in [`outside_accounts`].
fn account(index: usize) -> String {
    format!("{:012}", 700 + index)
}

/// The message this service states for an account the requester may not be answered for:
/// the account the caller authenticates as, then the account it was refused.
fn not_authorized_message(requester: &str, refused: &str) -> String {
    format!("Account {requester} is not authorized to access resources for account {refused}")
}

/// `BatchGetInvoiceProfile` for `accounts`.
async fn batch_get(router: &MultiServiceRouter, accounts: &[String]) -> (u16, Value) {
    call(
        router,
        "BatchGetInvoiceProfile",
        &json!({"AccountIds": accounts}),
    )
    .await
}

/// Create one invoice unit naming `receiver` and linking `linked`.
async fn create_unit(router: &MultiServiceRouter, name: &str, receiver: &str, linked: &[String]) {
    ok(
        router,
        "CreateInvoiceUnit",
        &json!({
            "Name": name,
            "InvoiceReceiver": receiver,
            "TaxInheritanceDisabled": false,
            "Rule": {"LinkedAccounts": linked},
            "ClientToken": format!("own-profile-sequence-{name}"),
        }),
    )
    .await;
}

/// What this service's state holds when the sequence runs. It decides which accounts are
/// readable — the account the caller authenticates as among them, which needs a configuration
/// naming it just as any other id does.
#[derive(Debug, Clone, Copy)]
enum Organization {
    /// Nothing stored at all: no invoice unit names any account, which is the state a
    /// freshly booted emulator serves and how a client first meets this operation.
    Bare,
    /// Invoice units that name other accounts only.
    UnitsNamingOtherAccounts,
    /// An invoice unit that links the caller's own account, which is what makes it readable.
    AUnitLinkingTheOwnAccount,
}

/// Every arrangement, so the class is stated in one place.
const ORGANIZATIONS: [Organization; 3] = [
    Organization::Bare,
    Organization::UnitsNamingOtherAccounts,
    Organization::AUnitLinkingTheOwnAccount,
];

/// Put this service's state into `organization`, returning every account it links into the
/// organization — the readable set at that moment, the caller's own account included where a
/// configuration names it.
async fn arrange(router: &MultiServiceRouter, organization: Organization) -> Vec<String> {
    let own = own_account();
    match organization {
        Organization::Bare => Vec::new(),
        Organization::UnitsNamingOtherAccounts => {
            create_unit(router, "others-only", &account(1), &[account(2), account(3)]).await;
            vec![account(1), account(2), account(3)]
        }
        Organization::AUnitLinkingTheOwnAccount => {
            create_unit(
                router,
                "links-the-own-account",
                &account(1),
                &[own.clone(), account(2)],
            )
            .await;
            vec![account(1), account(2), own]
        }
    }
}

/// Assert `requested` was answered with one profile per account asked about, in the order
/// the request first names it, and nothing else.
async fn assert_reported(
    router: &MultiServiceRouter,
    label: &str,
    requested: &[String],
    expected: &[String],
) -> (u16, Value) {
    let (status, body) = batch_get(router, requested).await;
    assert_eq!(
        status, 200,
        "case {label}: expected HTTP 200 for {} account ids, got {status} {body}",
        requested.len()
    );
    let profiles = body
        .get("Profiles")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {label}: expected a Profiles list, got {body}"));
    let actual: Vec<String> = profiles
        .iter()
        .map(|profile| {
            assert_eq!(
                profile.as_object().map(|members| members.len()),
                Some(1),
                "case {label}: a profile reports the account it is about alone, got {profile}"
            );
            profile
                .get("AccountId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {label}: expected an AccountId in {profile}"))
                .to_string()
        })
        .collect();
    assert_eq!(
        actual, expected,
        "case {label}: expected profiles for {expected:?}, got {actual:?}"
    );
    (status, body)
}

/// Assert `requested` was refused WHOLE with the modelled 403 naming the caller as the
/// requester and `refused` as the account it may not read.
async fn assert_refused(
    router: &MultiServiceRouter,
    label: &str,
    requested: &[String],
    refused: &str,
) -> (u16, Value) {
    let own = own_account();
    let (status, body) = batch_get(router, requested).await;
    assert_eq!(
        status, 403,
        "case {label}: expected HTTP 403 for {} account ids, got {status} {body}",
        requested.len()
    );
    assert_eq!(
        error_code(&body),
        "AccessDeniedException",
        "case {label}: expected the modelled AccessDeniedException, got {body}"
    );
    let expected = not_authorized_message(&own, refused);
    let actual = error_text(&body);
    assert_eq!(
        actual, expected,
        "case {label}: expected the message {expected:?}, got {actual:?}"
    );
    // The two variable parts are read back out of the sentence the way a client parses it:
    // the requester, and the account the request named that the organization does not
    // contain — which is the id a client asks for in order to learn which one it may not
    // read.
    let named = actual
        .strip_prefix("Account ")
        .and_then(|tail| tail.split_once(" is not authorized to access resources for account "));
    assert_eq!(
        named,
        Some((own.as_str(), refused)),
        "case {label}: the refusal must name the requester and the account it may not read, \
         got {actual:?}"
    );
    assert!(
        body.get("Profiles").is_none(),
        "case {label}: a refused batch reports no profiles, got {body}"
    );
    (status, body)
}

/// RULE: a client that resolves the account it authenticates as and asks for that account's
/// invoice profile is answered exactly while a stored configuration links that account, and
/// refused by name otherwise; adding an account id the
/// organization does not contain
/// refuses the WHOLE request with the modelled 403 naming the first id in request order the
/// requester may not read; and the first read answers exactly the same way afterwards, because
/// neither call writes.
#[tokio::test]
async fn the_caller_reads_its_own_profile_only_where_state_links_it() {
    let own = own_account();
    let outsiders = outside_accounts();

    for organization in ORGANIZATIONS {
        let router = emulator();
        // Exactly what this arrangement left readable, which is what every row below is
        // held against: the accounts state links, the caller's own among them only where a
        // configuration names it.
        let readable = arrange(&router, organization).await;
        let linked: Vec<String> = readable.iter().filter(|id| **id != own).cloned().collect();

        // The first call of the sequence: the caller's own account, alone.
        let own_label = format!("{organization:?}, the caller's own account alone");
        let own_alone = if readable.contains(&own) {
            assert_reported(
                &router,
                &own_label,
                std::slice::from_ref(&own),
                std::slice::from_ref(&own),
            )
            .await
        } else {
            assert_refused(&router, &own_label, std::slice::from_ref(&own), &own).await
        };

        // The second call, once per row: the caller's own account with ids beside it that
        // the organization does not contain, in each arrangement of the batch. Whichever id
        // of the batch comes first without being readable is the one the refusal names.
        let mut rows: Vec<(String, Vec<String>)> = vec![
            (
                "an outside id after the own account".to_string(),
                vec![own.clone(), outsiders[0].clone()],
            ),
            (
                "an outside id before the own account".to_string(),
                vec![outsiders[1].clone(), own.clone()],
            ),
            (
                "several outside ids, the first of them named".to_string(),
                vec![
                    own.clone(),
                    outsiders[2].clone(),
                    outsiders[3].clone(),
                    outsiders[0].clone(),
                ],
            ),
            (
                // `AccountIdList` carries no `@uniqueItems`, so a repeat is admitted.
                "an outside id among repeats of the own account".to_string(),
                vec![
                    own.clone(),
                    own.clone(),
                    outsiders[3].clone(),
                    own.clone(),
                    outsiders[1].clone(),
                ],
            ),
            (
                "an outside id last of a batch at the modelled list maximum".to_string(),
                {
                    let mut batch = vec![own.clone(); MAX_ACCOUNT_IDS - 1];
                    batch.push(outsiders[0].clone());
                    batch
                },
            ),
        ];
        if let Some(member) = linked.first() {
            rows.push((
                "an outside id after the own account and a linked account".to_string(),
                vec![own.clone(), member.clone(), outsiders[1].clone()],
            ));
            rows.push((
                "an outside id before the own account and a linked account".to_string(),
                vec![outsiders[2].clone(), own.clone(), member.clone()],
            ));
        }

        for (shape, requested) in rows {
            let label = format!("{organization:?}, {shape}");
            let refused = requested
                .iter()
                .find(|id| !readable.contains(id))
                .unwrap_or_else(|| panic!("case {label}: the row must carry an unreadable id"))
                .clone();
            assert_refused(&router, &label, &requested, &refused).await;
        }

        // The accounts this arrangement links are readable, which is what makes the refusals
        // above about the ids the organization does not contain rather than about the batch's
        // size or its shape.
        if !readable.is_empty() {
            assert_reported(
                &router,
                &format!("{organization:?}, every account state links"),
                &readable,
                &readable,
            )
            .await;
        }

        // Neither half of the sequence wrote: the first call answers exactly as it did, and
        // the invoice units are what they were.
        let own_again = if readable.contains(&own) {
            assert_reported(
                &router,
                &format!("{organization:?}, the caller's own account after the refusals"),
                std::slice::from_ref(&own),
                std::slice::from_ref(&own),
            )
            .await
        } else {
            assert_refused(
                &router,
                &format!("{organization:?}, the caller's own account after the refusals"),
                std::slice::from_ref(&own),
                &own,
            )
            .await
        };
        assert_eq!(
            own_alone, own_again,
            "case {organization:?}: the own-account read must answer identically after the \
             refusals, got {own_alone:?} then {own_again:?}"
        );
    }
}

/// RULE, the state half: an account id is readable exactly when a
/// stored configuration links it into the organization, so a create is what turns the very same
/// refused batch into an answer and a delete takes that membership with it again — the account
/// the caller authenticates as being refused before any configuration names it and answered
/// once one does.
#[tokio::test]
async fn a_configuration_is_what_admits_an_id_the_callers_own_included() {
    let router = emulator();
    let own = own_account();
    let subject = outside_accounts()[0].clone();
    let batch = [own.clone(), subject.clone()];

    // No configuration exists yet: nothing is readable, so the batch is refused naming the
    // FIRST id in request order — the account the request is signed for.
    assert_refused(
        &router,
        "the own account before any configuration",
        std::slice::from_ref(&own),
        &own,
    )
    .await;
    assert_refused(&router, "before any configuration", &batch, &own).await;

    // A configuration naming the account the caller authenticates as is what admits it, and
    // the batch is then refused naming the other id.
    create_unit(
        &router,
        "links-the-own-account",
        &account(2),
        std::slice::from_ref(&own),
    )
    .await;
    assert_reported(
        &router,
        "the own account after a create names it",
        std::slice::from_ref(&own),
        std::slice::from_ref(&own),
    )
    .await;
    assert_refused(&router, "before the subject is linked", &batch, &subject).await;

    let created = ok(
        &router,
        "CreateInvoiceUnit",
        &json!({
            "Name": "admits-the-subject",
            "InvoiceReceiver": account(1),
            "TaxInheritanceDisabled": false,
            "Rule": {"LinkedAccounts": [subject.clone()]},
            "ClientToken": "own-profile-sequence-admits",
        }),
    )
    .await;
    let arn = created
        .get("InvoiceUnitArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected an InvoiceUnitArn in {created}"))
        .to_string();

    assert_reported(&router, "after the create links it", &batch, &batch).await;

    ok(
        &router,
        "DeleteInvoiceUnit",
        &json!({"InvoiceUnitArn": arn, "ClientToken": "own-profile-sequence-delete"}),
    )
    .await;

    // The unit is gone, so its accounts left the organization with it — while the account the
    // caller authenticates as is answered still, its own configuration being untouched.
    assert_refused(&router, "after the delete retires the unit", &batch, &subject).await;
    assert_reported(
        &router,
        "the caller's own account after the delete",
        std::slice::from_ref(&own),
        std::slice::from_ref(&own),
    )
    .await;
}
