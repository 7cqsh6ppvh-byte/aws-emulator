// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the `domainName` SYNTAX rule of the SimpleDBv2 export
//! operations.
//!
//! The rule under test: an operation that names a SimpleDB domain judges the name's own
//! FORM before it resolves the name against the account's domains — a value Amazon
//! SimpleDB does not admit as a domain name (its documented syntax is 3 to 255
//! characters of `a-z`, `A-Z`, `0-9`, `_`, `-` and `.`) is the modelled
//! `InvalidParameterValueException`, stating the parameter and the requirement the value
//! missed, while a name that form admits goes on to the existence check and is answered
//! by it.
//!
//! That ordering is the half a caller cannot otherwise see: a malformed name is never
//! reported as a domain the account does not hold, not even when the account happens to
//! hold a domain under that very name.
//!
//! The suite covers both operations that name a domain — `StartDomainExport`'s required
//! `domainName` and `ListExports`' optional `domainName` filter. `GetExport` names no
//! domain (it is keyed by `exportArn`), so it is not part of the rule.
//!
//! Every case drives the real wire path: the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers.

use std::sync::Arc;

use serde_json::{json, Value};

use service_com_amazonaws_simpledbv2_simpledbv2::state::simpledb_domains::{
    MAX_DOMAIN_NAME_LEN, MIN_DOMAIN_NAME_LEN,
};
use service_com_amazonaws_simpledbv2_simpledbv2::state::ComAmazonawsSimpledbv2Simpledbv2State;

use crate::domain_export_lifecycle::{
    call_reporting_error_type, emulator, emulator_over, emulator_with_domains, error_code, member,
    ok_call, summary_arns,
};

/// The bucket every start below exports to — a name the modelled `S3BucketName` pattern
/// `^[a-z0-9A-Z]+[\.\-\w]*[a-z0-9A-Z]+$` admits, so no case is refused on it.
const BUCKET: &str = "domain-syntax-bucket";

/// The two operations that name a domain, and the request each makes of one name.
fn requests(domain: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "StartDomainExport",
            json!({ "domainName": domain, "s3Bucket": BUCKET }),
        ),
        ("ListExports", json!({ "domainName": domain })),
    ]
}

/// The sentence this service states for a parameter whose value it refused, rendered HERE
/// rather than taken from the crate under test: the recorded refusal of a malformed
/// `domainName` is "Found invalid value for parameter DomainName. DomainName must be
/// between 3 and 255 characters long."
fn invalid_parameter_sentence(requirement: &str) -> String {
    format!("Found invalid value for parameter DomainName. DomainName must {requirement}.")
}

/// The requirement clause the LENGTH half of the rule states, built from the documented
/// bound rather than written out.
fn length_requirement() -> String {
    format!("be between {MIN_DOMAIN_NAME_LEN} and {MAX_DOMAIN_NAME_LEN} characters long")
}

/// The requirement clause the ALPHABET half of the rule states. Source: the recorded
/// refusal of a `domainName` outside the alphabet — "DomainName must only contain
/// letters, numbers, underscores, periods, and hyphens." — which is the documented set
/// (`a-z`, `A-Z`, `0-9`, `_`, `-` and `.`) stated in those words.
const CHARACTER_REQUIREMENT: &str = "only contain letters, numbers, underscores, periods, and hyphens";

