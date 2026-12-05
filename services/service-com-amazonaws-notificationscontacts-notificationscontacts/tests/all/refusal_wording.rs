// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for how this service WORDS a refusal.
//!
//! Every case drives the real wire path — the production `MultiServiceRouter`, restJson1
//! serialization, the modelled-constraint walk and the handlers — so what is asserted is
//! what a signed AWS SDK request observes.
//!
//! The rules under test:
//!
//! * a request refused for the values it carried is answered with the
//!   `N validation error(s) detected:` envelope over one clause per offending member, each
//!   clause naming the member PATH and the requirement it broke and stating NO submitted
//!   value, and a `@pattern` requirement advertising the modelled expression without the
//!   whole-value anchors it is written with;
//! * a MAP carrying more entries than its modelled maximum is a refusal of the request's
//!   shape against the schema rather than of a member's own value, and is stated in that
//!   family's words with the count the request sent and the maximum the schema allows;
//! * the tag plane states a FIXED sentence for a resource it holds no record of, naming
//!   neither the ARN the request asked about nor the kind of resource it looked for, under
//!   the error shape the shared tagging frontend in front of this service answers with;
//! * every `ValidationException` this service answers carries the members the model
//!   declares on that shape — the `@required` `reason`, and a `fieldList` entry naming
//!   each member the refusal blames and the requirement that member broke — whichever
//!   LAYER refused the request: the framework's pre-handler constraint walk, the schema
//!   layer's property-count finding, or a handler applying a constraint itself;
//! * every failure names its error shape in the error-type response header by that shape's
//!   NAME and nothing else, whichever operation answered and whichever layer rendered the
//!   failure, while the body names the same shape and a success names none at all.
//!
//! Each expectation is TRANSCRIBED here rather than rendered by the code under test, so
//! the suite states AWS's wording independently of what produces it.

/// The refusal each ARN-addressed operation's own module header STATES, asserted against the
/// refusal that operation answers on the wire — the same two planes this suite's tag-plane
/// rules are about, read from the handler modules' prose. A child module of this suite rather
/// than a suite of its own, because it is the same rule about the same refusals seen from the
/// handler files. The `#[path]` is what points it into `tests/all/refusal_wording/`: this file
/// is itself reached through a `#[path]`, so a bare `mod` would resolve to a sibling of it.
#[path = "refusal_wording/header_states_the_refusal_it_answers.rs"]
mod header_states_the_refusal_it_answers;

use std::collections::BTreeMap;

use serde_json::{json, Value};
use service_com_amazonaws_notificationscontacts_notificationscontacts::service::error_type_locator::header_shape_named;

use crate::email_contacts::{
    activate, call, create, create_ok, delete, emulator, error_code, issued_code, label, list,
    send_code, unknown_arn, Emulator,
};
use crate::resource_tag_writes::{tag, untag, TAG_MUTATION_SUCCESS_STATUS};
use crate::resource_tags::{
    create_tagged, list_tags, pair, tag_map, tags_ok, MAX_TAGS, TAGGING_NOT_FOUND_CODE,
};

/// The envelope's separator between its count and the clauses it carries.
const ENVELOPE_SEPARATOR: &str = ": ";

/// What a clause puts between its subject and the requirement broken.
const CONSTRAINT_SEPARATOR: &str = " failed to satisfy constraint: ";

/// The expression a refusal of the activation `code` ADVERTISES: the modelled `Token`
/// pattern `^[a-z0-9]{7}$` (`smithy_query(query="shape",shape="Token")`) without its
/// whole-value anchors. Transcribed, so the suite pins the published expression itself.
const PUBLISHED_CODE_PATTERN: &str = "[a-z0-9]{7}";

/// The fixed sentence the tag plane states for a resource it holds no record of.
const RESOURCE_NOT_FOUND: &str = "Resource was not found";

/// The modelled `Token` length, both bounds (`len 7..7`), which an activation code of any
/// other size breaks.
const CODE_LEN: usize = 7;

/// One refusal of the activation `code` label: the value submitted, and the requirements
/// its clauses must state, in the order the walk finds them (a length bound before the
/// expression).
struct CodeCase {
    /// What this row varies, named in every assertion.
    what: &'static str,
    code: &'static str,
    requirements: Vec<String>,
}

/// The requirement a `@pattern` clause states for the activation code.
fn code_pattern_requirement() -> String {
    format!("Member must satisfy regular expression pattern: {PUBLISHED_CODE_PATTERN}")
}

