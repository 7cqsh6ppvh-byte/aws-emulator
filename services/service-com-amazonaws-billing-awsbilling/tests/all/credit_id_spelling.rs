// SPDX-License-Identifier: CC0-1.0

//! How a `credit/{creditId}/{option}` preference key spells the credit it names,
//! end to end over the awsJson1_0 wire.
//!
//! One rule: a `creditId` is the NUMBER its digits denote (the modelled
//! `CreditId` is `^[0-9]+$`, 1..32, and `GetCreditAllocationHistory$creditId`
//! carries the same id as a `Long`), so two spellings differing only in leading
//! zeros name the SAME credit. Therefore a preference key naming a credit the
//! family holds is honoured whichever spelling it uses, that credit's option has
//! ONE stored slot however it was spelled, two spellings of one id in one
//! request reference the same credit, and a read's `PREFERENCE_KEY` filter
//! selects that slot by any spelling of the id.
//!
//! The rows span what the rule generalises over: how many leading zeros the id
//! segment carries (none, one, several, up to the modelled length maximum and one
//! past it), which spelling the STORE holds the credit under, whether the credit
//! is the caller's own or another family member's, which option the key carries
//! (`status` and a sharing option), and whether the id names a credit at all.
//!
//! The wire harness (`call`, `error_code`, `message`) and the credit builder are
//! the ones `billing_views.rs`, `rejection_fidelity.rs` and `credits.rs` own.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_billing_awsbilling::{
    ComAmazonawsBillingAwsbillingState, EmulatedService,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::billing_views::{call, error_code, ACCOUNT_ID};
use crate::credits::{credit, seed};
use crate::rejection_fidelity::message;

/// The feature whose keys name one credit.
const FEATURE: &str = "CREDIT_PREFERENCE_OPTIONS";

/// A second, linked account of the same consolidated billing family.
const MEMBER_ACCOUNT_ID: &str = "210987654321";

/// The display name a seeded family member carries.
const MEMBER_NAME: &str = "Linked Account";

/// A credit of the caller's own account, stored under a plain id.
const OWN_CREDIT_ID: &str = "1";

/// A credit of the linked account, stored under a plain id.
const MEMBER_CREDIT_ID: &str = "7";

/// A credit of the caller stored under an id that itself carries leading zeros —
/// a `CreditId` the model admits (`^[0-9]+$`), and the spelling
/// `tests/all/credit_allocation_history.rs` seeds its leading-zero row with.
const PADDED_CREDIT_ID: &str = "0042";

/// The longest `CreditId` the model admits: `@length(max: 32)`
/// (`smithy_query(query="shape", shape="CreditId")`), so no zero can be prefixed
/// to it and still name a credit.
const LONGEST_CREDIT_ID: &str = "12345678901234567890123456789012";

/// The credits the world under test holds, as `(creditId, owning account)`.
const SEEDED_CREDITS: &[(&str, &str)] = &[
    (OWN_CREDIT_ID, ACCOUNT_ID),
    (MEMBER_CREDIT_ID, MEMBER_ACCOUNT_ID),
    (PADDED_CREDIT_ID, ACCOUNT_ID),
    (LONGEST_CREDIT_ID, ACCOUNT_ID),
];

/// One router over ONE shared engine — what `core/router` builds in production —
/// holding the family and the credits of [`SEEDED_CREDITS`].
///
/// Most credits are minted by AWS's billing systems rather than by an API of
/// this service, so the store is seeded the way those systems would and then
/// driven over the wire (the seam `tests/all/credits.rs` uses).
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    {
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        state
            .lock()
            .consolidated_billing_family
            .insert(MEMBER_ACCOUNT_ID.to_string(), MEMBER_NAME.to_string());
    }
    seed(
        &engine,
        SEEDED_CREDITS
            .iter()
            .map(|(credit_id, account_id)| credit(credit_id, account_id))
            .collect(),
    );
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    router
}

