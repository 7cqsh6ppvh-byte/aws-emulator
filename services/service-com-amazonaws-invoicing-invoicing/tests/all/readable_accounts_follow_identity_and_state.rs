// SPDX-License-Identifier: CC0-1.0

//! WHO `BatchGetInvoiceProfile` may be asked about as this service's state CHANGES, driven
//! end to end over its wire protocol (`POST /` with
//! `X-Amz-Target: Invoicing.BatchGetInvoiceProfile` and an awsJson1_0 body, through the same
//! `MultiServiceRouter` the production router uses).
//!
//! ONE rule, asserted over a table: **the accounts this service answers an invoice profile
//! for are exactly the account the request is signed for plus the accounts a stored
//! configuration links into the requester's organization — "This gets the invoice profile
//! associated with a set of accounts. The accounts must be linked accounts under the requester
//! management account organization"
//! (`smithy_query(query="doc", shape="BatchGetInvoiceProfile")`). A caller is authorized for
//! its own account's resources, so the account a request is signed for is readable with no
//! configuration at all; an account id neither that nor a configuration puts in the
//! organization is one the requester holds no access to, and naming it refuses the request
//! WHOLE with the modelled 403 `AccessDeniedException` naming the first such id in request
//! order.**
//!
//! The INVARIANT each step asserts is that the readable set is exactly `{the account the
//! request is signed for} ∪ {the accounts state links}` at that moment: the identity the
//! request is signed for is one of the ids the table carries and stays readable through every
//! step, while every other id becomes readable exactly when a configuration links it and stops
//! being readable when the configuration that linked it is gone. The steps walk
//! state through the writes that change that set — a create that links accounts, an update that
//! drops one from a rule, a delete that takes a unit's accounts with it — and after each one the
//! whole table of ids is asked again, in several batch shapes, so no answer can be a leftover of
//! the step before.
//!
//! The harness (`emulator`, `call`) is the one `wire_envelope_and_error_detail` builds;
//! `tests/all/main.rs` picks this file up, so it is reached through `crate::<suite>`.

use serde_json::{json, Value};
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

use crate::wire_envelope_and_error_detail::{call, emulator};

/// The account the caller authenticates as: read from the one source of truth for the
/// identity this emulator presents rather than spelled as a literal.
fn own_account() -> String {
    engine::emulator_account_id().to_string()
}

/// An account id of the modelled `AccountIdString` form (`@pattern ^\d{12}$`), derived from a
/// row index. The offset keeps every generated id distinct from the caller's own account,
/// which is all zeroes.
fn account(index: usize) -> String {
    format!("{:012}", 400 + index)
}

/// The message this service states for an account the requester may not be answered for:
/// built from the request — the account the caller authenticates as, and the account it was
/// refused.
fn not_authorized_message(refused: &str) -> String {
    format!(
        "Account {} is not authorized to access resources for account {refused}",
        own_account()
    )
}

/// `BatchGetInvoiceProfile` for `accounts`.
async fn batch_get(router: &MultiServiceRouter, accounts: &[String]) -> (u16, Value) {
    let answered = call(
        router,
        "BatchGetInvoiceProfile",
        &json!({"AccountIds": accounts}),
    )
    .await;
    (answered.status, answered.body)
}

/// The `AccountId` of each reported profile, in the order they were reported.
fn reported_accounts(case: &str, body: &Value) -> Vec<String> {
    body.get("Profiles")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: expected a Profiles list in {body}"))
        .iter()
        .map(|profile| {
            profile
                .get("AccountId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: expected an AccountId in {profile}"))
                .to_string()
        })
        .collect()
}

/// Create an invoice unit naming `receiver` and `linked`, and answer its ARN.
async fn create_unit(
    router: &MultiServiceRouter,
    name: &str,
    receiver: &str,
    linked: &[String],
) -> String {
    let answered = call(
        router,
        "CreateInvoiceUnit",
        &json!({
            "Name": name,
            "InvoiceReceiver": receiver,
            "TaxInheritanceDisabled": false,
            "Rule": {"LinkedAccounts": linked},
            "ClientToken": format!("membership-{name}"),
        }),
    )
    .await;
    assert_eq!(
        answered.status, 200,
        "creating {name} must succeed, got {answered:?}"
    );
    answered
        .member("InvoiceUnitArn")
        .unwrap_or_else(|| panic!("expected an InvoiceUnitArn in {:?}", answered.body))
        .to_string()
}

/// Assert `requested` is answered with a profile per account asked about, in the order the
/// request first names each one.
async fn assert_reported(router: &MultiServiceRouter, case: &str, requested: &[String]) {
    let (status, body) = batch_get(router, requested).await;
    assert_eq!(
        status, 200,
        "case {case:?} ({requested:?}): expected HTTP 200, got {status} {body}"
    );
    let mut expected: Vec<String> = Vec::new();
    for id in requested {
        if !expected.contains(id) {
            expected.push(id.clone());
        }
    }
    let actual = reported_accounts(case, &body);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected profiles for {expected:?}, got {actual:?}"
    );
}

