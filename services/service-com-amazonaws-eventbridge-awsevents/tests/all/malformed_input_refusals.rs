// SPDX-License-Identifier: CC0-1.0

//! Requests this service refuses on the FORM of what they carry, driven over the wire
//! (`awsJson1_1`, `POST /` with `X-Amz-Target: AWSEvents.<Operation>`) through the real
//! `MultiServiceRouter` — the same path a client takes, so routing, deserialization, the
//! modelled-constraint validator, the handler and serialization are all exercised.
//!
//! Five rules, each asserted over a TABLE of inputs rather than one request:
//!
//! 1. A member documented as the ARN of an EVENT BUS has to hold one, down to the name
//!    the ARN carries being a name a bus can have (`EventBusName`'s own grammar): what
//!    is wrong with anything else is the kind of ARN it is not, so the refusal names the
//!    member and that requirement — never a resource that does not exist.
//! 2. A member the model constrains by LENGTH alone and documents as an ARN has to hold a
//!    well-formed ARN, judged before any lookup, and the refusal echoes the value that was
//!    submitted; a well-formed ARN that merely addresses the wrong KIND of resource names
//!    the member instead. A value below the member's published minimum keeps the counted
//!    length clause the boundary states, except for the one member whose form this service
//!    checks itself — a dead-letter destination.
//! 3. A submitted `LogConfig` names the member it is MISSING and discloses no reason;
//!    a value outside that member's enum is a different class, which the boundary owns.
//! 4. A member documented as an Amazon Web Services Region has to NAME one, judged before
//!    the endpoint it addresses is resolved.
//! 5. A `@pattern` refusal quotes the expression this service publishes for the member's
//!    shape: for an api-destination's invocation endpoint, the model's own text with its
//!    whole-value anchors, so a caller that compiles it accepts what the service accepts.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for.
const REGION: &str = "us-west-2";

/// `EventBusName`'s modelled `@length` maximum
/// (`smithy_query(query="shape", shape="EventBusName")`, `@length 1..256` with
/// `@pattern ^[/\.\-_A-Za-z0-9]+$`). Written out here rather than imported, so a wrong
/// constant in the implementation cannot make a row pass.
const EVENT_BUS_NAME_MAX: usize = 256;

/// `RuleName`'s modelled `@length` maximum
/// (`smithy_query(query="shape", shape="RuleName")`, `@length 1..64`).
const RULE_NAME_MAX: usize = 64;

/// `HttpsEndpoint`'s modelled `@pattern`, exactly as the model writes it
/// (`smithy_query(query="shape", shape="HttpsEndpoint")`): the shape
/// `CreateApiDestination$InvocationEndpoint` and `UpdateApiDestination$InvocationEndpoint`
/// both target.
const HTTPS_ENDPOINT_PATTERN: &str =
    r"^((%[0-9A-Fa-f]{2}|[-()_.!~*';/?:@\x26=+$,A-Za-z0-9])+)([).!';/?:,])?$";

/// `RuleName`'s modelled `@pattern`, used as the CONTROL for rule 5: an expression this
/// service publishes without the whole-value pair the model wraps it in.
const RULE_NAME_PATTERN: &str = r"^[\.\-_A-Za-z0-9]+$";

/// One router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// One `awsJson1_1` call to EventBridge over the router.
async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let credential = format!(
        "AKIDTESTTESTTEST/20260101/{REGION}/events/aws4_request, SignedHeaders=host, \
         Signature=0000"
    );
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header(
            "authorization",
            format!("AWS4-HMAC-SHA256 Credential={credential}"),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    (status, parsed)
}

/// The wire error code (`__type`), without its namespace; the empty string on a success.
fn error_code(body: &Value) -> &str {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
}

