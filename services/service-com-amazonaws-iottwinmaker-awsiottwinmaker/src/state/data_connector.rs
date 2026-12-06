// SPDX-License-Identifier: CC0-1.0

//! The DATA CONNECTORS a component type declares, and the ONE hop this service
//! makes to one.
//!
//! A property definition's `isStoredExternally` says the property's values live
//! OUTSIDE this service ([`property_is_stored_externally`]), and a component
//! type's `functions` map is where the connector that serves them is named: a
//! `dataWriter` sets such a property's values and a `dataReader` (at entity
//! scope `dataReaderByEntity`, at component-type scope
//! `dataReaderByComponentType`) reads them; the current value of an ATTRIBUTE
//! property is read by an `attributePropertyValueReaderByEntity` (at entity
//! scope) or an `attributePropertyValueReaderByComponentType` (at
//! component-type scope). Each is "implemented by" an AWS
//! Lambda function ([`crate::ops::types::DataConnector`]), so the data plane
//! serves an externally stored property by INVOKING that function and relaying
//! what it answered — it has no series of its own to read or write for one.
//!
//! The invocation is made THROUGH THIS EMULATOR, over the in-process transport
//! the framework hands this crate
//! ([`smithy_server_runtime::OperationContext::callback`]): nothing is dialled
//! and no connection is opened, so what the data plane reports is what the
//! function itself returned. The Region the client is configured for is read off
//! the function's own ARN through [`::service_common::arn::region_of`], the
//! tree's one reading of that field, which reports it only when it is a Region
//! LABEL — the value lands in the authority of the endpoint URL, so a
//! caller-supplied value outside that grammar must not reach it, and anything
//! else falls back to this service's default Region.
//!
//! One concern of [`crate::state`], kept in its own file: the two data-plane
//! operations reach these through the parent module, which re-exports them.

use super::*;

use ::serde_json::{Map, Value};

/// The name under which a component type's `functions` map carries the data
/// connector that READS the values of its properties — the plain reader, which
/// serves a read however the request addressed it.
pub const DATA_READER_FUNCTION: &str = "dataReader";
/// The reader a component type declares for a read addressed at ONE entity's
/// component, which is the scope an `entityId` read has.
pub const DATA_READER_BY_ENTITY_FUNCTION: &str = "dataReaderByEntity";
/// The reader a component type declares for a CROSS-ENTITY read, which is the
/// scope a `componentTypeId` read has.
pub const DATA_READER_BY_COMPONENT_TYPE_FUNCTION: &str = "dataReaderByComponentType";

/// The reader a component type declares for the values of its ATTRIBUTE
/// properties — the static, non-time-series values of one entity's component,
/// which is the scope an `entityId` read has.
pub const ATTRIBUTE_READER_BY_ENTITY_FUNCTION: &str = "attributePropertyValueReaderByEntity";
/// The reader a component type declares for the ATTRIBUTE values of every
/// instance of it, which is the scope a `componentTypeId` read has.
pub const ATTRIBUTE_READER_BY_COMPONENT_TYPE_FUNCTION: &str =
    "attributePropertyValueReaderByComponentType";

/// The readers that serve a read addressed at one entity's component, most
/// specific first: the reader declared for exactly that scope, else the plain
/// one.
pub const ENTITY_READER_FUNCTIONS: &[&str] =
    &[DATA_READER_BY_ENTITY_FUNCTION, DATA_READER_FUNCTION];

/// The readers that serve a CROSS-ENTITY read, most specific first.
pub const COMPONENT_TYPE_READER_FUNCTIONS: &[&str] =
    &[DATA_READER_BY_COMPONENT_TYPE_FUNCTION, DATA_READER_FUNCTION];

/// The readers that serve the CURRENT value of one entity's component's
/// properties, most specific first: the attribute-value reader declared for
/// exactly that scope, then the time-series readers, which own the same
/// property's values and so serve a current-value read of it as well.
pub const ENTITY_ATTRIBUTE_READER_FUNCTIONS: &[&str] = &[
    ATTRIBUTE_READER_BY_ENTITY_FUNCTION,
    DATA_READER_BY_ENTITY_FUNCTION,
    DATA_READER_FUNCTION,
];

