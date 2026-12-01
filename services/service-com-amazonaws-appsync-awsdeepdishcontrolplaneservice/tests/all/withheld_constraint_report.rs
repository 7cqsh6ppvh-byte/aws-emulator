// SPDX-License-Identifier: CC0-1.0

//! The members of this service whose broken `@length` or `@pattern` is answered with the
//! generic CONSTRAINT REPORT, and what that report says, end to end over the restJson1 wire.
//!
//! The rule under test, one level above the four requests that filed the issue:
//!
//! > Where AppSync answers a member outside the form its target shape declares with the
//! > generic constraint report rather than with a sentence of its own, every clause of that
//! > report names the member PATH and the modelled requirement ALONE — no part of the
//! > submitted value — and a `@pattern` requirement publishes the expression the model's
//! > whole-value anchors wrap rather than the anchored text the model writes. The report
//! > carries one clause per requirement the request broke, in the order the validating walk
//! > reports them, under the envelope's own count. WHICH error it travels under is the
//! > surface's: the `/v2/apis…` Event-API surface answers the validation layer's own
//! > `ValidationException` (400), and the v1 data-plane operation that EVALUATES a template
//! > answers its own modelled `BadRequestException` (400).
//!
//! The rows differ along what the rule generalises over: the OPERATION carrying the member
//! (every channel-namespace row is run through each of the four operations that take the
//! name), the MEMBER (`name`, `codeHandlers`, `template`, `context`), the CONSTRAINT CLASS
//! broken (a minimum length, a maximum length, an expression, and several at once), WHICH
//! character outside the expression's class the value carries and WHERE it sits, and HOW FAR
//! past a bound the value is. Served rows sit at each published bound, so a refusal is about
//! the value rather than about the operation.
//!
//! The EDGE rows hold the rule where it stops: a member whose recordings show the report
//! QUOTING the value keeps that form, anchors included, so the rendering stays a property of
//! the member rather than of the service.
//!
//! The harness (`call`, `router`, `Answer`, `create_api`) is the error-contract suite's; the
//! Event-API and channel-namespace helpers are the channel-namespace suite's.

use serde_json::{json, Value};

use crate::channel_namespaces::create_event_api;
use crate::error_contract::{call, router, Answer};
use crate::resource_tags::encode_label;

/// The error code the validation layer in front of the service names a constraint refusal
/// with, which is what the `/v2/apis…` surface's recordings show for these members.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// AppSync's own modelled client error for a request that is not well formed
/// (`smithy_query(query="shape", shape="BadRequestException")`, `@httpError` 400).
const BAD_REQUEST: &str = "BadRequestException";

/// The status every refusal below takes.
const REFUSED: u16 = 400;

/// `Namespace`'s published length bounds (`@length` 1..50,
/// `smithy_query(query="shape", shape="Namespace")`).
const NAMESPACE_MIN_LEN: usize = 1;
const NAMESPACE_MAX_LEN: usize = 50;

/// `Namespace`'s published `@pattern` WITHOUT the whole-value anchors the model wraps it in
/// — the expression a clause publishes. Transcribed here rather than computed, so the suite
/// states the published expression independently of the code that strips those anchors.
const STATED_NAMESPACE_EXPRESSION: &str = r"([A-Za-z0-9](?:[A-Za-z0-9\-]{0,48}[A-Za-z0-9])?)";

/// `Code`'s published length bounds, the bounds on `codeHandlers` (`@length` 1..32768,
/// `smithy_query(query="shape", shape="Code")`).
const CODE_MIN_LEN: usize = 1;
const CODE_MAX_LEN: usize = 32_768;

/// `Template`'s published length bounds (`@length` 2..65536,
/// `smithy_query(query="shape", shape="Template")`).
const TEMPLATE_MIN_LEN: usize = 2;
const TEMPLATE_MAX_LEN: usize = 65_536;

/// `Context`'s published minimum length (`@length` 2..28000,
/// `smithy_query(query="shape", shape="Context")`).
const CONTEXT_MIN_LEN: usize = 2;

