// SPDX-License-Identifier: CC0-1.0

//! What makes an `APIKey` value a SECRET the service drew, end to end over the wire.
//!
//! `CreateAPIKey` answers "the generated, encrypted API key", which a client "can
//! copy for use in your JavaScript CAPTCHA integration" and hands back to this
//! service; `GetDecryptedAPIKey` "returns your API key in decrypted form". The model
//! gives the value no syntax beyond `APIKey`'s own (`length 1..2048`, `pattern \S` —
//! `smithy_query(query="shape",shape="APIKey")`), so what the value has to BE is a
//! token the service mints: a per-mint secret rather than a rendering of the request
//! anybody could compute. The RULE asserted here is that, for every definition a key
//! can be minted over:
//!
//! * the value is DRAWN, not derived — two services, each holding its own store,
//!   answer two DIFFERENT keys for one and the same definition, while one service
//!   asked twice answers the one key it already holds for it;
//! * no two definitions, and no two services, ever share a key value;
//! * the value spells out nothing the request carried — neither a token domain nor
//!   the scope word appears in it, so a reader of the token learns nothing about
//!   what it was minted for; and
//! * the value names a key only in the store that MINTED it: the other service
//!   reports no such key, and says so without touching the key the minting service
//!   holds.
//!
//! The last of those is a different case from the refusals `crate::api_key_minting`
//! and `crate::api_key_deletion` span: those ask a service about a value NO mint ever
//! answered, where this one asks it about a key another service really minted — a
//! value of exactly the form a mint produces, which a store that does not hold it must
//! still report as no key of its own.
//!
//! Each suite asserts that over a TABLE spanning the class: both scopes, one domain
//! to the documented maximum of five, the shortest and the longest domain the model
//! allows, and the punctuation `TokenDomain`'s pattern permits — with each scope kept
//! well inside [`MAX_API_KEYS_PER_SCOPE`], the bound a mint is refused past.
//!
//! Every call goes through the router's front door, the same door an SDK uses; the
//! only direct call into the crate is [`is_api_key_shaped`], used to assert that a
//! minted value has the form this service mints a key in.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_wafv2_awswaf_20190729::state::{
    is_api_key_shaped, MAX_API_KEYS_PER_SCOPE, MAX_TOKEN_DOMAINS_PER_API_KEY, SCOPE_CLOUDFRONT,
    SCOPE_REGIONAL,
};

use crate::web_acl_lifecycle::Waf;

/// The operations under test, named once.
const CREATE: &str = "CreateAPIKey";
/// See [`CREATE`].
const DECRYPT: &str = "GetDecryptedAPIKey";
/// See [`CREATE`].
const DELETE: &str = "DeleteAPIKey";
/// See [`CREATE`].
const LIST: &str = "ListAPIKeys";

/// The longest value `APIKey` allows
/// (`smithy_query(query="shape",shape="APIKey")` → `length 1..2048`).
const MAX_API_KEY_LENGTH: usize = 2048;

/// The longest value `TokenDomain` allows
/// (`smithy_query(query="shape",shape="TokenDomain")` → `length 1..253`, pattern
/// `^[\w\.\-/]+$`).
const MAX_TOKEN_DOMAIN_LENGTH: usize = 253;

/// The modelled refusal for a key the scope asked holds no record for
/// (`smithy_query(query="operation",operation="GetDecryptedAPIKey")` →
/// `WAFNonexistentItemException`, HTTP 400; `DeleteAPIKey` models it too).
const NONEXISTENT_ITEM: &str = "WAFNonexistentItemException";

/// How long a run of the request's own characters has to be before finding it inside
/// a drawn key means the key SPELLS it rather than having hit it by chance.
///
/// A key is rendered over a 64-character alphabet, so one drawn key of a few hundred
/// characters carries a given run of this length about once in a billion times, while
/// a key that carried any part of its request would repeat runs far longer than this.
/// Text SHORTER than this run says nothing either way — a one-character token domain
/// appears in nearly every rendering by chance — so [`assert_spells_out_nothing`]
/// skips such text openly rather than asserting something that cannot fail.
const SPELLED_RUN: usize = 6;

/// One definition a key is minted over.
struct Definition {
    /// What the row is called in an assertion.
    case: &'static str,
    /// The scope the key is defined in.
    scope: &'static str,
    /// The token domains the request names, in the order it names them.
    token_domains: Vec<String>,
}