/// The `message` member of a failure body.
fn message(body: &Value) -> &str {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// An ARN of this service, with the resource segment the caller names.
fn events_arn(resource: &str) -> String {
    format!(
        "arn:aws:events:{REGION}:{}:{resource}",
        engine::emulator_account_id()
    )
}

/// The ARN of the event bus `name`.
fn bus_arn(name: &str) -> String {
    events_arn(&format!("event-bus/{name}"))
}

/// An Amazon SQS queue ARN, the one ARN class a dead-letter destination may name.
fn queue_arn(name: &str) -> String {
    format!(
        "arn:aws:sqs:{REGION}:{}:{name}",
        engine::emulator_account_id()
    )
}

/// The refusal a member constrained by length alone states for a value that is no ARN:
/// the submitted value and the form that was expected.
fn arn_format_refusal(value: &str) -> String {
    format!("Parameter {value} is not valid. Reason: Provided Arn is not in correct format.")
}

/// The counted length clause the BOUNDARY states for a value below a member's published
/// minimum.
fn below_minimum_clause(path: &str, minimum: usize) -> String {
    format!(
        "1 validation error detected: Value '' at '{path}' failed to satisfy constraint: \
         Member must have length greater than or equal to {minimum}"
    )
}

/// Create the event bus `name`, asserting it was created.
async fn given_bus(router: &MultiServiceRouter, name: &str) {
    let (status, body) = call(router, "CreateEventBus", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "CreateEventBus({name}) answered {status} {body}"
    );
}

/// RULE 1: a member documented as the ARN of an event bus is refused naming the member
/// and the requirement it failed, whatever is wrong with the value — and the name the ARN
/// carries is held to `EventBusName`'s own grammar, because no bus has a name outside it.
///
/// The rows differ along what makes the value no event-bus ARN: the resource type it
/// names, the length of the name after that type (the published maximum, and one
/// character past it), and a character the name grammar does not admit. Every row
/// satisfies `EventBusArn`'s modelled pattern, so each is refused by the service rather
/// than at the boundary.
#[tokio::test]
async fn a_member_that_must_hold_an_event_bus_arn_names_that_requirement() {
    let router = emulator();
    let longest = "b".repeat(EVENT_BUS_NAME_MAX);
    given_bus(&router, &longest).await;

    let over_long = bus_arn(&"b".repeat(EVENT_BUS_NAME_MAX + 1));
    let spaced = bus_arn("bus one");
    let rows: [(&str, &str); 4] = [
        ("an ARN naming a rule", &events_arn("rule/some-rule")),
        ("an ARN naming an archive", &events_arn("archive/some-archive")),
        (
            "a bus name one character past the published maximum",
            over_long.as_str(),
        ),
        (
            "a bus name carrying a character the grammar does not admit",
            spaced.as_str(),
        ),
    ];
    for (case, event_source_arn) in rows {
        let (status, body) = call(
            &router,
            "CreateArchive",
            &json!({ "ArchiveName": "an-archive", "EventSourceArn": event_source_arn }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body), message(&body)),
            (
                400,
                "ValidationException",
                "Parameter EventSourceArn is not valid. Reason: Must contain an event bus ARN."
            ),
            "case {case:?}: expected the event-bus requirement, got {status} {body}"
        );
    }

    // The published maximum itself is a name a bus HAS, so the ARN carrying it addresses
    // that bus and the archive is created: the bound refused above is the model's, not a
    // cut of this service's own.
    let (status, body) = call(
        &router,
        "CreateArchive",
        &json!({ "ArchiveName": "at-the-bound", "EventSourceArn": bus_arn(&longest) }),
    )
    .await;
    assert_eq!(
        status, 200,
        "an event-bus ARN at the published name maximum must be accepted, got {status} {body}"
    );

    // A well-formed event-bus ARN naming a bus that was never created is a MISSING
    // resource, which is a different answer from a value that is no event-bus ARN.
    let (status, body) = call(
        &router,
        "CreateArchive",
        &json!({ "ArchiveName": "no-bus", "EventSourceArn": bus_arn("never-created") }),
    )
    .await;
    assert_eq!(
        (status, error_code(&body)),
        (400, "ResourceNotFoundException"),
        "a bus that does not exist is reported missing, got {status} {body}"
    );
}

