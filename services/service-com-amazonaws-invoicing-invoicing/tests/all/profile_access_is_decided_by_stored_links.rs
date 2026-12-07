// SPDX-License-Identifier: CC0-1.0

//! WHAT decides whether `BatchGetInvoiceProfile` answers for an account id, driven end to end
//! over this service's wire protocol (`POST /` with
//! `X-Amz-Target: Invoicing.BatchGetInvoiceProfile` and an awsJson1_0 body, through the same
//! `MultiServiceRouter` the production router uses).
//!
//! RULE: **an invoicing read is authorized for the accounts this service's state records as
//! LINKED accounts of the requester's organization, and for no other — the operation is
//! documented "This gets the invoice profile associated with a set of accounts. The accounts
//! must be linked accounts under the requester management account organization"
//! (`smithy_query(query="doc", shape="BatchGetInvoiceProfile")`), and authenticating admits
//! no account on its own: the account a request is signed for is the management account of
//! the organization it manages rather than a linked account of it, so every id, the caller's
//! own included, is answered exactly when a stored configuration links it. A request naming an
//! account outside that set is refused WHOLE with the modelled `AccessDeniedException`
//! (HTTP 403), naming the requester and the FIRST id in request order it may not read, and
//! reports no `Profiles` member at all.**
//!
//! The rows span what the rule generalises over: WHICH id is asked about (the one the request
//! is signed for, and other ids spanning the `AccountIdString` form — the smallest and largest
//! values, a repeated digit, an ordinary mixed-digit id), WHERE state does or does not name it
//! (nowhere, an invoice unit's `InvoiceReceiver`, a rule's `LinkedAccounts` — sole, one of
//! several, or in a configuration a later update superseded —, only in a unit deleted again,
//! only as a `BillSourceAccounts` entry) and the SHAPE of the batch it travels in (alone,
//! repeated, first, last, among readable ids, up to the modelled list maximum).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::multi_service_router::MultiServiceRouter;

/// The modelled maximum of `AccountIdList` (`@length(1..1000)`,
/// `smithy_query(query="operation", operation="BatchGetInvoiceProfile")`), so the rule is
/// driven at the largest batch a request may carry.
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

/// The account the caller authenticates as, read from the one source of truth for the identity
/// this emulator presents rather than spelled as a literal.
fn own_account() -> String {
    engine::emulator_account_id().to_string()
}

/// An account id of the modelled `AccountIdString` form (`@pattern ^\d{12}$`,
/// `smithy_query(query="shape", shape="AccountIdString")`), derived from a row index. The
/// offset keeps every generated id distinct from the account the caller authenticates as,
/// which is all zeroes, and from the ids [`SUBJECT_IDS`] carries.
fn account(index: usize) -> String {
    format!("{:012}", 600 + index)
}

/// The refusal sentence: the requester, then the account it may not read.
fn not_authorized_message(refused: &str) -> String {
    format!(
        "Account {} is not authorized to access resources for account {refused}",
        own_account()
    )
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

/// The `AccountId` of each reported profile, in the order they were reported.
fn reported_accounts(label: &str, body: &Value) -> Vec<String> {
    body.get("Profiles")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {label}: expected a Profiles list in {body}"))
        .iter()
        .map(|profile| {
            profile
                .get("AccountId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {label}: expected an AccountId in {profile}"))
                .to_string()
        })
        .collect()
}

/// Create one invoice unit naming `receiver`, `linked` and `bill_source`, returning its ARN.
async fn create_unit(
    router: &MultiServiceRouter,
    name: &str,
    receiver: &str,
    linked: &[String],
    bill_source: &[String],
) -> String {
    let mut rule = serde_json::Map::new();
    if !linked.is_empty() {
        rule.insert("LinkedAccounts".to_string(), json!(linked));
    }
    if !bill_source.is_empty() {
        rule.insert("BillSourceAccounts".to_string(), json!(bill_source));
    }
    let created = ok(
        router,
        "CreateInvoiceUnit",
        &json!({
            "Name": name,
            "InvoiceReceiver": receiver,
            "TaxInheritanceDisabled": false,
            "Rule": Value::Object(rule),
            "ClientToken": format!("stored-links-{name}"),
        }),
    )
    .await;
    created
        .get("InvoiceUnitArn")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("expected an InvoiceUnitArn in {created}"))
        .to_string()
}