/// The table: every way a definition can differ — which scope it lives in, how many
/// token domains it names, how long they are and which punctuation they carry.
fn definitions() -> Vec<Definition> {
    let longest_domain = format!(
        "{}.example.com",
        "d".repeat(MAX_TOKEN_DOMAIN_LENGTH - ".example.com".len())
    );
    let five_domains: Vec<String> = (0..MAX_TOKEN_DOMAINS_PER_API_KEY)
        .map(|index| format!("app{index}.example.com"))
        .collect();
    let table = vec![
        Definition {
            case: "one domain, regional",
            scope: SCOPE_REGIONAL,
            token_domains: vec!["example.com".to_string()],
        },
        Definition {
            case: "one domain, cloudfront",
            scope: SCOPE_CLOUDFRONT,
            token_domains: vec!["example.com".to_string()],
        },
        Definition {
            case: "the most domains one key can be used for",
            scope: SCOPE_REGIONAL,
            token_domains: five_domains,
        },
        Definition {
            case: "the longest domain the model allows",
            scope: SCOPE_REGIONAL,
            token_domains: vec![longest_domain],
        },
        Definition {
            case: "the shortest domain the model allows",
            scope: SCOPE_CLOUDFRONT,
            token_domains: vec!["a".to_string()],
        },
        Definition {
            case: "the punctuation a token domain's name may carry",
            scope: SCOPE_REGIONAL,
            token_domains: vec![
                "sub_domain.example.com".to_string(),
                "hyphen-ated.example.com".to_string(),
                "digits0123.example.com".to_string(),
            ],
        },
    ];
    for scope in [SCOPE_REGIONAL, SCOPE_CLOUDFRONT] {
        let in_scope = table.iter().filter(|row| row.scope == scope).count();
        assert!(
            in_scope <= MAX_API_KEYS_PER_SCOPE,
            "the table must stay inside the {MAX_API_KEYS_PER_SCOPE} keys a scope \
             holds, got {in_scope} rows in {scope}"
        );
    }
    table
}

/// Mint one key for `definition`; the call must succeed and answer a value of the
/// modelled form and of the form this service mints a key in.
async fn mint(waf: &Waf, definition: &Definition, who: &str) -> String {
    let case = definition.case;
    let answered = waf
        .ok(
            CREATE,
            json!({ "Scope": definition.scope, "TokenDomains": definition.token_domains }),
        )
        .await;
    let api_key = answered["APIKey"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?} ({who}): a mint must answer an APIKey, got {answered}")
        })
        .to_string();
    assert!(
        (1..=MAX_API_KEY_LENGTH).contains(&api_key.len())
            && !api_key.chars().any(char::is_whitespace),
        "case {case:?} ({who}): the key must satisfy APIKey's own length and pattern, \
         got {api_key:?}"
    );
    assert!(
        is_api_key_shaped(&api_key),
        "case {case:?} ({who}): a minted key must carry the form this service mints a \
         key in, got {api_key:?}"
    );
    api_key
}

/// The run of `text` that `value` spells out, when it spells one of [`SPELLED_RUN`]
/// characters or more.
fn spelled_run(value: &str, text: &str) -> Option<String> {
    text.as_bytes()
        .windows(SPELLED_RUN)
        .map(|window| String::from_utf8_lossy(window).into_owned())
        .find(|run| value.contains(run.as_str()))
}

/// Nothing the request carried is spelled out in the key it was answered: not a token
/// domain it named, and not the scope the key was minted in.
///
/// Only text of at least [`SPELLED_RUN`] characters is read — shorter text carries no
/// evidence — and the one row the model's shortest domain makes shorter than that is
/// covered by the scope word the same request carried.
fn assert_spells_out_nothing(api_key: &str, definition: &Definition, who: &str) {
    let case = definition.case;
    let mut read = 0_usize;
    for text in definition
        .token_domains
        .iter()
        .map(String::as_str)
        .chain([definition.scope])
        .filter(|text| text.len() >= SPELLED_RUN)
    {
        read += 1;
        assert!(
            spelled_run(api_key, text).is_none(),
            "case {case:?} ({who}): the key must spell out nothing the request \
             carried, got the run {:?} of {text:?} inside {api_key:?}",
            spelled_run(api_key, text).unwrap_or_default()
        );
    }
    assert!(
        read > 0,
        "case {case:?} ({who}): every row must carry text long enough to read, got \
         none of at least {SPELLED_RUN} characters"
    );
}

/// `domains` as the SET they name: sorted lexicographically, which is the order WAF
/// normalizes a key's domains to and therefore the order every read reports.
fn as_set(domains: &[String]) -> Vec<String> {
    let mut set = domains.to_vec();
    set.sort_unstable();
    set.dedup();
    set
}