/// Every row is one `ActivateEmailContact` call whose `code` the model refuses, the rows
/// differing along what the rule generalises over: WHICH constraint the value breaks (the
/// expression, each side of the 7..7 length, or both at once), which character takes it
/// outside the expression (case, punctuation, a non-ASCII letter), and how many clauses
/// the envelope therefore carries.
fn code_table() -> Vec<CodeCase> {
    let pattern = code_pattern_requirement();
    let too_short = format!("Member must have length greater than or equal to {CODE_LEN}");
    let too_long = format!("Member must have length less than or equal to {CODE_LEN}");
    vec![
        CodeCase {
            what: "an uppercase code of the modelled length",
            code: "ABC1234",
            requirements: vec![pattern.clone()],
        },
        CodeCase {
            what: "a code of the modelled length carrying a hyphen",
            code: "abc-123",
            requirements: vec![pattern.clone()],
        },
        CodeCase {
            what: "a code of the modelled length carrying a dot",
            code: "abc.123",
            requirements: vec![pattern.clone()],
        },
        CodeCase {
            what: "a code of the modelled length of non-ASCII letters",
            code: "\u{e9}\u{e8}\u{e7}\u{e0}\u{f9}\u{ee}\u{f4}",
            requirements: vec![pattern.clone()],
        },
        CodeCase {
            what: "a code one character short of the modelled length",
            code: "abc123",
            requirements: vec![too_short.clone(), pattern.clone()],
        },
        CodeCase {
            what: "a code one character past the modelled length",
            code: "abc12345",
            requirements: vec![too_long, pattern.clone()],
        },
        CodeCase {
            what: "a code far short of the modelled length",
            code: "qqq",
            requirements: vec![too_short, pattern],
        },
    ]
}

/// The whole sentence a refusal blaming `path` for `requirements` states.
fn envelope(path: &str, requirements: &[String]) -> String {
    let clauses: Vec<String> = requirements
        .iter()
        .map(|requirement| format!("Value at '{path}'{CONSTRAINT_SEPARATOR}{requirement}"))
        .collect();
    let count = match clauses.len() {
        1 => "1 validation error detected".to_string(),
        n => format!("{n} validation errors detected"),
    };
    format!("{count}{ENVELOPE_SEPARATOR}{}", clauses.join("; "))
}

/// The `message` of an error body.
fn message(body: &Value) -> &str {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a modelled failure carries a message, got {body:?}"))
}

/// A tag set of `count` distinct pairs.
fn generated(count: usize) -> BTreeMap<String, String> {
    (0..count)
        .map(|n| pair(&format!("key-{n:04}"), &format!("value-{n:04}")))
        .collect()
}

/// The sentence the schema family states for a map of `found` entries against the
/// modelled maximum `max`.
fn too_many_properties(found: usize, max: usize) -> String {
    format!("[object has too many properties (found {found} but schema requires at most {max})]")
}

