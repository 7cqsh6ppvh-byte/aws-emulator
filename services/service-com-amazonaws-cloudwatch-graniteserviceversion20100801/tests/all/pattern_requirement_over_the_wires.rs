// SPDX-License-Identifier: CC0-1.0

//! The EXPRESSION a `@pattern` refusal of this service quotes, read off the model and asserted
//! on each of the two text wires a client reaches this service on.
//!
//! The rule under test: **a refusal of a value against a modelled `@pattern` quotes the
//! expression the WHOLE value must satisfy — each end decided on its own, an end the model
//! ANCHORS carrying its `^` / `$` away with it and an end it leaves OPEN spelled with the
//! unconstrained run that end admits — with NOTHING added around what the anchors enclosed, not
//! even a group; and it quotes the same expression whichever protocol carried the call, because
//! the requirement belongs to the member's SHAPE rather than to a wire.** A client that lifts
//! the expression out of the message and re-validates locally has to get the expression the
//! service publishes, so an extra enclosing group — one that makes the quoted regex a different
//! expression from the modelled one — is as wrong as leaving the anchors on.
//!
//! The rows differ along what the rule generalises over: WHICH ends the model anchors and what
//! the enclosed expression does (a statistic, anchored at both ends around a top-level
//! alternation; a metric namespace, anchored at its opening end alone; a dataset identifier,
//! anchored at both ends and not alternating), the member and the operation that carried the
//! value, and the value itself — which the clause echoes, so each row states its own. Each row
//! is then asserted on BOTH text wires: the `awsQuery` form wire, where the class is named by its
//! legacy query code, and the `awsJson1_0` wire, where the same refusal names the class's shape.
//!
//! The declared expression is read off the operation's own INPUT SCHEMA rather than written out
//! here, so what the rows compare against is the model's text; the rendering under test is then
//! the one thing this suite spells out ([`whole_value_expression`]).
//!
//! The second test is the other half: the same operation, on the same form wire, with a value
//! the expression DOES admit is served and the model it created is read back.

use serde_json::{json, Value};

use aws_smithy_schema::Schema;
use aws_smithy_schema_server::constraints::PatternTrait;
use service_com_amazonaws_cloudwatch_graniteserviceversion20100801::ops::types::{
    DESCRIBE_ALARMS_FOR_METRIC_INPUT_SCHEMA, GET_DATASET_INPUT_SCHEMA,
    PUT_ANOMALY_DETECTOR_INPUT_SCHEMA,
};

use crate::harness::{build_router, call, element, error_code, error_message, ok, query_call};

/// The media type an `awsQuery` client of this service sends its form body under.
const FORM: &str = "application/x-www-form-urlencoded";

/// The clause a constraint refusal states a `@pattern` requirement in, as the framework words
/// it.
///
/// `pub(crate)` because the suite that drives the same requirement over the `rpcv2Cbor` wire
/// states the clause too, and one spelling of it serves both.
pub(crate) const PATTERN_CLAUSE: &str = "Member must satisfy regular expression pattern: ";

/// The error class a request-validation refusal names on each wire: the SHAPE name in a JSON
/// body, and the legacy query code in the `<Code>` of the form wire's envelope.
const VALIDATION_SHAPE: &str = "ValidationException";
const VALIDATION_QUERY_CODE: &str = "ValidationError";

/// The fault side the query envelope reports for a refusal the caller caused.
const SENDER_FAULT: &str = "Sender";

/// The namespace the anomaly-detector rows of this suite work in.
const NAMESPACE: &str = "MyApp/PatternOverTheWires";

/// The expression a refusal quotes for the declared pattern `declared`: the expression the WHOLE
/// value must satisfy, with each end decided on its own and nothing added around what the
/// anchors enclosed ([the module docs](self)).
///
/// A `$` the model ESCAPED is a literal dollar rather than an anchor, so it is not an end this
/// drops — the same reading the service's own rendering takes.
pub(crate) fn whole_value_expression(declared: &str) -> String {
    let (body, anchored_at_start) = match declared.strip_prefix('^') {
        Some(rest) => (rest, true),
        None => (declared, false),
    };
    let (body, anchored_at_end) = match body.strip_suffix('$') {
        Some(inner) if !ends_with_escape(inner) => (inner, true),
        _ => (body, false),
    };
    let open = |anchored: bool| if anchored { "" } else { ".*" };
    format!("{}{body}{}", open(anchored_at_start), open(anchored_at_end))
}

/// Whether `text` ends with a backslash that escapes whatever followed it: an ODD run of them,
/// since each pair is itself an escaped backslash.
fn ends_with_escape(text: &str) -> bool {
    text.chars().rev().take_while(|carried| *carried == '\\').count() % 2 == 1
}

