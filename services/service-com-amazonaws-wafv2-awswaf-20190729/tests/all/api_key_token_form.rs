// SPDX-License-Identifier: CC0-1.0

//! The FORM an `APIKey` value takes, end to end over the wire.
//!
//! `CreateAPIKey` "creates an API key that contains a set of token domains" and
//! answers "the generated, encrypted API key", and `GetDecryptedAPIKey` "returns
//! your API key in decrypted form" so a caller "can check the token domains that you
//! have defined for the key". The RULE asserted here is what that makes the value:
//! an ENCODING OVER THE KEY'S DEFINITION, sealed — the scope, the set of token
//! domains and the creation instant written into the value itself, so a caller holding
//! a key can decrypt it and check them. Concretely, for every definition a key can be
//! minted over:
//!
//! * the value satisfies `APIKey`'s own modelled form (`length 1..2048`,
//!   `pattern \S`) and the form this service mints a key in;
//! * it is rendered in the standard base64 alphabet (`A-Za-z0-9+/`) with that
//!   alphabet's `=` padding, and carries no character outside it;
//! * its WIDTH follows the definition it encodes: one byte of key per byte of token
//!   domain, and a wider key for every further domain — so a key minted over one short
//!   domain is narrower than one minted over the documented maximum of five long ones,
//!   and nothing is padded out to a width of the service's own choosing;
//! * the value itself decrypts back to the definition — the scope, the domains and the
//!   creation instant — rather than to a bookkeeping record beside it;
//! * it reads back to exactly that definition over the wire too, through
//!   `GetDecryptedAPIKey` and through the key's `ListAPIKeys` summary;
//! * two different definitions are two different keys, and no two mints answer one
//!   value by accident.
//!
//! Each suite asserts that over a TABLE spanning the class: both scopes, one to the
//! documented maximum of five token domains, the shortest and the longest domain the
//! model allows, and the punctuation `TokenDomain`'s pattern permits. A table keeps
//! within [`MAX_API_KEYS_PER_SCOPE`] keys per scope, the bound a mint is refused
//! past.

use serde_json::{json, Value};
use service_com_amazonaws_wafv2_awswaf_20190729::state::{
    decrypt_api_key, is_api_key_shaped, API_KEY_ENVELOPE_OVERHEAD_LEN, MAX_API_KEYS_PER_SCOPE,
    MAX_TOKEN_DOMAINS_PER_API_KEY, SCOPE_CLOUDFRONT, SCOPE_REGIONAL,
};

use crate::web_acl_lifecycle::{create_web_acl, visibility, Waf};

/// The bounds `APIKey` allows (`smithy_query(query="shape",shape="APIKey")` →
/// `length 1..2048`, `pattern \S`).
const MAX_API_KEY_LENGTH: usize = 2048;

/// The longest value `TokenDomain` allows
/// (`smithy_query(query="shape",shape="TokenDomain")` → `length 1..253`, pattern
/// `^[\w\.\-/]+$`).
const MAX_TOKEN_DOMAIN_LENGTH: usize = 253;

/// The padding character base64 completes a rendering with.
const BASE64_PAD: char = '=';

/// The `ErrorReason` WAF carries for a parameter whose text is not in the form that
/// parameter has to take, as recorded. Spelled out here rather than imported, so this
/// suite pins the sentence and not merely its reuse.
const FORMAT_NOT_VALID: &str = "The parameter contains formatting that is not valid.";

/// One definition a key is minted over.
struct Definition {
    /// What the row is called in an assertion.
    case: String,
    /// The scope the key is defined in.
    scope: &'static str,
    /// The token domains the key is defined over.
    domains: Vec<String>,
}

/// A domain of exactly `width` characters, within `TokenDomain`'s own pattern, and
/// distinct per `label` so two rows are two definitions.
fn domain_of_width(label: &str, width: usize) -> String {
    let mut domain = format!("w{width}x{label}");
    domain.truncate(width);
    let padding = width.saturating_sub(domain.len());
    format!("{domain}{}", "d".repeat(padding))
}

