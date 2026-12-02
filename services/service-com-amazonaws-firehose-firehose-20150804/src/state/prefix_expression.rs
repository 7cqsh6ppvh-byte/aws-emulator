// SPDX-License-Identifier: CC0-1.0

//! The grammar of a destination's CUSTOM Amazon S3 object-key prefixes, judged before the
//! configuration carrying them is written onto a stream.
//!
//! A destination that writes objects to Amazon S3 names where they go with two prefixes —
//! "The \"YYYY/MM/DD/HH\" time format prefix is automatically used for delivered Amazon S3
//! files. You can also specify a custom prefix" (`Prefix`) and "A prefix that Firehose
//! evaluates and adds to failed records before writing them to S3" (`ErrorOutputPrefix`) —
//! and a custom one is written in the `!{namespace:value}` expression language the delivery
//! path evaluates per object ([`crate::state::delivery`]). The model constrains neither
//! member beyond its length, so the grammar is a rule of the SERVICE: Firehose compiles both
//! prefixes while the configuration is being submitted and refuses a pair it could never
//! evaluate, which is why a create carrying one registers no stream at all.
//!
//! The rules, each stated once and applied to every Amazon S3 location a destination
//! configures ([`prefix_pairs`]):
//!
//! * an expression is `!{namespace:value}` — a `!{` that is never closed, one opened again
//!   inside an unclosed one, and a body carrying no namespace separator or no value are not
//!   expressions this service could evaluate;
//! * the namespace is one of the four the language declares ([`NAMESPACES`]), and the
//!   `firehose` namespace's value one of the two that namespace declares
//!   ([`FIREHOSE_VALUES`]);
//! * `!{firehose:error-output-type}` says WHY a record is in the error output, so it belongs
//!   to the error output prefix alone;
//! * a `Prefix` carrying any expression needs an `ErrorOutputPrefix`: a record whose
//!   expressions cannot be resolved has to have somewhere else to go.
//!
//! Asked as ONE question ([`invalid_prefix_expressions`]) by both paths that write a
//! destination configuration (`CreateDeliveryStream`, `UpdateDestination`), so neither can
//! apply one rule and skip another, and reported as the modelled `InvalidArgumentException`
//! both paths answer an argument fault with.

use crate::ops::types::S3DestinationConfiguration;
use crate::state::DestinationConfigKind;

/// The namespaces a prefix expression may name, each spelled as the expression language
/// does: the values Firehose supplies itself, the record's own arrival time, and the two
/// that carry a partition key derived from the record.
///
/// What each expands to is the delivery path's own business
/// ([`crate::state::delivery`]); this is the set a configuration may be WRITTEN with.
const NAMESPACES: &[&str] = &[
    FIREHOSE_NAMESPACE,
    "timestamp",
    PARTITION_KEY_NAMESPACES[0],
    PARTITION_KEY_NAMESPACES[1],
];

/// The namespaces whose value is a PARTITION KEY of the record being written: the one a
/// metadata-extraction query derived and the one a data transformation returned beside the
/// record. Both are values of the record, so both exist only where a record was placed.
const PARTITION_KEY_NAMESPACES: &[&str; 2] = &["partitionKeyFromQuery", "partitionKeyFromLambda"];

/// The namespace of the values Firehose supplies itself.
const FIREHOSE_NAMESPACE: &str = "firehose";

/// The values the [`FIREHOSE_NAMESPACE`] declares: why a record is in the error output, and
/// a value unique to the object being written.
const FIREHOSE_VALUES: &[&str] = &[ERROR_OUTPUT_TYPE, "random-string"];

/// The one expression that reports WHY a record could not be delivered.
const ERROR_OUTPUT_TYPE: &str = "error-output-type";

/// The opening of an expression.
const OPEN: &str = "!{";

/// The refusal for the first pair of custom prefixes of `config` that breaks one of the
/// rules of the expression language; `None` when every Amazon S3 location the destination
/// configures carries prefixes Firehose compiles.
///
/// The question is about the configuration as SUBMITTED, exactly as the other
/// destination-level rules beside it are ([`crate::state::incomplete_processor`],
/// [`crate::state::unsupported_iceberg_configuration`]): a prefix is stored whatever the
/// destination later does with it, so one that could never be evaluated is a bad argument
/// now rather than a delivery that fails forever.
pub fn invalid_prefix_expressions(config: &DestinationConfigKind) -> Option<String> {
    prefix_pairs(config)
        .into_iter()
        .find_map(|(prefix, error_output_prefix)| unevaluable_prefixes(prefix, error_output_prefix))
}