/// The error shape the `x-amzn-errortype` header names.
///
/// Smithy allows that header to carry the shape name alone, a namespaced shape id, or the
/// shape name followed by `:` and a URI, so the SHAPE NAME is what a case compares.
fn header_error_shape(header: Option<&str>) -> String {
    header
        .unwrap_or("<no x-amzn-errortype header>")
        .split(':')
        .next()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// Assert that `(status, header, body)` is the modelled `InvalidParameterValueException`
/// stating `requirement`, and that it echoes nothing the caller sent.
fn assert_invalid_parameter_value(
    case: &str,
    requirement: &str,
    submitted: &str,
    answered: (u16, Option<String>, Value),
) {
    let (status, error_type, body) = answered;
    let expected = invalid_parameter_sentence(requirement);
    assert_eq!(
        status, 400,
        "case {case}: expected HTTP 400, got {status} with {body:?}"
    );
    assert_eq!(
        header_error_shape(error_type.as_deref()),
        "InvalidParameterValueException",
        "case {case}: expected x-amzn-errortype to name InvalidParameterValueException, got \
         {error_type:?}"
    );
    assert_eq!(
        error_code(&body),
        "InvalidParameterValueException",
        "case {case}: expected the InvalidParameterValueException shape, got {body:?}"
    );
    let stated = member(&body, "message").unwrap_or_default();
    assert_eq!(
        stated, expected,
        "case {case}: expected {expected:?}, got {stated:?}"
    );
    // Only a submitted value long enough to be more than a fragment of the sentence can
    // be looked for: the sentence itself carries short runs of letters.
    assert!(
        submitted.len() < 4 || !stated.contains(submitted),
        "case {case}: the refusal must not echo the submitted value, got {stated:?}"
    );
}

/// One row of the table: the case, the name it submits and the requirement clause its
/// refusal has to state.
fn malformed_rows() -> Vec<(&'static str, String, String)> {
    let length = length_requirement();
    let character = CHARACTER_REQUIREMENT.to_string();
    vec![
        // The length clause, on each side of the documented bound. The EMPTY value is not
        // a row: `DomainName` is modelled `@length(min: 1)`, so the centralized
        // constraint walk refuses it before any handler runs.
        ("a one-character name", "d".to_string(), length.clone()),
        (
            "the recorded name, one under the documented minimum",
            "ab".to_string(),
            length.clone(),
        ),
        (
            "a name one past the documented maximum",
            "d".repeat(MAX_DOMAIN_NAME_LEN + 1),
            length.clone(),
        ),
        (
            "a name far past the documented maximum",
            "d".repeat(MAX_DOMAIN_NAME_LEN * 4),
            length.clone(),
        ),
        // The alphabet clause, one row per character class the alphabet excludes.
        (
            "a name carrying a space",
            "quarterly reports".to_string(),
            character.clone(),
        ),
        (
            "a name carrying the ARN path separator",
            "two/segments".to_string(),
            character.clone(),
        ),
        (
            "a name carrying the ARN field separator",
            "two:fields".to_string(),
            character.clone(),
        ),
        (
            "a name carrying a line feed",
            "lf\ninjected".to_string(),
            character.clone(),
        ),
        (
            "a name carrying a NUL",
            "nul\0injected".to_string(),
            character.clone(),
        ),
        (
            "a name carrying punctuation outside the alphabet",
            "orders!".to_string(),
            character.clone(),
        ),
        (
            "a name carrying a plus sign",
            "orders+archive".to_string(),
            character.clone(),
        ),
        (
            "a name outside the alphabet's script",
            "日本語ドメイン".to_string(),
            character.clone(),
        ),
        (
            "a name carrying an emoji",
            "orders\u{1f600}".to_string(),
            character,
        ),
    ]
}

/// The names the documented syntax ADMITS, one row per form, each of which must reach the
/// existence check instead of being faulted on its value.
fn admitted_rows() -> Vec<(&'static str, String)> {
    vec![
        (
            "a name at the documented minimum length",
            "d".repeat(MIN_DOMAIN_NAME_LEN),
        ),
        ("a plain lower-case name", "orders".to_string()),
        ("an upper-case name", "ORDERS".to_string()),
        (
            "every punctuation mark the alphabet admits",
            "a-b_c.1".to_string(),
        ),
        ("a digits-only name", "2026".to_string()),
        (
            "a name at the documented maximum length",
            "d".repeat(MAX_DOMAIN_NAME_LEN),
        ),
    ]
}

/// A name the syntax does not admit is refused on the VALUE by both operations that name
/// a domain, with the requirement its value missed — never as a domain that does not
/// exist.
#[tokio::test]
async fn a_name_outside_the_documented_syntax_is_refused_on_the_value() {
    // An account that holds no domain at all, so nothing below could be answered from
    // the registry even if the value rule were skipped.
    let router = emulator();

    for (case, domain, requirement) in malformed_rows() {
        for (operation, request) in requests(&domain) {
            assert_invalid_parameter_value(
                &format!("{operation} naming {case}"),
                &requirement,
                &domain,
                call_reporting_error_type(&router, operation, &request).await,
            );
        }
    }

    // A refused start stores nothing, so the unfiltered enumeration is still empty.
    let listed = ok_call(&router, "ListExports", &json!({})).await;
    assert_eq!(
        summary_arns(&listed),
        Vec::<String>::new(),
        "case after every refusal: a refused start must store no export, got {listed:?}"
    );
}

/// The ORDERING: the value rule runs BEFORE the existence check, so a name the syntax
/// does not admit is refused on the parameter even when the account's registry holds a
/// domain under exactly that name.
#[tokio::test]
async fn the_value_rule_precedes_the_existence_check() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    // Seeded straight into the registry, past the declaration screen that would skip
    // them: the point of the case is that HOLDING such a domain changes nothing.
    let held: Vec<(&str, String, String)> = vec![
        ("a held name under the documented minimum", "ab".to_string(), length_requirement()),
        (
            "a held name past the documented maximum",
            "d".repeat(MAX_DOMAIN_NAME_LEN + 1),
            length_requirement(),
        ),
        (
            "a held name carrying a space",
            "held domain".to_string(),
            CHARACTER_REQUIREMENT.to_string(),
        ),
    ];
    {
        let state = engine.state::<ComAmazonawsSimpledbv2Simpledbv2State>();
        let mut store = state.lock();
        for (_, name, _) in &held {
            assert!(
                store.create_domain(name),
                "case seeding {name:?}: the registry must take it"
            );
            assert!(
                store.has_domain(name),
                "case seeding {name:?}: the registry must hold it"
            );
        }
    }
    let router = emulator_over(engine);

    for (case, domain, requirement) in held {
        for (operation, request) in requests(&domain) {
            assert_invalid_parameter_value(
                &format!("{operation} naming {case}"),
                &requirement,
                &domain,
                call_reporting_error_type(&router, operation, &request).await,
            );
        }
    }

    // And nothing was exported for any of them.
    let listed = ok_call(&router, "ListExports", &json!({})).await;
    assert_eq!(
        summary_arns(&listed),
        Vec::<String>::new(),
        "case a held but malformed domain: no start may have stored a record, got {listed:?}"
    );
}

