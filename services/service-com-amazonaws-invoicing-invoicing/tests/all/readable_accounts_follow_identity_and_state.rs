// SPDX-License-Identifier: CC0-1.0

//! WHO `BatchGetInvoiceProfile` may be asked about as this service's state CHANGES, driven
//! end to end over its wire protocol (`POST /` with
//! `X-Amz-Target: Invoicing.BatchGetInvoiceProfile` and an awsJson1_0 body, through the same
//! `MultiServiceRouter` the production router uses).
//!
//! ONE rule, asserted over a table: **the accounts this service answers an invoice profile
//! for are the requester's OWN account and every other account a stored configuration links
//! into its organization — "This gets the invoice profile associated with a set of accounts.
//! The accounts must be linked accounts under the requester management account organization"
//! (`smithy_query(query="doc", shape="BatchGetInvoiceProfile")`). The account a request is
//! signed for is that organization's management account, which the requester administers, so
//! its identity authorizes it for its own account's resources whatever state holds; an
//! account id that is neither is one the requester holds no access to, and naming it refuses
//! the request WHOLE with the modelled 403 `AccessDeniedException` naming the first such id in
//! request order.**
//!
//! The INVARIANT each step asserts is that the readable set is exactly `{the own account} ∪
//! {the accounts state links}` at that moment: the own account is readable from the first call
//! against a bare organization and stays readable through every write, while every other id
//! becomes readable exactly when a configuration links it and stops being readable when the
//! configuration that linked it is gone. The steps walk state through the writes that change
//! that set — a create that links accounts, an update that drops one from a rule, a delete
//! that takes a unit's accounts with it — and after each one the whole table of ids is asked
//! again, in several batch shapes, so no answer can be a leftover of the step before.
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

/// Assert the readable set at this moment IS `{the own account} ∪ linked`: every id of it is
/// answered alone, repeated and beside the others, and every id outside it refuses the whole
/// batch wherever it sits in request order.
async fn assert_readable_set(
    router: &MultiServiceRouter,
    step: &str,
    linked: &[String],
    outsiders: &[String],
) {
    let own = own_account();
    let mut readable = vec![own.clone()];
    readable.extend(linked.iter().cloned());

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
    assert_reported(router, &format!("{step}, every readable id"), &readable).await;
    let mut reversed = readable.clone();
    reversed.reverse();
    assert_reported(router, &format!("{step}, in reverse order"), &reversed).await;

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

/// RULE: the requester's own account is readable whatever state holds, and every other
/// account exactly while a stored configuration links it.
#[tokio::test]
async fn the_readable_accounts_are_the_own_one_and_the_ones_state_links() {
    let router = emulator();
    let own = own_account();
    let receiver = account(1);
    let linked = account(2);
    let dropped = account(3);
    let stranger = account(9);

    // A bare organization links nothing at all: the caller's own account is readable because
    // of the identity it signs with, and no other id is.
    assert_readable_set(
        &router,
        "a bare organization",
        &[],
        &[receiver.clone(), linked.clone(), dropped.clone(), stranger.clone()],
    )
    .await;

    // A create is what admits the accounts it names — as the unit's receiver and as its
    // rule's linked accounts — and changes nothing about the caller's own.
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
        &[receiver.clone(), linked.clone(), dropped.clone()],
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
        &[receiver.clone(), linked.clone(), dropped.clone()],
        std::slice::from_ref(&stranger),
    )
    .await;

    // A delete takes the unit's accounts with it: every id the unit named stops being
    // readable, and the caller's own account is answered as it was from the first call.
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
        &[],
        &[receiver, linked, dropped, stranger],
    )
    .await;

    // Reading profiles changed nothing a later caller sees: the one write-free read of the
    // own account answers exactly as the first one did.
    assert_reported(
        &router,
        "the own account, read again after every step",
        std::slice::from_ref(&own),
    )
    .await;
}