/// The `@pattern` the member `member` of the input shape `input` declares, as the model declares
/// it — the constraint trait the codegen captured onto that member's schema.
///
/// `pub(crate)` for the same reason as [`PATTERN_CLAUSE`]: the suite that drives this
/// requirement over the `rpcv2Cbor` wire reads the expression off the model too.
pub(crate) fn declared_pattern(input: &Schema, member: &str) -> &'static str {
    let member_schema = input
        .members()
        .iter()
        .copied()
        .find(|declared| declared.member_name() == Some(member))
        .unwrap_or_else(|| panic!("the input shape must declare the member {member:?}"));
    let traits = member_schema
        .traits()
        .unwrap_or_else(|| panic!("the member {member:?} must carry its constraint traits"));
    traits
        .get(&PatternTrait::TRAIT_ID)
        .and_then(|carried| carried.as_any().downcast_ref::<PatternTrait>())
        .map(|pattern| pattern.regex)
        .unwrap_or_else(|| panic!("the member {member:?} must declare a @pattern"))
}

/// The text of the first `<tag>` element of an `awsQuery` answer, with the XML entities its
/// renderer escaped written back by the maintained XML coder: a clause quotes the value it
/// refused in apostrophes, which that envelope carries escaped.
fn xml_element(body: &str, tag: &str) -> String {
    let raw = element(body, tag);
    quick_xml::escape::unescape(&raw)
        .unwrap_or_else(|error| panic!("the <{tag}> element must decode ({error}): {body}"))
        .into_owned()
}

/// One refused row: the call on each wire, the member the clause names, the value it echoes and
/// the shape-declared expression the requirement is rendered from.
struct Row {
    /// What this row varies, named in every assertion it makes.
    case: &'static str,
    /// The operation the request is sent to, which is also the form wire's `Action`.
    operation: &'static str,
    /// The form fields an `awsQuery` client sends after `Action` and `Version`.
    fields: Vec<(&'static str, &'static str)>,
    /// The same request as an `awsJson1_0` client sends it.
    json: Value,
    /// The member path the clause names, as the validating walk spells one.
    member: &'static str,
    /// The value the clause echoes.
    submitted: &'static str,
    /// The `@pattern` the member's shape declares, read off the operation's input schema.
    declared: &'static str,
}

/// The rows: one per shape of expression the rule has to decide the ends of.
fn rows() -> Vec<Row> {
    vec![
        Row {
            // The recorded case: both ends anchored around a top-level alternation, which the
            // rule leaves exactly as the model wrote it.
            case: "a statistic no branch of the expression admits",
            operation: "PutAnomalyDetector",
            fields: vec![
                ("Namespace", NAMESPACE),
                ("MetricName", "Latency"),
                ("Stat", "NotARealStatistic"),
            ],
            json: json!({
                "Namespace": NAMESPACE,
                "MetricName": "Latency",
                "Stat": "NotARealStatistic",
            }),
            member: "stat",
            submitted: "NotARealStatistic",
            declared: declared_pattern(PUT_ANOMALY_DETECTOR_INPUT_SCHEMA, "Stat"),
        },
        Row {
            case: "a metric namespace opening with the one character its class forbids",
            operation: "DescribeAlarmsForMetric",
            fields: vec![("Namespace", ":Svc/Api"), ("MetricName", "Requests")],
            json: json!({"Namespace": ":Svc/Api", "MetricName": "Requests"}),
            member: "namespace",
            submitted: ":Svc/Api",
            declared: declared_pattern(DESCRIBE_ALARMS_FOR_METRIC_INPUT_SCHEMA, "Namespace"),
        },
        Row {
            case: "a dataset identifier that is a bare name",
            operation: "GetDataset",
            fields: vec![("DatasetIdentifier", "my-dataset")],
            json: json!({"DatasetIdentifier": "my-dataset"}),
            member: "datasetIdentifier",
            submitted: "my-dataset",
            declared: declared_pattern(GET_DATASET_INPUT_SCHEMA, "DatasetIdentifier"),
        },
    ]
}

/// The whole sentence a refusal of `submitted` at `member` states for the declared pattern
/// `declared`: the framework's envelope and clause, with this service's rendering of the
/// expression in it.
fn expected_message(submitted: &str, member: &str, declared: &str) -> String {
    format!(
        "1 validation error detected: Value '{submitted}' at '{member}' failed to satisfy \
         constraint: {PATTERN_CLAUSE}{}",
        whole_value_expression(declared)
    )
}

