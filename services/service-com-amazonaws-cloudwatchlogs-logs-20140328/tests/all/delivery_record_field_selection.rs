// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the RECORD FIELDS a delivery may be given and the OBJECT PREFIX it
//! delivers under, across the create, the configuration update and the reads.
//!
//! The rules under test:
//!
//! * `ConfigurationTemplate$allowedFields` are "the allowed fields that a caller can use in the
//!   recordFields parameter", and `RecordField$name` is "the name to use when specifying this
//!   record field in a CreateDelivery or UpdateDeliveryConfiguration operation": the fields a
//!   `recordFields` selection may name are the ones the template that governs the delivery
//!   publishes, so a selection naming any other field is refused `ValidationException` and no
//!   delivery is created or reconfigured with it.
//! * A delivery created without `recordFields` carries "the default record fields that will be
//!   delivered when a list of record fields is not provided", which is the governing template's
//!   `defaultDeliveryConfigValues.recordFields` — every one of which is therefore a field the
//!   same template allows, so a caller can restate the defaults it was given.
//! * `S3DeliveryConfiguration$suffixPath` targets `DeliverySuffixPath`, which is
//!   `@length(min: 1)` (`smithy_query(query="shape",shape="DeliverySuffixPath")`): the empty
//!   string is not one of its values, so a configuration stating it states NO prefix and the
//!   delivery delivers under — and is read back carrying — the prefix its sender publishes.
//!   Recorded AWS behaviour: the create answers the path the request stated, and the readers
//!   that follow answer the published default.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a value a
//! handler does not actually compute from the store cannot pass.
//!
//! The tables span what the rules generalise over rather than one request: three senders whose
//! published record schemas differ in size and in which fields are mandatory, selections whose
//! unknown name stands first, in the middle and last, names of the shortest and the longest
//! length the member admits (`FieldHeader` is `@length(min: 1, max: 64)`), and both operations
//! that take a selection; and, for the prefix, the empty path stated at the create and at the
//! update, beside the paths that are kept.

use serde_json::{json, Value};

use crate::harness::{Logs, REGION};

/// The operations under test, plus the ones a round trip goes through.
const CREATE: &str = "CreateDelivery";
const UPDATE: &str = "UpdateDeliveryConfiguration";
const GET: &str = "GetDelivery";
const TEMPLATES: &str = "DescribeConfigurationTemplates";
const PUT_SOURCE: &str = "PutDeliverySource";
const PUT_DESTINATION: &str = "PutDeliveryDestination";

/// The modelled refusal of both delivery writes.
const VALIDATION: &str = "ValidationException";

/// The `DeliveryDestinationType` of a destination that writes OBJECTS, as the model's enum
/// spells it (`smithy_query(query="shape",shape="DeliveryDestinationType")`).
const OBJECT_DESTINATION_TYPE: &str = "S3";

/// The `@length` MAXIMUM of one record field name: `RecordFields`' member targets `FieldHeader`
/// with `@length(min: 1, max: 64)` (`smithy_query(query="shape",shape="RecordFields")`), so a
/// name of this many characters is one the boundary admits and the service judges against the
/// fields its template publishes.
const MAX_FIELD_NAME_CHARS: usize = 64;

/// One sender: the ARN of the resource whose logs a delivery source represents, the log type it
/// sends, and the (service, resource type) its templates are keyed by. Each log type is one that
/// service sends (`smithy_query(query="doc",shape="PutDeliverySourceRequest",member="logType")`).
struct Sender {
    label: &'static str,
    source: &'static str,
    resource_arn: String,
    log_type: &'static str,
    service: &'static str,
    resource_type: &'static str,
}

/// Three senders whose published record schemas differ in size and in how many of their fields
/// a delivery may drop.
fn senders() -> Vec<Sender> {
    vec![
        Sender {
            label: "an S3 bucket's server access logs",
            source: "fields-s3-access",
            resource_arn: "arn:aws:s3:::vended-logs-fields".to_string(),
            log_type: "S3_SERVER_ACCESS_LOGS",
            service: "s3",
            resource_type: "bucket",
        },
        Sender {
            label: "an API Gateway stage's execution logs",
            source: "fields-apigateway-stage",
            resource_arn: format!("arn:aws:apigateway:{REGION}::/restapis/a1b2c3/stages/prod"),
            log_type: "EXECUTION_LOGS",
            service: "apigateway",
            resource_type: "stages",
        },
        Sender {
            label: "a Bedrock knowledge base's application logs",
            source: "fields-knowledge-base",
            resource_arn: format!("arn:aws:bedrock:{REGION}:123456789012:knowledge-base/KB1234EX"),
            log_type: "APPLICATION_LOGS",
            service: "bedrock",
            resource_type: "knowledge-base",
        },
    ]
}

