// SPDX-License-Identifier: CC0-1.0

//! The EXPRESSION a `@pattern` refusal of this service quotes, and — where that expression is
//! not the model snapshot's — the values the member it is about admits.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a response
//! that is not computed from the shared store cannot pass.
//!
//! RULE: a refusal that states a `@pattern` states the expression AWS's own request validator
//! holds for the shape the refused member targets — the model's trait string without the
//! anchors that validator does not state, and, for a shape whose live expression is not the
//! snapshot's at all, that live expression — and the expression a refusal STATES is the
//! expression the service ENFORCES, so a value the stated expression allows is served and any
//! other is refused with it.
//!
//! The rows below span what the rule generalises over: which shape and which expression, which
//! operation and member carries it (a scalar member, a member of a structure nested in a list),
//! whether the published form drops both anchors or only the trailing one, whether the live
//! expression is the snapshot's class or another one, which character puts a value outside the
//! class, and both directions of the admitting half.

use serde_json::{json, Value};

use crate::harness::{Logs, REGION};

/// The refusal error of an operation that declares `InvalidParameterException`, which is all
/// but the newer families. Source: the crate root's `OPERATIONS.md`, each operation's error
/// set.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The refusal error of the delivery family, which declares `ValidationException` and no
/// `InvalidParameterException`.
const VALIDATION: &str = "ValidationException";

/// The expression AWS states for `ImportId`: the model's `^[\-a-zA-Z0-9]+$` without the
/// anchors its validator does not state.
const IMPORT_ID_PATTERN: &str = r"[\-a-zA-Z0-9]+";

/// The expression AWS states for `ResourceIdentifier`: the class this crate declares for the
/// shape (`smithy-model/LOCAL-ADDITIONS.md`), which admits `#`, without those anchors.
const RESOURCE_IDENTIFIER_PATTERN: &str = r"[\w#+=/:,.@\-\*]*";

/// The expression AWS states for `QueryParameterName`: the one shape of this service whose
/// stated form keeps the trait's LEADING anchor and drops only the trailing one.
const QUERY_PARAMETER_NAME_PATTERN: &str = r"^[a-zA-Z_][a-zA-Z0-9_]*";

/// The expression AWS states for `DestinationName`, which is not the snapshot's `^[^:*]*$`:
/// the live class also requires at least one character that is not whitespace.
const DESTINATION_NAME_PATTERN: &str = r"(?!\s*$)[^:*]+";

/// The expression AWS states for `MetricName`: the model's `^[^:*$]*$` without its anchors.
const METRIC_NAME_PATTERN: &str = r"[^:*$]*";

/// The expression AWS states for `MetricNamespace`, which the snapshot declares the same
/// `^[^:*$]*$` on as `MetricName`: the live class bounds only the FIRST character.
const METRIC_NAMESPACE_PATTERN: &str = r"[^:].*";

/// The expression AWS states for `DeliveryId`, a shape it publishes no other form for: the
/// model's trait string exactly as it is spelled, anchors included.
const DELIVERY_ID_PATTERN: &str = r"^[0-9A-Za-z]+$";

/// The log group the metric-filter rows put filters on.
const GROUP: &str = "/published/patterns";

/// The whole message one refused member is stated in.
fn one_violation(member: &str, requirement: &str) -> String {
    format!(
        "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
         {requirement}"
    )
}