/// A name the syntax ADMITS is not faulted on its value: it reaches the existence check,
/// which refuses it only when the account holds no such domain and serves it when the
/// account does.
#[tokio::test]
async fn a_name_the_syntax_admits_reaches_the_existence_check() {
    let absent = emulator();
    for (case, domain) in admitted_rows() {
        for (operation, request) in requests(&domain) {
            let (status, error_type, body) =
                call_reporting_error_type(&absent, operation, &request).await;
            assert_eq!(
                (status, header_error_shape(error_type.as_deref()).as_str()),
                (400, "NoSuchDomainException"),
                "case {operation} naming {case}: a well-formed name the account does not hold \
                 must be the existence refusal, got {status} with {body:?}"
            );
        }

        // And the very same name, held by the account, is served by both operations.
        let holding = emulator_with_domains(&[domain.as_str()]);
        let started = ok_call(
            &holding,
            "StartDomainExport",
            &json!({ "domainName": domain, "s3Bucket": BUCKET }),
        )
        .await;
        let export_arn = member(&started, "exportArn")
            .unwrap_or_else(|| panic!("case {case}: no exportArn in {started:?}"));
        let listed = ok_call(&holding, "ListExports", &json!({ "domainName": domain })).await;
        assert_eq!(
            summary_arns(&listed),
            vec![export_arn],
            "case {case}: the filter on the held domain must report its export, got {listed:?}"
        );
    }
}