/// Every pair of prefixes `config` carries — one pair per Amazon S3 location, in the order
/// the destination's shape declares them.
///
/// A destination writes objects to Amazon S3 from several locations at once: the one it
/// delivers to itself, the intermediate location every other destination stages its records
/// through (`S3Configuration`), the record backup a destination that performs one writes
/// (`S3BackupConfiguration`), and — for an Apache Iceberg destination — the per-table
/// `S3ErrorOutputPrefix` a destination table reports its own failures under. Each carries its
/// OWN `Prefix`/`ErrorOutputPrefix` pair and is judged on its own, so a backup location's
/// prefixes are no part of the destination's own pair.
fn prefix_pairs(config: &DestinationConfigKind) -> Vec<(&str, &str)> {
    let mut pairs = Vec::new();
    match config {
        DestinationConfigKind::S3(config) => pairs.push(location_pair(config)),
        DestinationConfigKind::ExtendedS3(config) => {
            pairs.push((
                text(config.prefix.as_deref()),
                text(config.error_output_prefix.as_deref()),
            ));
            pairs.extend(config.s3_backup_configuration.as_ref().map(location_pair));
        }
        DestinationConfigKind::Redshift(config) => {
            pairs.push(location_pair(&config.s3_configuration));
            pairs.extend(config.s3_backup_configuration.as_ref().map(location_pair));
        }
        DestinationConfigKind::Elasticsearch(config) => {
            pairs.push(location_pair(&config.s3_configuration));
        }
        DestinationConfigKind::AmazonOpenSearchService(config) => {
            pairs.push(location_pair(&config.s3_configuration));
        }
        DestinationConfigKind::Splunk(config) => {
            pairs.push(location_pair(&config.s3_configuration));
        }
        DestinationConfigKind::HttpEndpoint(config) => {
            pairs.push(location_pair(&config.s3_configuration));
        }
        DestinationConfigKind::Snowflake(config) => {
            pairs.push(location_pair(&config.s3_configuration));
        }
        DestinationConfigKind::AmazonOpenSearchServerless(config) => {
            pairs.push(location_pair(&config.s3_configuration));
        }
        DestinationConfigKind::Iceberg(config) => {
            pairs.push(location_pair(&config.s3_configuration));
            // A destination table's own error output prefix is an ERROR OUTPUT prefix of
            // that location — "the table specific S3 error output prefix"
            // (`DestinationTableConfiguration$S3ErrorOutputPrefix`) — so it is judged as
            // one, with no data prefix of its own.
            pairs.extend(
                config
                    .destination_table_configuration_list
                    .iter()
                    .flatten()
                    .map(|table| ("", text(table.s3_error_output_prefix.as_deref()))),
            );
        }
    }
    pairs
}

/// The pair one Amazon S3 location carries.
fn location_pair(location: &S3DestinationConfiguration) -> (&str, &str) {
    (
        text(location.prefix.as_deref()),
        text(location.error_output_prefix.as_deref()),
    )
}

/// A prefix member the configuration left out, as the rules read it: the empty prefix, which
/// is what "cannot be null or empty" is stated over.
fn text(prefix: Option<&str>) -> &str {
    prefix.unwrap_or_default()
}

/// The refusal the pair `prefix` / `error_output_prefix` earns, worded as the rule it breaks
/// is worded; `None` for a pair Firehose compiles.
///
/// Most of these rules are CONSTRAINTS on the supplied prefixes and are stated inside the one
/// envelope that says so ([`constraint`]); the placement rule for the partition-key
/// namespaces states its own sentence, because it is about what dynamic partitioning can do
/// rather than about the text of a prefix.
fn unevaluable_prefixes(prefix: &str, error_output_prefix: &str) -> Option<String> {
    let data = match expressions(prefix) {
        Ok(expressions) => expressions,
        Err(broken) => return constraint(broken),
    };
    let error_output = match expressions(error_output_prefix) {
        Ok(expressions) => expressions,
        Err(broken) => return constraint(broken),
    };
    // Why a record is in the error output is known only where the error output is written,
    // so the expression reporting it belongs to that prefix alone.
    if data.iter().any(Expression::is_error_output_type) {
        return constraint(ERROR_OUTPUT_TYPE_PLACEMENT.to_string());
    }
    // And the other way about: a record is IN the error output because the partition key its
    // prefix asked for could not be derived, so no error output prefix can be built from one.
    if error_output.iter().any(Expression::is_partition_key) {
        return Some(PARTITION_KEY_IN_ERROR_OUTPUT.to_string());
    }
    // A prefix carrying no expression at all is the one Firehose partitions itself ("the
    // \"YYYY/MM/DD/HH\" time format prefix is automatically used"), so it states no
    // requirement on the error output; one that carries an expression says where its objects
    // go ITSELF, and the records it cannot place have to be told apart from them.
    if data.is_empty() {
        return None;
    }
    // So there has to be an error output prefix, and it has to separate the records by WHY
    // they are there: without the expression that reports it, a failed record would land
    // under one prefix whatever went wrong.
    if error_output_prefix.is_empty() {
        return constraint(ERROR_OUTPUT_PREFIX_REQUIRED.to_string());
    }
    if !error_output.iter().any(Expression::is_error_output_type) {
        return constraint(ERROR_OUTPUT_TYPE_REQUIRED.to_string());
    }
    None
}