/// The table: every way a definition can differ — how many domains it names, how
/// long each is, which punctuation they use, and which scope the key lives in.
fn definitions() -> Vec<Definition> {
    let longest = format!(
        "{}.example.com",
        "d".repeat(MAX_TOKEN_DOMAIN_LENGTH - ".example.com".len())
    );
    vec![
        Definition {
            case: "one domain, REGIONAL".to_string(),
            scope: SCOPE_REGIONAL,
            domains: vec!["example.com".to_string()],
        },
        Definition {
            case: "one domain, CLOUDFRONT".to_string(),
            scope: SCOPE_CLOUDFRONT,
            domains: vec!["example.com".to_string()],
        },
        Definition {
            case: "the shortest domain the model allows".to_string(),
            scope: SCOPE_REGIONAL,
            domains: vec!["a".to_string()],
        },
        Definition {
            case: "the longest domain the model allows".to_string(),
            scope: SCOPE_REGIONAL,
            domains: vec![longest.clone()],
        },
        Definition {
            case: "two domains".to_string(),
            scope: SCOPE_REGIONAL,
            domains: vec!["one.example.com".to_string(), "two.example.com".to_string()],
        },
        Definition {
            case: "the punctuation a domain name may carry".to_string(),
            scope: SCOPE_REGIONAL,
            domains: vec!["a_b-c.example.com".to_string()],
        },
        Definition {
            case: "the documented maximum of five domains".to_string(),
            scope: SCOPE_CLOUDFRONT,
            domains: (0..MAX_TOKEN_DOMAINS_PER_API_KEY)
                .map(|index| format!("host{index}.example.com"))
                .collect(),
        },
        Definition {
            case: "five domains, each as long as the model allows".to_string(),
            scope: SCOPE_REGIONAL,
            domains: (0..MAX_TOKEN_DOMAINS_PER_API_KEY)
                .map(|index| format!("{index}{}", &longest[1..]))
                .collect(),
        },
    ]
}

/// The widths a single token domain is minted at, spanning `TokenDomain`'s own
/// bounds: the shortest the model allows, the next one up, two in between and the
/// longest it allows
/// (`smithy_query(query="shape",shape="TokenDomain")` → `length 1..253`).
const SINGLE_DOMAIN_WIDTHS: [usize; 5] = [1, 2, 17, 64, MAX_TOKEN_DOMAIN_LENGTH];

/// One row per width in [`SINGLE_DOMAIN_WIDTHS`]: a definition of ONE domain, in one
/// scope, so two rows differ in nothing but how long that domain is.
fn length_cases() -> Vec<Definition> {
    let table: Vec<Definition> = SINGLE_DOMAIN_WIDTHS
        .into_iter()
        .map(|width| Definition {
            case: format!("a single domain of {width} characters"),
            scope: SCOPE_REGIONAL,
            domains: vec![domain_of_width("one", width)],
        })
        .collect();
    assert_within_scope_bound(&table);
    table
}

/// One row per count from one domain to the documented maximum of five, every domain
/// of the same width and in one scope, so two rows differ in nothing but HOW MANY
/// domains the definition names.
fn count_cases() -> Vec<Definition> {
    let table: Vec<Definition> = (1..=MAX_TOKEN_DOMAINS_PER_API_KEY)
        .map(|count| Definition {
            case: format!("{count} domains"),
            scope: SCOPE_REGIONAL,
            domains: (0..count)
                .map(|index| format!("c{count}-host{index}.example.com"))
                .collect(),
        })
        .collect();
    assert_within_scope_bound(&table);
    table
}

/// Every table stays within [`MAX_API_KEYS_PER_SCOPE`] keys per scope, the bound a
/// mint is refused past.
fn assert_within_scope_bound(table: &[Definition]) {
    for scope in [SCOPE_REGIONAL, SCOPE_CLOUDFRONT] {
        let mints = table.iter().filter(|case| case.scope == scope).count();
        assert!(
            mints <= MAX_API_KEYS_PER_SCOPE,
            "the table must stay within {MAX_API_KEYS_PER_SCOPE} keys per scope, got \
             {mints} in {scope}"
        );
    }
}