/// `UpdateBillingPreferences` for `FEATURE` and one or more key/value pairs.
async fn update(router: &MultiServiceRouter, pairs: &[(&str, &str)]) -> (u16, Value) {
    let keys: Vec<Value> = pairs
        .iter()
        .map(|(key, value)| json!({ "key": key, "value": value }))
        .collect();
    call(
        router,
        "UpdateBillingPreferences",
        &json!({ "feature": FEATURE, "billingPreferencesPerKey": keys }),
    )
    .await
}

/// The `(key, value)` pairs `GetBillingPreferences` reports for `FEATURE`,
/// optionally narrowed by a `PREFERENCE_KEY` filter.
async fn stored(router: &MultiServiceRouter, filter: Option<&[&str]>) -> Vec<(String, String)> {
    let mut request = json!({ "features": [FEATURE] });
    if let Some(values) = filter {
        request["filters"] = json!([{ "name": "PREFERENCE_KEY", "value": values }]);
    }
    let (status, body) = call(router, "GetBillingPreferences", &request).await;
    assert_eq!(
        status, 200,
        "case {filter:?}: the preference read must answer, got {status} {body:?}"
    );
    body["billingPreferences"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|entry| {
            let field = |name: &str| entry[name].as_str().unwrap_or_default().to_string();
            (field("key"), field("value"))
        })
        .collect()
}

/// One row of the spelling table: the id segment a key carries, the option it
/// carries, and what the rule answers for it.
struct Row {
    case: &'static str,
    credit_id: &'static str,
    option: &'static str,
    status: u16,
    code: &'static str,
    /// The slot the request is stored under when it is honoured: the id in its
    /// canonical spelling, with no leading zeros.
    slot: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the caller's own credit, no leading zero",
            credit_id: "1",
            option: "status",
            status: 200,
            code: "",
            slot: "credit/1/status",
        },
        Row {
            case: "the caller's own credit, one leading zero",
            credit_id: "01",
            option: "status",
            status: 200,
            code: "",
            slot: "credit/1/status",
        },
        Row {
            case: "the caller's own credit, three leading zeros",
            credit_id: "0001",
            option: "status",
            status: 200,
            code: "",
            slot: "credit/1/status",
        },
        Row {
            case: "the caller's own credit padded to the modelled length maximum",
            credit_id: "00000000000000000000000000000001",
            option: "status",
            status: 200,
            code: "",
            slot: "credit/1/status",
        },
        Row {
            case: "one character past the modelled length maximum",
            credit_id: "000000000000000000000000000000001",
            option: "status",
            status: 400,
            code: "ValidationException",
            slot: "",
        },
        Row {
            case: "a sharing option of the caller's own credit, with leading zeros",
            credit_id: "0001",
            option: "sharing",
            status: 200,
            code: "",
            slot: "credit/1/sharing",
        },
        Row {
            case: "another family member's credit, with leading zeros",
            credit_id: "007",
            option: "status",
            status: 200,
            code: "",
            slot: "credit/7/status",
        },
        Row {
            case: "a credit the store itself holds under a padded id, named plainly",
            credit_id: "42",
            option: "status",
            status: 200,
            code: "",
            slot: "credit/42/status",
        },
        Row {
            case: "a credit the store holds under a padded id, named with more zeros",
            credit_id: "00042",
            option: "status",
            status: 200,
            code: "",
            slot: "credit/42/status",
        },
        Row {
            case: "the longest modelled id, which carries no leading zero",
            credit_id: LONGEST_CREDIT_ID,
            option: "status",
            status: 200,
            code: "",
            slot: "credit/12345678901234567890123456789012/status",
        },
        Row {
            case: "an id no credit is held under, with leading zeros",
            credit_id: "0999",
            option: "status",
            status: 403,
            code: "AccessDeniedException",
            slot: "",
        },
        Row {
            case: "a zero id no credit is held under",
            credit_id: "00",
            option: "status",
            status: 403,
            code: "AccessDeniedException",
            slot: "",
        },
    ]
}