/// RULE 2, the tagging operations: a `ResourceARN` whose FORM is wrong is refused with the
/// value echoed back, before the tag set is read, while a well-formed ARN that merely
/// addresses the wrong KIND of resource names the member instead — and a value below the
/// member's published minimum keeps the counted length clause.
///
/// The malformed rows differ along what is wrong with the form: it is no ARN at all, and
/// the name the ARN carries is outside the resource's own modelled grammar (a bus name and
/// a rule name each one character past its published maximum, a rule name carrying a
/// character the grammar does not admit, and an empty name). The well-formed rows differ
/// along which resource the ARN addresses: another service's, and two kinds of this
/// service's own that carry no tags.
#[tokio::test]
async fn a_tagged_resource_arn_is_refused_on_its_form_with_the_value_echoed() {
    let router = emulator();
    let long_bus = bus_arn(&"b".repeat(EVENT_BUS_NAME_MAX + 1));
    let long_rule = events_arn(&format!("rule/{}", "r".repeat(RULE_NAME_MAX + 1)));
    let odd_rule = events_arn("rule/rule!one");
    let empty_name = bus_arn("");
    let malformed: [(&str, &str); 5] = [
        ("text that is no ARN at all", "not-an-arn"),
        (
            "a bus name one character past the published maximum",
            long_bus.as_str(),
        ),
        (
            "a rule name one character past the published maximum",
            long_rule.as_str(),
        ),
        (
            "a rule name carrying a character the grammar does not admit",
            odd_rule.as_str(),
        ),
        ("an empty resource name", empty_name.as_str()),
    ];

    // Every operation that addresses a resource by `ResourceARN` reads it the same way.
    fn requests(resource_arn: &str) -> [(&'static str, Value); 3] {
        [
            (
                "ListTagsForResource",
                json!({ "ResourceARN": resource_arn }),
            ),
            (
                "TagResource",
                json!({ "ResourceARN": resource_arn, "Tags": [{ "Key": "k", "Value": "v" }] }),
            ),
            (
                "UntagResource",
                json!({ "ResourceARN": resource_arn, "TagKeys": ["k"] }),
            ),
        ]
    }

    for (case, resource_arn) in malformed {
        for (operation, request) in requests(resource_arn) {
            let (status, body) = call(&router, operation, &request).await;
            assert_eq!(
                (status, error_code(&body), message(&body)),
                (
                    400,
                    "ValidationException",
                    arn_format_refusal(resource_arn).as_str()
                ),
                "case {case:?}: {operation} must echo the value it refused, got {status} {body}"
            );
        }
    }

    // Nothing is wrong with the FORM of these: each names a resource, just not one this
    // API tags, so the refusal states what the MEMBER has to hold.
    let other_service = queue_arn("a-queue");
    let well_formed: [(&str, &str); 3] = [
        ("an ARN of another service", other_service.as_str()),
        ("an archive of this service", &events_arn("archive/an-archive")),
        (
            "an api destination of this service",
            &events_arn("api-destination/a-destination/abc123"),
        ),
    ];
    for (case, resource_arn) in well_formed {
        for (operation, request) in requests(resource_arn) {
            let (status, body) = call(&router, operation, &request).await;
            assert_eq!(
                (status, error_code(&body), message(&body)),
                (
                    400,
                    "ValidationException",
                    format!(
                        "Parameter ResourceARN is not valid. Reason: {resource_arn:?} is not the \
                         ARN of an EventBridge rule or event bus."
                    )
                    .as_str()
                ),
                "case {case:?}: {operation} must name the member, got {status} {body}"
            );
        }
    }

    // Below the member's published minimum the boundary's own clause stands.
    let (status, body) = call(
        &router,
        "ListTagsForResource",
        &json!({ "ResourceARN": "" }),
    )
    .await;
    assert_eq!(
        (status, error_code(&body), message(&body)),
        (
            400,
            "ValidationException",
            below_minimum_clause("resourceARN", 1).as_str()
        ),
        "the empty value states the published minimum, got {status} {body}"
    );

    // A well-formed ARN of a resource this API tags, naming one that does not exist, is a
    // missing resource rather than a malformed request.
    let (status, body) = call(
        &router,
        "ListTagsForResource",
        &json!({ "ResourceARN": bus_arn("never-created") }),
    )
    .await;
    assert_eq!(
        (status, error_code(&body)),
        (400, "ResourceNotFoundException"),
        "a resource that does not exist is reported missing, got {status} {body}"
    );
}

/// RULE 2, a rule listing by target: a `TargetArn` that is no ARN addresses no resource a
/// rule could point at, so the listing is refused rather than answered — and a value
/// below the published minimum keeps the counted length clause.
///
/// The rows differ along which part of the ARN form is missing: no fields at all, a
/// single character, too few fields, and an empty vendor field.
#[tokio::test]
async fn a_rule_listing_refuses_a_target_arn_that_is_no_arn() {
    let router = emulator();
    let rows: [(&str, &str); 4] = [
        ("a single character", "q"),
        ("text that is no ARN at all", "not-an-arn"),
        ("too few fields", "arn:aws:sqs:us-west-2:000000000000"),
        ("an empty vendor field", "arn:aws::us-west-2:000000000000:q"),
    ];
    for (case, target_arn) in rows {
        let (status, body) = call(
            &router,
            "ListRuleNamesByTarget",
            &json!({ "TargetArn": target_arn }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body), message(&body)),
            (
                400,
                "ValidationException",
                arn_format_refusal(target_arn).as_str()
            ),
            "case {case:?}: expected the ARN-format refusal, got {status} {body}"
        );
        assert!(
            body.get("RuleNames").is_none(),
            "case {case:?}: a refused listing must report no rule names, got {body}"
        );
    }

    let (status, body) = call(
        &router,
        "ListRuleNamesByTarget",
        &json!({ "TargetArn": "" }),
    )
    .await;
    assert_eq!(
        (status, error_code(&body), message(&body)),
        (
            400,
            "ValidationException",
            below_minimum_clause("targetArn", 1).as_str()
        ),
        "the empty value states the published minimum, got {status} {body}"
    );

    // A well-formed ARN no rule points at is answered: the FORM is what was refused
    // above, never the absence of a rule pointing at the resource.
    let (status, body) = call(
        &router,
        "ListRuleNamesByTarget",
        &json!({ "TargetArn": queue_arn("nothing-points-here") }),
    )
    .await;
    assert_eq!(
        (status, body["RuleNames"].clone()),
        (200, json!([])),
        "a well-formed target ARN is answered with the rules pointing at it, got {body}"
    );
}