/// Mint one key; the call must succeed and answer a key value.
async fn mint(waf: &Waf, definition: &Definition) -> String {
    let answered = waf
        .ok(
            "CreateAPIKey",
            json!({ "Scope": definition.scope, "TokenDomains": definition.domains }),
        )
        .await;
    answered["APIKey"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: a mint must answer an APIKey, got {answered}",
                definition.case
            )
        })
        .to_string()
}

/// The token domains `GetDecryptedAPIKey` reports for `api_key`.
async fn decrypted_domains(waf: &Waf, scope: &str, api_key: &str) -> Vec<String> {
    let decrypted: Value = waf
        .ok(
            "GetDecryptedAPIKey",
            json!({ "Scope": scope, "APIKey": api_key }),
        )
        .await;
    decrypted["TokenDomains"]
        .as_array()
        .expect("GetDecryptedAPIKey must report TokenDomains")
        .iter()
        .map(|domain| domain.as_str().unwrap_or_default().to_string())
        .collect()
}

/// How many bytes a key's value carries, decoded by the padded standard-alphabet
/// coder a key is rendered with: the size of the token itself rather than of its
/// rendering. That coder requires canonical padding, so a value it decodes at all is
/// a padded standard-base64 rendering.
fn carried_bytes(api_key: &str, case: &str) -> usize {
    use base64::Engine as _;

    base64::engine::general_purpose::STANDARD
        .decode(api_key)
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: a key must be a padded standard-base64 token, got \
                 {api_key:?} ({error})"
            )
        })
        .len()
}

/// Every minted key satisfies `APIKey`'s modelled form, is rendered in the standard
/// base64 alphabet with that alphabet's padding, and carries the form this service
/// mints a key in — whatever definition it was minted over.
#[tokio::test]
async fn a_minted_key_has_the_modelled_form() {
    let waf = Waf::new();
    for definition in definitions() {
        let case = definition.case.clone();
        let api_key = mint(&waf, &definition).await;
        assert!(
            (1..=MAX_API_KEY_LENGTH).contains(&api_key.len()),
            "case {case:?}: the key must satisfy APIKey's length 1..{MAX_API_KEY_LENGTH}, \
             got {} characters",
            api_key.len()
        );
        assert!(
            !api_key.chars().any(char::is_whitespace),
            "case {case:?}: the key must satisfy APIKey's pattern, got {api_key:?}"
        );
        assert!(
            is_api_key_shaped(&api_key),
            "case {case:?}: the key must carry the form this service mints, got \
             {api_key:?}"
        );

        // The standard alphabet, and nothing outside it: no URL-safe substitute
        // characters, and the padding only where padding goes.
        let body = api_key.trim_end_matches(BASE64_PAD);
        assert!(
            body.chars().all(|character| {
                character.is_ascii_alphanumeric() || character == '+' || character == '/'
            }),
            "case {case:?}: the key must be rendered over A-Za-z0-9+/, got {api_key:?}"
        );
        assert_eq!(
            api_key.len() % 4,
            0,
            "case {case:?}: a padded rendering must be a multiple of four characters, \
             got {} in {api_key:?}",
            api_key.len()
        );

        // The padding a rendering of this many bytes takes, which is what makes the
        // value the padded standard form rather than the unpadded one.
        let carried = carried_bytes(&api_key, &case);
        let expected_padding = (3 - carried % 3) % 3;
        assert_eq!(
            api_key.len() - body.len(),
            expected_padding,
            "case {case:?}: a rendering of {carried} bytes must carry \
             {expected_padding} padding characters, got {api_key:?}"
        );
    }
}

