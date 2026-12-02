// SPDX-License-Identifier: CC0-1.0

//! What a replay's `Destination.FilterArns` may hold, and who owns the rule an
//! archive is served by — end to end over the wire (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: AWSEvents.<Operation>`) through the real `MultiServiceRouter`.
//!
//! The RULES asserted here:
//!
//! * "A list of ARNs for rules to replay events to"
//!   (`ReplayDestination$FilterArns`, a member the model constrains by length
//!   alone): every entry has to be the ARN OF A RULE, so an entry that names no
//!   rule — a bare name, an ARN of another resource kind or of another service,
//!   text that is no ARN — is refused for the member it is, with the member's own
//!   sentence;
//! * a rule an Amazon Web Services service provisioned on the account's behalf
//!   (`Rule$ManagedBy`) is that service's, so no replay may be routed through one
//!   — the rule serving an archive among them — and naming one is refused with
//!   that condition's own sentence;
//! * an entry naming a rule that does not exist is answered as the MISSING RULE
//!   it is, while one naming a rule of another bus is refused for taking the
//!   replay off the destination bus;
//! * a refused `StartReplay` creates NOTHING: the replay it would have made
//!   cannot be read back and its name is still free, so the corrective,
//!   well-formed call under the same name succeeds and reads back the very
//!   filters it was given;
//! * `Destination.Arn` naming a bus this account holds no bus for is the missing
//!   bus it is, and the constraint on which bus a replay may go to is asked of a
//!   bus that exists;
//! * the `ManagedBy` of a rule THIS service provisioned names this service in the
//!   environment the call arrived in, never a host Amazon Web Services publishes
//!   its own endpoints at.
//!
//! Each table spans the class rather than one case: the rows differ along the
//! FORM of the rejected entry, along which managed rule a filter names and where
//! in the list it sits, and along the host the call addressed the emulator at.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::state;
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for.
const REGION: &str = "us-west-2";

/// The host a call addresses when the suite is not asserting anything about the
/// address: the service's own regional endpoint, which names no address of this
/// emulator at all.
fn aws_endpoint_host() -> String {
    format!("events.{REGION}.amazonaws.com")
}

/// One `awsJson1_1` call to EventBridge over the router, addressed at `host`.
async fn events_at(
    router: &MultiServiceRouter,
    host: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", host)
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/events/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&payload).unwrap_or_else(|error| {
            panic!(
                "{operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&payload)
            )
        })
    };
    (status, parsed)
}

/// One `awsJson1_1` call to EventBridge, addressed at the service's own endpoint.
async fn events(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    events_at(router, &aws_endpoint_host(), operation, body).await
}

fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// The wire error code of a failure body (`__type` on awsJson), without its
/// namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .map(|name| name.rsplit('#').next().unwrap_or(name).to_string())
        .unwrap_or_default()
}