/// RULE 2, the one member whose form this service checks itself: a dead-letter
/// destination's ARN states the ARN-format refusal for every value that is not an ARN —
/// the empty one included, where the boundary would otherwise have stated its minimum.
///
/// The rows differ along the value (the empty value, text that is no ARN, an ARN of a
/// service EventBridge writes no dead-letter event to, a queue ARN) and along the writer
/// that carries it: an event bus's own configuration, through both operations that write
/// one, and one target's.
#[tokio::test]
async fn a_dead_letter_destination_that_is_no_arn_is_refused_in_one_sentence() {
    let router = emulator();
    let bus = "dlq-bus";
    given_bus(&router, bus).await;

    // (case, the submitted Arn, the message, or None for a request that is accepted)
    let unsupported = format!("arn:aws:sns:{REGION}:{}:a-topic", engine::emulator_account_id());
    let rows: [(&str, &str, Option<String>); 4] = [
        ("the empty value", "", Some(arn_format_refusal(""))),
        (
            "text that is no ARN at all",
            "not-an-arn",
            Some(arn_format_refusal("not-an-arn")),
        ),
        (
            "an ARN of a service that is no dead-letter resource",
            unsupported.as_str(),
            Some("sns is not supported as a dead letter resource.".to_string()),
        ),
        ("a queue ARN", &queue_arn("the-dead-letter-queue"), None),
    ];

    for (case, arn, expected) in rows {
        let requests: [(&str, Value); 2] = [
            (
                "CreateEventBus",
                json!({ "Name": format!("bus-for-{}", arn.len()), "DeadLetterConfig": { "Arn": arn } }),
            ),
            (
                "UpdateEventBus",
                json!({ "Name": bus, "DeadLetterConfig": { "Arn": arn } }),
            ),
        ];
        for (operation, request) in requests {
            let (status, body) = call(&router, operation, &request).await;
            match &expected {
                Some(expected) => assert_eq!(
                    (status, error_code(&body), message(&body)),
                    (400, "ValidationException", expected.as_str()),
                    "case {case:?}: {operation} must state one sentence, got {status} {body}"
                ),
                None => assert_eq!(
                    status, 200,
                    "case {case:?}: {operation} must accept a queue ARN, got {status} {body}"
                ),
            }
        }
    }

    // The same member inside a target of a rule, refused before the rule is even resolved.
    let (status, body) = call(
        &router,
        "PutTargets",
        &json!({
            "Rule": "no-such-rule",
            "Targets": [{
                "Id": "t1",
                "Arn": queue_arn("a-queue"),
                "DeadLetterConfig": { "Arn": "" },
            }],
        }),
    )
    .await;
    assert_eq!(
        (status, error_code(&body), message(&body)),
        (400, "ValidationException", arn_format_refusal("").as_str()),
        "a target's dead-letter destination states the same sentence, got {status} {body}"
    );
}