/// Assert `requested` was answered with one profile per account asked about, in the order the
/// request first names it.
async fn assert_reported(router: &MultiServiceRouter, label: &str, requested: &[String]) {
    let (status, body) = batch_get(router, requested).await;
    assert_eq!(
        status, 200,
        "case {label}: expected HTTP 200 for {} account ids, got {status} {body}",
        requested.len()
    );
    let mut expected: Vec<String> = Vec::new();
    for id in requested {
        if !expected.contains(id) {
            expected.push(id.clone());
        }
    }
    let actual = reported_accounts(label, &body);
    assert_eq!(
        actual, expected,
        "case {label}: expected profiles for {expected:?}, got {actual:?}"
    );
}

/// Assert `requested` was refused WHOLE with the modelled 403 naming `refused`.
async fn assert_refused(
    router: &MultiServiceRouter,
    label: &str,
    requested: &[String],
    refused: &str,
) {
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
    let expected = not_authorized_message(refused);
    let actual = error_text(&body);
    assert_eq!(
        actual, expected,
        "case {label}: expected the message {expected:?}, got {actual:?}"
    );
    assert!(
        body.get("Profiles").is_none(),
        "case {label}: a refused request reports no profiles at all, got {body}"
    );
}

/// Where a stored configuration can name an account, and the ways state can stop naming it:
/// the two members that link an account into the organization (an invoice unit's
/// `InvoiceReceiver`, and an invoice-unit rule's `LinkedAccounts`,
/// `smithy_query(query="shape", shape="InvoiceUnitRule")`), plus `BillSourceAccounts`, which
/// the model documents as accounts that "can be payer accounts from other organizations".
#[derive(Debug, Clone, Copy)]
enum Named {
    /// A freshly booted emulator: no invoice unit at all, which is the state the recorded
    /// refusal of this operation was answered against.
    NoConfigurationAtAll,
    /// Configurations exist, naming other accounts only.
    OnlyOtherAccounts,
    /// The subject is an invoice unit's `InvoiceReceiver`.
    AsInvoiceReceiver,
    /// The subject is the sole entry of a rule's `LinkedAccounts`.
    AsSoleLinkedAccount,
    /// The subject is one entry among several of a rule's `LinkedAccounts`.
    AsOneLinkedAccountOfSeveral,
    /// The subject is named by a configuration a later `UpdateInvoiceUnit` superseded: it left
    /// that unit's rule, not the organization, and the configuration naming it is retained.
    InASupersededRule,
    /// The only unit naming the subject was deleted again, which takes its accounts with it.
    OnlyInADeletedUnit,
    /// The subject is named only as a `BillSourceAccounts` entry.
    AsBillSourceAccountOnly,
}

/// Every arrangement, so the class is stated in one place.
const ARRANGEMENTS: [Named; 8] = [
    Named::NoConfigurationAtAll,
    Named::OnlyOtherAccounts,
    Named::AsInvoiceReceiver,
    Named::AsSoleLinkedAccount,
    Named::AsOneLinkedAccountOfSeveral,
    Named::InASupersededRule,
    Named::OnlyInADeletedUnit,
    Named::AsBillSourceAccountOnly,
];

impl Named {
    /// Whether this arrangement leaves the subject a LINKED account of the organization, which
    /// is the whole of what decides whether an account is readable — the caller's own id
    /// included.
    fn links_the_subject(self) -> bool {
        matches!(
            self,
            Named::AsInvoiceReceiver
                | Named::AsSoleLinkedAccount
                | Named::AsOneLinkedAccountOfSeveral
                | Named::InASupersededRule
        )
    }
}

/// Apply `arrangement` to `subject`, returning the accounts OTHER than the subject it links
/// into the organization.
async fn arrange(router: &MultiServiceRouter, arrangement: Named, subject: &str) -> Vec<String> {
    match arrangement {
        Named::NoConfigurationAtAll => Vec::new(),
        Named::OnlyOtherAccounts => {
            create_unit(router, "others", &account(1), &[account(2)], &[]).await;
            vec![account(1), account(2)]
        }
        Named::AsInvoiceReceiver => {
            create_unit(router, "subject-receives", subject, &[account(2)], &[]).await;
            vec![account(2)]
        }
        Named::AsSoleLinkedAccount => {
            create_unit(
                router,
                "subject-linked",
                &account(1),
                &[subject.to_string()],
                &[],
            )
            .await;
            vec![account(1)]
        }
        Named::AsOneLinkedAccountOfSeveral => {
            create_unit(
                router,
                "subject-among-several",
                &account(1),
                &[account(2), subject.to_string(), account(3)],
                &[],
            )
            .await;
            vec![account(1), account(2), account(3)]
        }
        Named::InASupersededRule => {
            let arn = create_unit(
                router,
                "subject-superseded",
                &account(1),
                &[account(2), subject.to_string()],
                &[],
            )
            .await;
            ok(
                router,
                "UpdateInvoiceUnit",
                &json!({
                    "InvoiceUnitArn": arn,
                    "Rule": {"LinkedAccounts": [account(2)]},
                    "ClientToken": "stored-links-superseded",
                }),
            )
            .await;
            vec![account(1), account(2)]
        }
        Named::OnlyInADeletedUnit => {
            let arn = create_unit(
                router,
                "subject-retired",
                &account(1),
                &[subject.to_string()],
                &[],
            )
            .await;
            ok(
                router,
                "DeleteInvoiceUnit",
                &json!({"InvoiceUnitArn": arn, "ClientToken": "stored-links-retire"}),
            )
            .await;
            Vec::new()
        }
        Named::AsBillSourceAccountOnly => {
            create_unit(
                router,
                "subject-bill-source",
                &account(1),
                &[account(2)],
                &[subject.to_string()],
            )
            .await;
            vec![account(1), account(2)]
        }
    }
}