#[tokio::test]
async fn the_modelled_credit_id_length_bound_is_what_a_padded_id_is_measured_against() {
    // The lengths the rows stand for, so a typo in one of them fails here rather
    // than silently testing another case. Source: the modelled `CreditId`,
    // `@length(min: 1, max: 32)` over `^[0-9]+$`.
    for (case, id, expected) in [
        ("the longest id", LONGEST_CREDIT_ID, 32),
        ("the caller's credit padded to the maximum", "00000000000000000000000000000001", 32),
        ("one past the maximum", "000000000000000000000000000000001", 33),
    ] {
        assert_eq!(
            id.len(),
            expected,
            "case {case:?}: expected a {expected}-character id, got {id:?}"
        );
    }
}

#[tokio::test]
async fn a_credit_key_names_the_credit_its_digits_denote() {
    for row in rows() {
        let router = emulator();
        let key = format!("credit/{}/{}", row.credit_id, row.option);
        let (status, body) = update(&router, &[(key.as_str(), "DISABLED")]).await;
        assert_eq!(
            status, row.status,
            "case {:?}: expected HTTP {} for key {key:?}, got {status} {body:?}",
            row.case, row.status
        );
        if row.status == 200 {
            // The honoured key is stored under its canonical slot, whichever
            // spelling named the credit.
            assert_eq!(
                stored(&router, None).await,
                vec![(row.slot.to_string(), "DISABLED".to_string())],
                "case {:?}: expected the key stored as {:?}",
                row.case,
                row.slot
            );
            continue;
        }
        assert_eq!(
            error_code(&body),
            row.code,
            "case {:?}: expected {}, got {body:?}",
            row.case,
            row.code
        );
        // A refusal names what the caller asked about: the id as written for an
        // id that names no credit, the whole key for one outside the id shape.
        let names = if row.status == 403 {
            row.credit_id.to_string()
        } else {
            key.clone()
        };
        let stated = message(&body);
        assert!(
            stated.contains(&names),
            "case {:?}: expected the refusal to name {names:?}, got {stated:?}",
            row.case
        );
        assert_eq!(
            stored(&router, None).await,
            Vec::new(),
            "case {:?}: a refused key stores nothing",
            row.case
        );
    }
}