/// How many names the property case below draws.
const CASES: usize = 192;

/// The generator's seed, fixed and stated here so a failing case is reproducible; it is
/// printed by every assertion message below.
const SEED: &str = "simpledbv2-domain-name-syntax-00";

/// The characters a drawn name is built from: every class the documented alphabet admits,
/// and a spread of the classes it does not (space, the ARN separators, other ASCII
/// punctuation, a control character and non-ASCII text).
const DRAWN_CHARACTERS: &[char] = &[
    'a', 'z', 'A', 'Z', '0', '9', '_', '-', '.', ' ', '/', ':', '!', '+', '%', '*', '\n', '\0', 'é',
    '語',
];

/// The names the property case draws: a length spanning both sides of the documented
/// bound, over the character set above. Nothing is written to disk — failure persistence
/// is off and a drawn case is a plain `String`.
fn drawn_names() -> Vec<String> {
    use proptest::strategy::{Strategy, ValueTree};
    use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};

    assert_eq!(
        SEED.len(),
        32,
        "seed {SEED:?}: the generator's seed is 32 bytes, got {}",
        SEED.len()
    );
    let mut runner = TestRunner::new_with_rng(
        Config {
            // The count is the loop's below, which draws one value tree per case; what
            // this configuration contributes is that no failure is persisted to disk.
            failure_persistence: None,
            ..Config::default()
        },
        TestRng::from_seed(RngAlgorithm::ChaCha, SEED.as_bytes()),
    );
    // The drawn lengths straddle the documented minimum and stay short enough for the
    // suite to drive every case over the wire; the published bounds themselves and the
    // values just past them are the table rows above. The empty value is not drawn: it is
    // outside the modelled `@length(min: 1)`, so the centralized walk answers it.
    let strategy = proptest::collection::vec(
        proptest::sample::select(DRAWN_CHARACTERS),
        1..=(MIN_DOMAIN_NAME_LEN + 8),
    )
    .prop_map(|characters| characters.into_iter().collect::<String>());
    (0..CASES)
        .map(|case| {
            strategy
                .new_tree(&mut runner)
                .unwrap_or_else(|error| {
                    panic!("seed {SEED:?}: case {case} could not be generated: {error}")
                })
                .current()
        })
        .collect()
}

/// The INVARIANT over drawn names: a name the documented syntax admits is never refused
/// on its value, a name it does not admit always is — and which clause the refusal states
/// follows the rule, never the registry.
#[tokio::test]
async fn every_drawn_name_is_judged_by_the_documented_syntax() {
    // The account holds nothing, so an admitted name is answered by the existence check.
    let router = emulator();

    for (case, drawn) in drawn_names().into_iter().enumerate() {
        let length = drawn.chars().count();
        let admitted_characters = drawn
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.'));
        let expected = if !(MIN_DOMAIN_NAME_LEN..=MAX_DOMAIN_NAME_LEN).contains(&length) {
            Some(length_requirement())
        } else if !admitted_characters {
            Some(CHARACTER_REQUIREMENT.to_string())
        } else {
            None
        };

        for (operation, request) in requests(&drawn) {
            let answered = call_reporting_error_type(&router, operation, &request).await;
            match &expected {
                Some(requirement) => assert_invalid_parameter_value(
                    &format!("seed {SEED:?} case {case} ({operation}, drawn {drawn:?})"),
                    requirement,
                    &drawn,
                    answered,
                ),
                None => {
                    let (status, error_type, body) = answered;
                    assert_eq!(
                        (status, header_error_shape(error_type.as_deref()).as_str()),
                        (400, "NoSuchDomainException"),
                        "seed {SEED:?} case {case} ({operation}, drawn {drawn:?}): a name the \
                         syntax admits must reach the existence check, got {status} with {body:?}"
                    );
                }
            }
        }
    }
}
