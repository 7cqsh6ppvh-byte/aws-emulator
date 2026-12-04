// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the two SELECTIONS a discovery read is made with: the data source a
//! `GetLogFields` names, and the log group an identifier names when that identifier is an ARN.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a
//! response that is not computed from the shared store cannot pass.
//!
//! The two rules under test:
//!
//! * a data source is named by BOTH of `GetLogFields`' required parameters together, so a pair
//!   in which either names nothing selects no data source and is refused for the parameters,
//!   while a pair naming a categorization — one AWS publishes or one nothing has ingested for
//!   — is answered with a field schema;
//! * a log group is a resource of ONE Region and an endpoint serves that Region alone, so a
//!   `logGroupIdentifier` given as an ARN whose Region field names another Region is refused
//!   rather than read as a local group of the same name — on every operation that takes the
//!   name-or-ARN selector pair.
//!
//! The tables span what each rule generalises over: which half of the pair names nothing and
//! how (empty, blank), which operation the identifier arrives on, and which Region the ARN
//! names.

use serde_json::{json, Value};

use crate::harness::{batch, now_ms, Logs, REGION};

/// The error code both refusals carry on the data-source surface: a parameter of the request
/// is specified incorrectly.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The whole sentence `GetLogFields` refuses a selection it cannot read with: fixed text,
/// carrying neither parameter nor the value either held. Stated here independently of the
/// crate under test.
const INVALID_DATA_SOURCE: &str = "Invalid data source parameters";

/// The error code a cross-member check on the log-group selectors carries: the service's
/// refusal of a request it cannot perform, which is the shape the selector pair's other
/// refusals carry too.
const VALIDATION: &str = "ValidationException";

/// The Regions an out-of-region ARN names, spanning three partitions' naming shapes — none of
/// them the Region the harness signs for ([`REGION`]).
const OTHER_REGIONS: [&str; 3] = ["us-west-2", "ap-southeast-1", "eu-central-1"];

/// The sentence a cross-region log-group ARN is refused with, naming the Region the request is
/// served in. Stated here independently of the crate under test.
fn cross_region_message(region: &str) -> String {
    format!(
        "Invalid LogGroup ARN. Cross-region requests are not supported. Region must be: {region}"
    )
}

/// RULE: a `GetLogFields` whose data-source pair has a half naming nothing selects no data
/// source and is refused for the parameters.
#[tokio::test]
async fn a_data_source_selection_naming_nothing_is_refused() {
    let logs = Logs::new();
    // (case, dataSourceName, dataSourceType): each half named by nothing, in each way a
    // parameter can hold no name, and both halves at once.
    let cases: Vec<(&str, &str, &str)> = vec![
        ("an empty name", "", "flow"),
        ("a blank name", "   ", "flow"),
        ("a name of one tab", "\t", "connection"),
        ("an empty type", "amazon_vpc", ""),
        ("a blank type", "aws_alb", " "),
        ("a type of one newline", "aws_alb", "\n"),
        ("neither half named", "", ""),
        ("neither half named, both blank", " ", "\t"),
    ];

    for (case, name, data_source_type) in cases {
        let request = json!({"dataSourceName": name, "dataSourceType": data_source_type});
        let (code, message) = logs.refusal("GetLogFields", &request).await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case}: expected {INVALID_PARAMETER}, got {code} ({message})"
        );
        assert_eq!(
            message, INVALID_DATA_SOURCE,
            "case {case}: expected {INVALID_DATA_SOURCE:?}, got {message:?}"
        );
    }
}

/// RULE: a pair that DOES name a data source is answered with a field schema, whether AWS
/// publishes that data source or nothing has ingested for it — the refusal above is about a
/// selection the service cannot read, not about a categorization it holds no logs for.
#[tokio::test]
async fn a_data_source_selection_that_names_one_is_answered() {
    let logs = Logs::new();
    // The two kinds of name: one in the namespace AWS publishes its own data sources under
    // (`S3TablesIntegration$datasourceName`, e.g. `aws_alb`, and `GroupingIdentifier`'s own
    // example `amazon_vpc`), and one of a caller's own.
    let cases: Vec<(&str, &str, &str)> = vec![
        ("an AWS data source", "aws_alb", "access"),
        ("another AWS data source", "amazon_vpc", "flow"),
        ("a caller's own data source", "my_app_logs", "json"),
        ("a name nothing has ingested for", "nothing-here", "unknown"),
    ];

    for (case, name, data_source_type) in cases {
        let answer = logs
            .ok(
                "GetLogFields",
                &json!({"dataSourceName": name, "dataSourceType": data_source_type}),
            )
            .await;
        let fields = answer
            .get("logFields")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("case {case}: a served read reports logFields, got {answer}"));
        assert!(
            !fields.is_empty(),
            "case {case}: every data source carries the generated fields, got {answer}"
        );
    }
}

