// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for how this service WORDS the refusal of a modelled
//! `@pattern` it has to apply by hand.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes.
//!
//! The rule under test: a modelled `@pattern` this service applies ITSELF is refused in
//! the same words every constraint refusal of this service carries — the
//! `N validation error detected:` envelope around
//! `Value at '<the member path>' failed to satisfy constraint: Member must satisfy regular
//! expression pattern: <the expression this service publishes for the member>`, stating no
//! submitted value, with `fieldList` blaming that same path with the requirement half of
//! that clause — whichever member and whichever expression it is.
//!
//! `N` is the number of violations the REQUEST carries, not the number the answer happens
//! to mention: one request breaking several of these patterns is refused ONCE, with a
//! clause and a blamed field for each — which is what
//! [`a_request_breaking_several_hand_applied_patterns_states_every_one`] below drives, the
//! rows of the table above each carrying exactly ONE offending value so that each
//! transcribes one clause.
//!
//! THREE modelled patterns reach this service by hand, for reasons that are the
//! framework's rather than the model's: `EmailContactName`'s `[\w-.~]+`, whose character
//! class the walk's regex engine refuses; `TagKey`'s `^(?!aws:).{1,128}$`, a map-key
//! constraint the walk does not visit and a look-ahead it cannot compile; and
//! `EmailContactAddress`'s `^(.+)@(.+)$`, which that engine compiles but reads with a `.`
//! excluding a line FEED alone, where the modelled ECMA-262 `.` excludes every line
//! terminator — so a value whose only offence is one of the other three terminators
//! satisfies the compiled expression and reaches the handler. The table below spans all
//! THREE, and every member each travels through: `CreateEmailContact$name`,
//! `CreateEmailContact$emailAddress`, `CreateEmailContact$tags`, `TagResource$tags` and
//! `UntagResource$tagKeys` — the span [`HAND_APPLIED_SITES`] states from this service's
//! own pattern constants, which
//! [`the_table_spans_every_pattern_this_service_applies_by_hand`] holds the table to, so
//! a pattern this crate starts or stops applying by hand cannot leave the span stale.
//!
//! The expectation is TRANSCRIBED: the envelope, `at '<path>'` and the expression this
//! service publishes for the member are pinned as literal text, so the suite states AWS's
//! wording independently of the code that renders it.

use std::collections::BTreeSet;

use serde_json::{json, Map, Value};
use service_com_amazonaws_notificationscontacts_notificationscontacts::ops::types::UNTAG_RESOURCE_INPUT_SCHEMA;
use service_com_amazonaws_notificationscontacts_notificationscontacts::state::{
    EMAIL_CONTACT_ADDRESS_PATTERN, EMAIL_CONTACT_NAME_PATTERN, MAX_TAG_KEY_LEN, TAG_KEY_PATTERN,
};
// The ceiling the framework's own constraint walk collects violations under, which is the
// one a refusal this service words itself is bounded by too.
use service_common::validation::MAX_VIOLATIONS;

use crate::email_contacts::{create, emulator, error_code, list, Emulator};
use crate::resource_tag_writes::{tag, untag, TAG_MUTATION_SUCCESS_STATUS};
use crate::resource_tags::{create_tagged, pair, tag_map, tags_ok};

/// What the framework's constraint clause puts between its subject and the requirement
/// the refused value broke.
const CONSTRAINT_SEPARATOR: &str = " failed to satisfy constraint: ";

/// The expression a refusal ADVERTISES for a member whose modelled `@pattern` is
/// [`TAG_KEY_PATTERN`]: that pattern as this service publishes it, without the
/// whole-value anchors it is written with. Transcribed, so the suite states the published
/// expression independently of the code that strips those anchors.
const PUBLISHED_TAG_KEY_PATTERN: &str = r"(?!aws:).{1,128}";

/// The same for [`EMAIL_CONTACT_NAME_PATTERN`], which the model writes with neither
/// anchor — so what this service publishes for it is that expression itself.
const PUBLISHED_NAME_PATTERN: &str = r"[\w-.~]+";

/// The same for [`EMAIL_CONTACT_ADDRESS_PATTERN`], also written with both anchors.
const PUBLISHED_ADDRESS_PATTERN: &str = r"(.+)@(.+)";

/// The prefix `TagKey`'s leading `(?!aws:)` look-ahead excludes.
const RESERVED_PREFIX: &str = "aws:";