/// Assert `requested` is refused WHOLE with the modelled 403 naming `refused`.
async fn assert_refused(
    router: &MultiServiceRouter,
    case: &str,
    requested: &[String],
    refused: &str,
) {
    let (status, body) = batch_get(router, requested).await;
    assert_eq!(
        status, 403,
        "case {case:?} ({requested:?}): expected HTTP 403, got {status} {body}"
    );
    let code = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default();
    assert_eq!(
        code, "AccessDeniedException",
        "case {case:?}: expected the modelled AccessDeniedException, got {body}"
    );
    let expected = not_authorized_message(refused);
    assert_eq!(
        body.get("message")
            .or_else(|| body.get("Message"))
            .and_then(Value::as_str),
        Some(expected.as_str()),
        "case {case:?}: expected the message {expected:?}, got {body}"
    );
    assert!(
        body.get("Profiles").is_none(),
        "case {case:?}: a refused batch reports no profiles, got {body}"
    );
}

/// Assert the readable set at this moment IS `linked`: every id of it is answered alone,
/// repeated and beside the others, and every id outside it refuses the whole batch wherever it
/// sits in request order.
async fn assert_readable_set(
    router: &MultiServiceRouter,
    step: &str,
    linked: &[String],
    outsiders: &[String],
) {
    let readable: Vec<String> = linked.to_vec();

    for id in &readable {
        assert_reported(router, &format!("{step}, {id} alone"), std::slice::from_ref(id)).await;
        // `AccountIdList` carries no `@uniqueItems`, so a repeat is admitted and answers one
        // profile per account asked about.
        assert_reported(
            router,
            &format!("{step}, {id} repeated"),
            &[id.clone(), id.clone(), id.clone()],
        )
        .await;
    }
    // `AccountIdList` is `@length(1..1000)`, so there is a batch of every readable id to ask
    // about only while the organization links one.
    if !readable.is_empty() {
        assert_reported(router, &format!("{step}, every readable id"), &readable).await;
        let mut reversed = readable.clone();
        reversed.reverse();
        assert_reported(router, &format!("{step}, in reverse order"), &reversed).await;
    }

    for outsider in outsiders {
        assert_refused(
            router,
            &format!("{step}, {outsider} alone"),
            std::slice::from_ref(outsider),
            outsider,
        )
        .await;
        // A readable account travelling beside it rescues nothing, and the refusal names the
        // first id of the batch the requester holds no access to.
        let mut after = readable.clone();
        after.push(outsider.clone());
        assert_refused(
            router,
            &format!("{step}, {outsider} after every readable id"),
            &after,
            outsider,
        )
        .await;
        let mut before = vec![outsider.clone()];
        before.extend(readable.iter().cloned());
        assert_refused(
            router,
            &format!("{step}, {outsider} before every readable id"),
            &before,
            outsider,
        )
        .await;
    }
}

/// RULE: the account the request is signed for is readable throughout, and every other
/// account is readable exactly while a stored configuration links it.
#[tokio::test]
async fn the_readable_accounts_are_the_caller_and_the_ones_state_links() {
    let router = emulator();
    let own = own_account();
    let receiver = account(1);
    let linked = account(2);
    let dropped = account(3);
    let stranger = account(9);

    // A bare organization links nothing at all: only the account the caller signs with is
    // readable, which it is with no configuration behind it.
    assert_readable_set(
        &router,
        "a bare organization",
        std::slice::from_ref(&own),
        &[
            receiver.clone(),
            linked.clone(),
            dropped.clone(),
            stranger.clone(),
        ],
    )
    .await;

    // A create is what admits the accounts it names — as the unit's receiver and as its
    // rule's linked accounts — beside the account the caller signs with.
    let arn = create_unit(
        &router,
        "first-unit",
        &receiver,
        &[linked.clone(), dropped.clone()],
    )
    .await;
    assert_readable_set(
        &router,
        "after a create links three accounts",
        &[
            own.clone(),
            receiver.clone(),
            linked.clone(),
            dropped.clone(),
        ],
        std::slice::from_ref(&stranger),
    )
    .await;

    // An update that drops an account from the rule leaves that unit's rule, not the
    // organization: the configuration naming it is retained, so it stays readable.
    let updated = call(
        &router,
        "UpdateInvoiceUnit",
        &json!({
            "InvoiceUnitArn": arn,
            "Rule": {"LinkedAccounts": [linked.clone()]},
            "ClientToken": "membership-update",
        }),
    )
    .await;
    assert_eq!(
        updated.status, 200,
        "updating the unit must succeed, got {updated:?}"
    );
    assert_readable_set(
        &router,
        "after an update drops one account from the rule",
        &[
            own.clone(),
            receiver.clone(),
            linked.clone(),
            dropped.clone(),
        ],
        std::slice::from_ref(&stranger),
    )
    .await;

    // A delete takes the unit's accounts with it: every id the unit named stops being
    // readable, while the account the caller signs with is readable still — no configuration
    // admitted it in the first place.
    let deleted = call(
        &router,
        "DeleteInvoiceUnit",
        &json!({"InvoiceUnitArn": arn, "ClientToken": "membership-delete"}),
    )
    .await;
    assert_eq!(
        deleted.status, 200,
        "deleting the unit must succeed, got {deleted:?}"
    );
    assert_readable_set(
        &router,
        "after the unit is deleted",
        std::slice::from_ref(&own),
        &[receiver, linked, dropped, stranger],
    )
    .await;

    // Reading profiles changed nothing a later caller sees: the write-free read of the
    // account the caller signs with answers exactly as the first one did.
    assert_reported(
        &router,
        "the own account, read again after every step",
        std::slice::from_ref(&own),
    )
    .await;
}