/// A key's WIDTH follows the definition it encodes, one byte of key per byte of token
/// domain: two keys whose definitions differ only in how long their single domain is
/// differ in width by exactly that difference, so the value is an encoding over the
/// definition rather than a record of a width the service picked.
#[tokio::test]
async fn a_minted_keys_width_grows_with_the_length_of_its_definition() {
    let waf = Waf::new();
    // `(case, the characters of token domain the definition names, the bytes the key
    // carries)`, one row per width in the table.
    let mut measured: Vec<(String, usize, usize)> = Vec::new();
    for definition in length_cases() {
        let case = definition.case.clone();
        let defined: usize = definition.domains.iter().map(String::len).sum();
        let api_key = mint(&waf, &definition).await;
        measured.push((case.clone(), defined, carried_bytes(&api_key, &case)));
    }
    assert_eq!(
        measured.len(),
        SINGLE_DOMAIN_WIDTHS.len(),
        "the table must mint one key per width, got {measured:?}"
    );
    for pair in measured.windows(2) {
        let [(narrower_case, narrower_defined, narrower_carried), (case, defined, carried)] = pair
        else {
            continue;
        };
        // Signed, so a key that came back NARROWER than the one before it reports what
        // diverged rather than overflowing the subtraction.
        let widened = width_delta(*carried, *narrower_carried);
        let defined_wider = width_delta(*defined, *narrower_defined);
        assert_eq!(
            widened, defined_wider,
            "case {case:?}: a definition {defined_wider} characters wider than case \
             {narrower_case:?}'s ({narrower_carried} bytes) must mint a key that many \
             bytes wider, got {carried} bytes, {widened} more"
        );
    }
}

/// How much wider `wider` is than `narrower`, as a signed difference: a value that is
/// not wider reports a negative difference instead of wrapping.
fn width_delta(wider: usize, narrower: usize) -> i64 {
    i64::try_from(wider).unwrap_or(i64::MAX) - i64::try_from(narrower).unwrap_or(i64::MAX)
}

/// A key's width also grows with HOW MANY domains its definition names: every further
/// token domain the key "contains" widens the value by at least that domain's own
/// characters, up to the documented maximum of five domains.
#[tokio::test]
async fn a_minted_keys_width_grows_with_how_many_domains_its_definition_names() {
    let waf = Waf::new();
    let mut previous: Option<(String, usize)> = None;
    for definition in count_cases() {
        let case = definition.case.clone();
        let added: usize = definition
            .domains
            .last()
            .map(String::len)
            .unwrap_or_default();
        let api_key = mint(&waf, &definition).await;
        let carried = carried_bytes(&api_key, &case);
        if let Some((fewer_case, fewer_carried)) = &previous {
            assert!(
                carried >= fewer_carried + added,
                "case {case:?}: one domain more than case {fewer_case:?} \
                 ({fewer_carried} bytes) must widen the key by at least that domain's \
                 {added} characters, got {carried} bytes"
            );
        }
        previous = Some((case, carried));
    }
    assert!(
        previous.is_some(),
        "the table must mint at least one key, got none"
    );
}