/// The requirement a value outside `expression` states.
fn pattern_requirement(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// A `PutMetricFilter` body naming one transformation, every other member of it inside its own
/// constraints so the transformation is the only thing that can be refused.
fn put_filter(filter: &str, transformation: Value) -> Value {
    json!({
        "logGroupName": GROUP,
        "filterName": filter,
        "filterPattern": "ERROR",
        "metricTransformations": [transformation],
    })
}

/// One metric transformation naming `name` in `namespace`.
fn transformation(name: &str, namespace: &str) -> Value {
    json!({"metricName": name, "metricNamespace": namespace, "metricValue": "1"})
}

/// A refusal that quotes a `@pattern` quotes the expression AWS states for the shape the
/// refused member targets, whichever operation and member carried the value.
#[tokio::test]
async fn a_pattern_refusal_quotes_the_expression_aws_states() {
    let logs = Logs::new();
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;

    // (case, operation, body, the member refused, the code, the expression stated)
    let rows: Vec<(&str, &str, Value, &str, &str, &str)> = vec![
        (
            "an import id with an underscore",
            "CancelImportTask",
            json!({"importId": "import_1"}),
            "importId",
            INVALID_PARAMETER,
            IMPORT_ID_PATTERN,
        ),
        (
            "the same shape under another operation's required member",
            "DescribeImportTaskBatches",
            json!({"importId": "import_1"}),
            "importId",
            INVALID_PARAMETER,
            IMPORT_ID_PATTERN,
        ),
        (
            "the same shape under an optional filter",
            "DescribeImportTasks",
            json!({"importId": "import id"}),
            "importId",
            INVALID_PARAMETER,
            IMPORT_ID_PATTERN,
        ),
        (
            "a resource identifier with a bang",
            "AssociateKmsKey",
            json!({
                "kmsKeyId": engine::emulator_arn("kms", REGION, "key/1234abcd-12ab-34cd-56ef-1234567890ab"),
                "resourceIdentifier": "arn:aws:logs:eu-west-2:000000000000:log-group:bang!",
            }),
            "resourceIdentifier",
            INVALID_PARAMETER,
            RESOURCE_IDENTIFIER_PATTERN,
        ),
        (
            "the same shape under the disassociate",
            "DisassociateKmsKey",
            json!({"resourceIdentifier": "arn:aws:logs:eu-west-2:000000000000:log-group:bang!"}),
            "resourceIdentifier",
            INVALID_PARAMETER,
            RESOURCE_IDENTIFIER_PATTERN,
        ),
        (
            "a query parameter name opening with a digit, inside a list of structures",
            "PutQueryDefinition",
            json!({
                "name": "published-pattern-query",
                "queryString": "fields @message",
                "parameters": [{"name": "1st", "value": "x"}],
            }),
            "parameters.1.member.name",
            INVALID_PARAMETER,
            QUERY_PARAMETER_NAME_PATTERN,
        ),
        (
            "a destination name with a colon",
            "DeleteDestination",
            json!({"destinationName": "dest:1"}),
            "destinationName",
            INVALID_PARAMETER,
            DESTINATION_NAME_PATTERN,
        ),
        (
            "a destination name of whitespace alone, which the snapshot's class admits",
            "PutDestinationPolicy",
            json!({"destinationName": " \t ", "accessPolicy": "{}"}),
            "destinationName",
            INVALID_PARAMETER,
            DESTINATION_NAME_PATTERN,
        ),
        (
            "a metric name with a dollar sign",
            "PutMetricFilter",
            put_filter("published-metric-name", transformation("Err$", "Custom/App")),
            "metricTransformations.1.member.metricName",
            INVALID_PARAMETER,
            METRIC_NAME_PATTERN,
        ),
        (
            "a metric namespace opening with a colon, the shape that shares that expression",
            "PutMetricFilter",
            put_filter("published-namespace", transformation("Errors", ":Custom/App")),
            "metricTransformations.1.member.metricNamespace",
            INVALID_PARAMETER,
            METRIC_NAMESPACE_PATTERN,
        ),
        (
            "an empty metric namespace, which the snapshot's length minimum admits",
            "PutMetricFilter",
            put_filter("published-empty-namespace", transformation("Errors", "")),
            "metricTransformations.1.member.metricNamespace",
            INVALID_PARAMETER,
            METRIC_NAMESPACE_PATTERN,
        ),
        (
            "the same shape under the metric-filter read's own filter",
            "DescribeMetricFilters",
            json!({"metricName": "Errors", "metricNamespace": ":Custom/App"}),
            "metricNamespace",
            INVALID_PARAMETER,
            METRIC_NAMESPACE_PATTERN,
        ),
        (
            "a shape AWS states no other form for keeps the model's anchors",
            "GetDelivery",
            json!({"id": "delivery-1"}),
            "id",
            VALIDATION,
            DELIVERY_ID_PATTERN,
        ),
    ];

    for (case, operation, body, member, expected_code, expression) in rows {
        let expected = one_violation(member, &pattern_requirement(expression));
        let (code, message) = logs.refusal(operation, &body).await;
        assert_eq!(
            code, expected_code,
            "case {case:?}: expected {expected_code:?}, got {code:?} {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }
}

/// The expression a refusal STATES for a metric namespace is the expression the put ENFORCES:
/// every namespace the live class allows is stored and read back, and every namespace outside
/// it is refused with that expression and stores nothing.
#[tokio::test]
async fn the_metric_namespace_class_a_refusal_states_is_the_class_a_put_accepts() {
    let logs = Logs::new();
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;

    // Namespaces the live class admits and the snapshot's `^[^:*$]*$` does not: the reserved
    // characters anywhere but the first position, which AWS stores.
    let admitted = [
        "Custom/App",
        "Custom:App",
        "Custom$App",
        "Custom*App",
        "a:b$c*d",
        "*leading-star",
        "$leading-dollar",
    ];
    for (index, namespace) in admitted.iter().enumerate() {
        let filter = format!("admitted-namespace-{index}");
        logs.ok(
            "PutMetricFilter",
            &put_filter(&filter, transformation("Errors", namespace)),
        )
        .await;
        let stored = stored_namespaces(&logs, &filter).await;
        assert_eq!(
            stored,
            vec![(*namespace).to_string()],
            "case {namespace:?}: the stored filter reports the namespace it was put with, got \
             {stored:?}"
        );
    }

    // Namespaces the live class refuses and the snapshot's admits: one opening with a colon,
    // and the empty one.
    let expected = one_violation(
        "metricTransformations.1.member.metricNamespace",
        &pattern_requirement(METRIC_NAMESPACE_PATTERN),
    );
    for namespace in [":Custom/App", ":", ""] {
        let filter = "refused-namespace";
        let (code, message) = logs
            .refusal(
                "PutMetricFilter",
                &put_filter(filter, transformation("Errors", namespace)),
            )
            .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {namespace:?}: expected {INVALID_PARAMETER}, got {code} {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {namespace:?}: expected {expected:?}, got {message:?}"
        );
        let stored = stored_namespaces(&logs, filter).await;
        assert!(
            stored.is_empty(),
            "case {namespace:?}: a refused put stores nothing, got {stored:?}"
        );
    }
}

/// The namespaces the filter named `filter` reports, read back through
/// `DescribeMetricFilters` — empty when the group holds no such filter.
async fn stored_namespaces(logs: &Logs, filter: &str) -> Vec<String> {
    let page = logs
        .ok(
            "DescribeMetricFilters",
            &json!({"logGroupName": GROUP, "filterNamePrefix": filter}),
        )
        .await;
    page.get("metricFilters")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("a read reports metricFilters, got {page}"))
        .iter()
        .filter(|reported| reported.get("filterName").and_then(Value::as_str) == Some(filter))
        .flat_map(|reported| {
            reported
                .get("metricTransformations")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        })
        .filter_map(|transformation| {
            transformation
                .get("metricNamespace")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect()
}

/// The class a destination-name refusal states is the class the three operations that address
/// a destination by its name enforce: a name of whitespace alone is the malformed parameter it
/// is, answered before any destination is resolved, while a name the class admits is served.
#[tokio::test]
async fn a_whitespace_destination_name_is_refused_before_anything_is_resolved() {
    let logs = Logs::new();
    let expected = one_violation(
        "destinationName",
        &pattern_requirement(DESTINATION_NAME_PATTERN),
    );
    let target = format!("arn:aws:kinesis:{REGION}:000000000000:stream/published-patterns");
    let role = "arn:aws:iam::000000000000:role/CWLtoKinesisRole".to_string();

    // One row: the operation, and the body it carries a destination name on.
    struct Blank {
        case: &'static str,
        operation: &'static str,
        body: Box<dyn Fn(&str) -> Value>,
    }

    let blank_bodies: Vec<Blank> = vec![
        Blank {
            case: "the delete, which would otherwise look the name up",
            operation: "DeleteDestination",
            body: Box::new(|name| json!({"destinationName": name})),
        },
        Blank {
            case: "the put, which would otherwise store it",
            operation: "PutDestination",
            body: Box::new(move |name| {
                json!({"destinationName": name, "targetArn": target, "roleArn": role})
            }),
        },
        Blank {
            case: "the policy put, which would otherwise read the document",
            operation: "PutDestinationPolicy",
            body: Box::new(|name| json!({"destinationName": name, "accessPolicy": "not json"})),
        },
    ];
    for Blank {
        case,
        operation,
        body,
    } in &blank_bodies
    {
        for name in [" ", "   ", "\t", "\n", " \t\r\n"] {
            let (code, message) = logs.refusal(operation, &body(name)).await;
            assert_eq!(
                code, INVALID_PARAMETER,
                "case {case:?} with {name:?}: expected {INVALID_PARAMETER}, got {code} \
                 {message:?}"
            );
            assert_eq!(
                message, expected,
                "case {case:?} with {name:?}: expected {expected:?}, got {message:?}"
            );
        }
    }

    // Nothing was stored by the refused puts, and a name the class admits — one carrying
    // whitespace among other characters — is served and read back.
    let served = "spaced destination name";
    logs.ok(
        "PutDestination",
        &json!({
            "destinationName": served,
            "targetArn": format!("arn:aws:kinesis:{REGION}:000000000000:stream/published-patterns"),
            "roleArn": "arn:aws:iam::000000000000:role/CWLtoKinesisRole",
        }),
    )
    .await;
    let page = logs.ok("DescribeDestinations", &json!({})).await;
    let names: Vec<String> = page
        .get("destinations")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("a read reports destinations, got {page}"))
        .iter()
        .filter_map(|destination| {
            destination
                .get("destinationName")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    assert_eq!(
        names,
        vec![served.to_string()],
        "case \"the account's destinations\": only the served name is held, got {names:?}"
    );
}

/// A resource identifier the live class admits and the snapshot's does not — the ARN of a log
/// group whose name carries `#` — is served, so the class a refusal states is the class the
/// association accepts.
#[tokio::test]
async fn a_resource_identifier_carrying_a_hash_is_served() {
    let logs = Logs::new();
    let group = "published#patterns";
    logs.ok("CreateLogGroup", &json!({"logGroupName": group}))
        .await;
    let (_arn, log_group_arn) = logs.group_arns(group).await;
    let key = engine::emulator_arn("kms", REGION, "key/1234abcd-12ab-34cd-56ef-1234567890ab");
    logs.ok(
        "AssociateKmsKey",
        &json!({"resourceIdentifier": log_group_arn, "kmsKeyId": key}),
    )
    .await;
    let reported = logs
        .describe_group(group)
        .await
        .unwrap_or_else(|| panic!("case {group}: the group is reported"));
    let stored = reported.get("kmsKeyId").and_then(Value::as_str);
    assert_eq!(
        stored,
        Some(key.as_str()),
        "case {group}: the association is stored on the group, got {reported}"
    );
}

/// A constraint one of a metric transformation's DIMENSION KEYS breaks is stated at the
/// `dimensions` member with the whole set a key has to satisfy, and enforced: a key past the
/// 255 characters `DimensionsKey` admits is refused, and one at the bound is stored.
#[tokio::test]
async fn a_dimension_key_past_its_bound_is_refused_at_the_map_member() {
    let logs = Logs::new();
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;

    // Source: the model's `Dimensions` map, whose keys target `DimensionsKey`
    // (`@length` 0..255).
    const MAX_KEY_CHARS: usize = 255;
    let expected = one_violation(
        "metricTransformations.1.member.dimensions",
        "Map keys must satisfy constraint: [Member must have length less than or equal to 255, \
         Member must have length greater than or equal to 0]",
    );

    // A dimensioned put whose pattern names the field the dimension selects, so the only thing
    // that can be refused is the key.
    let dimensioned = |filter: &str, key: &str| {
        json!({
            "logGroupName": GROUP,
            "filterName": filter,
            "filterPattern": "{ $.eventType = \"Error\" }",
            "metricTransformations": [{
                "metricName": "Errors",
                "metricNamespace": "Custom/App",
                "metricValue": "1",
                "dimensions": {key: "$.eventType"},
            }],
        })
    };

    for key in [
        "k".repeat(MAX_KEY_CHARS + 1),
        "k".repeat(MAX_KEY_CHARS + 100),
    ] {
        let (code, message) = logs
            .refusal("PutMetricFilter", &dimensioned("refused-key", &key))
            .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case a {}-character key: expected {INVALID_PARAMETER}, got {code} {message:?}",
            key.chars().count()
        );
        assert_eq!(
            message,
            expected,
            "case a {}-character key: expected {expected:?}, got {message:?}",
            key.chars().count()
        );
    }

    // The bound itself, and the empty key the minimum admits, are served and read back.
    for (case, key) in [
        ("the longest key the map admits", "k".repeat(MAX_KEY_CHARS)),
        ("the empty key", String::new()),
    ] {
        let filter = format!("served-key-{}", key.chars().count());
        logs.ok("PutMetricFilter", &dimensioned(&filter, &key)).await;
        let page = logs
            .ok(
                "DescribeMetricFilters",
                &json!({"logGroupName": GROUP, "filterNamePrefix": filter}),
            )
            .await;
        let reported = page
            .get("metricFilters")
            .and_then(Value::as_array)
            .and_then(|filters| filters.first().cloned())
            .unwrap_or_else(|| panic!("case {case}: the filter is reported, got {page}"));
        let dimensions = reported
            .get("metricTransformations")
            .and_then(Value::as_array)
            .and_then(|transformations| transformations.first())
            .and_then(|transformation| transformation.get("dimensions"))
            .cloned()
            .unwrap_or_else(|| panic!("case {case}: the dimensions are reported, got {reported}"));
        assert_eq!(
            dimensions,
            json!({key.as_str(): "$.eventType"}),
            "case {case}: the stored dimensions are the ones put, got {dimensions}"
        );
    }
}

/// `StandardUnit` as this service lists it: the 27 values the model declares, in the order the
/// validator's own hash table holds them in — the bucket each value's string hash falls in, and
/// within one bucket the reverse of the order the values reached the clause in, which is the
/// order the model declares them.
///
/// Source: the rule itself (`crate::service`'s enum value set rule), applied to
/// `smithy_query(query="shape",shape="StandardUnit")`'s values.
const STANDARD_UNIT_SET: &str = "Gigabits/Second, Gigabits, Percent, Terabits, Bits, Kilobits, \
                                 Megabytes/Second, Kilobytes, Megabits/Second, Terabytes, Bytes, \
                                 Count, Gigabytes, Milliseconds, Count/Second, Gigabytes/Second, \
                                 None, Terabytes/Second, Bytes/Second, Megabits, \
                                 Kilobytes/Second, Megabytes, Microseconds, Kilobits/Second, \
                                 Terabits/Second, Bits/Second, Seconds";

/// A unit outside `StandardUnit` is refused with the admissible set listed in that one order,
/// and every value the set lists is admitted by a put and read back — so the order a refusal
/// states is no claim about which values the operation takes.
#[tokio::test]
async fn a_unit_outside_its_enum_lists_the_set_in_the_published_order() {
    let logs = Logs::new();
    logs.ok("CreateLogGroup", &json!({"logGroupName": GROUP}))
        .await;

    let expected = one_violation(
        "metricTransformations.1.member.unit",
        &format!("Member must satisfy enum value set: [{STANDARD_UNIT_SET}]"),
    );
    // (case, the unit the request names)
    for (case, unit) in [
        ("an unknown unit", "Furlongs"),
        ("a declared value in the wrong case", "bytes"),
        ("the empty string", ""),
    ] {
        let mut body = put_filter("refused-unit", transformation("Errors", "Custom/App"));
        body["metricTransformations"][0]["unit"] = json!(unit);
        let (code, message) = logs.refusal("PutMetricFilter", &body).await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case:?}: expected {INVALID_PARAMETER}, got {code} {message:?}"
        );
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
    }

    for (index, unit) in STANDARD_UNIT_SET.split(", ").enumerate() {
        let filter = format!("served-unit-{index}");
        let mut body = put_filter(&filter, transformation("Errors", "Custom/App"));
        body["metricTransformations"][0]["unit"] = json!(unit);
        logs.ok("PutMetricFilter", &body).await;
        let page = logs
            .ok(
                "DescribeMetricFilters",
                &json!({"logGroupName": GROUP, "filterNamePrefix": filter}),
            )
            .await;
        let reported = page
            .get("metricFilters")
            .and_then(Value::as_array)
            .and_then(|filters| filters.first().cloned())
            .unwrap_or_else(|| panic!("case {unit}: the filter is reported, got {page}"));
        let stored = reported
            .get("metricTransformations")
            .and_then(Value::as_array)
            .and_then(|transformations| transformations.first())
            .and_then(|transformation| transformation.get("unit"))
            .and_then(Value::as_str);
        assert_eq!(
            stored,
            Some(unit),
            "case {unit}: the stored unit is the one put, got {reported}"
        );
    }
}