/// The readers that serve the CURRENT values of every instance of a component
/// type, most specific first. See [`ENTITY_ATTRIBUTE_READER_FUNCTIONS`].
pub const COMPONENT_TYPE_ATTRIBUTE_READER_FUNCTIONS: &[&str] = &[
    ATTRIBUTE_READER_BY_COMPONENT_TYPE_FUNCTION,
    DATA_READER_BY_COMPONENT_TYPE_FUNCTION,
    DATA_READER_FUNCTION,
];

/// How long one data-connector invocation is given to answer before the read
/// that made it is refused as a connector that TIMED OUT.
///
/// This emulator's own ceiling rather than a duration AWS publishes: the
/// operations model `ConnectorTimeoutException` without stating the wait, so
/// this is held generous — a function's own `Timeout` is what bounds the run —
/// and exists so a connector that never answers cannot hold a request open for
/// ever.
pub const CONNECTOR_DEADLINE: ::std::time::Duration = ::std::time::Duration::from_secs(30);

/// The most values one connector answer contributes to one read.
///
/// The answer is a function's output, which this service does not get to size,
/// so the series it is read into are bounded here the way the store-backed read
/// bounds its own pass: past the ceiling the rest of the answer is dropped
/// rather than materialised.
pub const MAX_CONNECTOR_VALUES: usize = 20_000;

/// The `aws.api#service$arnNamespace` a function ARN carries, which is what
/// [`::service_common::arn::region_of`] matches a connector's ARN against.
const LAMBDA_ARN_VENDOR: &str = "lambda";

/// The connector NAME and the AWS Lambda function the component type
/// `component_type_id` serves its properties through for the first of
/// `function_names` it declares — its own, or one it inherits from a component
/// type it extends ([`Workspace::component_type_chain`]).
///
/// The names are tried in order, so a type declaring a reader for the scope of
/// the read is served by that one and a type declaring only the plain reader by
/// it. A connector that is `isNative` (one the service implements itself) names
/// no function, so it resolves to none here and the property is served out of
/// this service's own store.
pub fn data_connector_lambda<'names>(
    workspace: &Workspace,
    component_type_id: Option<&str>,
    function_names: &'names [&'names str],
) -> Option<(&'names str, String)> {
    let component_type_id = component_type_id?;
    let chain = workspace.component_type_chain(component_type_id);
    function_names.iter().find_map(|function_name| {
        chain.iter().find_map(|component_type| {
            component_type
                .functions
                .get(*function_name)?
                .implemented_by
                .as_ref()?
                .lambda
                .as_ref()
                .map(|lambda| (*function_name, lambda.arn.clone()))
        })
    })
}

/// Why a data connector served no answer: the function was not reached, it
/// failed, or it had not answered within [`CONNECTOR_DEADLINE`].
///
/// The two are told apart because the operations model them apart — a connector
/// that failed and one that timed out are different modelled refusals, both
/// HTTP 424 — so the caller is told which of the two happened.
#[derive(Debug)]
pub struct ConnectorFailure {
    /// Whether the function had not answered in time, as opposed to answering a
    /// failure or not being reached at all.
    pub timed_out: bool,
    /// What went wrong: the AWS Lambda function the invocation was of, named by
    /// its ARN, and what that invocation came to.
    ///
    /// A connector failure is reported against the Lambda function that failed,
    /// named first and in full, because the function is what the caller has to
    /// go and look at: a function that RAISED is reported in the service's own
    /// words for exactly that, which send the caller to the function's logs,
    /// since the exception itself is not this service's to relay. The other
    /// three — a function that was not invoked at all, one that had not answered
    /// in time and one that answered something other than a JSON document — are
    /// this service's own wording in the same register, each naming the
    /// connector the function implements, since that is the declaration a caller
    /// would change.
    pub reason: String,
}