/// Every SITE a modelled `@pattern` of this service is applied at by hand: the input
/// member a value travels through, written `<Operation>$<member>`, and the modelled
/// expression that member's target declares — named by this service's own constant, so a
/// pattern this crate starts or stops applying by hand shows up here rather than in
/// prose.
///
/// This is the span the suite claims to be exhaustive over, and
/// [`the_table_spans_every_pattern_this_service_applies_by_hand`] holds the table to it.
const HAND_APPLIED_SITES: [(&str, &str); 5] = [
    ("CreateEmailContact$name", EMAIL_CONTACT_NAME_PATTERN),
    (
        "CreateEmailContact$emailAddress",
        EMAIL_CONTACT_ADDRESS_PATTERN,
    ),
    ("CreateEmailContact$tags", TAG_KEY_PATTERN),
    ("TagResource$tags", TAG_KEY_PATTERN),
    ("UntagResource$tagKeys", TAG_KEY_PATTERN),
];

/// The expression a refusal ADVERTISES for a member whose modelled `@pattern` is
/// `modelled`: the transcribed published form of each pattern this service applies by
/// hand. A modelled expression with no published form here is one this suite does not
/// state the wording of, which is the drift the coverage test exists to catch.
fn published_expression(modelled: &str) -> &'static str {
    match modelled {
        TAG_KEY_PATTERN => PUBLISHED_TAG_KEY_PATTERN,
        EMAIL_CONTACT_NAME_PATTERN => PUBLISHED_NAME_PATTERN,
        EMAIL_CONTACT_ADDRESS_PATTERN => PUBLISHED_ADDRESS_PATTERN,
        other => panic!(
            "this suite states the published form of every pattern applied by hand, and \
             none for {other:?}"
        ),
    }
}

/// How the offending value reaches the service.
enum Request {
    /// `CreateEmailContact` carrying this `name`.
    Name(String),
    /// `CreateEmailContact` carrying this `emailAddress`.
    Address(String),
    /// `CreateEmailContact` carrying a tag map with these keys.
    CreateTags(Vec<String>),
    /// `TagResource` carrying a tag map with these keys.
    TagResourceTags(Vec<String>),
    /// `UntagResource` naming these keys, in this order.
    UntagTagKeys(Vec<String>),
}

/// One by-hand `@pattern` refusal.
struct Case {
    /// What this row varies, named in every assertion.
    what: &'static str,
    /// The [`HAND_APPLIED_SITES`] entry this row drives.
    site: &'static str,
    request: Request,
    /// The one value of the request outside the pattern, which the refusal must NOT
    /// state.
    value: String,
    /// The path the clause must blame.
    path: String,
    /// The expression a refusal of the member that path names advertises.
    pattern: &'static str,
}