/// The delivery source of a sender, created.
async fn provision_source(logs: &Logs, sender: &Sender) {
    logs.ok(
        PUT_SOURCE,
        &json!({
            "name": sender.source,
            "resourceArn": sender.resource_arn,
            "logType": sender.log_type,
        }),
    )
    .await;
}

/// A delivery destination that writes objects, created under `name`, answering its ARN.
async fn provision_destination(logs: &Logs, name: &str) -> String {
    let answer = logs
        .ok(
            PUT_DESTINATION,
            &json!({
                "name": name,
                "deliveryDestinationConfiguration": {
                    "destinationResourceArn": format!("arn:aws:s3:::vended-logs-{name}"),
                },
            }),
        )
        .await;
    assert_eq!(
        answer["deliveryDestination"]["deliveryDestinationType"].as_str(),
        Some(OBJECT_DESTINATION_TYPE),
        "case {name}: a bucket destination implies {OBJECT_DESTINATION_TYPE}, got {answer}"
    );
    answer["deliveryDestination"]["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name}: a put answers the destination's ARN, got {answer}"))
        .to_string()
}

/// The ONE template the catalogue publishes for a sender's logs delivered to a bucket.
async fn template(logs: &Logs, sender: &Sender) -> Value {
    let answer = logs
        .ok(
            TEMPLATES,
            &json!({
                "service": sender.service,
                "logTypes": [sender.log_type],
                "resourceTypes": [sender.resource_type],
                "deliveryDestinationTypes": [OBJECT_DESTINATION_TYPE],
            }),
        )
        .await;
    let published = answer["configurationTemplates"]
        .as_array()
        .unwrap_or_else(|| panic!("case {:?}: a templates page, got {answer}", sender.label))
        .clone();
    assert_eq!(
        published.len(),
        1,
        "case {:?}: one template per service, log type, resource type and destination type, got \
         {published:?}",
        sender.label
    );
    published[0].clone()
}