/// Invoke the data connector `lambda_arn` with `payload` as its event and read
/// the JSON document it answered with.
///
/// Synchronous — the read or the write is not served until the connector has
/// answered, because its answer IS what the operation reports — and bounded by
/// [`CONNECTOR_DEADLINE`], so a function that never returns is reported as a
/// connector that timed out rather than holding the request open.
///
/// A function that RAISED (Lambda's `FunctionError`) and a function that could
/// not be invoked at all are both a connector that failed: neither produced the
/// values or the verdict the operation would relay, so nothing is reported as
/// having been served.
pub async fn invoke_data_connector(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    function_name: &str,
    lambda_arn: &str,
    payload: &Value,
) -> Result<Value, ConnectorFailure> {
    let call = lambda_client(ctx, lambda_arn)
        .invoke()
        .function_name(lambda_arn)
        // "RequestResponse (default) – Invoke the function synchronously": the
        // answer is what the operation relays, so there is nothing to serve
        // until the run ends.
        .invocation_type(::aws_sdk_lambda::types::InvocationType::RequestResponse)
        .payload(::aws_sdk_lambda::primitives::Blob::new(
            ::serde_json::to_vec(payload).unwrap_or_default(),
        ))
        .send();
    let answered = match ::tokio::time::timeout(CONNECTOR_DEADLINE, call).await {
        Ok(answered) => answered,
        Err(_elapsed) => {
            return Err(ConnectorFailure {
                timed_out: true,
                reason: format!(
                    "Lambda function {lambda_arn} timed out after {} seconds. Please check your \
                     lambda logs for detailed information.",
                    CONNECTOR_DEADLINE.as_secs()
                ),
            })
        }
    };
    let output = match answered {
        Ok(output) => output,
        Err(error) => {
            use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;
            let detail = error
                .message()
                .map(str::to_string)
                .unwrap_or_else(|| error.code().unwrap_or("Unknown").to_string());
            return Err(ConnectorFailure {
                timed_out: false,
                reason: format!(
                    "Lambda function {lambda_arn}, which implements the {function_name} \
                     connector, could not be invoked: {detail}"
                ),
            });
        }
    };
    if output
        .function_error
        .as_deref()
        .is_some_and(|signal| !signal.trim().is_empty())
    {
        return Err(ConnectorFailure {
            timed_out: false,
            reason: format!(
                "Lambda function {lambda_arn} throws exception. Please check your lambda logs \
                 for detailed information."
            ),
        });
    }
    let bytes = output
        .payload
        .map(::aws_sdk_lambda::primitives::Blob::into_inner)
        .unwrap_or_default();
    // A connector answers a JSON document; anything else is a connector this
    // service cannot read an answer out of, which is a failed connector rather
    // than an empty answer.
    ::serde_json::from_slice(&bytes).map_err(|error| ConnectorFailure {
        timed_out: false,
        reason: format!(
            "Lambda function {lambda_arn}, which implements the {function_name} connector, \
             answered no JSON document: {error}"
        ),
    })
}