/// The `message` a failure body carries.
fn error_message(body: &Value) -> &str {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// The bus, the rules and the archives every table below replays over.
struct Scenario {
    bus_name: String,
    bus_arn: String,
    archive_arn: String,
    /// The ARN of a rule the CUSTOMER put on the destination bus: the one form of
    /// entry `FilterArns` admits.
    customer_rule_arn: String,
    /// The ARNs of the rules this service provisioned for the two archives on the
    /// bus.
    managed_rule_arns: Vec<String>,
}

/// The bus with two archives on it (so two MANAGED rules exist) and one rule of
/// the customer's own.
async fn scenario(router: &MultiServiceRouter) -> Scenario {
    let bus_name = "replay-filter-bus".to_string();
    let (status, body) = events(router, "CreateEventBus", &json!({ "Name": bus_name })).await;
    assert_eq!(status, 200, "CreateEventBus answered {status} {body}");
    let bus_arn = body["EventBusArn"]
        .as_str()
        .unwrap_or_else(|| panic!("no EventBusArn in {body}"))
        .to_string();

    let (status, body) = events(
        router,
        "PutRule",
        &json!({
            "Name": "orders",
            "EventBusName": bus_name,
            "EventPattern": json!({ "source": ["com.demo.orders"] }).to_string(),
        }),
    )
    .await;
    assert_eq!(status, 200, "PutRule answered {status} {body}");
    let customer_rule_arn = body["RuleArn"]
        .as_str()
        .unwrap_or_else(|| panic!("no RuleArn in {body}"))
        .to_string();

    let mut archive_arn = String::new();
    let mut managed_rule_arns = Vec::new();
    for archive in ["filtered-archive", "second-archive"] {
        let (status, body) = events(
            router,
            "CreateArchive",
            &json!({ "ArchiveName": archive, "EventSourceArn": bus_arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {archive:?}: CreateArchive answered {status} {body}"
        );
        if archive_arn.is_empty() {
            archive_arn = body["ArchiveArn"]
                .as_str()
                .unwrap_or_else(|| panic!("no ArchiveArn in {body}"))
                .to_string();
        }
        // The rule this service provisions for an archive, read back through
        // `DescribeRule` rather than assembled here, so the filter below names
        // the ARN the service itself reports for it.
        let rule_name = state::archive_rule_name(archive);
        let (status, body) = events(
            router,
            "DescribeRule",
            &json!({ "Name": rule_name, "EventBusName": bus_name }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {archive:?}: DescribeRule answered {status} {body}"
        );
        managed_rule_arns.push(
            body["Arn"]
                .as_str()
                .unwrap_or_else(|| panic!("case {archive:?}: no Arn in {body}"))
                .to_string(),
        );
    }

    Scenario {
        bus_name,
        bus_arn,
        archive_arn,
        customer_rule_arn,
        managed_rule_arns,
    }
}

/// A `StartReplay` over the scenario's archive, named `name` and confined to
/// `filters`.
async fn start_replay(
    router: &MultiServiceRouter,
    scenario: &Scenario,
    name: &str,
    filters: &[String],
) -> (u16, Value) {
    let now = ::aws_smithy_types::DateTime::from(::std::time::SystemTime::now()).secs();
    events(
        router,
        "StartReplay",
        &json!({
            "ReplayName": name,
            "EventSourceArn": scenario.archive_arn,
            "EventStartTime": now - 600,
            "EventEndTime": now + 600,
            "Destination": { "Arn": scenario.bus_arn, "FilterArns": filters },
        }),
    )
    .await
}

/// What `DescribeReplay` answers for `name`.
async fn describe_replay(router: &MultiServiceRouter, name: &str) -> (u16, Value) {
    events(router, "DescribeReplay", &json!({ "ReplayName": name })).await
}

/// The sentence a filter that is not a rule ARN is refused with.
const MUST_CONTAIN_RULES_ARNS: &str =
    "Parameter Destination.FilterArns is not valid. Reason: Must contain rules ARNs.";

/// The sentence a filter naming a service's own managed rule is refused with.
const MUST_NOT_BE_SERVICE_RULE: &str =
    "Parameter Destination.FilterArns is not valid. Reason: Must not be service rule.";

/// RULE: every `Destination.FilterArns` entry has to be the ARN of a RULE; an
/// entry that names no rule is refused with the member's own sentence, and
/// nothing is created for the call.
///
/// The rows span the FORMS such an entry takes: a bare rule name, a name
/// qualified by its bus, a well-formed ARN of another resource kind of this
/// service, an ARN of another service, text that is no ARN at all, an `events`
/// rule ARN whose name is outside `RuleName`'s grammar (`state::MAX_RULE_NAME_CHARS`,
/// the model's own bound) and the empty entry — plus a list whose SECOND entry is
/// the bad one, so the whole list is judged and not only its head.
#[tokio::test]
async fn a_filter_that_is_no_rule_arn_is_refused_for_the_member_it_is() {
    let router = emulator();
    let scenario = scenario(&router).await;
    let account = engine::emulator_account_id();
    let overlong_rule_name = "r".repeat(state::MAX_RULE_NAME_CHARS + 1);

    // (case, the FilterArns list the call carries)
    let rows: Vec<(&str, Vec<String>)> = vec![
        ("a bare rule name", vec!["orders".to_string()]),
        (
            "a rule name qualified by its bus",
            vec![format!("{}/orders", scenario.bus_name)],
        ),
        (
            "the ARN of the event bus the replay goes to",
            vec![scenario.bus_arn.clone()],
        ),
        (
            "the ARN of the archive the events come from",
            vec![scenario.archive_arn.clone()],
        ),
        (
            "an ARN of another service",
            vec![format!("arn:aws:sqs:{REGION}:{account}:a-queue")],
        ),
        ("text that is no ARN at all", vec!["orders-rule".to_string()]),
        (
            "an events rule ARN whose name is outside RuleName's grammar",
            vec![format!(
                "arn:aws:events:{REGION}:{account}:rule/{}/{overlong_rule_name}",
                scenario.bus_name
            )],
        ),
        (
            "a bad entry after a good one",
            vec![scenario.customer_rule_arn.clone(), "orders".to_string()],
        ),
    ];

    for (case, filters) in &rows {
        let name = "filter-form";
        let (status, body) = start_replay(&router, &scenario, name, filters).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            MUST_CONTAIN_RULES_ARNS,
            "case {case:?}: expected the member's sentence, got {body}"
        );
        // Nothing was created, so the name the refused call used is still free.
        let (status, body) = describe_replay(&router, name).await;
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: a refused StartReplay left a replay behind: {status} {body}"
        );
        assert_eq!(
            error_message(&body),
            state::no_such_replay(name),
            "case {case:?}: expected the missing-replay sentence, got {body}"
        );
    }

    // The EMPTY entry never reaches this reading at all: `FilterArns`' member is
    // `@length 1..1600` (`smithy_query(query="shape", shape="ReplayDestinationFilters")`),
    // so the boundary refuses it for the constraint it failed — which is a
    // refusal of the same class, stated by the validator rather than here.
    let (status, body) = start_replay(&router, &scenario, "filter-form", &[String::new()]).await;
    assert_eq!(
        status, 400,
        "case the empty entry: expected HTTP 400, got {status} {body}"
    );
    assert_eq!(
        error_code(&body),
        "ValidationException",
        "case the empty entry: expected a ValidationException, got {body}"
    );

    // The positive control: the same call carrying a rule ARN of the destination
    // bus is accepted under the very name every row above was refused for.
    let (status, body) = start_replay(
        &router,
        &scenario,
        "filter-form",
        std::slice::from_ref(&scenario.customer_rule_arn),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the well-formed filter: StartReplay answered {status} {body}"
    );
}

/// RULE: a rule an Amazon Web Services service provisioned on the account's
/// behalf may not be a replay's destination filter, and the refusal leaves the
/// replay name free for the corrective call.
///
/// The rows span the managed rules of the bus — the archive the replay reads
/// from, and another archive's — and the position of such an entry in the list.
#[tokio::test]
async fn a_filter_naming_a_service_managed_rule_is_refused() {
    let router = emulator();
    let scenario = scenario(&router).await;

    // (case, the FilterArns list the call carries)
    let rows: Vec<(&str, Vec<String>)> = vec![
        (
            "the rule serving the archive the replay reads from",
            vec![scenario.managed_rule_arns[0].clone()],
        ),
        (
            "the rule serving another archive of the same bus",
            vec![scenario.managed_rule_arns[1].clone()],
        ),
        (
            "a managed rule beside a rule of the customer's own",
            vec![
                scenario.customer_rule_arn.clone(),
                scenario.managed_rule_arns[0].clone(),
            ],
        ),
    ];

    let name = "service-rule-filter";
    for (case, filters) in &rows {
        let (status, body) = start_replay(&router, &scenario, name, filters).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "ValidationException",
            "case {case:?}: expected a ValidationException, got {body}"
        );
        assert_eq!(
            error_message(&body),
            MUST_NOT_BE_SERVICE_RULE,
            "case {case:?}: expected the condition's sentence, got {body}"
        );
        let (status, body) = describe_replay(&router, name).await;
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: a refused StartReplay left a replay behind: {status} {body}"
        );
    }

    // The corrective call under the SAME name is served, and reads back the
    // filters it was given rather than any rule of the service's own.
    let filters = vec![scenario.customer_rule_arn.clone()];
    let (status, body) = start_replay(&router, &scenario, name, &filters).await;
    assert_eq!(status, 200, "StartReplay answered {status} {body}");
    for member in ["ReplayArn", "ReplayStartTime", "State"] {
        assert!(
            !body[member].is_null(),
            "the started replay reports no {member}: {body}"
        );
    }
    assert_eq!(
        body["ReplayArn"].as_str().unwrap_or_default(),
        state::replay_arn(REGION, name),
        "the started replay reports another ARN: {body}"
    );
    let (status, body) = describe_replay(&router, name).await;
    assert_eq!(status, 200, "DescribeReplay answered {status} {body}");
    assert_eq!(
        body["Destination"]["FilterArns"],
        json!(filters),
        "DescribeReplay reports other filters than the ones accepted: {body}"
    );
}