/// `CertificateArn`'s published expression, as the model writes it — anchors included,
/// because the EDGE row below asserts that this member's report keeps them
/// (`smithy_query(query="shape", shape="CertificateArn")`).
const CERTIFICATE_ARN_PATTERN: &str =
    r"^arn:[a-z-]*:(acm|iam):[a-z0-9-]*:\d{12}:(certificate|server-certificate)/[0-9A-Za-z_/-]*$";

/// The envelope a report of `clauses` carries: the count, and the clauses joined by `; `.
fn report_over(clauses: &[String]) -> String {
    match clauses.len() {
        1 => format!("1 validation error detected: {}", clauses[0]),
        n => format!("{n} validation errors detected: {}", clauses.join("; ")),
    }
}

/// One clause of the report: the member path and the requirement, with no value at all.
fn clause(member: &str, requirement: &str) -> String {
    format!("Value at '{member}' failed to satisfy constraint: {requirement}")
}

/// The requirement a clause states for a value outside `pattern`.
fn pattern_requirement(pattern: &str) -> String {
    format!("Member must satisfy regular expression pattern: {pattern}")
}

/// The requirement a clause states for a value past a declared maximum length.
fn max_length_requirement(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

/// The requirement a clause states for a value short of a declared minimum length.
fn min_length_requirement(min: usize) -> String {
    format!("Member must have length greater than or equal to {min}")
}

/// The clauses a `name` outside the declared form states: the length bound it crossed, then
/// the expression it missed — the order the validating walk reports them in.
fn name_clauses(name: &str) -> Vec<String> {
    let length = name.chars().count();
    let mut clauses = Vec::new();
    if length < NAMESPACE_MIN_LEN {
        clauses.push(clause(
            "name",
            &min_length_requirement(NAMESPACE_MIN_LEN),
        ));
    } else if length > NAMESPACE_MAX_LEN {
        clauses.push(clause("name", &max_length_requirement(NAMESPACE_MAX_LEN)));
    }
    clauses.push(clause(
        "name",
        &pattern_requirement(STATED_NAMESPACE_EXPRESSION),
    ));
    clauses
}

/// Assert one refusal: its status, the error code the surface answers it under, the whole
/// report, and that neither the submitted value nor the model's anchored expression is in it.
fn assert_report(case: &str, code: &str, submitted: &str, expected: &str, answer: &Answer) {
    assert_eq!(
        (answer.status, answer.error_type.as_str()),
        (REFUSED, code),
        "case {case:?}: expected {REFUSED} {code}, got {answer:?}"
    );
    assert_eq!(
        answer.message, expected,
        "case {case:?}: expected the report {expected:?}, got {answer:?}"
    );
    assert!(
        !answer.message.contains(&format!("Value '{submitted}'"))
            && !answer.message.contains("Value null"),
        "case {case:?}: expected no part of the submitted value quoted, got {answer:?}"
    );
    assert!(
        !answer.message.contains('^') && !answer.message.contains(")?$"),
        "case {case:?}: expected the expression published without its whole-value anchors, \
         got {answer:?}"
    );
}

/// The names OUTSIDE the form `Namespace` declares, with the clauses each states: a
/// character the class does not admit at each position it can sit, and each length bound
/// crossed.
///
/// An EMPTY name is left to the create alone: a path label cannot carry it, so the
/// operations that address a namespace by URI can never submit one.
fn malformed_names() -> Vec<(&'static str, String)> {
    vec![
        ("a leading hyphen", "-orders".to_string()),
        ("a trailing hyphen", "orders-".to_string()),
        ("an underscore, which the class does not admit", "orders_v2".to_string()),
        ("a dot", "orders.v2".to_string()),
        ("a space", "orders v2".to_string()),
        ("a colon at the end", "orders:".to_string()),
        ("a non-ASCII letter", "commandés".to_string()),
        ("an emoji", "orders🎉".to_string()),
        (
            "one character past the maximum length, which the expression cannot admit either",
            "n".repeat(NAMESPACE_MAX_LEN + 1),
        ),
        (
            "a name past the maximum length ending in a character the expression forbids",
            format!("{}-", "n".repeat(NAMESPACE_MAX_LEN)),
        ),
        (
            "a name far past the maximum length, at 2,000 characters",
            "n".repeat(2_000),
        ),
    ]
}

/// The names INSIDE the declared form: each published length bound, and the character
/// classes the expression admits.
fn served_names() -> Vec<(&'static str, String)> {
    vec![
        ("a name at the modelled minimum length", "n".repeat(NAMESPACE_MIN_LEN)),
        ("a name at the modelled maximum length", "n".repeat(NAMESPACE_MAX_LEN)),
        ("the hyphen the class admits inside a name", "orders-v2".to_string()),
        ("digits alone", "2026".to_string()),
    ]
}

/// The path a channel namespace addressed by `name` sits at.
///
/// The name is a non-greedy `@httpLabel`, so it is percent-encoded the way an AWS SDK
/// encodes one — which is how a name carrying a character outside the unreserved set
/// reaches the handler at all.
fn namespace_path(api_id: &str, name: &str) -> String {
    format!("/v2/apis/{api_id}/channelNamespaces/{}", encode_label(name))
}

/// Every operation that carries a channel namespace's `name`, as the request that submits
/// that name: the create carries it in the BODY, the other three as a path label.
///
/// The label rows are only reachable for a name a request line can carry, which is what
/// `addressable` decides.
fn namespace_requests(api_id: &str, name: &str) -> Vec<(&'static str, &'static str, String, Option<Value>)> {
    let create = (
        "CreateChannelNamespace",
        "POST",
        format!("/v2/apis/{api_id}/channelNamespaces"),
        Some(json!({"name": name})),
    );
    if !addressable(name) {
        return vec![create];
    }
    vec![
        create,
        (
            "GetChannelNamespace",
            "GET",
            namespace_path(api_id, name),
            None,
        ),
        (
            "UpdateChannelNamespace",
            "POST",
            namespace_path(api_id, name),
            Some(json!({})),
        ),
        (
            "DeleteChannelNamespace",
            "DELETE",
            namespace_path(api_id, name),
            None,
        ),
    ]
}

/// Whether `name` can be carried as a path label at all: a label cannot be empty, and a
/// request line has a length limit of its own.
fn addressable(name: &str) -> bool {
    !name.is_empty() && name.len() <= 1_024
}

/// RULE: a channel namespace's `name` outside the form `Namespace` declares is refused by
/// EVERY operation that carries it, with the report under the validation layer's own code —
/// the member, the requirements it broke, the unanchored expression, and nothing of the
/// submitted name.
#[tokio::test]
async fn a_namespace_name_outside_the_declared_form_states_the_withheld_report() {
    let router = router();
    let api_id = create_event_api(&router, "Events_withheld_report", &["API_KEY"]).await;

    for (case, name) in malformed_names() {
        let expected = report_over(&name_clauses(&name));
        for (operation, method, path, body) in namespace_requests(&api_id, &name) {
            let case = format!("{operation} with {case}");
            let answer = call(&router, method, &path, body).await;
            assert_report(&case, VALIDATION_EXCEPTION, &name, &expected, &answer);
        }
    }

    // The create's own body-carried edge: an EMPTY name is short of the minimum and matches
    // no expression, so the report carries both clauses under the plural envelope.
    let answer = call(
        &router,
        "POST",
        &format!("/v2/apis/{api_id}/channelNamespaces"),
        Some(json!({"name": ""})),
    )
    .await;
    assert_report(
        "CreateChannelNamespace with an empty name",
        VALIDATION_EXCEPTION,
        "",
        &report_over(&name_clauses("")),
        &answer,
    );
}

/// RULE: a name INSIDE the declared form is served by every one of those operations and
/// round-trips, so the refusals above are about the value rather than about the operation.
#[tokio::test]
async fn a_namespace_name_inside_the_declared_form_round_trips() {
    let router = router();
    let api_id = create_event_api(&router, "Events_withheld_served", &["API_KEY"]).await;

    for (case, name) in served_names() {
        let created = call(
            &router,
            "POST",
            &format!("/v2/apis/{api_id}/channelNamespaces"),
            Some(json!({"name": name, "codeHandlers": "export const onPublish = 1"})),
        )
        .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected the create to be served, got {created:?}"
        );

        let read = call(&router, "GET", &namespace_path(&api_id, &name), None).await;
        assert_eq!(
            read.body["channelNamespace"]["name"].as_str(),
            Some(name.as_str()),
            "case {case:?}: expected the created namespace back, got {read:?}"
        );

        let updated = call(
            &router,
            "POST",
            &namespace_path(&api_id, &name),
            Some(json!({"codeHandlers": "export const onPublish = 2"})),
        )
        .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected the update to be served, got {updated:?}"
        );

        let deleted = call(&router, "DELETE", &namespace_path(&api_id, &name), None).await;
        assert_eq!(
            deleted.status, 200,
            "case {case:?}: expected the delete to be served, got {deleted:?}"
        );
    }
}