/// The VALUE carries the definition: a minted key decrypts, on its own, back to the
/// scope it was minted in, the set of token domains it was minted over and the instant
/// it was minted at — the three things `GetDecryptedAPIKey` reports — and it is wide
/// enough to be carrying them, while still fitting inside `APIKey`'s own ceiling for
/// every definition a key can be minted over.
#[tokio::test]
async fn a_minted_key_decrypts_on_its_own_to_the_definition_it_encodes() {
    let waf = Waf::new();
    for definition in definitions() {
        let case = definition.case.clone();
        let defined: usize = definition.domains.iter().map(String::len).sum();
        let mut expected = definition.domains.clone();
        expected.sort();
        expected.dedup();
        let api_key = mint(&waf, &definition).await;

        let decrypted = decrypt_api_key(&api_key).unwrap_or_else(|| {
            panic!("case {case:?}: the key value itself must decrypt, got {api_key:?}")
        });
        assert_eq!(
            (decrypted.scope.as_str(), &decrypted.token_domains),
            (definition.scope, &expected),
            "case {case:?}: the value must carry the scope and the domains it was \
             minted over, got {decrypted:?}"
        );

        // The instant the value carries is the instant the service reports for the
        // key, in the epoch seconds the wire renders a modelled timestamp as.
        let reported: Value = waf
            .ok(
                "GetDecryptedAPIKey",
                json!({ "Scope": definition.scope, "APIKey": &api_key }),
            )
            .await;
        let seconds = reported["CreationTimestamp"].as_f64().unwrap_or_else(|| {
            panic!("case {case:?}: a decrypted read must report a CreationTimestamp, got {reported}")
        });
        #[allow(clippy::cast_possible_truncation)]
        let reported_millis = (seconds * 1000.0).round() as i64;
        assert_eq!(
            decrypted.created_at_millis, reported_millis,
            "case {case:?}: the value must carry the creation instant the service \
             reports ({reported_millis} ms), got {} ms",
            decrypted.created_at_millis
        );

        // Wide enough to be carrying that definition — the sealing's own overhead
        // plus the domains themselves — and inside the length the model allows.
        assert!(
            carried_bytes(&api_key, &case) > API_KEY_ENVELOPE_OVERHEAD_LEN + defined,
            "case {case:?}: a key must carry its {defined} characters of definition \
             beside the {API_KEY_ENVELOPE_OVERHEAD_LEN} bytes of sealing, got {} bytes",
            carried_bytes(&api_key, &case)
        );
        assert!(
            (1..=MAX_API_KEY_LENGTH).contains(&api_key.len()),
            "case {case:?}: a key must stay inside APIKey's \
             {MAX_API_KEY_LENGTH}-character ceiling, got {} characters",
            api_key.len()
        );
    }
}

/// Both reads of a key — its decrypted form, out of the value itself, and its listing
/// summary, out of the key's own record — report exactly the token domains the mint
/// named, for every definition a key can be minted over, so the two agree.
#[tokio::test]
async fn both_reads_of_a_key_report_the_definition_it_was_minted_over() {
    let waf = Waf::new();
    for definition in definitions() {
        let case = definition.case.clone();
        let api_key = mint(&waf, &definition).await;
        let mut expected = definition.domains.clone();
        expected.sort();
        expected.dedup();

        let decrypted = decrypted_domains(&waf, definition.scope, &api_key).await;
        assert_eq!(
            decrypted, expected,
            "case {case:?}: GetDecryptedAPIKey must report the domains the key was \
             defined over, got {decrypted:?}"
        );

        let listed: Value = waf
            .ok("ListAPIKeys", json!({ "Scope": definition.scope }))
            .await;
        let summary = listed["APIKeySummaries"]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {case:?}: ListAPIKeys must report summaries, got {listed}")
            })
            .iter()
            .find(|summary| summary["APIKey"].as_str() == Some(api_key.as_str()))
            .unwrap_or_else(|| {
                panic!("case {case:?}: ListAPIKeys must list the key just minted, got {listed}")
            })
            .clone();
        let reported: Vec<String> = summary["TokenDomains"]
            .as_array()
            .unwrap_or_else(|| {
                panic!("case {case:?}: a summary must carry TokenDomains, got {summary}")
            })
            .iter()
            .map(|domain| domain.as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: ListAPIKeys must report the domains the key was defined \
             over, got {reported:?}"
        );
    }
}

/// A key reads back to exactly the definition it was minted over — the set of token
/// domains, in the one order a key's record stores them in — and no two definitions
/// share a key.
#[tokio::test]
async fn a_key_decrypts_back_to_its_own_definition() {
    let waf = Waf::new();
    let mut minted: Vec<String> = Vec::new();
    for definition in definitions() {
        let case = definition.case.clone();
        let api_key = mint(&waf, &definition).await;
        let mut expected = definition.domains.clone();
        expected.sort();
        expected.dedup();
        let reported = decrypted_domains(&waf, definition.scope, &api_key).await;
        assert_eq!(
            reported, expected,
            "case {case:?}: the key must read back to the domains it was defined \
             over, got {reported:?}"
        );
        assert!(
            !minted.contains(&api_key),
            "case {case:?}: two definitions must not share a key, got {api_key:?}"
        );
        minted.push(api_key);
    }
}