/// The Lambda client one hop is made with.
///
/// The transport is this emulator's own, in process, so the invocation is served
/// by the AWS Lambda this emulator mounts and no connection is opened; the
/// credentials are the ones the callback hands over, which sign this call and
/// are never reported or logged. The Region only selects the endpoint the client
/// is configured for — the transport serves it in process whatever that label
/// says — and is read off the function's ARN rather than taken from the request,
/// because that is the endpoint the function lives behind.
fn lambda_client(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    lambda_arn: &str,
) -> ::aws_sdk_lambda::Client {
    let region = ::service_common::arn::region_of(lambda_arn, LAMBDA_ARN_VENDOR)
        .unwrap_or(DEFAULT_REGION);
    let config = ::aws_sdk_lambda::Config::builder()
        .behavior_version(::aws_sdk_lambda::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_lambda::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://lambda.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or
        // watch for a stalled stream, and each of those would need a sleep
        // implementation this client is not given. The deadline the invocation
        // is held to is [`CONNECTOR_DEADLINE`], applied by the caller above.
        .retry_config(::aws_sdk_lambda::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_lambda::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_lambda::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_lambda::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_lambda::Client::from_conf(config)
}

/// The `properties` a connector is handed beside the request: the definition of
/// each property the invocation is about, as a read reports it
/// ([`crate::state::metadata_transfer::document::property_definition_json`]
/// renders the modelled shape).
///
/// A connector serves the values of the properties it is told about, so it is
/// handed what each of them is declared as — the `dataType` first of all, since
/// the values it answers with have to carry that type.
pub fn connector_properties_json(
    definitions: &BTreeMap<String, crate::ops::types::PropertyDefinitionRequest>,
) -> Value {
    let mut written = Map::new();
    for (property_name, definition) in definitions {
        written.insert(
            property_name.clone(),
            ::serde_json::json!({"definition": property_definition_json(definition)}),
        );
    }
    Value::Object(written)
}

/// The `propertyFilters` a reader connector is handed: the filters the request
/// carried, each as the property it selects on, the operator it compares with
/// and the value it compares against.
///
/// A filter decides which of the window's values are in the series at all, so
/// the connector that OWNS the series is the one that applies it.
pub fn property_filters_json(filters: &[crate::ops::types::PropertyFilter]) -> Value {
    Value::Array(
        filters
            .iter()
            .map(|filter| {
                let mut written = Map::new();
                if let Some(property_name) = &filter.property_name {
                    written.insert(
                        "propertyName".to_string(),
                        Value::from(property_name.as_str()),
                    );
                }
                written.insert(
                    "operator".to_string(),
                    Value::from(
                        filter
                            .operator
                            .as_deref()
                            .unwrap_or(COMPARISON_OPERATOR_EQUALS),
                    ),
                );
                if let Some(value) = &filter.value {
                    written.insert("value".to_string(), data_value_json(value, 0));
                }
                Value::Object(written)
            })
            .collect(),
    )
}

/// One `EntityPropertyReference` as a connector payload carries it.
pub fn entity_property_reference_json(reference: &crate::ops::types::EntityPropertyReference) -> Value {
    let mut written = Map::new();
    written.insert(
        "propertyName".to_string(),
        Value::from(reference.property_name.as_str()),
    );
    if let Some(entity_id) = &reference.entity_id {
        written.insert("entityId".to_string(), Value::from(entity_id.as_str()));
    }
    if let Some(component_name) = &reference.component_name {
        written.insert(
            "componentName".to_string(),
            Value::from(component_name.as_str()),
        );
    }
    if let Some(component_path) = &reference.component_path {
        written.insert(
            "componentPath".to_string(),
            Value::from(component_path.as_str()),
        );
    }
    if let Some(external_id_property) = &reference.external_id_property {
        let keyed: BTreeMap<&String, &String> = external_id_property.iter().collect();
        written.insert(
            "externalIdProperty".to_string(),
            ::serde_json::json!(keyed),
        );
    }
    Value::Object(written)
}

/// One `PropertyValue` as a connector payload carries it: the instant the value
/// is for, in both the ISO 8601 member and the epoch-second one it deprecated,
/// and the value itself.
pub fn property_value_json(value: &crate::ops::types::PropertyValue) -> Value {
    let mut written = Map::new();
    if let Some(time) = &value.time {
        written.insert("time".to_string(), Value::from(time.as_str()));
    }
    if let Some(timestamp) = &value.timestamp {
        written.insert(
            "timestamp".to_string(),
            Value::from(timestamp.secs()),
        );
    }
    written.insert(
        "value".to_string(),
        data_value_json(&value.value, 0),
    );
    Value::Object(written)
}

/// One `PropertyValue` as a connector ANSWERED with it: the value, and the
/// instant it is for taken from the ISO 8601 member, else rendered from the
/// epoch-second member the connector may use instead.
///
/// A value carrying no instant at all is none of a series: a reported
/// `PropertyValue` states the instant its value belongs to, so there would be
/// nowhere in the history to put it.
pub fn property_value_of(answered: &Value) -> Option<crate::ops::types::PropertyValue> {
    let time = match answered.get("time").and_then(Value::as_str) {
        Some(time) => time.to_string(),
        None => {
            let seconds = answered.get("timestamp").and_then(Value::as_i64)?;
            time_of_instant(i128::from(seconds) * NANOS_PER_SECOND)?
        }
    };
    Some(crate::ops::types::PropertyValue {
        // The deprecated member is not reported: `time` is what replaced it
        // ("use time instead"), and it carries the same instant.
        timestamp: None,
        value: answered
            .get("value")
            .map(|value| data_value(value, 0))
            .unwrap_or_default(),
        time: Some(time),
    })
}

/// One entry as a connector ANSWERED with it: the reference it addresses and
/// the values it carries, read back into the modelled shape.
///
/// `None` for an entry naming no property: `EntityPropertyReference` requires
/// `propertyName`, so there is no entry to report without one.
pub fn property_value_entry_of(answered: &Value) -> Option<crate::ops::types::PropertyValueEntry> {
    let named = answered.get("entityPropertyReference")?;
    let property_name = named.get("propertyName")?.as_str()?.to_string();
    let text = |member: &str| {
        named
            .get(member)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    Some(crate::ops::types::PropertyValueEntry {
        entity_property_reference: crate::ops::types::EntityPropertyReference {
            property_name,
            entity_id: text("entityId"),
            component_name: text("componentName"),
            component_path: text("componentPath"),
            external_id_property: named
                .get("externalIdProperty")
                .and_then(Value::as_object)
                .map(|keyed| {
                    keyed
                        .iter()
                        .filter_map(|(key, value)| {
                            Some((key.clone(), value.as_str()?.to_string()))
                        })
                        .collect()
                }),
        },
        property_values: Some(
            answered
                .get("propertyValues")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(property_value_of)
                .collect(),
        ),
    })
}

/// One series a data connector answered with: the property of the component the
/// values belong to, and the values themselves.
#[derive(Debug)]
pub struct ConnectorSeries {
    /// The reference the connector named the series by, filled in from the
    /// request where the connector left a member out.
    pub reference: crate::ops::types::EntityPropertyReference,
    /// The values, in the order the connector reported them: the connector is
    /// given the time direction the request asked for, so the order it answers
    /// in is the order the page reports.
    pub values: Vec<crate::ops::types::PropertyValue>,
}

/// What a reader connector answered: the series it served, and the continuation
/// it offers for the values it did not.
#[derive(Debug)]
pub struct ReaderAnswer {
    pub series: Vec<ConnectorSeries>,
    /// The connector's OWN continuation token, opaque to this service and never
    /// handed to a caller: a page the service hands back carries a token of its
    /// own minting over this one.
    pub next_token: Option<String>,
}

/// The series and the continuation inside a reader connector's answer.
///
/// `propertyValues` is the member the connector interface answers a history in,
/// each entry naming the property its values belong to. A member the connector
/// left out is filled in from the request — the entity and component the
/// invocation was about, and the one selected property where the request named
/// exactly one — because the connector was asked about exactly that scope; an
/// entry naming no property at all is dropped, since a reported reference states
/// the property its values are of.
///
/// Bounded by [`MAX_CONNECTOR_VALUES`] over the whole answer: the values are a
/// function's output, so the read materialises at most that many of them.
pub fn reader_answer(
    answered: &Value,
    address: &crate::ops::types::EntityPropertyReference,
    selected: &[String],
) -> ReaderAnswer {
    let mut read = 0usize;
    let mut series = Vec::new();
    for one in answered
        .get("propertyValues")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let named = one.get("entityPropertyReference");
        let property_name = named
            .and_then(|reference| reference.get("propertyName"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| match selected {
                [only] => Some(only.clone()),
                _ => None,
            });
        let Some(property_name) = property_name else {
            continue;
        };
        let reference = crate::ops::types::EntityPropertyReference {
            property_name,
            entity_id: named
                .and_then(|reference| reference.get("entityId"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| address.entity_id.clone()),
            component_name: named
                .and_then(|reference| reference.get("componentName"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| address.component_name.clone()),
            component_path: named
                .and_then(|reference| reference.get("componentPath"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| address.component_path.clone()),
            // No external id: the reference names the entity and component the
            // values were read for, not a primary key of the external system.
            external_id_property: None,
        };
        let mut values = Vec::new();
        for value in one
            .get("values")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            if read >= MAX_CONNECTOR_VALUES {
                break;
            }
            if let Some(value) = property_value_of(value) {
                read = read.saturating_add(1);
                values.push(value);
            }
        }
        series.push(ConnectorSeries { reference, values });
    }
    ReaderAnswer {
        series,
        next_token: answered
            .get("nextToken")
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
            .map(str::to_string),
    }
}

/// One CURRENT value a data connector answered with: the property of the
/// component the value belongs to, and the value itself.
#[derive(Debug)]
pub struct ConnectorAttributeValue {
    /// The reference the connector named the value by, filled in from the scope
    /// the invocation was about where the connector left a member out.
    pub reference: crate::ops::types::EntityPropertyReference,
    pub value: crate::ops::types::DataValue,
}

/// The current values inside an ATTRIBUTE-value reader's answer
/// ([`ATTRIBUTE_READER_BY_ENTITY_FUNCTION`],
/// [`ATTRIBUTE_READER_BY_COMPONENT_TYPE_FUNCTION`]).
///
/// `propertyValues` is the member the connector interface answers them in: a MAP
/// keyed by property name for a reader invoked about ONE component — the
/// invocation already named the component, so an entry carries only the value —
/// and a LIST of entries each naming the reference its value is of for a reader
/// invoked about a component TYPE, whose instances are one component of one
/// entity each. Both forms are read here, and an entry carries its value either
/// under `propertyValue` or as the `DataValue` itself.
///
/// Every reference member an entry leaves out is filled in from the scope the
/// invocation was about, exactly as a series' reference is ([`reader_answer`]):
/// the entity and component the read addressed, and the one selected property
/// where the invocation named exactly one. An entry naming no property at all is
/// dropped — a reported value states the property it is of — and so is one
/// carrying no value at all, since a property the connector served nothing for
/// has no current value to report.
///
/// Bounded by [`MAX_CONNECTOR_VALUES`]: the answer is a function's output, so at
/// most that many values are materialised.
pub fn attribute_answer(
    answered: &Value,
    address: &crate::ops::types::EntityPropertyReference,
    selected: &[String],
) -> Vec<ConnectorAttributeValue> {
    let listed: Vec<(Option<&str>, &Value)> = match answered.get("propertyValues") {
        Some(Value::Object(keyed)) => keyed
            .iter()
            .map(|(property_name, entry)| (Some(property_name.as_str()), entry))
            .collect(),
        Some(Value::Array(entries)) => entries.iter().map(|entry| (None, entry)).collect(),
        _ => Vec::new(),
    };
    let mut values = Vec::new();
    for (key, entry) in listed.into_iter().take(MAX_CONNECTOR_VALUES) {
        // The reference an entry names itself by, under either of the two
        // members the interface writes one in.
        let named = entry
            .get("propertyReference")
            .or_else(|| entry.get("entityPropertyReference"));
        let member = |member: &str| {
            named
                .and_then(|reference| reference.get(member))
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        let property_name = member("propertyName")
            .or_else(|| key.map(str::to_string))
            .or_else(|| match selected {
                [only] => Some(only.clone()),
                _ => None,
            });
        let Some(property_name) = property_name else {
            continue;
        };
        let value = data_value(entry.get("propertyValue").unwrap_or(entry), 0);
        if !carries_a_value(&value) {
            continue;
        }
        values.push(ConnectorAttributeValue {
            reference: crate::ops::types::EntityPropertyReference {
                property_name,
                entity_id: member("entityId").or_else(|| address.entity_id.clone()),
                component_name: member("componentName")
                    .or_else(|| address.component_name.clone()),
                component_path: member("componentPath")
                    .or_else(|| address.component_path.clone()),
                // No external id: the reference names the entity and component
                // the value was read for, not a primary key of the external
                // system.
                external_id_property: None,
            },
            value,
        });
    }
    values
}

/// Whether `value` carries a value at all — whether any of the members the
/// modelled union of a `DataValue` holds one in is set.
///
/// A `DataValue` with none of them set states nothing, so it is not a value a
/// read reports: a property one is answered for reads as having no value, the
/// same as a property nothing was answered for.
pub fn carries_a_value(value: &crate::ops::types::DataValue) -> bool {
    value.boolean_value.is_some()
        || value.double_value.is_some()
        || value.integer_value.is_some()
        || value.long_value.is_some()
        || value.string_value.is_some()
        || value.list_value.is_some()
        || value.map_value.is_some()
        || value.relationship_value.is_some()
        || value.expression.is_some()
}

/// The member a writer connector's payload identifies one entry of the batch
/// by, so the error it answers against an entry names which entry it refused.
///
/// `PropertyValueEntry` carries no such member on the wire this service serves —
/// the batch is a list — so the position of the entry in the request is what it
/// is identified by, written in exactly one spelling (a plain decimal) so the
/// answer's value is read back as the position it names.
pub const CONNECTOR_ENTRY_ID: &str = "entryId";

/// One entry as a writer connector's payload carries it: the position it holds
/// in the batch, the reference it addresses and the values it would set.
pub fn writer_entry_json(position: usize, entry: &crate::ops::types::PropertyValueEntry) -> Value {
    let mut written = Map::new();
    written.insert(
        CONNECTOR_ENTRY_ID.to_string(),
        Value::from(position.to_string()),
    );
    written.insert(
        "entityPropertyReference".to_string(),
        entity_property_reference_json(&entry.entity_property_reference),
    );
    written.insert(
        "propertyValues".to_string(),
        Value::Array(
            entry
                .property_values
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(property_value_json)
                .collect(),
        ),
    );
    Value::Object(written)
}

/// One entry a writer connector REFUSED: which entry of the request it refused,
/// and the connector's own verdict on it.
#[derive(Debug)]
pub struct ConnectorRefusal {
    /// The position in the request of the entry the connector refused, as the
    /// entry it answered against names it.
    pub position: Option<usize>,
    pub error_code: String,
    pub error_message: String,
    /// The entry the connector answered against, as it wrote it — what a
    /// refusal naming no entry of the request is still reported against
    /// ([`property_value_entry_of`]).
    pub entry: Value,
}

/// The refusals inside a writer connector's answer, in the order it reported
/// them.
///
/// `errorEntries` is the member the connector interface answers refusals in,
/// each holding one or more errors carrying an `errorCode`, an `errorMessage`
/// and the `entry` they are about. Which entry of the REQUEST each refusal is
/// about is read off that entry: the position the payload identified it by
/// ([`CONNECTOR_ENTRY_ID`]), else the entry of the request whose own payload the
/// answer echoed, so a connector that hands the entry back unchanged still
/// names one.
///
/// Bounded by the entries the request carried: `Entries` is modelled
/// `@length(1..10)`, so an answer cannot report more refusals than that, and
/// anything past it is dropped rather than relayed onto a response whose
/// `errorEntries` the model bounds the same way.
pub fn connector_refusals(answered: &Value, sent: &[Value]) -> Vec<ConnectorRefusal> {
    let mut refusals = Vec::new();
    for entry in answered
        .get("errorEntries")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        for error in entry
            .get("errors")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            if refusals.len() >= sent.len() {
                return refusals;
            }
            let refused = error.get("entry");
            let position = refused
                .and_then(|refused| refused.get(CONNECTOR_ENTRY_ID))
                .and_then(Value::as_str)
                .and_then(|position| position.parse::<usize>().ok())
                .filter(|position| *position < sent.len())
                .or_else(|| {
                    let refused = refused?;
                    sent.iter().position(|one| one == refused)
                });
            refusals.push(ConnectorRefusal {
                position,
                entry: refused.cloned().unwrap_or(Value::Null),
                error_code: error
                    .get("errorCode")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                error_message: error
                    .get("errorMessage")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            });
        }
    }
    refusals
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reference a connector's answer is filled in from where it names no
    /// entity or component of its own.
    fn address() -> crate::ops::types::EntityPropertyReference {
        crate::ops::types::EntityPropertyReference {
            entity_id: Some("unit-1".to_string()),
            component_name: Some("Sensor".to_string()),
            property_name: String::new(),
            ..crate::ops::types::EntityPropertyReference::default()
        }
    }

    #[test]
    fn a_readers_answer_is_read_into_the_series_it_names() {
        let answered = ::serde_json::json!({
            "propertyValues": [{
                "entityPropertyReference": {"propertyName": "Flow"},
                "values": [
                    {"time": "2026-01-01T00:00:00Z", "value": {"doubleValue": 1.5}},
                    {"timestamp": 1_767_225_660i64, "value": {"doubleValue": 2.5}},
                    {"value": {"doubleValue": 3.5}},
                ],
            }],
            "nextToken": "offset-3",
        });
        let answer = reader_answer(&answered, &address(), &["Flow".to_string()]);
        assert_eq!(
            answer.next_token.as_deref(),
            Some("offset-3"),
            "the connector's own continuation is read back, got {answer:?}"
        );
        assert_eq!(
            answer.series.len(),
            1,
            "one series was answered, got {answer:?}"
        );
        let series = &answer.series[0];
        assert_eq!(
            (
                series.reference.property_name.as_str(),
                series.reference.entity_id.as_deref(),
                series.reference.component_name.as_deref(),
            ),
            ("Flow", Some("unit-1"), Some("Sensor")),
            "the reference is filled in from the address, got {series:?}"
        );
        // The value carrying neither instant member is none of the series.
        let times: Vec<Option<&str>> = series
            .values
            .iter()
            .map(|value| value.time.as_deref())
            .collect();
        assert_eq!(
            times,
            vec![Some("2026-01-01T00:00:00Z"), Some("2026-01-01T00:01:00Z")],
            "a value naming no instant is dropped, got {series:?}"
        );
    }

    #[test]
    fn a_writers_refusal_names_the_entry_of_the_request_it_refused() {
        let sent = vec![
            ::serde_json::json!({"entryId": "0", "propertyValues": []}),
            ::serde_json::json!({"entryId": "1", "propertyValues": []}),
        ];
        // One refusal names its entry by the position the payload carried, one
        // hands the whole entry back unchanged, and one names an entry the
        // request never sent.
        let answered = ::serde_json::json!({
            "errorEntries": [
                {"errors": [{
                    "errorCode": "NegativeReading",
                    "errorMessage": "below zero",
                    "entry": {"entryId": "1"},
                }]},
                {"errors": [{
                    "errorCode": "NegativeReading",
                    "errorMessage": "below zero",
                    "entry": sent[0].clone(),
                }]},
            ],
        });
        let refusals = connector_refusals(&answered, &sent);
        let positions: Vec<Option<usize>> =
            refusals.iter().map(|refusal| refusal.position).collect();
        assert_eq!(
            positions,
            vec![Some(1), Some(0)],
            "each refusal names the entry it refused, got {refusals:?}"
        );
        assert!(
            refusals
                .iter()
                .all(|refusal| refusal.error_code == "NegativeReading"),
            "the connector's own code is relayed, got {refusals:?}"
        );
    }

    #[test]
    fn more_refusals_than_the_request_carried_entries_are_not_relayed() {
        let sent = vec![::serde_json::json!({"entryId": "0"})];
        let answered = ::serde_json::json!({
            "errorEntries": [
                {"errors": [
                    {"errorCode": "A", "errorMessage": "a", "entry": {"entryId": "0"}},
                    {"errorCode": "B", "errorMessage": "b", "entry": {"entryId": "0"}},
                ]},
            ],
        });
        let refusals = connector_refusals(&answered, &sent);
        assert_eq!(
            refusals.len(),
            1,
            "one entry was sent, so at most one refusal is relayed, got {refusals:?}"
        );
    }
}