/// The `TokenDomains` a read of a key reports.
fn token_domains(body: &Value, case: &str) -> Vec<String> {
    body["TokenDomains"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected TokenDomains, got {body}"))
        .iter()
        .map(|domain| domain.as_str().unwrap_or_default().to_string())
        .collect()
}

/// The key values a scope's listing reports.
async fn listed_keys(waf: &Waf, scope: &str) -> Vec<String> {
    let page = waf.ok(LIST, json!({ "Scope": scope })).await;
    page["APIKeySummaries"]
        .as_array()
        .unwrap_or_else(|| panic!("scope {scope}: a listing must carry APIKeySummaries, got {page}"))
        .iter()
        .map(|summary| summary["APIKey"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// A minted key is DRAWN per mint, not computed from the request: two services each
/// holding their own store answer two different values for one and the same
/// definition, and asking one service twice answers the one key that service already
/// holds — so no two definitions, and no two services, ever share a key value.
#[tokio::test]
async fn one_definition_minted_by_two_services_draws_two_different_keys() {
    let first = Waf::new();
    let second = Waf::new();
    let mut drawn: BTreeSet<String> = BTreeSet::new();
    let table = definitions();

    for definition in &table {
        let case = definition.case;
        let here = mint(&first, definition, "the first service").await;
        let there = mint(&second, definition, "the second service").await;
        assert_ne!(
            here, there,
            "case {case:?}: two services must DRAW two different keys for one \
             definition, got the one value {here:?} from both"
        );

        // The same service asked again answers the key it already holds for the
        // definition: the value is drawn ONCE, per key, and then stored.
        let again = mint(&first, definition, "the first service, asked again").await;
        assert_eq!(
            again, here,
            "case {case:?}: a second mint for a definition the scope already holds a \
             key for must answer that key {here:?}, got {again:?}"
        );

        for (who, api_key) in [("the first service", &here), ("the second service", &there)] {
            assert!(
                drawn.insert(api_key.clone()),
                "case {case:?} ({who}): no two mints may answer one key value, got a \
                 repeat of {api_key:?}"
            );
            assert_spells_out_nothing(api_key, definition, who);
        }
    }

    assert_eq!(
        drawn.len(),
        table.len() * 2,
        "every row minted in both services must have drawn its own key value, got \
         {} distinct values for {} mints",
        drawn.len(),
        table.len() * 2
    );
}

/// A key value names a key only in the store that MINTED it: the service that minted
/// it reads back the definition it was minted over and lists it, and the other
/// service — which never minted it — reports no such key to a read or a delete, and
/// leaves the minting service's key alone.
#[tokio::test]
async fn a_drawn_key_names_a_key_only_in_the_store_that_minted_it() {
    let minter = Waf::new();
    let stranger = Waf::new();

    for definition in &definitions() {
        let case = definition.case;
        let api_key = mint(&minter, definition, "the minting service").await;
        let expected = as_set(&definition.token_domains);

        // The minting service holds it: the key reads back to its own definition and
        // shows up in its scope's listing.
        let decrypted = minter
            .ok(
                DECRYPT,
                json!({ "Scope": definition.scope, "APIKey": api_key }),
            )
            .await;
        assert_eq!(
            token_domains(&decrypted, case),
            expected,
            "case {case:?}: the minting service must read the key back to the \
             definition it was minted over, got {decrypted}"
        );
        assert!(
            listed_keys(&minter, definition.scope)
                .await
                .contains(&api_key),
            "case {case:?}: the minting service's listing must carry the key it \
             minted, got {:?}",
            listed_keys(&minter, definition.scope).await
        );

        // The service that never minted it holds no key under that value, and says
        // so with the modelled refusal rather than reporting a definition for it.
        for operation in [DECRYPT, DELETE] {
            let body = stranger
                .refused(
                    operation,
                    json!({ "Scope": definition.scope, "APIKey": api_key }),
                    NONEXISTENT_ITEM,
                    case,
                )
                .await;
            assert!(
                body["TokenDomains"].is_null(),
                "case {case:?}: {operation} on a key this service never minted must \
                 report no definition for it, got {body}"
            );
        }
        assert!(
            !listed_keys(&stranger, definition.scope)
                .await
                .contains(&api_key),
            "case {case:?}: the listing of a service that never minted the key must \
             not carry it, got {:?}",
            listed_keys(&stranger, definition.scope).await
        );

        // Nothing the other service was asked touched the key that was minted here.
        let after = minter
            .ok(
                DECRYPT,
                json!({ "Scope": definition.scope, "APIKey": api_key }),
            )
            .await;
        assert_eq!(
            token_domains(&after, case),
            expected,
            "case {case:?}: a refused read of the key elsewhere must leave the \
             minting service's key alone, got {after}"
        );
    }
}