/// RULE 3: a submitted `LogConfig` is refused naming the MEMBER it is missing — that
/// member's own name, not the path through the configuration that carried it — and
/// discloses no reason: neither that the configuration needed the member nor what it
/// would have admitted.
///
/// The rows differ along which member is left out, and along the value the other member
/// carries, so no row passes on the strength of one admitted value.
#[tokio::test]
async fn a_log_configuration_names_the_member_it_is_missing() {
    let router = emulator();
    let bus = "logged-bus";
    given_bus(&router, bus).await;

    // (case, the submitted LogConfig, the member the refusal must name)
    let rows: [(&str, Value, &str); 5] = [
        (
            "no IncludeDetail, beside logging that is on",
            json!({ "Level": "INFO" }),
            "IncludeDetail",
        ),
        (
            "no IncludeDetail, beside logging that is off",
            json!({ "Level": "OFF" }),
            "IncludeDetail",
        ),
        (
            "no Level, beside detail that is included",
            json!({ "IncludeDetail": "FULL" }),
            "Level",
        ),
        (
            "no Level, beside detail that is left out",
            json!({ "IncludeDetail": "NONE" }),
            "Level",
        ),
        (
            "neither member, which names the first of them",
            json!({}),
            "IncludeDetail",
        ),
    ];

    for (case, log_config, member) in rows {
        let requests: [(&str, Value); 2] = [
            (
                "CreateEventBus",
                json!({ "Name": "bus-never-created", "LogConfig": log_config.clone() }),
            ),
            (
                "UpdateEventBus",
                json!({ "Name": bus, "LogConfig": log_config.clone() }),
            ),
        ];
        for (operation, request) in requests {
            let (status, body) = call(&router, operation, &request).await;
            assert_eq!(
                (status, error_code(&body), message(&body)),
                (
                    400,
                    "ValidationException",
                    format!("Parameter {member} is not valid.").as_str()
                ),
                "case {case:?}: {operation} must name the member alone, got {status} {body}"
            );
        }
    }

    // A value the member's enum does not admit is a different class, and keeps the
    // counted clause the boundary states for it — the member's own enum, at its path.
    for (case, log_config, path) in [
        (
            "an IncludeDetail the enum does not admit",
            json!({ "IncludeDetail": "PARTIAL", "Level": "INFO" }),
            "logConfig.includeDetail",
        ),
        (
            "a Level differing from an admitted value only in case",
            json!({ "IncludeDetail": "FULL", "Level": "info" }),
            "logConfig.level",
        ),
    ] {
        let (status, body) = call(
            &router,
            "UpdateEventBus",
            &json!({ "Name": bus, "LogConfig": log_config }),
        )
        .await;
        let stated = message(&body).to_string();
        assert_eq!(
            (status, error_code(&body)),
            (400, "ValidationException"),
            "case {case:?}: expected a refusal, got {status} {body}"
        );
        assert!(
            stated.starts_with("1 validation error detected: ")
                && stated.contains(&format!("at '{path}'"))
                && stated.contains("Member must satisfy enum value set: ["),
            "case {case:?}: expected the counted enum clause at {path}, got {stated:?}"
        );
    }

    // A configuration naming both members is stored and read back, so the refusals above
    // are about the submitted values rather than about the member being unwritable.
    let (status, body) = call(
        &router,
        "UpdateEventBus",
        &json!({ "Name": bus, "LogConfig": { "IncludeDetail": "FULL", "Level": "TRACE" } }),
    )
    .await;
    assert_eq!(
        status, 200,
        "an admitted configuration answered {status} {body}"
    );
    let (status, described) = call(&router, "DescribeEventBus", &json!({ "Name": bus })).await;
    assert_eq!(
        (status, described["LogConfig"].clone()),
        (200, json!({ "IncludeDetail": "FULL", "Level": "TRACE" })),
        "the stored configuration must be the one that was written, got {described}"
    );
}