/// RULE, on the other member of the same surface: `codeHandlers` outside `Code`'s declared
/// `@length` states the report naming THAT member and the bound it crossed, with none of the
/// submitted module in it — on both operations that carry the member — and a request that
/// breaks the name's requirements as well states every clause, in the walk's order.
#[tokio::test]
async fn code_handlers_outside_the_declared_length_state_the_withheld_report() {
    let router = router();
    let api_id = create_event_api(&router, "Events_withheld_handlers", &["API_KEY"]).await;
    let held = "held";
    let created = call(
        &router,
        "POST",
        &format!("/v2/apis/{api_id}/channelNamespaces"),
        Some(json!({"name": held, "codeHandlers": "export const onPublish = 1"})),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case seed the namespace: expected 200, got {created:?}"
    );
    let stored = created.body["channelNamespace"].clone();

    // The rows differ along the bound crossed and how far past it the module is.
    let rows: Vec<(&str, String, String)> = vec![
        (
            "code handlers one character past the ceiling",
            "c".repeat(CODE_MAX_LEN + 1),
            max_length_requirement(CODE_MAX_LEN),
        ),
        (
            "code handlers far past the ceiling",
            "c".repeat(CODE_MAX_LEN * 2),
            max_length_requirement(CODE_MAX_LEN),
        ),
        (
            "empty code handlers, short of the minimum",
            String::new(),
            min_length_requirement(CODE_MIN_LEN),
        ),
    ];

    for (case, code_handlers, requirement) in rows {
        let expected = report_over(&[clause("codeHandlers", &requirement)]);
        let requests: Vec<(&str, String)> = vec![
            (
                "CreateChannelNamespace",
                format!("/v2/apis/{api_id}/channelNamespaces"),
            ),
            ("UpdateChannelNamespace", namespace_path(&api_id, held)),
        ];
        for (operation, path) in requests {
            let case = format!("{operation} with {case}");
            let answer = call(
                &router,
                "POST",
                &path,
                Some(json!({"name": held, "codeHandlers": code_handlers})),
            )
            .await;
            assert_report(&case, VALIDATION_EXCEPTION, &code_handlers, &expected, &answer);
        }

        // Neither refusal touched the namespace the API holds.
        let read = call(&router, "GET", &namespace_path(&api_id, held), None).await;
        assert_eq!(
            read.body["channelNamespace"], stored,
            "case {case:?}: expected the stored namespace untouched, got {read:?}"
        );
    }

    // A request that breaks the name's bound, the name's expression and the module's
    // ceiling at once states all three clauses, in the order the walk reports them.
    let name = format!("{}-", "n".repeat(NAMESPACE_MAX_LEN));
    let module = "c".repeat(CODE_MAX_LEN + 1);
    let mut clauses = name_clauses(&name);
    clauses.push(clause("codeHandlers", &max_length_requirement(CODE_MAX_LEN)));
    let answer = call(
        &router,
        "POST",
        &format!("/v2/apis/{api_id}/channelNamespaces"),
        Some(json!({"name": name, "codeHandlers": module})),
    )
    .await;
    assert_report(
        "CreateChannelNamespace with every requirement of both members broken",
        VALIDATION_EXCEPTION,
        &name,
        &report_over(&clauses),
        &answer,
    );
}