#[tokio::test]
async fn every_spelling_of_one_credit_shares_one_preference_slot() {
    // One credit's option is ONE slot: each spelling overwrites the value the
    // previous one set rather than opening a second slot beside it.
    let spellings = [
        ("plain", "1"),
        ("one leading zero", "01"),
        ("three leading zeros", "0001"),
        ("padded to the modelled maximum", "00000000000000000000000000000001"),
    ];
    let router = emulator();
    for (index, (case, credit_id)) in spellings.iter().enumerate() {
        let key = format!("credit/{credit_id}/status");
        // A different value per spelling, so the read shows WHICH write landed.
        let value = if index % 2 == 0 { "ENABLED" } else { "DISABLED" };
        let (status, body) = update(&router, &[(key.as_str(), value)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the update to succeed, got {status} {body:?}"
        );
        assert_eq!(
            stored(&router, None).await,
            vec![("credit/1/status".to_string(), value.to_string())],
            "case {case:?}: expected one slot holding {value:?}"
        );
    }
}

#[tokio::test]
async fn two_spellings_of_one_credit_in_one_request_reference_the_same_credit() {
    // "For CREDIT_PREFERENCE_OPTIONS, all keys must reference the same creditId"
    // — two spellings of one id DO reference the same credit, so a request
    // carrying different options under different spellings is honoured and lands
    // both.
    let router = emulator();
    let (status, body) = update(
        &router,
        &[
            ("credit/0001/status", "ENABLED"),
            ("credit/1/sharing", "DISABLED"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"two options, two spellings\": expected the update to succeed, got {status} {body:?}"
    );
    assert_eq!(
        stored(&router, None).await,
        vec![
            ("credit/1/sharing".to_string(), "DISABLED".to_string()),
            ("credit/1/status".to_string(), "ENABLED".to_string()),
        ],
        "case \"two options, two spellings\": expected one slot per option"
    );

    // Two spellings of one credit AND one option name one key twice, which the
    // doc's "must not be duplicated" refuses — and nothing is written.
    let router = emulator();
    let (status, body) = update(
        &router,
        &[
            ("credit/1/status", "ENABLED"),
            ("credit/0001/status", "DISABLED"),
        ],
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case \"one option, two spellings\": expected the modeled refusal, got {status} {body:?}"
    );
    assert_eq!(
        stored(&router, None).await,
        Vec::new(),
        "case \"one option, two spellings\": a refused request stores nothing"
    );

    // Two DIFFERENT credits in one request are still refused, however they are
    // spelled.
    let router = emulator();
    let (status, body) = update(
        &router,
        &[
            ("credit/0001/status", "ENABLED"),
            ("credit/007/status", "ENABLED"),
        ],
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, "ValidationException"),
        "case \"two credits\": expected the modeled refusal, got {status} {body:?}"
    );
    assert_eq!(
        stored(&router, None).await,
        Vec::new(),
        "case \"two credits\": a refused request stores nothing"
    );
}

#[tokio::test]
async fn a_preference_key_filter_selects_the_slot_by_any_spelling_of_the_id() {
    // The read reads the key the same way the write does, so a filter naming the
    // credit in any spelling selects the stored slot, and a filter naming a
    // DIFFERENT credit selects nothing.
    let router = emulator();
    for (case, key) in [
        ("the caller's own credit", "credit/0001/status"),
        ("a credit stored under a padded id", "credit/42/status"),
    ] {
        let (status, body) = update(&router, &[(key, "ENABLED")]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the update to succeed, got {status} {body:?}"
        );
    }

    for (case, filter, expected) in [
        ("plain", "credit/1/status", "credit/1/status"),
        ("one leading zero", "credit/01/status", "credit/1/status"),
        ("many leading zeros", "credit/000001/status", "credit/1/status"),
        ("padded past the stored spelling", "credit/00042/status", "credit/42/status"),
        ("the stored padded spelling", "credit/0042/status", "credit/42/status"),
    ] {
        assert_eq!(
            stored(&router, Some(&[filter])).await,
            vec![(expected.to_string(), "ENABLED".to_string())],
            "case {case:?}: expected the filter {filter:?} to select {expected:?}"
        );
    }

    assert_eq!(
        stored(&router, Some(&["credit/0007/status"])).await,
        Vec::new(),
        "case \"another credit\": a filter naming a credit with no preference selects nothing"
    );
}

#[tokio::test]
async fn a_minted_credit_id_names_no_credit_the_ledger_already_holds() {
    // The same numeric reading where ids are HANDED OUT: an id a stored credit
    // already names is not minted again, including when that credit is held
    // under a padded spelling of the number. The rows are the spellings a credit
    // may be stored under, against the first id the source hands out (1).
    for (case, stored_id, expected) in [
        ("a plain id the source would hand out", "1", "2"),
        ("the same number with one leading zero", "01", "2"),
        (
            "the same number padded to the modelled maximum",
            "00000000000000000000000000000001",
            "2",
        ),
        ("a number the source is nowhere near", "0999", "1"),
    ] {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        seed(&engine, vec![credit(stored_id, ACCOUNT_ID)]);
        let state = engine.state::<ComAmazonawsBillingAwsbillingState>();
        let minted = state.lock().mint_credit_id();
        assert_eq!(
            minted, expected,
            "case {case:?}: expected the mint to skip to {expected:?}, got {minted:?}"
        );
    }
}