#[tokio::test]
async fn every_refusal_of_the_activation_code_names_the_member_and_states_no_value() {
    let table = code_table();
    assert!(
        table.len() >= 5,
        "the table must span the class, got {} rows",
        table.len()
    );

    let em = emulator();
    let arn = create_ok(&em, "oncall", "oncall@example.com").await;

    for case in &table {
        let (status, body) = activate(&em, &arn, case.code).await;
        assert_eq!(
            status, 400,
            "case {:?}: a code outside the modelled constraints must be refused, got {status} / \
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
        let expected = envelope("code", &case.requirements);
        assert_eq!(
            stated, expected,
            "case {:?}: expected {expected:?}, got {stated:?}",
            case.what
        );
        assert!(
            !stated.contains(case.code),
            "case {:?}: the refusal must not state the code it refused, got {stated:?}",
            case.what
        );
    }
}

/// The same rule at another member of another operation, and through a path that names a
/// position: nothing about it is keyed to the activation code.
#[tokio::test]
async fn the_same_wording_refuses_every_other_constrained_member() {
    let em = emulator();

    // (case, the request, the member path blamed, the requirement stated)
    let long_name = "n".repeat(65);
    let rows: Vec<(&str, Value, &str, String)> = vec![
        (
            "a contact name past its modelled length",
            json!({ "name": long_name, "emailAddress": "oncall@example.com" }),
            "name",
            "Member must have length less than or equal to 64".to_string(),
        ),
        (
            "an address short of its modelled length",
            json!({ "name": "oncall", "emailAddress": "a@b" }),
            "emailAddress",
            "Member must have length greater than or equal to 6".to_string(),
        ),
        (
            "an address outside its modelled expression",
            json!({ "name": "oncall", "emailAddress": "not-an-address" }),
            "emailAddress",
            "Member must satisfy regular expression pattern: (.+)@(.+)".to_string(),
        ),
    ];

    for (case, request, path, requirement) in rows {
        let (status, body) = create(&em, &request).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400, got {status} / {body:?}"
        );
        let stated = message(&body);
        let expected = envelope(path, std::slice::from_ref(&requirement));
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn the_tag_plane_states_a_fixed_sentence_for_a_resource_it_holds_no_record_of() {
    let em = emulator();

    // A contact created and then deleted: the ARN was real once, and the sentence may not
    // depend on that either.
    let deleted = create_ok(&em, "deleted", "deleted@example.com").await;
    let (status, body) = delete(&em, &deleted).await;
    assert_eq!(
        status, 200,
        "deleting the contact must succeed, got {status} / {body:?}"
    );

    // Rows differ along what the rule generalises over: which ARN names nothing (never
    // created, three different ids, and one since deleted) and which of the three tag
    // operations asks about it.
    let arns = [
        ("an ARN of all zeroes", unknown_arn('0')),
        ("an ARN of all z", unknown_arn('z')),
        ("an ARN of all a", unknown_arn('a')),
        ("the ARN of a deleted contact", deleted.clone()),
    ];

    for (what, arn) in arns {
        let writes = tag_map([pair("team", "infra")]);
        let keys = vec!["team".to_string()];
        let answers = [
            ("TagResource", tag(&em, &arn, &writes).await),
            ("ListTagsForResource", list_tags(&em, &arn).await),
            ("UntagResource", untag(&em, &arn, &keys).await),
        ];

        for (operation, (status, body)) in answers {
            let case = format!("{what} through {operation}");
            assert_eq!(
                status, 404,
                "case {case:?}: a tag call naming no stored resource must be refused, got \
                 {status} / {body:?}"
            );
            assert_eq!(
                error_code(&body),
                TAGGING_NOT_FOUND_CODE,
                "case {case:?}: expected {TAGGING_NOT_FOUND_CODE}, got {body:?}"
            );
            let stated = message(&body);
            assert_eq!(
                stated, RESOURCE_NOT_FOUND,
                "case {case:?}: expected {RESOURCE_NOT_FOUND:?}, got {stated:?}"
            );
            assert!(
                !stated.contains(&arn),
                "case {case:?}: the sentence must carry no ARN, got {stated:?}"
            );
            // The frontend's shape carries the sentence alone: no resource members, which
            // belong to the modelled refusal the CONTACT operations answer.
            assert_eq!(
                (
                    body.get("resourceId").and_then(Value::as_str),
                    body.get("resourceType").and_then(Value::as_str),
                ),
                (None, None),
                "case {case:?}: expected no resource members, got {body:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_map_past_its_modelled_maximum_is_refused_in_the_schema_familys_words() {
    let em = emulator();
    let arn = create_ok(&em, "tagged", "tagged@example.com").await;

    // Rows differ along how far past the maximum the map reaches, and along which
    // operation's `tags` member it travels through.
    for count in [MAX_TAGS + 1, MAX_TAGS + 7, 2 * MAX_TAGS] {
        let case = format!("a tag map of {count} entries on TagResource");
        let (status, body) = tag(&em, &arn, &generated(count)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a map past the modelled maximum must be refused, got {status} / \
             {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body:?}"
        );
        let stated = message(&body);
        let expected = too_many_properties(count, MAX_TAGS);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }

    // The same member of the create that mints the resource the map travels with.
    let count = MAX_TAGS + 1;
    let case = format!("a tag map of {count} entries on CreateEmailContact");
    let (status, body) = create(
        &em,
        &json!({
            "name": "over",
            "emailAddress": "over@example.com",
            "tags": Value::Object(
                generated(count)
                    .into_iter()
                    .map(|(key, value)| (key, json!(value)))
                    .collect(),
            ),
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected 400, got {status} / {body:?}"
    );
    let stated = message(&body);
    let expected = too_many_properties(count, MAX_TAGS);
    assert_eq!(
        stated, expected,
        "case {case:?}: expected {expected:?}, got {stated:?}"
    );

    // The boundary: a map of exactly the modelled maximum is NOT refused, so the sentence
    // above belongs to the count and not to the size of the request.
    let at_the_bound = generated(MAX_TAGS);
    let (status, body) = tag(&em, &arn, &at_the_bound).await;
    assert_eq!(
        status, TAG_MUTATION_SUCCESS_STATUS,
        "case \"a tag map of exactly the modelled maximum\": expected \
         {TAG_MUTATION_SUCCESS_STATUS}, got {status} / {body:?}"
    );
    let reported = tags_ok(&em, &arn).await;
    assert_eq!(
        reported, at_the_bound,
        "case \"a tag map of exactly the modelled maximum\": every pair must land, got {} pairs",
        reported.len()
    );
}

/// A refused tag-plane call persists nothing and leaves the resource it named readable,
/// so the wording above is all that the refusal does.
#[tokio::test]
async fn a_refused_tag_call_changes_nothing() {
    let em = emulator();
    let start = tag_map([pair("keep", "me")]);
    let arn = create_tagged(&em, "kept", Some(&start)).await;

    let (status, _) = tag(&em, &arn, &generated(MAX_TAGS + 1)).await;
    assert_eq!(
        status, 400,
        "case \"a refused over-full map\": expected 400, got {status}"
    );
    let reported = tags_ok(&em, &arn).await;
    assert_eq!(
        reported, start,
        "case \"a refused over-full map\": the stored set must be untouched, got {reported:?}"
    );

    let unknown = unknown_arn('q');
    let (status, _) = tag(&em, &unknown, &tag_map([pair("team", "infra")])).await;
    assert_eq!(
        status, 404,
        "case \"a tag write naming nothing\": expected 404, got {status}"
    );
    let (status, body) = list_tags(&em, &unknown).await;
    assert_eq!(
        status, 404,
        "case \"a tag write naming nothing\": nothing may have been created by it, got \
         {status} / {body:?}"
    );
}

/// Every refusal of this service names its shape where a restJson1 client reads it: in
/// the error body's `__type`, and in the error-type response header beside it.
///
/// The FORM that header carries it in — the shape's name and nothing else — and the shape the
/// TAG PLANE names are owned by [`every_failure_names_its_shape_by_name_alone`].
#[tokio::test]
async fn every_refusal_names_its_shape() {
    let em = emulator();
    let arn = create_ok(&em, "shape", "shape@example.com").await;

    // The header a restJson1 client may resolve the shape from carries the shape NAME,
    // for a failure a handler returned as much as for a refusal rendered before one ran.
    let raw = crate::email_contacts::call_http(
        &em,
        "GET",
        &format!("/emailcontacts/{}", label(&unknown_arn('0'))),
        None,
    )
    .await;
    let header = raw
        .headers()
        .get("x-amzn-errortype")
        .map(|value| value.to_str().unwrap_or("<not utf-8>").to_string());
    let resolved = header.as_deref().map(header_shape_named);
    assert_eq!(
        resolved,
        Some("ResourceNotFoundException"),
        "case \"a modelled failure a handler returned\": the error-type header must name the \
         shape, got {header:?}"
    );

    // (case, the answer, the shape it must name)
    let answers = [
        (
            "a modelled failure a handler returned",
            call(
                &em,
                "GET",
                &format!("/emailcontacts/{}", label(&unknown_arn('0'))),
                None,
            )
            .await,
            "ResourceNotFoundException",
        ),
        (
            "the failure the tag plane's frontend answers",
            call(
                &em,
                "GET",
                &format!("/tags/{}", label(&unknown_arn('0'))),
                None,
            )
            .await,
            TAGGING_NOT_FOUND_CODE,
        ),
        (
            "a refusal of the values the request carried",
            activate(&em, &arn, "ABC1234").await,
            "ValidationException",
        ),
    ];

    for (case, (status, body), shape) in answers {
        assert!(
            (400..500).contains(&status),
            "case {case:?}: expected a client failure, got {status} / {body:?}"
        );
        assert_eq!(
            body.get("__type").and_then(Value::as_str),
            Some(shape),
            "case {case:?}: the body must name the shape, got {body:?}"
        );
    }
}

/// One failure to read the error-type header off: the request that provokes it, the status
/// it answers and the error shape it names.
struct ShapeCase {
    what: String,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    status: u16,
    shape: &'static str,
}

/// The error-type header of one answer, or `None` when it carries none.
fn error_type_header(response: &http::Response<bytes::Bytes>) -> Option<String> {
    response
        .headers()
        .get("x-amzn-errortype")
        .map(|value| value.to_str().unwrap_or("<not utf-8>").to_string())
}

/// Every failure this service renders names its error shape in the error-type header by that
/// shape's NAME and nothing else — no namespace before it and no locator after it — whichever
/// operation answered and whichever layer rendered it, and the body names the same shape.
///
/// The ARN-addressed TAG operations are the rows that name the shared tagging frontend's own
/// shape rather than the `ResourceNotFoundException` this model declares for them, because
/// that frontend is what refuses an ARN resolving to no resource.
///
/// The rows differ along what the rule generalises over: the operation and its HTTP method
/// (POST, GET, DELETE, PUT), the plane it belongs to (the tag plane and the contact plane),
/// the shape named (the tagging frontend's, `ResourceNotFoundException`,
/// `ValidationException`), the status (404, 400), and the LAYER that rendered the failure (a
/// handler's modelled error, a handler's unmodelled one, the pre-handler constraint walk, and
/// the schema layer's property-count finding).
#[tokio::test]
async fn every_failure_names_its_shape_by_name_alone() {
    let em = emulator();
    let arn = create_ok(&em, "qualified", "qualified@example.com").await;
    let writes = json!({ "tags": { "team": "infra" } });
    let over_full = json!({
        "tags": Value::Object(
            generated(MAX_TAGS + 1)
                .into_iter()
                .map(|(key, value)| (key, json!(value)))
                .collect(),
        )
    });

    let cases = vec![
        ShapeCase {
            what: "TagResource naming no stored contact".to_string(),
            method: "POST",
            uri: format!("/tags/{}", label(&unknown_arn('0'))),
            body: Some(writes.clone()),
            status: 404,
            shape: TAGGING_NOT_FOUND_CODE,
        },
        ShapeCase {
            what: "ListTagsForResource naming no stored contact".to_string(),
            method: "GET",
            uri: format!("/tags/{}", label(&unknown_arn('z'))),
            body: None,
            status: 404,
            shape: TAGGING_NOT_FOUND_CODE,
        },
        ShapeCase {
            what: "UntagResource naming no stored contact".to_string(),
            method: "DELETE",
            uri: format!("/tags/{}?tagKeys=team", label(&unknown_arn('a'))),
            body: None,
            status: 404,
            shape: TAGGING_NOT_FOUND_CODE,
        },
        ShapeCase {
            what: "GetEmailContact naming no stored contact".to_string(),
            method: "GET",
            uri: format!("/emailcontacts/{}", label(&unknown_arn('q'))),
            body: None,
            status: 404,
            shape: "ResourceNotFoundException",
        },
        ShapeCase {
            what: "DeleteEmailContact naming no stored contact".to_string(),
            method: "DELETE",
            uri: format!("/emailcontacts/{}", label(&unknown_arn('7'))),
            body: None,
            status: 404,
            shape: "ResourceNotFoundException",
        },
        ShapeCase {
            what: "SendActivationCode naming no stored contact".to_string(),
            method: "POST",
            uri: format!(
                "/2022-10-31/emailcontacts/{}/activate/send",
                label(&unknown_arn('b'))
            ),
            body: None,
            status: 404,
            shape: "ResourceNotFoundException",
        },
        ShapeCase {
            what: "ActivateEmailContact carrying a code outside its modelled expression"
                .to_string(),
            method: "PUT",
            uri: format!("/emailcontacts/{}/activate/ABC1234", label(&arn)),
            body: None,
            status: 400,
            shape: "ValidationException",
        },
        ShapeCase {
            what: format!("TagResource carrying {} tag entries", MAX_TAGS + 1),
            method: "POST",
            uri: format!("/tags/{}", label(&arn)),
            body: Some(over_full),
            status: 400,
            shape: "ValidationException",
        },
    ];

    for case in &cases {
        let what = &case.what;
        let raw =
            crate::email_contacts::call_http(&em, case.method, &case.uri, case.body.as_ref()).await;
        let status = raw.status().as_u16();
        assert_eq!(
            status, case.status,
            "case {what:?}: expected status {}, got {status}",
            case.status
        );

        let header = error_type_header(&raw);
        assert_eq!(
            header.as_deref(),
            Some(case.shape),
            "case {what:?}: expected the error-type header {:?}, got {header:?}",
            case.shape
        );

        // Nothing beside the name: no namespace before it, and no locator after it.
        let resolved = header.as_deref().map(header_shape_named);
        assert_eq!(
            resolved,
            Some(case.shape),
            "case {what:?}: expected the header to name {:?} and nothing else, got {resolved:?}",
            case.shape
        );

        // The body names the same shape, so a client reading either reaches one error.
        let parsed: Value = serde_json::from_slice(raw.body())
            .unwrap_or_else(|e| panic!("case {what:?}: the failure body must be JSON: {e}"));
        assert_eq!(
            parsed.get("__type").and_then(Value::as_str),
            Some(case.shape),
            "case {what:?}: the body must name the same shape, got {parsed:?}"
        );
    }
}

/// The value `ValidationExceptionReason` carries for a request a named field made invalid
/// (`smithy_query(query="shape",shape="ValidationExceptionReason")`), transcribed so the
/// suite states it independently of the constant the implementation holds.
const FIELD_VALIDATION_FAILED: &str = "fieldValidationFailed";

/// The modelled bounds the rows below sit one step outside of, from
/// `smithy_query(query="shape",shape="EmailContactName,EmailContactAddress,TagValue")` and
/// `smithy_query(query="operation",operation="ListEmailContacts")`.
const MAX_NAME_LEN: usize = 64;
const MIN_ADDRESS_LEN: usize = 6;
const MAX_TAG_VALUE_LEN: usize = 256;
const MIN_PAGE_SIZE: u32 = 1;
const MAX_PAGE_SIZE: u32 = 100;

/// The expression a refusal of a tag KEY advertises: the modelled `TagKey` pattern
/// `^(?!aws:).{1,128}$` without its whole-value anchors. Transcribed, like every other
/// expectation here.
const PUBLISHED_TAG_KEY_PATTERN: &str = "(?!aws:).{1,128}";

/// The `reason` an answer states.
fn reason(body: &Value) -> &str {
    body.get("reason")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("a ValidationException states a reason, got {body:?}"))
}

/// The members an answer blames, read off its `fieldList` in the order it lists them: each
/// entry's member path and the requirement that member broke.
fn blamed_members(body: &Value) -> Vec<(String, String)> {
    let listed = body
        .get("fieldList")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("a ValidationException lists the fields it blames, got {body:?}"));
    listed
        .iter()
        .map(|field| {
            let name = field
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("a blamed field names its member, got {field:?}"));
            let stated = field
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("a blamed field states its requirement, got {field:?}"));
            (name.to_string(), stated.to_string())
        })
        .collect()
}

/// The whole sentence a refusal blaming each `(member path, requirement)` in `clauses`
/// states: one clause per entry, under the envelope that counts them.
fn envelope_blaming(clauses: &[(&str, String)]) -> String {
    let stated: Vec<String> = clauses
        .iter()
        .map(|(path, requirement)| format!("Value at '{path}'{CONSTRAINT_SEPARATOR}{requirement}"))
        .collect();
    let count = match stated.len() {
        1 => "1 validation error detected".to_string(),
        n => format!("{n} validation errors detected"),
    };
    format!("{count}{ENVELOPE_SEPARATOR}{}", stated.join("; "))
}

/// How one refused request reaches the service.
enum Offending {
    /// `CreateEmailContact` with this body.
    Create(Value),
    /// `ActivateEmailContact` on a freshly created contact, with this code.
    Activate(&'static str),
    /// `ListEmailContacts` with this query string.
    List(&'static str),
    /// `TagResource` on a freshly created contact, with this tag map.
    Tag(BTreeMap<String, String>),
    /// `UntagResource` on a freshly created contact, naming these keys.
    Untag(Vec<String>),
}

/// One refused request, the sentence it is refused with, and the members its answer must
/// blame — in the `fieldList` order.
struct ModelledRefusal {
    /// What this row varies, named in every assertion.
    what: &'static str,
    request: Offending,
    stated: String,
    blamed: Vec<(&'static str, String)>,
}

/// A row whose sentence is the envelope over the members it blames.
fn stated_as_envelope(
    what: &'static str,
    request: Offending,
    blamed: Vec<(&'static str, String)>,
) -> ModelledRefusal {
    ModelledRefusal {
        what,
        stated: envelope_blaming(&blamed),
        request,
        blamed,
    }
}

/// The requirement a tag-key `@pattern` clause states.
fn tag_key_requirement() -> String {
    format!("Member must satisfy regular expression pattern: {PUBLISHED_TAG_KEY_PATTERN}")
}

/// Every row is one request this service refuses with its modelled `ValidationException`,
/// the rows differing along what the rule generalises over: WHICH layer refused it (the
/// framework's pre-handler constraint walk, the schema layer's property-count finding, and
/// a handler applying a modelled `@pattern` itself), which constraint class the value broke
/// (a length bound on either side, a value range on either side, an expression, a map's
/// entry count), where the value travelled (a body member, a nested map entry, a path
/// label, a query parameter, a list element), which operation carried it, and how many
/// members one request blames.
fn modelled_refusal_table() -> Vec<ModelledRefusal> {
    let long_name = "n".repeat(MAX_NAME_LEN + 1);
    let long_value = "v".repeat(MAX_TAG_VALUE_LEN + 1);
    let over_full = generated(MAX_TAGS + 1);
    vec![
        stated_as_envelope(
            "a code one character short of the modelled length, by the walk",
            Offending::Activate("abc123"),
            vec![
                (
                    "code",
                    format!("Member must have length greater than or equal to {CODE_LEN}"),
                ),
                ("code", code_pattern_requirement()),
            ],
        ),
        stated_as_envelope(
            "a code outside the modelled expression, by the walk",
            Offending::Activate("ABC1234"),
            vec![("code", code_pattern_requirement())],
        ),
        stated_as_envelope(
            "a name past the modelled length, by the walk",
            Offending::Create(json!({ "name": long_name, "emailAddress": "oncall@example.com" })),
            vec![(
                "name",
                format!("Member must have length less than or equal to {MAX_NAME_LEN}"),
            )],
        ),
        stated_as_envelope(
            "an address outside the modelled expression, by the walk",
            Offending::Create(json!({ "name": "oncall", "emailAddress": "not-an-address" })),
            vec![(
                "emailAddress",
                "Member must satisfy regular expression pattern: (.+)@(.+)".to_string(),
            )],
        ),
        stated_as_envelope(
            "two offending members of one request, by the walk",
            Offending::Create(json!({ "name": "n".repeat(MAX_NAME_LEN + 1), "emailAddress": "a@b.c" })),
            vec![
                (
                    "name",
                    format!("Member must have length less than or equal to {MAX_NAME_LEN}"),
                ),
                (
                    "emailAddress",
                    format!("Member must have length greater than or equal to {MIN_ADDRESS_LEN}"),
                ),
            ],
        ),
        stated_as_envelope(
            "a tag value past the modelled length, by the walk",
            Offending::Create(json!({
                "name": "oncall",
                "emailAddress": "oncall@example.com",
                "tags": { "long": long_value },
            })),
            vec![(
                "tags.long",
                format!("Member must have length less than or equal to {MAX_TAG_VALUE_LEN}"),
            )],
        ),
        stated_as_envelope(
            "a page size below the modelled range, by the walk",
            Offending::List("maxResults=0"),
            vec![(
                "maxResults",
                format!("Member must have value greater than or equal to {MIN_PAGE_SIZE}"),
            )],
        ),
        stated_as_envelope(
            "a page size past the modelled range, by the walk",
            Offending::List("maxResults=101"),
            vec![(
                "maxResults",
                format!("Member must have value less than or equal to {MAX_PAGE_SIZE}"),
            )],
        ),
        ModelledRefusal {
            what: "a tag map past the modelled entry maximum, by the schema layer",
            stated: too_many_properties(MAX_TAGS + 1, MAX_TAGS),
            request: Offending::Tag(over_full),
            blamed: vec![(
                "tags",
                format!("Member must have length less than or equal to {MAX_TAGS}"),
            )],
        },
        stated_as_envelope(
            "a reserved tag key, by the handler that applies that expression",
            Offending::Tag(tag_map([pair("aws:owner", "infra")])),
            vec![("tags", tag_key_requirement())],
        ),
        stated_as_envelope(
            "a reserved key in a tagKeys list, by the same handler-applied expression",
            Offending::Untag(vec![
                "team".to_string(),
                "aws:owner".to_string(),
                "env".to_string(),
            ]),
            vec![("tagKeys.2.member", tag_key_requirement())],
        ),
    ]
}

/// Drive one row and return its status and body.
async fn drive_offending(em: &Emulator, index: usize, request: &Offending) -> (u16, Value) {
    match request {
        Offending::Create(body) => create(em, body).await,
        Offending::Activate(code) => {
            let arn = create_ok(
                em,
                &format!("contact-{index}"),
                &format!("contact-{index}@example.com"),
            )
            .await;
            activate(em, &arn, code).await
        }
        Offending::List(query) => list(em, query).await,
        Offending::Tag(tags) => {
            let arn = create_tagged(em, &format!("contact-{index}"), None).await;
            tag(em, &arn, tags).await
        }
        Offending::Untag(keys) => {
            let arn = create_tagged(em, &format!("contact-{index}"), None).await;
            untag(em, &arn, keys).await
        }
    }
}

/// Every `ValidationException` this service answers carries what the model declares on that
/// shape: the `@required` `reason`, and a `fieldList` naming each blamed member with the
/// requirement it broke — whichever layer refused the request, and without changing the
/// sentence that refusal states.
#[tokio::test]
async fn every_modelled_refusal_states_its_reason_and_blames_every_member() {
    let table = modelled_refusal_table();
    assert!(
        table.len() >= 8,
        "the table must span the class, got {} rows",
        table.len()
    );

    for (index, case) in table.iter().enumerate() {
        // One account per row: the published per-account email-contact quota bounds how
        // many contacts one account may hold, and these rows are about the answer's shape.
        let em = emulator();
        let (status, body) = drive_offending(&em, index, &case.request).await;

        assert_eq!(
            status, 400,
            "case {:?}: a request outside the model must be refused, got {status} / {body:?}",
            case.what
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {:?}: expected ValidationException, got {body:?}",
            case.what
        );

        // The sentence is the one this service already stated: carrying the modelled
        // members adds to the answer and rewords nothing.
        let stated = message(&body);
        assert_eq!(
            stated, case.stated,
            "case {:?}: expected {:?}, got {stated:?}",
            case.what, case.stated
        );

        assert_eq!(
            reason(&body),
            FIELD_VALIDATION_FAILED,
            "case {:?}: expected the reason {FIELD_VALIDATION_FAILED:?}, got {body:?}",
            case.what
        );

        let actual = blamed_members(&body);
        let expected: Vec<(String, String)> = case
            .blamed
            .iter()
            .map(|(path, requirement)| ((*path).to_string(), requirement.clone()))
            .collect();
        assert_eq!(
            actual, expected,
            "case {:?}: expected the blamed members {expected:?}, got {actual:?}",
            case.what
        );

        // The modelled members carry no more of the caller's input than the sentence does.
        assert!(
            !body.to_string().contains("Value '"),
            "case {:?}: the answer must quote no submitted value, got {body:?}",
            case.what
        );
    }
}

/// The same shape for the refusal a handler raises about a well-formed value it compared
/// against stored state: the member it blames is the one the request carried it in, and the
/// requirement it states is that comparison's own sentence.
///
/// This is the second answer `ActivateEmailContact` has for ONE member — the first is the
/// walk's, in the table above — so the two are pinned to carry the same modelled members.
#[tokio::test]
async fn a_refusal_raised_against_stored_state_blames_its_member_in_the_same_shape() {
    let em = emulator();
    let arn = create_ok(&em, "mismatch", "mismatch@example.com").await;
    let (status, body) = send_code(&em, &arn).await;
    assert_eq!(
        status, 200,
        "sending the activation code must succeed, got {status} / {body:?}"
    );
    let issued = issued_code(&em, &arn).expect("the send must leave a token outstanding");

    // The sentence this refusal states, transcribed: its fixed text, and the ARN of the
    // contact whose stored token the submitted code disagreed with.
    let expected = format!("Input token did not match stored Activation Token for arn {arn}");

    // Two well-formed codes of the modelled length, neither of them the issued one: the
    // rule is about the comparison failing, not about which value failed it.
    for wrong in ["0".repeat(CODE_LEN), "z".repeat(CODE_LEN)] {
        assert_ne!(
            wrong, issued,
            "the case needs a code the store did not issue, got the issued one"
        );
        let case = format!("the well-formed code {wrong:?}");
        let (status, body) = activate(&em, &arn, &wrong).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a code that is not the stored one must be refused, got {status} / \
             {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {body:?}"
        );
        assert_eq!(
            reason(&body),
            FIELD_VALIDATION_FAILED,
            "case {case:?}: expected the reason {FIELD_VALIDATION_FAILED:?}, got {body:?}"
        );
        let stated = message(&body);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
        let actual = blamed_members(&body);
        assert_eq!(
            actual,
            vec![("code".to_string(), expected.clone())],
            "case {case:?}: the blamed member must be the one the code arrived through, got \
             {actual:?}"
        );
    }
}

/// A SUCCESS names no error shape at all: the header is a failure's, so nothing that
/// succeeded carries it — whatever the status and whether the answer has a body.
#[tokio::test]
async fn a_successful_answer_names_no_error_shape() {
    let em = emulator();
    let arn = create_ok(&em, "succeeding", "succeeding@example.com").await;
    let writes = json!({ "tags": { "team": "infra" } });

    // (case, method, uri, body)
    let cases: Vec<(&str, &str, String, Option<Value>)> = vec![
        (
            "the create that minted the contact",
            "POST",
            "/2022-09-19/emailcontacts".to_string(),
            Some(json!({ "name": "another", "emailAddress": "another@example.com" })),
        ),
        (
            "a tag write that answers no content",
            "POST",
            format!("/tags/{}", label(&arn)),
            Some(writes),
        ),
        (
            "a tag removal that answers no content",
            "DELETE",
            format!("/tags/{}?tagKeys=team", label(&arn)),
            None,
        ),
        (
            "a read of the tag set",
            "GET",
            format!("/tags/{}", label(&arn)),
            None,
        ),
        (
            "a read of the contact",
            "GET",
            format!("/emailcontacts/{}", label(&arn)),
            None,
        ),
    ];

    for (case, method, uri, body) in cases {
        let raw = crate::email_contacts::call_http(&em, method, &uri, body.as_ref()).await;
        let status = raw.status().as_u16();
        assert!(
            (200..300).contains(&status),
            "case {case:?}: expected a success, got {status}"
        );
        let header = error_type_header(&raw);
        assert_eq!(
            header, None,
            "case {case:?}: a success names no error shape, got {header:?}"
        );
    }
}