/// A token domain that IS a public suffix is refused by every member that takes one,
/// and a registrable domain is accepted — the rule every `TokenDomains` member states:
/// "public suffixes aren't allowed. For example, you can't use `gov.au` or `co.uk` as
/// token domains" (`CreateAPIKey$TokenDomains`, and `TokenDomains` on a web ACL
/// created or updated).
///
/// The refused rows span the shapes a public suffix takes rather than the one domain
/// the report named: a single-label suffix, two-label ones, a suffix of the list's
/// private section, and one written in another case — plus the position the bad domain
/// takes in the list. The accepted rows span a registration under each of those
/// suffixes, which is what makes the rule about the suffix and not about the text
/// around it. Every row is run through all three members, so a domain one operation
/// refuses cannot enter the store through another.
#[tokio::test]
async fn a_token_domain_that_is_a_public_suffix_is_refused_everywhere_one_is_taken() {
    // `(case, the domains a request names, the domain WAF is expected to report)`.
    // Each offending value is an entry of the Public Suffix List — the list that
    // DEFINES a public suffix, read through the `psl` crate: `com`, `co.uk` and
    // `gov.au` from its ICANN section and `github.io` from its private one. The list
    // is matched without regard to case, and a name may be written fully qualified
    // with the root's own trailing dot, so those rows are the same suffixes.
    let refused: &[(&str, &[&str], &str)] = &[
        ("a single-label suffix", &["com"], "com"),
        ("a two-label suffix", &["co.uk"], "co.uk"),
        ("another two-label suffix", &["gov.au"], "gov.au"),
        ("a suffix in upper case", &["CO.UK"], "CO.UK"),
        (
            "a suffix of the list's private section",
            &["github.io"],
            "github.io",
        ),
        (
            "a suffix written fully qualified, with the root's own dot",
            &["co.uk."],
            "co.uk.",
        ),
        (
            "a registrable domain followed by a suffix",
            &["store.abc.com", "co.uk"],
            "co.uk",
        ),
        (
            "a suffix followed by a registrable domain",
            &["co.uk", "store.abc.com"],
            "co.uk",
        ),
    ];
    // The same suffixes with a registrable label in front of them, which is what a
    // client application's domain is. Fewer rows than [`MAX_API_KEYS_PER_SCOPE`], the
    // bound a mint is refused past.
    let accepted: &[(&str, &[&str])] = &[
        ("a registration under a single-label suffix", &["abc.com"]),
        ("a registration under a two-label suffix", &["abc.co.uk"]),
        ("a subdomain of one", &["store.abc.co.uk"]),
        (
            "a registration under a private-section suffix",
            &["mysite.github.io"],
        ),
        ("two registrable domains", &["abc.com", "store.abc.co.uk"]),
    ];
    assert!(
        accepted.len() <= MAX_API_KEYS_PER_SCOPE,
        "the accepted table must stay within {MAX_API_KEYS_PER_SCOPE} keys per scope, \
         got {}",
        accepted.len()
    );

    let waf = Waf::new();
    let (web_acl_id, _web_acl_arn, lock_token) =
        create_web_acl(&waf, SCOPE_REGIONAL, "token-domain-acl", json!([])).await;

    for (case, domains, offending) in refused {
        for (operation, body) in token_domain_requests(domains, &web_acl_id, &lock_token) {
            let refusal = waf
                .refused(
                    operation,
                    body,
                    "WAFInvalidParameterException",
                    &format!("{operation}: {case}"),
                )
                .await;
            assert_eq!(
                refusal["Field"].as_str(),
                Some("TOKEN_DOMAIN"),
                "case {operation} {case:?}: the refusal must name the token-domain \
                 field, got {refusal}"
            );
            assert_eq!(
                refusal["Parameter"].as_str(),
                Some(*offending),
                "case {operation} {case:?}: the refusal must echo the domain at fault, \
                 got {refusal}"
            );
            assert_eq!(
                refusal["Reason"].as_str(),
                Some(FORMAT_NOT_VALID),
                "case {operation} {case:?}: expected the formatting reason, got {refusal}"
            );
            assert_eq!(
                refusal["message"].as_str(),
                Some(
                    format!(
                        "Error reason: {FORMAT_NOT_VALID}, field: TOKEN_DOMAIN, \
                         parameter: {offending}"
                    )
                    .as_str()
                ),
                "case {operation} {case:?}: the message must be composed from Reason, \
                 Field and Parameter, got {refusal}"
            );
        }
    }

    // Nothing a refusal named entered the store: the web ACL still carries no token
    // domains at all, and no web ACL by the name a refused create asked for exists.
    let read_back = waf
        .ok(
            "GetWebACL",
            json!({ "Name": "token-domain-acl", "Scope": SCOPE_REGIONAL, "Id": &web_acl_id }),
        )
        .await;
    assert!(
        read_back["WebACL"]["TokenDomains"].is_null(),
        "a refused save must leave the web ACL without token domains, got {read_back}"
    );

    // Each accepted row mints a key and saves the web ACL, which rotates its lock
    // token: the row reads back what it stored, through the readers a client uses.
    let mut lock_token = lock_token;
    for (case, domains) in accepted {
        let minted = waf
            .ok(
                "CreateAPIKey",
                json!({ "Scope": SCOPE_REGIONAL, "TokenDomains": domains }),
            )
            .await;
        assert!(
            minted["APIKey"].as_str().is_some_and(|key| !key.is_empty()),
            "case {case:?}: a registrable domain must mint a key, got {minted}"
        );
        let saved = waf
            .ok(
                "UpdateWebACL",
                json!({
                    "Name": "token-domain-acl",
                    "Scope": SCOPE_REGIONAL,
                    "Id": &web_acl_id,
                    "LockToken": &lock_token,
                    "DefaultAction": { "Allow": {} },
                    "VisibilityConfig": visibility("token-domain-acl"),
                    "TokenDomains": domains,
                }),
            )
            .await;
        lock_token = saved["NextLockToken"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case {case:?}: an accepted update answers a NextLockToken, got {saved}")
            })
            .to_string();
        let read_back = waf
            .ok(
                "GetWebACL",
                json!({ "Name": "token-domain-acl", "Scope": SCOPE_REGIONAL, "Id": &web_acl_id }),
            )
            .await;
        assert_eq!(
            read_back["WebACL"]["TokenDomains"],
            json!(domains),
            "case {case:?}: the saved web ACL must carry the domains it accepted, got \
             {read_back}"
        );
    }
}

/// One request per member that takes token domains, each naming `domains`: the API
/// key's own, and a web ACL created and updated with them.
fn token_domain_requests(
    domains: &[&str],
    web_acl_id: &str,
    lock_token: &str,
) -> Vec<(&'static str, Value)> {
    vec![
        (
            "CreateAPIKey",
            json!({ "Scope": SCOPE_REGIONAL, "TokenDomains": domains }),
        ),
        (
            "CreateWebACL",
            json!({
                "Name": "token-domain-created",
                "Scope": SCOPE_REGIONAL,
                "DefaultAction": { "Allow": {} },
                "VisibilityConfig": visibility("token-domain-created"),
                "TokenDomains": domains,
            }),
        ),
        (
            "UpdateWebACL",
            json!({
                "Name": "token-domain-acl",
                "Scope": SCOPE_REGIONAL,
                "Id": web_acl_id,
                "LockToken": lock_token,
                "DefaultAction": { "Allow": {} },
                "VisibilityConfig": visibility("token-domain-acl"),
                "TokenDomains": domains,
            }),
        ),
    ]
}