/// Create a log group with one stream holding one event, so every reader under test has
/// something to answer, and return both ARN forms the group carries.
///
/// The event is stamped a minute ago: inside the ingestion window every put is admitted
/// against, and inside the fifteen-minute window a field discovery that names no `time`
/// searches.
async fn group_with_event(logs: &Logs, group: &str, stream: &str) -> (String, String) {
    logs.ok("CreateLogGroup", &json!({"logGroupName": group}))
        .await;
    logs.ok(
        "CreateLogStream",
        &json!({"logGroupName": group, "logStreamName": stream}),
    )
    .await;
    logs.ok(
        "PutLogEvents",
        &json!({
            "logGroupName": group,
            "logStreamName": stream,
            "logEvents": batch(&[(now_ms() - 60 * 1_000, "{\"level\":\"INFO\"}")]),
        }),
    )
    .await;
    logs.group_arns(group).await
}

/// The operations that take the `logGroupName` / `logGroupIdentifier` selector pair, each with
/// the members it needs besides the selector. Source: the model — `DescribeLogStreams`,
/// `FilterLogEvents`, `GetLogEvents` and `GetLogGroupFields` each bind both selectors.
fn identifier_operations(stream: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("DescribeLogStreams", json!({})),
        ("FilterLogEvents", json!({})),
        ("GetLogEvents", json!({"logStreamName": stream})),
        ("GetLogGroupFields", json!({})),
    ]
}

/// RULE: a `logGroupIdentifier` given as a log-group ARN of another Region names no log group
/// this endpoint can reach, so every operation taking that selector refuses it and names the
/// Region the request had to carry.
#[tokio::test]
async fn a_cross_region_log_group_arn_is_refused() {
    let logs = Logs::new();
    let group = "/identifier/cross-region";
    let stream = "events";
    group_with_event(&logs, group, stream).await;

    for region in OTHER_REGIONS {
        // The ARN form the member admits: `logGroupIdentifier` carries
        // `@pattern("^[\w#+=/:,.@-]*$")`, so the version ending in the `:*` that covers a
        // group's streams is refused at the boundary and never reaches this rule.
        let away = engine::emulator_arn("logs", region, &format!("log-group:{group}"));
        for (operation, extra) in identifier_operations(stream) {
            let mut request = extra;
            request["logGroupIdentifier"] = json!(away);
            let case = format!("{operation} with an ARN in {region}");
            let (code, message) = logs.refusal(operation, &request).await;
            assert_eq!(
                code, VALIDATION,
                "case {case}: expected {VALIDATION}, got {code} ({message})"
            );
            assert_eq!(
                message,
                cross_region_message(REGION),
                "case {case}: expected {:?}, got {message:?}",
                cross_region_message(REGION)
            );
        }
    }
}

/// RULE: the same identifier IN the serving Region is served — as the ARN form the member
/// admits and as a plain name — so the refusal above is about the Region the ARN names and
/// nothing else.
#[tokio::test]
async fn an_identifier_in_the_serving_region_is_served() {
    let logs = Logs::new();
    let group = "/identifier/local";
    let stream = "events";
    let (_wildcard_arn, plain_arn) = group_with_event(&logs, group, stream).await;

    for identifier in [group.to_string(), plain_arn] {
        for (operation, extra) in identifier_operations(stream) {
            let mut request = extra;
            request["logGroupIdentifier"] = json!(identifier);
            let answer = logs.ok(operation, &request).await;
            let case = format!("{operation} with {identifier}");
            // Each reader reports its own collection, and every one of them is about the group
            // the identifier named — which holds one stream and one event.
            let member = match operation {
                "DescribeLogStreams" => "logStreams",
                "FilterLogEvents" | "GetLogEvents" => "events",
                _ => "logGroupFields",
            };
            let reported = answer
                .get(member)
                .and_then(Value::as_array)
                .unwrap_or_else(|| panic!("case {case}: expected {member}, got {answer}"));
            assert!(
                !reported.is_empty(),
                "case {case}: the identifier names the group that holds the event, got {answer}"
            );
        }
    }
}

/// RULE: a log-group ARN of the serving Region whose NAME no group carries is still not a
/// cross-region refusal — the Region check is about the ARN's Region field alone, and an ARN
/// that names no Region at all names none to compare.
#[tokio::test]
async fn a_local_arn_naming_no_group_is_not_a_region_refusal() {
    let logs = Logs::new();
    let local = engine::emulator_arn("logs", REGION, "log-group:/identifier/absent");
    // The same ARN with an EMPTY Region field: it names no Region, so there is nothing for the
    // Region check to refuse and the identifier resolves by its name segment like any other.
    let region_less = local.replacen(&format!(":{REGION}:"), "::", 1);
    assert!(
        region_less.contains("logs::"),
        "case an ARN naming no Region: the case's own ARN carries an empty Region field, got \
         {region_less}"
    );

    // `GetLogGroupFields` answers an empty field list for a name no group carries, so what each
    // case shows is that the ARN was read as a local identifier rather than refused.
    for identifier in [local, region_less] {
        let answer = logs
            .ok(
                "GetLogGroupFields",
                &json!({"logGroupIdentifier": identifier}),
            )
            .await;
        assert_eq!(
            answer.get("logGroupFields").and_then(Value::as_array),
            Some(&Vec::new()),
            "case {identifier}: expected an empty field list, got {answer}"
        );
    }
}