/// RULE: a `Destination.FilterArns` entry that is a rule ARN naming a rule that
/// does not exist is answered as the MISSING RULE it is — the rule by name and
/// the bus it was sought on — while a rule that exists on another bus is the
/// destination-bus refusal instead.
///
/// The rows span where the named rule is: nowhere on the destination bus, nowhere
/// on the account's `default` bus (the form a rule ARN without a bus segment
/// names), nowhere on a bus that does not exist at all, and on another bus of the
/// same account.
#[tokio::test]
async fn a_filter_naming_a_rule_that_does_not_exist_is_the_missing_rule_it_is() {
    let router = emulator();
    let scenario = scenario(&router).await;
    let account = engine::emulator_account_id();

    // A rule on ANOTHER bus, so one row has a real rule of the wrong bus to name.
    let (status, body) = events(&router, "CreateEventBus", &json!({ "Name": "other-bus" })).await;
    assert_eq!(status, 200, "CreateEventBus answered {status} {body}");
    let (status, body) = events(
        &router,
        "PutRule",
        &json!({
            "Name": "elsewhere",
            "EventBusName": "other-bus",
            "EventPattern": json!({ "source": ["com.demo.orders"] }).to_string(),
        }),
    )
    .await;
    assert_eq!(status, 200, "PutRule answered {status} {body}");
    let foreign_rule_arn = body["RuleArn"].as_str().unwrap_or_default().to_string();

    // (case, the filter, the error code, the sentence)
    let rows: Vec<(&str, String, &str, String)> = vec![
        (
            "a rule nobody put on the destination bus",
            format!(
                "arn:aws:events:{REGION}:{account}:rule/{}/nobody-put-this",
                scenario.bus_name
            ),
            "ResourceNotFoundException",
            state::no_such_rule(&scenario.bus_name, "nobody-put-this"),
        ),
        (
            "a rule ARN carrying no bus segment, which names the default bus",
            format!("arn:aws:events:{REGION}:{account}:rule/nobody-put-this"),
            "ResourceNotFoundException",
            state::no_such_rule(state::DEFAULT_EVENT_BUS_NAME, "nobody-put-this"),
        ),
        (
            "a rule on a bus that does not exist",
            format!("arn:aws:events:{REGION}:{account}:rule/no-such-bus/nobody-put-this"),
            "ResourceNotFoundException",
            state::no_such_rule("no-such-bus", "nobody-put-this"),
        ),
        (
            "a rule that exists on another bus of this account",
            foreign_rule_arn,
            "ValidationException",
            "Parameter Destination.FilterArns is not valid. Reason: Rule must be on the \
             destination event bus."
                .to_string(),
        ),
    ];

    for (case, filter, code, expected) in &rows {
        let name = "missing-filter-rule";
        let (status, body) =
            start_replay(&router, &scenario, name, std::slice::from_ref(filter)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {body}"
        );
        assert_eq!(
            &error_code(&body),
            code,
            "case {case:?}: expected a {code}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            expected,
            "case {case:?}: expected the message {expected:?}, got {body}"
        );
        let (status, body) = describe_replay(&router, name).await;
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: a refused StartReplay left a replay behind: {status} {body}"
        );
    }
}