/// The field names a template publishes as allowed, in the published order.
fn allowed_fields(case: &str, template: &Value) -> Vec<String> {
    template["allowedFields"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: a template publishes allowedFields, got {template}"))
        .iter()
        .map(|field| {
            field["name"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: an allowed field has a name, got {field}"))
                .to_string()
        })
        .collect()
}

/// The default record fields a template publishes, in the published order.
fn default_record_fields(case: &str, template: &Value) -> Vec<String> {
    template["defaultDeliveryConfigValues"]["recordFields"]
        .as_array()
        .unwrap_or_else(|| {
            panic!("case {case}: a template publishes its default record fields, got {template}")
        })
        .iter()
        .map(|field| field.as_str().unwrap_or_default().to_string())
        .collect()
}

/// The `recordFields` a delivery reports.
fn record_fields(case: &str, delivery: &Value) -> Vec<String> {
    delivery["recordFields"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: a delivery reports its record fields, got {delivery}"))
        .iter()
        .map(|field| field.as_str().unwrap_or_default().to_string())
        .collect()
}

/// The `delivery` a response carries.
fn delivery(case: &str, operation: &str, answer: &Value) -> Value {
    answer
        .get("delivery")
        .filter(|delivery| !delivery.is_null())
        .cloned()
        .unwrap_or_else(|| panic!("case {case}: {operation} must carry a delivery, got {answer}"))
}

/// Every default record field is one the same template allows, and a delivery created without a
/// selection carries exactly that published list — through the create and through the read.
#[tokio::test]
async fn the_default_record_fields_are_published_and_allowed() {
    let logs = Logs::new();
    for sender in senders() {
        let case = sender.label;
        provision_source(&logs, &sender).await;
        let destination_arn = provision_destination(&logs, sender.source).await;
        let published = template(&logs, &sender).await;
        let allowed = allowed_fields(case, &published);
        let defaults = default_record_fields(case, &published);

        // A default a caller cannot restate is no default: every published default is a field
        // the same template allows.
        for field in &defaults {
            assert!(
                allowed.contains(field),
                "case {case}: the default field {field:?} is one the template allows, got \
                 {allowed:?}"
            );
        }

        let created = delivery(
            case,
            CREATE,
            &logs
                .ok(
                    CREATE,
                    &json!({
                        "deliverySourceName": sender.source,
                        "deliveryDestinationArn": destination_arn,
                    }),
                )
                .await,
        );
        assert_eq!(
            record_fields(case, &created),
            defaults,
            "case {case}: a delivery created with no selection carries the published defaults, \
             got {created}"
        );
        let id = created["id"].as_str().expect("a created delivery has an id");
        let read = delivery(case, GET, &logs.ok(GET, &json!({"id": id})).await);
        assert_eq!(
            record_fields(case, &read),
            defaults,
            "case {case}: {GET} reports the same list the create reported, got {read}"
        );
    }
}

/// A selection naming a field the governing template does not publish is refused, and nothing
/// is created or reconfigured with it; a selection of published fields is stored as given.
#[tokio::test]
async fn a_selection_naming_a_field_the_template_does_not_publish_is_refused() {
    let logs = Logs::new();
    for sender in senders() {
        let case = sender.label;
        provision_source(&logs, &sender).await;
        let destination_arn = provision_destination(&logs, sender.source).await;
        let published = template(&logs, &sender).await;
        let allowed = allowed_fields(case, &published);
        let defaults = default_record_fields(case, &published);
        // A selection is the caller leaving fields OUT, which a log type whose every field is
        // mandatory offers no room for; those senders are governed by their own rule and are not
        // rows of this one.
        if defaults.is_empty() {
            continue;
        }

        // The unknown names: the shortest the member admits, the longest it admits, and one of
        // the published names in another case — none of which the template publishes.
        let unknown: Vec<String> = vec![
            "z".to_string(),
            "u".repeat(MAX_FIELD_NAME_CHARS),
            allowed[0].to_uppercase(),
        ];
        for name in &unknown {
            assert!(
                !allowed.contains(name),
                "case {case}: the row's unknown name {name:?} is one the template does not \
                 publish, got {allowed:?}"
            );
            // Each position the unknown name can stand in: first, in the middle and last.
            let mut positions: Vec<(String, Vec<String>)> = Vec::new();
            for (label, at) in [("first", 0), ("in the middle", defaults.len() / 2), ("last", defaults.len())] {
                let mut selection = defaults.clone();
                selection.insert(at, name.clone());
                positions.push((format!("{case}: {name:?} {label}"), selection));
            }
            for (position, selection) in positions {
                let (code, message) = logs
                    .refusal(
                        CREATE,
                        &json!({
                            "deliverySourceName": sender.source,
                            "deliveryDestinationArn": destination_arn,
                            "recordFields": selection,
                        }),
                    )
                    .await;
                assert_eq!(
                    code, VALIDATION,
                    "case {position}: expected {VALIDATION}, got {code} / {message}"
                );
                assert_eq!(
                    message, "Provided invalid record fields",
                    "case {position}: the refusal states the class, got {message:?}"
                );
            }
        }

        // Nothing was created by any of those refusals: the account holds no delivery for the
        // pair yet, so a selection of PUBLISHED fields is still the first create of it.
        let page = logs.ok("DescribeDeliveries", &json!({})).await;
        let held = page["deliveries"].as_array().cloned().unwrap_or_default();
        assert!(
            held.iter().all(|delivery| {
                delivery["deliverySourceName"].as_str() != Some(sender.source)
            }),
            "case {case}: a refused create stored no delivery, got {held:?}"
        );

        // A selection of published fields is accepted and stored as given — here the defaults
        // in the published order, less the last one, which is a field the caller left out.
        let selection: Vec<String> = defaults[..defaults.len().saturating_sub(1)].to_vec();
        let created = delivery(
            case,
            CREATE,
            &logs
                .ok(
                    CREATE,
                    &json!({
                        "deliverySourceName": sender.source,
                        "deliveryDestinationArn": destination_arn,
                        "recordFields": selection.clone(),
                    }),
                )
                .await,
        );
        assert_eq!(
            record_fields(case, &created),
            selection,
            "case {case}: a selection of published fields is the delivery's, got {created}"
        );

        // The same rule holds for the reconfiguration, and the delivery keeps the fields it had
        // when one is refused.
        let id = created["id"]
            .as_str()
            .expect("a created delivery has an id")
            .to_string();
        let mut rejected = selection.clone();
        rejected.push(unknown[1].clone());
        let (code, message) = logs
            .refusal(UPDATE, &json!({"id": id, "recordFields": rejected}))
            .await;
        assert_eq!(
            code, VALIDATION,
            "case {case}: the update refuses an unpublished field too, got {code} / {message}"
        );
        assert_eq!(
            message, "Provided invalid record fields",
            "case {case}: the update states the same class, got {message:?}"
        );
        let read = delivery(case, GET, &logs.ok(GET, &json!({"id": &id})).await);
        assert_eq!(
            record_fields(case, &read),
            selection,
            "case {case}: a refused update left the delivery's fields alone, got {read}"
        );

        // And an update naming published fields is stored.
        logs.ok(UPDATE, &json!({"id": &id, "recordFields": defaults.clone()}))
            .await;
        let read = delivery(case, GET, &logs.ok(GET, &json!({"id": &id})).await);
        assert_eq!(
            record_fields(case, &read),
            defaults,
            "case {case}: an accepted update is what the reader reports, got {read}"
        );
    }
}

/// The empty suffix path is not a value the member admits, so a delivery configured with it
/// delivers under the prefix its sender publishes — whether the empty path was stated at the
/// create or at the reconfiguration — while a non-empty path is kept as stated.
#[tokio::test]
async fn an_empty_suffix_path_leaves_the_published_prefix_in_place() {
    let logs = Logs::new();
    let senders = senders();
    let sender = &senders[0];
    provision_source(&logs, sender).await;
    let published = template(&logs, sender).await;
    let published_prefix = published["defaultDeliveryConfigValues"]["s3DeliveryConfiguration"]
        ["suffixPath"]
        .as_str()
        .unwrap_or_else(|| panic!("the template publishes a suffix path, got {published}"))
        .to_string();
    assert!(
        !published_prefix.is_empty(),
        "the sender under test publishes a prefix of its own, got {published_prefix:?}"
    );

    // (case, the suffix path the configuration states, what the delivery is read back under)
    let cases: [(&str, String, String); 4] = [
        (
            "the empty path, stated at the create",
            String::new(),
            published_prefix.clone(),
        ),
        (
            "a path in the variables the sender publishes",
            "{region}/{yyyy}/".to_string(),
            "{region}/{yyyy}/".to_string(),
        ),
        (
            "a path of one character, the shortest the member admits",
            "p".to_string(),
            "p".to_string(),
        ),
        (
            "the longest path the member admits",
            "p".repeat(256),
            "p".repeat(256),
        ),
    ];

    for (index, (case, stated, expected)) in cases.into_iter().enumerate() {
        let destination_arn = provision_destination(&logs, &format!("prefix-{index}")).await;
        let created = delivery(
            case,
            CREATE,
            &logs
                .ok(
                    CREATE,
                    &json!({
                        "deliverySourceName": sender.source,
                        "deliveryDestinationArn": destination_arn,
                        "s3DeliveryConfiguration": {"suffixPath": stated},
                    }),
                )
                .await,
        );
        // The create answers the path the request stated.
        assert_eq!(
            created["s3DeliveryConfiguration"]["suffixPath"].as_str(),
            Some(stated.as_str()),
            "case {case}: the create answers the stated path, got {created}"
        );
        let id = created["id"]
            .as_str()
            .expect("a created delivery has an id")
            .to_string();
        let read = delivery(case, GET, &logs.ok(GET, &json!({"id": &id})).await);
        assert_eq!(
            read["s3DeliveryConfiguration"]["suffixPath"].as_str(),
            Some(expected.as_str()),
            "case {case}: expected the delivery to deliver under {expected:?}, got {read}"
        );

        // The reconfiguration holds the same rule: stating the empty path again leaves the
        // published prefix in place, and stating a path takes it.
        logs.ok(
            UPDATE,
            &json!({"id": &id, "s3DeliveryConfiguration": {"suffixPath": ""}}),
        )
        .await;
        let read = delivery(case, GET, &logs.ok(GET, &json!({"id": &id})).await);
        assert_eq!(
            read["s3DeliveryConfiguration"]["suffixPath"].as_str(),
            Some(published_prefix.as_str()),
            "case {case}: an empty path at the update leaves the published prefix, got {read}"
        );
        logs.ok(
            UPDATE,
            &json!({"id": &id, "s3DeliveryConfiguration": {"suffixPath": "{region}/{dd}/"}}),
        )
        .await;
        let read = delivery(case, GET, &logs.ok(GET, &json!({"id": &id})).await);
        assert_eq!(
            read["s3DeliveryConfiguration"]["suffixPath"].as_str(),
            Some("{region}/{dd}/"),
            "case {case}: a stated path at the update is the delivery's, got {read}"
        );
    }
}