/// The ids every arrangement is driven around: the account the request is signed for, and
/// others spanning the modelled `AccountIdString` form — the smallest value that is not the
/// caller's own, the largest, a repeated digit and an ordinary mixed-digit id.
fn subject_ids() -> Vec<(&'static str, String)> {
    vec![
        ("the account the request is signed for", own_account()),
        ("the smallest other id", "000000000001".to_string()),
        ("the largest id", "999999999999".to_string()),
        ("a repeated digit", "111111111111".to_string()),
        ("an ordinary id", "123456789012".to_string()),
    ]
}

/// RULE: an account id is readable exactly where a stored configuration links it into the
/// organization, the id the request is signed for no differently from any other — the identity
/// admits nothing by itself.
#[tokio::test]
async fn an_account_is_readable_exactly_where_a_configuration_links_it() {
    for (subject_label, subject) in subject_ids() {
        // The first row is the id the request is signed for and every other row is an id that
        // is not, so the rows together state that the answer turns on the links alone rather
        // than on which id was asked for.
        if subject_label != "the account the request is signed for" {
            assert_ne!(
                subject,
                own_account(),
                "case {subject_label}: this row is about an id other than the one the request \
                 is signed for"
            );
        }
        for arrangement in ARRANGEMENTS {
            let router = emulator();
            let others = arrange(&router, arrangement, &subject).await;
            let label = format!("{arrangement:?}, {subject_label} ({subject})");
            for other in &others {
                assert_ne!(
                    *other, subject,
                    "case {label}: the ids the arrangement links beside the subject must be \
                     other accounts"
                );
            }

            // The batch shapes the subject travels in. `AccountIdList` carries no
            // `@uniqueItems`, so a repeat is admitted, and the answer is one profile per
            // account asked about.
            let mut shapes: Vec<(String, Vec<String>)> = vec![
                ("alone".to_string(), vec![subject.clone()]),
                ("repeated".to_string(), vec![subject.clone(); 3]),
                (
                    "at the modelled list maximum".to_string(),
                    vec![subject.clone(); MAX_ACCOUNT_IDS],
                ),
            ];
            if let Some(first_other) = others.first() {
                shapes.push((
                    "after a linked account".to_string(),
                    vec![first_other.clone(), subject.clone()],
                ));
                shapes.push((
                    "before a linked account".to_string(),
                    vec![subject.clone(), first_other.clone()],
                ));
                let mut among = others.clone();
                among.insert(others.len() / 2, subject.clone());
                shapes.push(("among the linked accounts".to_string(), among));
            }

            for (shape, requested) in shapes {
                let label = format!("{label}, {shape}");
                if arrangement.links_the_subject() {
                    assert_reported(&router, &label, &requested).await;
                } else {
                    // Every other id of these shapes is one the arrangement really linked,
                    // so the subject is the first id in request order the requester may not
                    // read.
                    assert_refused(&router, &label, &requested, &subject).await;
                }
            }

            // The accounts the arrangement linked are readable whatever the subject's own
            // membership is: the decision is per account, from state.
            if !others.is_empty() {
                assert_reported(&router, &format!("{label}, the linked accounts"), &others).await;
            }
        }
    }
}