/// RULE: a `Destination.Arn` naming an event bus this account holds no bus for is
/// answered as the MISSING BUS it is; the constraint on WHICH bus a replay may go
/// to is asked of a bus that exists.
///
/// The rows span the two outcomes: a bus name nothing holds, and a bus that
/// exists but is not the one the archive's events were captured from.
#[tokio::test]
async fn a_destination_bus_that_does_not_exist_is_the_missing_bus_it_is() {
    let router = emulator();
    let scenario = scenario(&router).await;
    let account = engine::emulator_account_id();
    let (status, body) = events(&router, "CreateEventBus", &json!({ "Name": "bystander-bus" })).await;
    assert_eq!(status, 200, "CreateEventBus answered {status} {body}");
    let bystander_arn = body["EventBusArn"].as_str().unwrap_or_default().to_string();

    // (case, the Destination.Arn, the error code, the sentence)
    let rows: [(&str, String, &str, String); 2] = [
        (
            "a bus this account holds no bus for",
            format!("arn:aws:events:{REGION}:{account}:event-bus/no-such-bus"),
            "ResourceNotFoundException",
            state::no_such_event_bus("no-such-bus"),
        ),
        (
            "a bus that exists but is not the archive's source",
            bystander_arn,
            "ValidationException",
            "Parameter Destination.Arn is not valid. Reason: Cross event bus replay is not \
             permitted."
                .to_string(),
        ),
    ];

    let now = ::aws_smithy_types::DateTime::from(::std::time::SystemTime::now()).secs();
    for (case, destination, code, expected) in &rows {
        let (status, body) = events(
            &router,
            "StartReplay",
            &json!({
                "ReplayName": "destination-bus",
                "EventSourceArn": scenario.archive_arn,
                "EventStartTime": now - 600,
                "EventEndTime": now + 600,
                "Destination": { "Arn": destination },
            }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {body}"
        );
        assert_eq!(
            &error_code(&body),
            code,
            "case {case:?}: expected a {code}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            expected,
            "case {case:?}: expected the message {expected:?}, got {body}"
        );
    }
}

/// RULE: the `ManagedBy` of a rule this service provisioned names this service in
/// the environment the call arrived in — a principal under the zone this emulator
/// may announce a name of its own in — and never a host Amazon Web Services
/// publishes its own endpoints at.
///
/// The rows span the addresses a call reaches the emulator at: its own loopback
/// endpoint, and the service's AWS endpoint host (a caller that resolves AWS's
/// own names, which names no address of this process).
#[tokio::test]
async fn the_rule_serving_an_archive_reports_an_owner_of_this_environment() {
    // (case, the host the calls address, whether that host is one of this
    // emulator's own)
    let rows: [(&str, String, bool); 3] = [
        ("the loopback name", "localhost:9297".to_string(), true),
        ("a loopback literal", "127.0.0.1:9297".to_string(), true),
        ("the service's AWS endpoint host", aws_endpoint_host(), false),
    ];

    for (case, host, own_address) in rows {
        let router = emulator();
        let (status, body) =
            events_at(&router, &host, "CreateEventBus", &json!({ "Name": "owned-bus" })).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateEventBus answered {status} {body}"
        );
        let bus_arn = body["EventBusArn"].as_str().unwrap_or_default().to_string();
        let archive = "owned-archive";
        let (status, body) = events_at(
            &router,
            &host,
            "CreateArchive",
            &json!({ "ArchiveName": archive, "EventSourceArn": bus_arn }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateArchive answered {status} {body}"
        );

        let (status, body) = events_at(
            &router,
            &host,
            "DescribeRule",
            &json!({ "Name": state::archive_rule_name(archive), "EventBusName": "owned-bus" }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeRule answered {status} {body}"
        );
        let managed_by = body["ManagedBy"].as_str().unwrap_or_default().to_string();
        // `ManagedBy` is `@length 1..128`
        // (`smithy_query(query="shape", shape="ManagedBy")`).
        let length = managed_by.chars().count();
        assert!(
            (1..=128).contains(&length),
            "case {case:?}: ManagedBy is outside the modelled length, got {managed_by:?}"
        );
        assert!(
            managed_by.starts_with(&format!("{}.", state::ARN_NAMESPACE)),
            "case {case:?}: ManagedBy names another service, got {managed_by:?}"
        );
        assert!(
            !service_common::data_plane_addressing::addresses_an_aws_endpoint(&managed_by),
            "case {case:?}: ManagedBy names a host Amazon Web Services publishes, \
             got {managed_by:?}"
        );
        if own_address {
            assert!(
                service_common::data_plane_addressing::names_the_loopback_interface(&managed_by),
                "case {case:?}: ManagedBy names no address of this emulator, got {managed_by:?}"
            );
        }
    }
}