/// RULE, on the v1 data-plane surface: the evaluated `template` and `context` outside their
/// declared `@length` state the same withheld report, under the operation's OWN modelled
/// `BadRequestException` — the code that surface answers — and a value inside the bounds is
/// evaluated.
#[tokio::test]
async fn an_evaluated_template_outside_the_declared_length_states_the_withheld_report() {
    let router = router();
    let path = "/v1/dataplane-evaluatetemplate";

    // (case, the template, the context, the clause the report states)
    let rows: Vec<(&str, String, String, String)> = vec![
        (
            "a one-character template, short of the minimum",
            "x".to_string(),
            "{}".to_string(),
            clause("template", &min_length_requirement(TEMPLATE_MIN_LEN)),
        ),
        (
            "an empty template",
            String::new(),
            "{}".to_string(),
            clause("template", &min_length_requirement(TEMPLATE_MIN_LEN)),
        ),
        (
            "a template one character past the maximum",
            "t".repeat(TEMPLATE_MAX_LEN + 1),
            "{}".to_string(),
            clause("template", &max_length_requirement(TEMPLATE_MAX_LEN)),
        ),
        (
            "a one-character context, short of the minimum",
            "{}".to_string(),
            "{".to_string(),
            clause("context", &min_length_requirement(CONTEXT_MIN_LEN)),
        ),
    ];

    for (case, template, context, stated) in rows {
        let answer = call(
            &router,
            "POST",
            path,
            Some(json!({"template": template, "context": context})),
        )
        .await;
        // The value the clause is about, which is the one the report must not quote.
        let submitted = if stated.contains("'template'") {
            template.clone()
        } else {
            context.clone()
        };
        assert_report(
            case,
            BAD_REQUEST,
            &submitted,
            &report_over(&[stated]),
            &answer,
        );
    }

    // A template at the published minimum, over a context at its own, is evaluated — so the
    // rows above are refused for their size rather than for the operation.
    let answer = call(
        &router,
        "POST",
        path,
        Some(json!({"template": "{}", "context": "{}"})),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case \"a template and a context at their published minimum\": expected the \
         evaluation to be served, got {answer:?}"
    );
}

/// RULE's EDGE: the rendering is the MEMBER's, not the service's. A member whose recordings
/// show the report quoting the value it refused keeps that form — the submitted value and
/// the expression as the model writes it, anchors included.
#[tokio::test]
async fn a_member_whose_report_quotes_its_value_keeps_that_form() {
    let router = router();
    let rejected = "arn:aws:s3:::held/certificate/one";

    let answer = call(
        &router,
        "POST",
        "/v1/domainnames",
        Some(json!({
            "domainName": "certificate.example.com",
            "certificateArn": rejected,
        })),
    )
    .await;
    assert_eq!(
        (answer.status, answer.error_type.as_str()),
        (REFUSED, BAD_REQUEST),
        "case \"a certificate ARN outside its declared expression\": expected {REFUSED} \
         {BAD_REQUEST}, got {answer:?}"
    );
    let expected = report_over(&[format!(
        "Value '{rejected}' at 'certificateArn' failed to satisfy constraint: {}",
        pattern_requirement(CERTIFICATE_ARN_PATTERN)
    )]);
    assert_eq!(
        answer.message, expected,
        "case \"a certificate ARN outside its declared expression\": expected the value and \
         the anchored expression kept, got {answer:?}"
    );
}