/// RULE, the ORDER half: the refusal names the first id in request order the requester may not
/// read, and the request is refused whole — so which id a batch is refused for is decided by
/// the readable set (the stored links) and by position.
#[tokio::test]
async fn the_refusal_names_the_first_unreadable_id_in_request_order() {
    let router = emulator();
    let own = own_account();
    let linked = [account(1), account(2)];
    // One configuration links two ordinary accounts; the account the request is signed for is
    // not among them, so it is as unreadable as any other id the configuration leaves out.
    create_unit(&router, "two-linked", &linked[0], &[linked[1].clone()], &[]).await;
    let outsiders = ["111111111111".to_string(), "999999999999".to_string()];
    // The rows below are about ids the configuration does not link: each has to be an id
    // other than the two it does, and other than the one the request is signed for, or a row
    // would stop being the case it names.
    for outsider in &outsiders {
        assert_ne!(
            *outsider,
            own_account(),
            "case the outsiders: an outsider must not be the account the request is signed for"
        );
        assert!(
            !linked.contains(outsider),
            "case the outsiders: an outsider must be an id the configuration does not link"
        );
    }

    // (label, the batch, the id the refusal must name — None when every id is readable)
    let rows: Vec<(&str, Vec<String>, Option<String>)> = vec![
        (
            "every id readable",
            vec![linked[0].clone(), linked[1].clone()],
            None,
        ),
        ("the signed-for id alone", vec![own.clone()], Some(own.clone())),
        (
            "the signed-for id first, an outsider after it",
            vec![own.clone(), outsiders[0].clone()],
            Some(own.clone()),
        ),
        (
            "the signed-for id after an outsider",
            vec![outsiders[0].clone(), own.clone()],
            Some(outsiders[0].clone()),
        ),
        (
            "the signed-for id after the linked accounts",
            vec![linked[0].clone(), linked[1].clone(), own.clone()],
            Some(own.clone()),
        ),
        (
            "two linked ids and an outsider between them",
            vec![linked[1].clone(), outsiders[1].clone(), linked[0].clone()],
            Some(outsiders[1].clone()),
        ),
        (
            "repeats of the signed-for id before an outsider",
            vec![
                own.clone(),
                own.clone(),
                outsiders[0].clone(),
                linked[0].clone(),
            ],
            Some(own.clone()),
        ),
        (
            "a batch at the modelled list maximum, the outsider last",
            {
                let mut batch = vec![linked[0].clone(); MAX_ACCOUNT_IDS - 1];
                batch.push(outsiders[1].clone());
                batch
            },
            Some(outsiders[1].clone()),
        ),
        (
            "a batch at the modelled list maximum of the signed-for id alone",
            vec![own.clone(); MAX_ACCOUNT_IDS],
            Some(own.clone()),
        ),
        (
            "a batch at the modelled list maximum of a linked id alone",
            vec![linked[1].clone(); MAX_ACCOUNT_IDS],
            None,
        ),
    ];

    for (label, requested, refused) in rows {
        match &refused {
            Some(refused) => assert_refused(&router, label, &requested, refused).await,
            None => assert_reported(&router, label, &requested).await,
        }
    }
}

/// RULE, the read half: the decision comes from state, and the read does
/// not change it — a refused request leaves the invoice units exactly as they were and
/// answers identically when repeated, so no account is admitted by having been asked about.
#[tokio::test]
async fn a_refused_read_admits_nothing_and_writes_nothing() {
    let router = emulator();
    let own = own_account();
    let subject = "111111111111".to_string();

    // A freshly booted emulator holds no configuration at all, so no id is readable — the
    // account the request is signed for included, which is the state the recorded refusal of
    // this operation was answered against.
    let before = ok(&router, "ListInvoiceUnits", &json!({})).await;
    assert_refused(
        &router,
        "no configuration at all, the signed-for account",
        std::slice::from_ref(&own),
        &own,
    )
    .await;
    let first = batch_get(&router, std::slice::from_ref(&subject)).await;
    assert_eq!(
        first,
        batch_get(&router, std::slice::from_ref(&subject)).await,
        "case repeated refusal: the same request must answer identically, got {first:?}"
    );
    assert_refused(
        &router,
        "no configuration at all, another account",
        std::slice::from_ref(&subject),
        &subject,
    )
    .await;
    let after = ok(&router, "ListInvoiceUnits", &json!({})).await;
    assert_eq!(
        before, after,
        "case state after refused reads: ListInvoiceUnits must be unchanged, got {before} then \
         {after}"
    );

    // A create is what admits an account, and it admits exactly the ones it names.
    create_unit(
        &router,
        "admits-both",
        &account(1),
        &[own.clone(), subject.clone()],
        &[],
    )
    .await;
    assert_reported(
        &router,
        "after a create links both",
        &[own.clone(), subject.clone()],
    )
    .await;
    assert_refused(
        &router,
        "after a create links both, an id it does not name",
        &[own.clone(), account(9)],
        &account(9),
    )
    .await;
}