fn keys(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

/// Every row is one request refused by a pattern this service applies by hand, the rows
/// differing along what the rule generalises over: which of the THREE patterns is broken,
/// which member the value travels through (a map key, a list element, a plain string),
/// which part of the expression the value breaks (the reserved prefix, each side of the
/// 1..128 bound, a line terminator, a character outside the name class), WHICH line
/// terminator it is and where in the value it sits, how many offending values the request
/// carries, and WHERE the offending one sits among the legal ones — which is what decides
/// the position a list path names.
fn refusal_table() -> Vec<Case> {
    let over_long = "k".repeat(MAX_TAG_KEY_LEN + 1);
    vec![
        // `TagKey` through a map KEY: the map member is what a refusal blames, because
        // the centralized walk visits no map key and so has no position to name there.
        Case {
            what: "a reserved tag key on TagResource",
            site: "TagResource$tags",
            request: Request::TagResourceTags(keys(&["aws:owner"])),
            value: "aws:owner".to_string(),
            path: "tags".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        Case {
            what: "the reserved prefix alone on TagResource",
            site: "TagResource$tags",
            request: Request::TagResourceTags(keys(&[RESERVED_PREFIX])),
            value: RESERVED_PREFIX.to_string(),
            path: "tags".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        Case {
            what: "the empty tag key on TagResource",
            site: "TagResource$tags",
            request: Request::TagResourceTags(keys(&[""])),
            value: String::new(),
            path: "tags".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        Case {
            what: "a tag key one character past the maximum on TagResource",
            site: "TagResource$tags",
            request: Request::TagResourceTags(vec![over_long.clone()]),
            value: over_long.clone(),
            path: "tags".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        Case {
            what: "a reserved tag key beside two legal ones on TagResource",
            site: "TagResource$tags",
            request: Request::TagResourceTags(keys(&["team", "aws:owner", "env"])),
            value: "aws:owner".to_string(),
            path: "tags".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        Case {
            what: "two refused tag keys on TagResource, the lexicographically first blamed",
            site: "TagResource$tags",
            request: Request::TagResourceTags(keys(&["aws:owner", ""])),
            value: String::new(),
            path: "tags".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        // The same pattern, the same path spelling, through the create that mints the
        // resource the map travels with.
        Case {
            what: "a tag key carrying a line terminator on CreateEmailContact",
            site: "CreateEmailContact$tags",
            request: Request::CreateTags(keys(&["line\u{2028}break"])),
            value: "line\u{2028}break".to_string(),
            path: "tags".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        Case {
            what: "a reserved tag key beside a legal one on CreateEmailContact",
            site: "CreateEmailContact$tags",
            request: Request::CreateTags(keys(&["team", "aws:cost"])),
            value: "aws:cost".to_string(),
            path: "tags".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        // `TagKey` through a LIST element: the walk names an element by its 1-based
        // position and the step into the collection, so the path moves with the position.
        Case {
            what: "a reserved element alone on UntagResource",
            site: "UntagResource$tagKeys",
            request: Request::UntagTagKeys(keys(&["aws:owner"])),
            value: "aws:owner".to_string(),
            path: "tagKeys.1.member".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        Case {
            what: "a reserved element after a legal one on UntagResource",
            site: "UntagResource$tagKeys",
            request: Request::UntagTagKeys(keys(&["team", "aws:owner"])),
            value: "aws:owner".to_string(),
            path: "tagKeys.2.member".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        Case {
            what: "an over-long element third on UntagResource",
            site: "UntagResource$tagKeys",
            request: Request::UntagTagKeys(vec![
                "team".to_string(),
                "env".to_string(),
                over_long.clone(),
            ]),
            value: over_long,
            path: "tagKeys.3.member".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        // One offending element among legal ones. A list carrying SEVERAL offending
        // elements is a request with several violations, which
        // [`a_request_breaking_several_hand_applied_patterns_states_every_one`] owns:
        // each is stated in the one envelope, so such a request cannot be a row of this
        // table, whose rows transcribe one clause each.
        Case {
            what: "an element carrying a line feed after a legal one on UntagResource",
            site: "UntagResource$tagKeys",
            request: Request::UntagTagKeys(keys(&["team", "line\nbreak"])),
            value: "line\nbreak".to_string(),
            path: "tagKeys.2.member".to_string(),
            pattern: PUBLISHED_TAG_KEY_PATTERN,
        },
        // `EmailContactName` through a plain string member: the member names itself.
        Case {
            what: "a name carrying a space on CreateEmailContact",
            site: "CreateEmailContact$name",
            request: Request::Name("team alpha".to_string()),
            value: "team alpha".to_string(),
            path: "name".to_string(),
            pattern: PUBLISHED_NAME_PATTERN,
        },
        Case {
            what: "a name carrying a slash on CreateEmailContact",
            site: "CreateEmailContact$name",
            request: Request::Name("a/b".to_string()),
            value: "a/b".to_string(),
            path: "name".to_string(),
            pattern: PUBLISHED_NAME_PATTERN,
        },
        Case {
            what: "a name of non-ascii letters on CreateEmailContact",
            site: "CreateEmailContact$name",
            request: Request::Name("équipe".to_string()),
            value: "équipe".to_string(),
            path: "name".to_string(),
            pattern: PUBLISHED_NAME_PATTERN,
        },
        // `EmailContactAddress` through a third plain string member, which likewise names
        // itself. The values that reach the HANDLER here are the ones the walk's own
        // engine ADMITS and the modelled expression excludes: a carriage return, a line
        // separator or a paragraph separator, which that engine's `.` matches and the
        // modelled ECMA-262 `.` does not. Every row sits inside the member's own 6..254
        // `@length`, so only the pattern can refuse it. The values the walk itself
        // refuses — a line feed, a missing separator, a separator with nothing on one
        // side — are the sibling suite `email_contact_address_pattern`'s rows.
        Case {
            what: "an address carrying a carriage return in its local part",
            site: "CreateEmailContact$emailAddress",
            request: Request::Address("on\rcall@example.com".to_string()),
            value: "on\rcall@example.com".to_string(),
            path: "emailAddress".to_string(),
            pattern: PUBLISHED_ADDRESS_PATTERN,
        },
        Case {
            what: "an address opening with a carriage return",
            site: "CreateEmailContact$emailAddress",
            request: Request::Address("\roncall@example.com".to_string()),
            value: "\roncall@example.com".to_string(),
            path: "emailAddress".to_string(),
            pattern: PUBLISHED_ADDRESS_PATTERN,
        },
        Case {
            what: "an address carrying the line separator U+2028 in its domain",
            site: "CreateEmailContact$emailAddress",
            request: Request::Address("oncall@exa\u{2028}mple.com".to_string()),
            value: "oncall@exa\u{2028}mple.com".to_string(),
            path: "emailAddress".to_string(),
            pattern: PUBLISHED_ADDRESS_PATTERN,
        },
        Case {
            what: "an address ending in the paragraph separator U+2029",
            site: "CreateEmailContact$emailAddress",
            request: Request::Address("oncall@example.com\u{2029}".to_string()),
            value: "oncall@example.com\u{2029}".to_string(),
            path: "emailAddress".to_string(),
            pattern: PUBLISHED_ADDRESS_PATTERN,
        },
    ]
}

/// The tag map a request carries for `keys`, each pair valued the same way.
fn tag_object(names: &[String]) -> Value {
    let mut tags = Map::new();
    for name in names {
        tags.insert(name.clone(), json!("v"));
    }
    Value::Object(tags)
}

/// The starting tag set of a contact a write-row is driven against, so a refused write
/// can be shown to have persisted nothing.
fn starting_tags() -> std::collections::BTreeMap<String, String> {
    tag_map([pair("keep", "me")])
}

/// Drive one row and return its status and body.
async fn refused(em: &Emulator, index: usize, request: &Request) -> (u16, Value) {
    match request {
        Request::Name(name) => {
            create(
                em,
                &json!({
                    "name": name,
                    "emailAddress": format!("contact-{index}@example.com"),
                }),
            )
            .await
        }
        Request::Address(address) => {
            create(
                em,
                &json!({
                    "name": format!("contact-{index}"),
                    "emailAddress": address,
                }),
            )
            .await
        }
        Request::CreateTags(names) => {
            create(
                em,
                &json!({
                    "name": format!("contact-{index}"),
                    "emailAddress": format!("contact-{index}@example.com"),
                    "tags": tag_object(names),
                }),
            )
            .await
        }
        Request::TagResourceTags(names) => {
            let arn = create_tagged(em, &format!("contact-{index}"), Some(&starting_tags())).await;
            let request = tag_map(names.iter().map(|name| pair(name, "v")));
            tag(em, &arn, &request).await
        }
        Request::UntagTagKeys(names) => {
            let arn = create_tagged(em, &format!("contact-{index}"), Some(&starting_tags())).await;
            untag(em, &arn, names).await
        }
    }
}

/// The words a `@pattern` refusal at `path` carries: the whole envelope, and the
/// requirement half of its clause.
///
/// TRANSCRIBED — the sentence this service states is the rule under test, so it is written
/// out here rather than produced by the code that renders it.
fn transcribed(path: &str, pattern: &str) -> (String, String) {
    let requirement = format!("Member must satisfy regular expression pattern: {pattern}");
    let envelope =
        format!("1 validation error detected: Value at '{path}'{CONSTRAINT_SEPARATOR}{requirement}");
    (envelope, requirement)
}

/// A value short enough to name in an assertion message.
fn shown(value: &str) -> String {
    let head: String = value.chars().take(24).collect();
    if head.chars().count() == value.chars().count() {
        format!("{head:?}")
    } else {
        format!("{head:?}… [{} characters]", value.chars().count())
    }
}

/// The `message` of a `ValidationException` body.
fn message(body: &Value) -> &str {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a ValidationException carries a message, got {body:?}"))
}

#[tokio::test]
async fn every_hand_applied_pattern_is_refused_in_this_services_own_words() {
    let table = refusal_table();
    assert!(
        table.len() >= 5,
        "the refusal table must span the class, got {} rows",
        table.len()
    );

    // One account per row: the published per-account email-contact quota bounds how many
    // contacts one account may HOLD at a time, and these rows are about the wording of a
    // refusal rather than about that quota.
    for (index, case) in table.iter().enumerate() {
        let em = emulator();
        let (status, body) = refused(&em, index, &case.request).await;

        assert_eq!(
            status, 400,
            "case {:?}: a value outside the modelled pattern must be refused, got {status} / \
             {body:?}",
            case.what
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {:?}: expected ValidationException, got {body:?}",
            case.what
        );

        let stated = message(&body);
        let (expected, requirement) = transcribed(&case.path, case.pattern);
        assert_eq!(
            stated, expected,
            "case {:?}: expected {expected:?}, got {stated:?}",
            case.what
        );

        // The halves of that sentence, each pinned on its own, and the one thing it must
        // NOT carry: the value the request submitted.
        assert!(
            stated.starts_with("1 validation error detected: "),
            "case {:?}: the refusal must carry the validation envelope, got {stated:?}",
            case.what
        );
        assert!(
            stated.contains(&format!("Value at '{}'", case.path)),
            "case {:?}: the refusal must blame the member path {:?} and state no value, got \
             {stated:?}",
            case.what,
            case.path
        );
        // A row whose refused value occurs inside the ADVERTISED expression itself — the
        // reserved prefix that expression's look-ahead names — cannot be told apart by
        // containment; the equality above already pins its whole sentence.
        assert!(
            case.value.is_empty()
                || case.pattern.contains(case.value.as_str())
                || !stated.contains(&case.value),
            "case {:?}: the refusal must not state the value it refused ({}), got {stated:?}",
            case.what,
            shown(&case.value)
        );
        assert!(
            stated.contains(&format!(
                "{CONSTRAINT_SEPARATOR}Member must satisfy regular expression pattern: {}",
                case.pattern
            )),
            "case {:?}: the refusal must state the expression this service publishes, got \
             {stated:?}",
            case.what
        );

        // `fieldList` blames the same path with the requirement half of that clause.
        let fields = body
            .get("fieldList")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {:?}: expected a fieldList, got {body:?}", case.what));
        assert_eq!(
            fields.len(),
            1,
            "case {:?}: one refused value blames one field, got {fields:?}",
            case.what
        );
        let field = fields
            .first()
            .unwrap_or_else(|| panic!("case {:?}: expected one field, got {fields:?}", case.what));
        assert_eq!(
            field.get("name").and_then(Value::as_str),
            Some(case.path.as_str()),
            "case {:?}: the blamed field must be the member path, got {field:?}",
            case.what
        );
        assert_eq!(
            field.get("message").and_then(Value::as_str),
            Some(requirement.as_str()),
            "case {:?}: the blamed field must carry the requirement half of the clause, got \
             {field:?}",
            case.what
        );
    }
}

/// The same request with its one offending value dropped is accepted, so the refusals
/// above are the pattern's and not the request's shape.
#[tokio::test]
async fn the_same_request_without_the_offending_value_is_accepted() {
    let em = emulator();
    let arn = create_tagged(&em, "accepted", Some(&starting_tags())).await;
    let legal = tag_map([pair("team", "infra"), pair("env", "prod")]);

    let (status, body) = tag(&em, &arn, &legal).await;
    assert_eq!(
        status, TAG_MUTATION_SUCCESS_STATUS,
        "case \"a tag map every key of which the pattern admits\": expected \
         {TAG_MUTATION_SUCCESS_STATUS}, got {status} / {body:?}"
    );
    let mut expected = starting_tags();
    expected.extend(legal);
    let reported = tags_ok(&em, &arn).await;
    assert_eq!(
        reported, expected,
        "case \"a tag map every key of which the pattern admits\": the pairs must land, got \
         {reported:?}"
    );

    let (status, body) = untag(&em, &arn, &keys(&["team", "env"])).await;
    assert_eq!(
        status, TAG_MUTATION_SUCCESS_STATUS,
        "case \"a tagKeys list every element of which the pattern admits\": expected \
         {TAG_MUTATION_SUCCESS_STATUS}, got {status} / {body:?}"
    );
    let reported = tags_ok(&em, &arn).await;
    assert_eq!(
        reported,
        starting_tags(),
        "case \"a tagKeys list every element of which the pattern admits\": the named keys \
         must be removed, got {reported:?}"
    );
}

/// `TagKey` declares its 1..128 bound INSIDE the pattern the centralized walk cannot
/// apply, so a key of ANY size reaches the handler. Such a key still earns the refusal,
/// which still names the path and the expression — and because no clause of this service
/// states the value it refused, the answer stays small whatever the request's size: one
/// request cannot choose the size of its own error response.
#[tokio::test]
async fn a_huge_refused_tag_key_is_refused_without_being_stated() {
    let em = emulator();
    let arn = create_tagged(&em, "huge", Some(&starting_tags())).await;
    let huge = format!("{RESERVED_PREFIX}{}", "k".repeat(100_000));

    let (status, body) = tag(&em, &arn, &tag_map([pair(&huge, "v")])).await;
    assert_eq!(
        status, 400,
        "case \"a tag key far past any bound\": expected 400, got {status} / {body:?}"
    );
    let stated = message(&body);
    let (expected, _) = transcribed("tags", PUBLISHED_TAG_KEY_PATTERN);
    assert_eq!(
        stated, expected,
        "case \"a tag key far past any bound\": expected {expected:?}, got {stated:?}"
    );
    assert!(
        !stated.contains(&"k".repeat(MAX_TAG_KEY_LEN)),
        "case \"a tag key far past any bound\": the refusal must not state the key it refused, \
         got {stated:?}"
    );
    assert!(
        stated.len() < huge.len() / 10,
        "case \"a tag key far past any bound\": a {} byte key must not produce a request-sized \
         message, got {} bytes",
        huge.len(),
        stated.len()
    );
    let reported = tags_ok(&em, &arn).await;
    assert_eq!(
        reported,
        starting_tags(),
        "case \"a tag key far past any bound\": a refused write persists nothing, got \
         {reported:?}"
    );
}

/// The expressions these refusals ADVERTISE are the model's own stripped of the
/// whole-value anchors each is written with, rather than literals that can drift from the
/// model.
#[test]
fn each_published_expression_is_the_modelled_one_without_its_anchors() {
    // (case, the model's expression, the one a refusal advertises)
    for (case, modelled, published) in [
        (
            "the tag-key expression, anchored at both ends",
            TAG_KEY_PATTERN,
            PUBLISHED_TAG_KEY_PATTERN,
        ),
        (
            "the name expression, anchored by neither end",
            EMAIL_CONTACT_NAME_PATTERN,
            PUBLISHED_NAME_PATTERN,
        ),
        (
            "the address expression, anchored at both ends",
            EMAIL_CONTACT_ADDRESS_PATTERN,
            PUBLISHED_ADDRESS_PATTERN,
        ),
    ] {
        let head = modelled.strip_prefix('^').unwrap_or(modelled);
        let stripped = head.strip_suffix('$').unwrap_or(head);
        assert_eq!(
            stripped, published,
            "case {case:?}: expected {stripped:?}, got {published:?}"
        );
    }
}

/// The table above spans EVERY pattern this service applies by hand and every input member
/// each travels through — the span [`HAND_APPLIED_SITES`] states from this service's own
/// pattern constants — so the suite that owns how such a refusal is WORDED cannot claim a
/// narrower set than the crate applies, and a site added to or dropped from that set fails
/// here instead of leaving the claim stale.
#[test]
fn the_table_spans_every_pattern_this_service_applies_by_hand() {
    let table = refusal_table();
    let claimed: BTreeSet<&str> = HAND_APPLIED_SITES.iter().map(|(site, _)| *site).collect();
    let covered: BTreeSet<&str> = table.iter().map(|case| case.site).collect();
    assert_eq!(
        covered, claimed,
        "case \"every member site a pattern is applied by hand at\": the table must drive \
         each of {claimed:?}, got {covered:?}"
    );

    // Every modelled expression applied by hand is advertised by at least one row, and
    // each row advertises the one published for the pattern of the site it drives.
    let patterns: BTreeSet<&str> = HAND_APPLIED_SITES
        .iter()
        .map(|(_, modelled)| published_expression(modelled))
        .collect();
    let advertised: BTreeSet<&str> = table.iter().map(|case| case.pattern).collect();
    assert_eq!(
        advertised, patterns,
        "case \"every pattern applied by hand\": the table must advertise each of \
         {patterns:?}, got {advertised:?}"
    );
    for case in &table {
        let (_, modelled) = HAND_APPLIED_SITES
            .iter()
            .find(|(site, _)| *site == case.site)
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: the row's site {:?} must be one a pattern is applied by hand at",
                    case.what, case.site
                )
            });
        assert_eq!(
            case.pattern,
            published_expression(modelled),
            "case {:?}: the row must advertise the expression published for {:?}",
            case.what,
            case.site
        );
    }
}

/// The expression the tag-key refusals state is the one the MODEL declares for the member
/// they blame, read off the generated input schema rather than transcribed.
#[test]
fn the_applied_tag_key_expression_is_the_models_own() {
    let member = UNTAG_RESOURCE_INPUT_SCHEMA
        .members()
        .iter()
        .find(|member| member.member_name() == Some("tagKeys"))
        .expect("UntagResourceRequest declares a `tagKeys` member");
    let declared = member
        .traits()
        .and_then(|traits| {
            traits.get(&aws_smithy_schema_server::constraints::ElementConstraintsTrait::TRAIT_ID)
        })
        .and_then(|found| {
            found
                .as_any()
                .downcast_ref::<aws_smithy_schema_server::constraints::ElementConstraintsTrait>()
        })
        .and_then(|element| {
            element
                .inner()
                .get(&aws_smithy_schema_server::constraints::PatternTrait::TRAIT_ID)
        })
        .and_then(|found| {
            found
                .as_any()
                .downcast_ref::<aws_smithy_schema_server::constraints::PatternTrait>()
        })
        .map(|pattern| pattern.regex);
    assert_eq!(
        declared,
        Some(TAG_KEY_PATTERN),
        "the expression these refusals state must be the one the model declares for the \
         element of UntagResourceRequest$tagKeys, got {declared:?}"
    );
}

/// How a request that breaks SEVERAL of this service's hand-applied patterns reaches it.
enum Several {
    /// `CreateEmailContact` carrying this `name`, this `emailAddress` and a tag map with
    /// these keys — the three members of one request a pattern is applied to by hand.
    Create {
        name: &'static str,
        address: &'static str,
        /// The keys of the tag map, or nothing for a request carrying no `tags`.
        tag_keys: &'static [&'static str],
    },
    /// `UntagResource` naming these keys, in this order: one member whose ELEMENTS each
    /// carry the pattern.
    Untag(&'static [&'static str]),
}

/// One request carrying several refused values, and the clauses its ONE answer states, in
/// order: each as the member path blamed and the expression advertised for it.
struct Aggregated {
    /// What this row varies, named in every assertion.
    what: &'static str,
    request: Several,
    clauses: Vec<(&'static str, &'static str)>,
}

/// Every row is one request breaking SEVERAL hand-applied patterns, the rows differing
/// along what the rule generalises over: HOW MANY constraints one request breaks, WHICH
/// of the three patterns they are, which members they travel through (two plain strings
/// and a map in one request, or several elements of one list), and WHERE the offending
/// values sit among legal ones — which is what decides the positions the list paths name.
/// The last row carries ONE violation, so the singular envelope is pinned by the same
/// rule.
fn aggregated_table() -> Vec<Aggregated> {
    vec![
        Aggregated {
            what: "a name outside its class and a reserved tag key, in one create",
            request: Several::Create {
                name: "on call",
                address: "oncall@example.com",
                tag_keys: &["aws:owner"],
            },
            clauses: vec![
                ("name", PUBLISHED_NAME_PATTERN),
                ("tags", PUBLISHED_TAG_KEY_PATTERN),
            ],
        },
        Aggregated {
            what: "an address carrying a line separator and a reserved tag key",
            request: Several::Create {
                name: "oncall",
                address: "on\u{2028}call@example.com",
                tag_keys: &["team", "aws:cost"],
            },
            clauses: vec![
                ("emailAddress", PUBLISHED_ADDRESS_PATTERN),
                ("tags", PUBLISHED_TAG_KEY_PATTERN),
            ],
        },
        Aggregated {
            what: "a name and an address both outside their patterns",
            request: Several::Create {
                name: "a/b",
                address: "on\rcall@example.com",
                tag_keys: &[],
            },
            clauses: vec![
                ("name", PUBLISHED_NAME_PATTERN),
                ("emailAddress", PUBLISHED_ADDRESS_PATTERN),
            ],
        },
        Aggregated {
            what: "all three members of one create outside their patterns",
            request: Several::Create {
                name: "équipe",
                address: "oncall@exa\u{2028}mple.com",
                tag_keys: &["aws:owner", "team"],
            },
            clauses: vec![
                ("name", PUBLISHED_NAME_PATTERN),
                ("emailAddress", PUBLISHED_ADDRESS_PATTERN),
                ("tags", PUBLISHED_TAG_KEY_PATTERN),
            ],
        },
        Aggregated {
            what: "two refused elements of one tagKeys list",
            request: Several::Untag(&["aws:owner", "line\nbreak"]),
            clauses: vec![
                ("tagKeys.1.member", PUBLISHED_TAG_KEY_PATTERN),
                ("tagKeys.2.member", PUBLISHED_TAG_KEY_PATTERN),
            ],
        },
        Aggregated {
            what: "two refused elements among legal ones, each at its own position",
            request: Several::Untag(&["team", "aws:owner", "env", "line\u{2029}break"]),
            clauses: vec![
                ("tagKeys.2.member", PUBLISHED_TAG_KEY_PATTERN),
                ("tagKeys.4.member", PUBLISHED_TAG_KEY_PATTERN),
            ],
        },
        Aggregated {
            what: "one refused value in a request that could have carried three",
            request: Several::Create {
                name: "on call",
                address: "oncall@example.com",
                tag_keys: &["team"],
            },
            clauses: vec![("name", PUBLISHED_NAME_PATTERN)],
        },
    ]
}

/// Drive one such request and return its status and body.
async fn refused_several(em: &Emulator, index: usize, request: &Several) -> (u16, Value) {
    match request {
        Several::Create {
            name,
            address,
            tag_keys,
        } => {
            let mut body = Map::new();
            body.insert("name".to_string(), json!(name));
            body.insert("emailAddress".to_string(), json!(address));
            if !tag_keys.is_empty() {
                body.insert("tags".to_string(), tag_object(&keys(tag_keys)));
            }
            create(em, &Value::Object(body)).await
        }
        Several::Untag(names) => {
            let arn = create_tagged(em, &format!("contact-{index}"), Some(&starting_tags())).await;
            untag(em, &arn, &keys(names)).await
        }
    }
}

/// The whole sentence a refusal stating `clauses` carries, and the requirement half of
/// each: AWS's envelope, whose count word is the number of violations the request carried,
/// around one constraint clause per violation.
///
/// TRANSCRIBED, like [`transcribed`]: the PLURAL form of that envelope is part of the rule
/// under test, so it is written out here rather than produced by the code that renders it.
fn transcribed_envelope(clauses: &[(&str, &str)]) -> (String, Vec<String>) {
    let requirements: Vec<String> = clauses
        .iter()
        .map(|(_, pattern)| format!("Member must satisfy regular expression pattern: {pattern}"))
        .collect();
    let stated: Vec<String> = clauses
        .iter()
        .zip(&requirements)
        .map(|((path, _), requirement)| {
            format!("Value at '{path}'{CONSTRAINT_SEPARATOR}{requirement}")
        })
        .collect();
    let envelope = match stated.len() {
        1 => format!("1 validation error detected: {}", stated[0]),
        count => format!(
            "{count} validation errors detected: {}",
            stated.join("; ")
        ),
    };
    (envelope, requirements)
}

/// A request breaking several of the patterns this service applies by hand is answered
/// ONCE, stating every violation it carries: the envelope counts them all, a clause names
/// each member path and the expression it broke, and `fieldList` blames one field per
/// clause — the same answer the centralized walk gives a request that breaks several
/// constraints IT can apply, rather than the first violation alone with the rest left for
/// another round trip.
#[tokio::test]
async fn a_request_breaking_several_hand_applied_patterns_states_every_one() {
    for (index, case) in aggregated_table().into_iter().enumerate() {
        let em = emulator();
        let (status, body) = refused_several(&em, index, &case.request).await;

        assert_eq!(
            status, 400,
            "case {:?}: a request outside these patterns must be refused, got {status} / \
             {body:?}",
            case.what
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {:?}: expected ValidationException, got {body:?}",
            case.what
        );

        let stated = message(&body);
        let (expected, requirements) = transcribed_envelope(&case.clauses);
        assert_eq!(
            stated, expected,
            "case {:?}: expected {expected:?}, got {stated:?}",
            case.what
        );

        let fields = body
            .get("fieldList")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {:?}: expected a fieldList, got {body:?}", case.what));
        assert_eq!(
            fields.len(),
            case.clauses.len(),
            "case {:?}: every clause blames a field, got {fields:?}",
            case.what
        );
        for (position, ((path, _), requirement)) in
            case.clauses.iter().zip(&requirements).enumerate()
        {
            let field = &fields[position];
            assert_eq!(
                field.get("name").and_then(Value::as_str),
                Some(*path),
                "case {:?}: field {position} must blame {path:?}, got {field:?}",
                case.what
            );
            assert_eq!(
                field.get("message").and_then(Value::as_str),
                Some(requirement.as_str()),
                "case {:?}: field {position} must carry the requirement half of its clause, got \
                 {field:?}",
                case.what
            );
        }

        // A refused create persists nothing, however many of its members were refused.
        if matches!(case.request, Several::Create { .. }) {
            let (status, listed) = list(&em, "").await;
            assert_eq!(
                status, 200,
                "case {:?}: the listing must answer, got {status} / {listed:?}",
                case.what
            );
            assert_eq!(
                listed["emailContacts"].as_array().map(Vec::len),
                Some(0),
                "case {:?}: a refused create must store no contact, got {listed:?}",
                case.what
            );
        }
    }
}

/// A list that breaks the pattern at every position is still answered in bounded words:
/// the clauses stop at the ceiling the framework's own walk collects violations under
/// (`service_common::validation::MAX_VIOLATIONS`), so one request cannot choose the size of
/// its own error response by writing a longer list — and the refused write still persists
/// nothing.
#[tokio::test]
async fn an_aggregated_refusal_states_no_more_clauses_than_the_walk_collects() {
    let em = emulator();
    let arn = create_tagged(&em, "bounded", Some(&starting_tags())).await;
    let submitted: Vec<String> = (0..MAX_VIOLATIONS * 2)
        .map(|position| format!("{RESERVED_PREFIX}key-{position}"))
        .collect();

    let (status, body) = untag(&em, &arn, &submitted).await;
    assert_eq!(
        status, 400,
        "case \"a tagKeys list refused at every position\": expected 400, got {status} / {body:?}"
    );
    let stated = message(&body);
    let opening = format!("{MAX_VIOLATIONS} validation errors detected: ");
    assert!(
        stated.starts_with(&opening),
        "case \"a tagKeys list refused at every position\": expected the envelope to open \
         {opening:?}, got {stated:?}"
    );
    assert_eq!(
        stated.matches(CONSTRAINT_SEPARATOR).count(),
        MAX_VIOLATIONS,
        "case \"a tagKeys list refused at every position\": expected {MAX_VIOLATIONS} clauses, \
         got {stated:?}"
    );

    let fields = body
        .get("fieldList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("expected a fieldList, got {body:?}"));
    assert_eq!(
        fields.len(),
        MAX_VIOLATIONS,
        "case \"a tagKeys list refused at every position\": expected {MAX_VIOLATIONS} blamed \
         fields, got {} of them",
        fields.len()
    );
    // The clauses are the first positions the caller wrote, each named by its own.
    for position in [1, MAX_VIOLATIONS] {
        let expected = format!("tagKeys.{position}.member");
        let field = &fields[position - 1];
        assert_eq!(
            field.get("name").and_then(Value::as_str),
            Some(expected.as_str()),
            "case \"a tagKeys list refused at every position\": expected {expected:?}, got \
             {field:?}"
        );
    }

    let reported = tags_ok(&em, &arn).await;
    assert_eq!(
        reported,
        starting_tags(),
        "case \"a tagKeys list refused at every position\": a refused write persists nothing, \
         got {reported:?}"
    );
}