/// A rule the supplied prefixes do not satisfy, in the envelope Firehose states such a rule
/// in (`crate::service::prefix_constraint_message`).
fn constraint(broken: String) -> Option<String> {
    Some(crate::service::prefix_constraint_message(broken))
}

/// The refusal for an `ErrorOutputPrefix` built from a partition key. It is the whole
/// sentence rather than a constraint clause: the fault is asking dynamic partitioning for the
/// one prefix whose records have no partition, so Firehose states it as a fact about those
/// namespaces.
const PARTITION_KEY_IN_ERROR_OUTPUT: &str =
    "Dynamic Partitioning Namespaces can't be part of an error prefix expression";

/// The constraint a `Prefix` carrying expressions beside no `ErrorOutputPrefix` does not
/// satisfy.
const ERROR_OUTPUT_PREFIX_REQUIRED: &str =
    "ErrorOutputPrefix cannot be null or empty when Prefix contains expressions";

/// The constraint a `Prefix` naming the error output type does not satisfy: it is stated
/// over the DATA prefix, which is the one that may not carry the expression, and names the
/// expression it may not carry.
const ERROR_OUTPUT_TYPE_PLACEMENT: &str =
    "Prefix must not contain any occurrence of !{firehose:error-output-type}";

/// The constraint an `ErrorOutputPrefix` that reports nothing about WHY a record failed does
/// not satisfy, stated over that prefix and naming the expression it has to carry.
const ERROR_OUTPUT_TYPE_REQUIRED: &str =
    "ErrorOutputPrefix must contain at least one occurrence of !{firehose:error-output-type}";

/// One `!{namespace:value}` expression of a prefix, as the configuration wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Expression<'a> {
    namespace: &'a str,
    value: &'a str,
}

impl Expression<'_> {
    /// Whether this is the expression that reports why a record is in the error output.
    fn is_error_output_type(&self) -> bool {
        self.namespace == FIREHOSE_NAMESPACE && self.value == ERROR_OUTPUT_TYPE
    }

    /// Whether this expression carries a partition key dynamic partitioning derived from the
    /// record — the namespaces whose value is the record's own, whichever of the two derived
    /// it.
    fn is_partition_key(&self) -> bool {
        PARTITION_KEY_NAMESPACES.contains(&self.namespace)
    }
}

/// Every expression `prefix` carries, in the order it carries them; `Err` carries the
/// constraint the prefix breaks where one of them is not an expression this service could
/// evaluate.
fn expressions(prefix: &str) -> Result<Vec<Expression<'_>>, String> {
    let mut carried = Vec::new();
    let mut rest = prefix;
    while let Some(at) = rest.find(OPEN) {
        let opened = &rest[at + OPEN.len()..];
        // An expression the prefix never closes, and one opened again inside it, are both
        // text no evaluation could read a namespace out of.
        let Some(end) = opened.find('}') else {
            return Err(malformed_expression_message(prefix));
        };
        let (body, after) = opened.split_at(end);
        if body.contains(OPEN) {
            return Err(malformed_expression_message(prefix));
        }
        rest = &after['}'.len_utf8()..];
        // The separator is the FIRST colon: a timestamp pattern may carry colons of its
        // own, and they are part of the value rather than a second namespace. A body with
        // no colon at all names a namespace and nothing else, so the whole of it is the
        // keyword that was read.
        let Some((namespace, value)) = body.split_once(':') else {
            return Err(invalid_namespace_message(body));
        };
        if !NAMESPACES.contains(&namespace) {
            return Err(invalid_namespace_message(namespace));
        }
        if value.is_empty()
            || (namespace == FIREHOSE_NAMESPACE && !FIREHOSE_VALUES.contains(&value))
        {
            return Err(invalid_value_message(value));
        }
        carried.push(Expression { namespace, value });
    }
    Ok(carried)
}

/// The constraint a prefix whose `!{` is never closed does not satisfy: the prefix AS WRITTEN
/// is the one variable part, because what the service could not read is the whole of it —
/// there is no expression to name — and the fixed text states the form an expression takes.
fn malformed_expression_message(prefix: &str) -> String {
    format!("Invalid expression usage: {prefix}.Must be of the form !{{<namespace>:<value>}}")
}

/// The constraint a prefix naming a namespace the language does not declare does not
/// satisfy: the keyword read from the request is the one variable part, so a caller sees what
/// was rejected rather than a list of what it could have written.
fn invalid_namespace_message(namespace: &str) -> String {
    format!("Namespace to the left of colon ({namespace}) is an invalid keyword!")
}

/// The constraint an expression whose namespace declares its values states over a value that
/// is not one of them — and over an expression carrying no value at all. The counterpart of
/// [`invalid_namespace_message`], over the other side of the separator.
fn invalid_value_message(value: &str) -> String {
    format!("Value to the right of colon ({value}) is an invalid keyword!")
}