/// RULE 4: a `HomeRegion` that names no Region is refused before the endpoint it
/// addresses is resolved, naming the parameter and no reason.
///
/// The rows differ along what the value is: a run of letters the member's modelled
/// grammar admits, a plausible but unpublished Region, a Region-shaped value of another
/// grammar, and one that is a prefix of a real Region.
#[tokio::test]
async fn a_home_region_that_names_no_region_is_refused_before_the_lookup() {
    let router = emulator();
    let rows: [(&str, &str); 4] = [
        ("a lowercase run of the modelled length", "aaaaaaaaa"),
        ("a plausible but unpublished Region", "us-east-9"),
        ("a Region-shaped value of no partition", "zz-central-1"),
        ("a trailing hyphen", "us-west-2-a"),
    ];
    for (case, home_region) in rows {
        let requests: [(&str, Value); 2] = [
            (
                "DescribeEndpoint",
                json!({ "Name": "an-endpoint", "HomeRegion": home_region }),
            ),
            ("ListEndpoints", json!({ "HomeRegion": home_region })),
        ];
        for (operation, request) in requests {
            let (status, body) = call(&router, operation, &request).await;
            assert_eq!(
                (status, error_code(&body), message(&body)),
                (
                    400,
                    "ValidationException",
                    "Parameter HomeRegion is not valid."
                ),
                "case {case:?}: {operation} must refuse the parameter, got {status} {body}"
            );
        }
    }

    // A Region that EXISTS is resolved: the read then answers about the endpoint rather
    // than about the request, whichever Region of whichever partition it names.
    for home_region in ["us-west-2", "eu-central-1", "cn-north-1", "us-gov-west-1"] {
        let (status, body) = call(
            &router,
            "DescribeEndpoint",
            &json!({ "Name": "an-endpoint", "HomeRegion": home_region }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body)),
            (400, "ResourceNotFoundException"),
            "case {home_region:?}: a Region that exists holds no such endpoint, got {body}"
        );
        let (status, body) = call(&router, "ListEndpoints", &json!({ "HomeRegion": home_region })).await;
        assert_eq!(
            (status, body["Endpoints"].clone()),
            (200, json!([])),
            "case {home_region:?}: a listing in a Region that exists is answered, got {body}"
        );
    }
}

/// RULE 5: the expression a `@pattern` refusal quotes is the one this service PUBLISHES
/// for the member's shape — for an invocation endpoint the model's own text, its
/// whole-value anchors included, and for the control member the expression without them.
///
/// The rows differ along the operation that carries the member and the character that
/// breaks the pattern.
#[tokio::test]
async fn a_pattern_refusal_quotes_the_published_expression() {
    let router = emulator();
    let unanchored = RULE_NAME_PATTERN
        .trim_start_matches('^')
        .trim_end_matches('$');

    // (case, operation, request, the member path, the expression the clause must quote)
    let rows: [(&str, &str, Value, &str, &str); 3] = [
        (
            "an invocation endpoint carrying a space, on the update",
            "UpdateApiDestination",
            json!({ "Name": "a-destination", "InvocationEndpoint": "https://api.example.com/a b" }),
            "invocationEndpoint",
            HTTPS_ENDPOINT_PATTERN,
        ),
        (
            "an invocation endpoint carrying a backslash, on the create",
            "CreateApiDestination",
            json!({
                "Name": "a-destination",
                "ConnectionArn": events_arn("connection/a-connection/abc123"),
                "InvocationEndpoint": "https://api.example.com/a\\b",
                "HttpMethod": "POST",
            }),
            "invocationEndpoint",
            HTTPS_ENDPOINT_PATTERN,
        ),
        (
            "a rule name carrying a character outside its own expression",
            "PutRule",
            json!({ "Name": "rule one" }),
            "name",
            unanchored,
        ),
    ];

    for (case, operation, request, path, expression) in rows {
        let submitted = request[path_member(path)]
            .as_str()
            .expect("the row submits the member as a string")
            .to_string();
        let (status, body) = call(&router, operation, &request).await;
        let expected = format!(
            "1 validation error detected: Value '{submitted}' at '{path}' failed to satisfy \
             constraint: Member must satisfy regular expression pattern: {expression}"
        );
        assert_eq!(
            (status, error_code(&body), message(&body)),
            (400, "ValidationException", expected.as_str()),
            "case {case:?}: expected the published expression, got {status} {body}"
        );
    }
}

/// The modelled member name a violation path's segment belongs to: the path is the
/// member's own name in lowerCamel, and the request spells it as the model declares it.
fn path_member(path: &str) -> &'static str {
    match path {
        "invocationEndpoint" => "InvocationEndpoint",
        "name" => "Name",
        other => panic!("no modelled member is known for the path {other:?}"),
    }
}