/// Every assertion about the expression a clause QUOTED, stated apart from the sentence as a
/// whole because the rendering is the point of this suite: the quoted expression carries no
/// anchor of the model's and nothing the model did not write around it.
fn assert_quoted_as_published(case: &str, wire: &str, stated: &str, declared: &str) {
    for quoted in stated.split(PATTERN_CLAUSE).skip(1) {
        assert!(
            !quoted.starts_with('^') && !quoted.ends_with('$'),
            "case {case:?} on the {wire} wire: the quoted expression must carry no anchor of the \
             model's, got {quoted:?}"
        );
        let enclosed = declared.trim_start_matches('^').trim_end_matches('$');
        assert!(
            quoted.contains(enclosed),
            "case {case:?} on the {wire} wire: the quoted expression must hold what the model's \
             anchors enclosed ({enclosed:?}), got {quoted:?}"
        );
        assert_eq!(
            quoted,
            whole_value_expression(declared),
            "case {case:?} on the {wire} wire: the quoted expression must add nothing around \
             what the anchors enclosed"
        );
    }
}

#[tokio::test]
async fn a_pattern_refusal_quotes_one_expression_on_every_wire() {
    let router = build_router();
    for Row {
        case,
        operation,
        fields,
        json,
        member,
        submitted,
        declared,
    } in rows()
    {
        let expected = expected_message(submitted, member, declared);

        // The form wire: the class is named by its legacy query code in the envelope's own
        // element, and the sentence is the one the shape's requirement states.
        let (status, media_type, body) = query_call(&router, FORM, &[], operation, &fields).await;
        assert_eq!(
            (status, media_type.as_str()),
            (400, "text/xml"),
            "case {case:?}: expected HTTP 400 in the query envelope, got {status} with {body}"
        );
        assert_eq!(
            (
                xml_element(&body, "Type").as_str(),
                xml_element(&body, "Code").as_str()
            ),
            (SENDER_FAULT, VALIDATION_QUERY_CODE),
            "case {case:?}: expected a {SENDER_FAULT} fault of class {VALIDATION_QUERY_CODE}, \
             got {body}"
        );
        let stated = xml_element(&body, "Message");
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the form wire's refusal to read {expected:?}, got {stated:?}"
        );
        assert_quoted_as_published(case, "query", &stated, declared);

        // The JSON wire: the same refusal, the class under its SHAPE name, the same sentence.
        let (status, answered) = call(&router, operation, &json).await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, VALIDATION_SHAPE),
            "case {case:?}: expected HTTP 400 {VALIDATION_SHAPE}, got {status} with {answered}"
        );
        let stated = error_message(&answered);
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the JSON wire's refusal to read {expected:?}, got {stated:?}"
        );
        assert_quoted_as_published(case, "JSON", &stated, declared);
    }
}

#[tokio::test]
async fn a_statistic_the_expression_admits_is_served_on_the_form_wire_and_read_back() {
    // The other half: the refusals above differ from these calls in the one value the expression
    // judges, so each admitted form of statistic is stored by the same operation on the same
    // wire and reported by the read.
    let router = build_router();
    // One value per branch of the expression this suite's first row quotes: a named statistic, a
    // percentile, the interquartile mean, and a trimmed mean over a percentile range.
    let admitted = [
        ("a named statistic", "Average"),
        ("a percentile", "p99"),
        ("the interquartile mean", "IQM"),
        ("a trimmed mean over a percentile range", "TM(25%:75%)"),
    ];
    for (case, stat) in admitted {
        let metric_name = format!("FormWire-{stat}");
        let (status, media_type, body) = query_call(
            &router,
            FORM,
            &[],
            "PutAnomalyDetector",
            &[
                ("Namespace", NAMESPACE),
                ("MetricName", &metric_name),
                ("Stat", stat),
            ],
        )
        .await;
        assert_eq!(
            (status, media_type.as_str()),
            (200, "text/xml"),
            "case {case:?}: expected the form call to be served, got {status} with {body}"
        );

        let described = ok(
            &router,
            "DescribeAnomalyDetectors",
            &json!({"Namespace": NAMESPACE, "MetricName": metric_name}),
        )
        .await;
        let stats: Vec<&str> = described
            .get("AnomalyDetectors")
            .and_then(Value::as_array)
            .map(|detectors| {
                detectors
                    .iter()
                    .filter_map(|detector| {
                        detector
                            .pointer("/SingleMetricAnomalyDetector/Stat")
                            .and_then(Value::as_str)
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            stats,
            vec![stat],
            "case {case:?}: expected the read to report the statistic the form call named, got \
             {described}"
        );
    }
}
