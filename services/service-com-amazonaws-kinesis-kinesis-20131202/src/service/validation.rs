// SPDX-License-Identifier: CC0-1.0

//! The WORDS of this service's input-validation refusal: how the constraint violations the
//! framework's own boundary walk found become the `message` a 400 `ValidationException`
//! carries.
//!
//! [`crate::service`] owns the SEAM — which requests are read for violations, and how those
//! violations are collected with the values the caller submitted — and this module owns the
//! sentence, so the clause rules live in ONE place instead of in each operation that trips
//! them. What is ENFORCED is always the model's: every violation handed to [`refusal`] comes
//! from the framework's own walk, and nothing here accepts or refuses anything.
//!
//! The rules, each holding for every member of every operation rather than for the members
//! one report happened to cite:
//!
//! 1. the envelope is AWS's `<N> validation error(s) detected: ` over one clause per
//!    violation, and a clause states the value, the member's dotted path and the requirement
//!    it failed in the framework's own words — both come from the shared renderer
//!    (`service_common::validation_message::aws_validation_refusal_withholding_with`), so no
//!    requirement and no member path is spelled in this crate;
//! 2. the value a clause quotes is the one the caller SUBMITTED, in full: the message is the
//!    only place the service reports the offending input back, and a caller comparing the
//!    echo against what it sent has to see its own bytes. The framework's own walk stores a
//!    shortened rendering of a long value, so [`crate::service`] collects the violations
//!    with the submitted values restored before handing them here;
//! 3. a reported `@pattern` is the expression the service's own front door PUBLISHES for that
//!    member ([`STATED_EXPRESSIONS`]) — reproduced as published rather than re-derived — and
//!    for an expression published no differently it is the model's own without the `^`/`$`
//!    anchors a model writes to demand a whole-string match
//!    (`service_common::validation::unanchored`);
//! 4. an enumerated type's value set is listed in the order the front door's own HASH TABLE
//!    of those values is walked (`service_common::validation_message::in_hashed_enum_order`)
//!    — ascending bucket of each value's string hash, and the later-declared of two values
//!    that share a bucket first — which is neither the order the model declares its members
//!    in nor lexicographic;
//! 5. the clause of a member whose value this front door WITHHOLDS states NO value at all
//!    ([`WITHHELD_VALUE_MEMBERS`]), whatever the class of constraint the value broke — an
//!    expression, a length or a value set — because which half a clause states follows the
//!    MEMBER as its own INPUT SHAPE declares it, so the same member name in another
//!    operation's input is a different member and may state the value. So does the clause of a
//!    member whose value has no TEXT rendering at all — a BLOB, read off the MODEL
//!    ([`BLOB_MEMBERS`]);
//! 5a. a clause about a COLLECTION member's own `@length` quotes the collection the request
//!    carried, including the one it carried no element in, which is quoted as the empty
//!    rendering of its kind (`[]` for a list, `{}` for a map) — the value half is dropped
//!    only for a member rule 5 withholds, because which half a clause states follows the
//!    MEMBER and not the kind of shape or the constraint class;
//! 6. a constraint broken by an ELEMENT of a list member is stated AT THAT LIST MEMBER — no
//!    element position and no `member` step in the path — quoting the whole list the request
//!    carried and nesting the ELEMENT SHAPE'S WHOLE declared constraint set inside
//!    `Member must satisfy constraint: [ … ]` ([`element_set`]). The set is the element
//!    shape's, not just the constraint that happened to fail, so a request breaking two of an
//!    element's constraints — or carrying two offending elements — is ONE validation error
//!    about one member; it is read off the MODEL ([`input_schemas`]) because a violation
//!    carries only what failed. A constraint broken by the list ITSELF (its `@length`, its
//!    `@uniqueItems`), and one broken by a member INSIDE a structure element, keep their own
//!    clause and their own path.
//! 6a. a constraint broken by one of a MAP member's VALUES is likewise stated AT THAT MAP
//!    MEMBER — no entry key in the path — quoting the whole map the request carried and
//!    nesting the VALUE SHAPE'S WHOLE declared constraint set inside
//!    `Map value must satisfy constraint: [ … ]`, so one offending map is ONE validation error
//!    however many of its entries broke it. The clause is built by the layer holding the
//!    request ([`crate::service`] through
//!    `service_common::submitted_collections::stated_map_value_clauses`), which is the only
//!    one that can quote the map; a constraint broken by the map ITSELF (its `@length`) keeps
//!    its own clause, and so does one broken by a KEY, which no walk ahead of a handler
//!    reports at all and the handler therefore states
//!    (`crate::state::tag_map_key_refusal`);
//! 7. the CLAUSES of one member are stated in the order this front door states them: the
//!    EXPRESSION the value has to match before every other requirement of that member
//!    (`service_common::validation_message::in_pattern_first_order`), with the members
//!    themselves left where the walk found them.
//!
//! The status (400) and the error code are what the framework already answers a constraint
//! failure with on this `awsJson1_1` service and are restated by that shared renderer, not
//! changed.

use ::std::collections::HashMap;

use ::aws_smithy_schema::Schema;
use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use ::service_common::validation::list_of_element;
use ::smithy_server_runtime::{Refusal, Refused};

/// This service's wording for the violations the framework found against the input shape
/// `input`, or `None` when there is nothing to word (no violations) and for a refusal that is
/// not a constraint failure (an unauthenticated caller keeps the framework's 403 and its
/// wording), which keeps the framework's own.
///
/// `input` is the input shape the violations were found against, and `None` where the seam
/// holds no operation — it decides the clauses of the members one OPERATION's input states
/// differently from another's ([`WITHHELD_VALUE_MEMBERS`]), and nothing else.
///
/// `lists` yields every list of scalar elements the REQUEST carried, keyed by the member path
/// the walk reports that list at and already rendered
/// (`service_common::validation::submitted_lists`) — the value the clause stated at a list
/// member quotes, which no violation carries. It is a closure because it is only read when a
/// violation names a list ELEMENT, so a refusal that has none never reads the request again,
/// and the request-less seam passes one that yields nothing: a clause then keeps the
/// framework's own echo rather than a value the caller never sent.
pub(super) fn refusal(
    input: Option<&Schema>,
    violations: &[Violation],
    lists: impl FnOnce() -> HashMap<String, String>,
    map_values: impl FnOnce() -> HashMap<String, String>,
) -> Option<Refused> {
    // The value set of an enumerated type is re-ordered BEFORE the clauses are rendered, so
    // the clause itself — the member path, the echoed value and the requirement's wording —
    // still comes from the one place that writes it.
    let stated: Vec<Violation> = violations
        .iter()
        .map(::service_common::validation_message::in_hashed_enum_order)
        // A collection the request carried NO element in is quoted as the collection it is:
        // the walk's `<n> items`/`<n> entries` summary names the whole value where that `<n>`
        // is zero, so the clause states it without reading the request back
        // (`service_common::validation_message::quoting_an_empty_submitted_collection`). A
        // collection with elements in it is quoted from the request itself, by the seam that
        // has one ([`crate::service`]).
        .map(::service_common::validation_message::quoting_an_empty_submitted_collection)
        .collect();
    // The CLAUSES of one member are then put in the order this front door states them (rule
    // 7): only their order changes, never a clause.
    let stated: Vec<Violation> = ::service_common::validation_message::in_pattern_first_order(
        &stated,
    )
    .into_iter()
    .cloned()
    .collect();
    let lists = if stated
        .iter()
        .any(|violation| list_of_element(&violation.path).is_some())
    {
        lists()
    } else {
        HashMap::new()
    };
    // A clause stated at a MAP member is asked for only when a violation names an entry of
    // one — a path with a step below the member that is no list element's — so a refusal
    // holding none never reads the request again.
    let map_values = if stated.iter().any(|violation| names_a_map_entry(&violation.path)) {
        map_values()
    } else {
        HashMap::new()
    };
    let input = input.map(|schema| schema.shape_id().shape_name());
    ::service_common::validation_message::aws_validation_refusal_over_collections_stating_quoting_withholding_violations(
        &Refusal::Invalid(stated),
        stated_expression,
        |collection| lists.get(collection).cloned(),
        |violation| withholds_value(input, violation),
        element_set,
        |path| map_values.get(path).cloned(),
    )
}

/// Whether `path` could name an ENTRY of a map member: it carries a step below its first
/// one, and that step is not the `<1-based position>.member` pair a LIST element's path
/// carries. Which members really are maps is the MODEL's
/// (`service_common::submitted_collections::stated_map_value_clauses`, which reads it); this
/// only decides whether that reading is worth making for a refusal at all.
fn names_a_map_entry(path: &str) -> bool {
    path.contains('.') && list_of_element(path).is_none()
}

/// The message this service states for violations a HANDLER collected itself against the
/// input shape `input`, rather than for a refusal the framework's own walk handed over, and
/// `None` when there is nothing to word.
///
/// The same clauses under the same rules through the same [`refusal`], so one broken constraint
/// cannot be worded two ways depending on which layer found it. A handler states the member it
/// collected the violation on, so there is no request to read a list or a map off here.
pub(crate) fn stated_message(input: &Schema, violations: &[Violation]) -> Option<String> {
    refusal(Some(input), violations, HashMap::new, HashMap::new).map(|refused| refused.message)
}

/// The requirement the clause stated at the list member `collection` nests: every constraint
/// the ELEMENT shape declares, in the order a clause states them, inside
/// `Member must satisfy constraint: [ … ]` — and `None` for a member no input shape declares
/// element constraints for, whose violations keep the framework's own per-element clause.
///
/// The constraints come from the MODEL ([`input_schemas`]), because a violation carries only
/// the one that failed; each sentence is the framework's own
/// (`service_common::validation_message::requirement`) so a nested requirement reads exactly
/// like one a reported member gets, with this service's two renderings applied to it: an
/// expression as the front door publishes it ([`stated_expression`]) and an enumerated value
/// set in the order the front door lists one (rule 4 above).
fn element_set(collection: &str) -> Option<String> {
    use ::service_common::validation_message::{
        element_set_requirement, hashed_enum_order, requirement,
    };
    let declared =
        ::service_common::validation_message::element_constraint_set(&input_schemas(), collection)?;
    let requirements: Vec<String> = declared
        .into_iter()
        .map(|kind| match kind {
            ViolationKind::Pattern(pattern) => {
                requirement(ViolationKind::Pattern(stated_expression(&pattern)))
            }
            ViolationKind::EnumValue(values) => requirement(ViolationKind::EnumValue(
                hashed_enum_order(&values)
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
            )),
            other => requirement(other),
        })
        .collect();
    Some(element_set_requirement(&requirements))
}

/// Every INPUT shape of this service, as the generated schema statics.
///
/// ALL of them, not the ones one report happened to cite: an element constraint set is a
/// property of an input shape, so leaving an operation out would silently word its list
/// clauses with less than the model declares. Regenerate with
/// `grep -h 'const INPUT_SCHEMA' src/ops/*.rs`, which names exactly these statics; an input
/// shape missing from this list is not a wrong clause, only a clause that keeps the
/// framework's per-element wording.
fn input_schemas() -> Vec<&'static Schema> {
    use crate::ops::types as t;
    vec![
        t::ADD_TAGS_TO_STREAM_INPUT_SCHEMA,
        t::CREATE_CHANNEL_INPUT_SCHEMA,
        t::CREATE_STREAM_INPUT_SCHEMA,
        t::DECREASE_STREAM_RETENTION_PERIOD_INPUT_SCHEMA,
        t::DELETE_CHANNEL_INPUT_SCHEMA,
        t::DELETE_RESOURCE_POLICY_INPUT_SCHEMA,
        t::DELETE_STREAM_INPUT_SCHEMA,
        t::DEREGISTER_STREAM_CONSUMER_INPUT_SCHEMA,
        t::DESCRIBE_ACCOUNT_SETTINGS_INPUT_SCHEMA,
        t::DESCRIBE_CHANNEL_INPUT_SCHEMA,
        t::DESCRIBE_LIMITS_INPUT_SCHEMA,
        t::DESCRIBE_STREAM_CONSUMER_INPUT_SCHEMA,
        t::DESCRIBE_STREAM_INPUT_SCHEMA,
        t::DESCRIBE_STREAM_SUMMARY_INPUT_SCHEMA,
        t::DISABLE_ENHANCED_MONITORING_INPUT_SCHEMA,
        t::ENABLE_ENHANCED_MONITORING_INPUT_SCHEMA,
        t::GET_RECORDS_INPUT_SCHEMA,
        t::GET_RESOURCE_POLICY_INPUT_SCHEMA,
        t::GET_SHARD_ITERATOR_INPUT_SCHEMA,
        t::INCREASE_STREAM_RETENTION_PERIOD_INPUT_SCHEMA,
        t::LIST_CHANNELS_INPUT_SCHEMA,
        t::LIST_SHARDS_INPUT_SCHEMA,
        t::LIST_STREAMS_INPUT_SCHEMA,
        t::LIST_STREAM_CONSUMERS_INPUT_SCHEMA,
        t::LIST_TAGS_FOR_RESOURCE_INPUT_SCHEMA,
        t::LIST_TAGS_FOR_STREAM_INPUT_SCHEMA,
        t::MERGE_SHARDS_INPUT_SCHEMA,
        t::PUT_RECORDS_INPUT_SCHEMA,
        t::PUT_RECORD_INPUT_SCHEMA,
        t::PUT_RESOURCE_POLICY_INPUT_SCHEMA,
        t::REGISTER_STREAM_CONSUMER_INPUT_SCHEMA,
        t::REMOVE_TAGS_FROM_STREAM_INPUT_SCHEMA,
        t::SPLIT_SHARD_INPUT_SCHEMA,
        t::START_STREAM_ENCRYPTION_INPUT_SCHEMA,
        t::STOP_STREAM_ENCRYPTION_INPUT_SCHEMA,
        t::TAG_RESOURCE_INPUT_SCHEMA,
        t::UNTAG_RESOURCE_INPUT_SCHEMA,
        t::UPDATE_ACCOUNT_SETTINGS_INPUT_SCHEMA,
        t::UPDATE_CHANNEL_INPUT_SCHEMA,
        t::UPDATE_MAX_RECORD_SIZE_INPUT_SCHEMA,
        t::UPDATE_SHARD_COUNT_INPUT_SCHEMA,
        t::UPDATE_STREAM_MODE_INPUT_SCHEMA,
        t::UPDATE_STREAM_RECORD_DISTRIBUTION_STRATEGY_INPUT_SCHEMA,
        t::UPDATE_STREAM_WARM_THROUGHPUT_INPUT_SCHEMA,
    ]
}

/// The members whose clause states NO value: the member path is named, the requirement is
/// named, and neither the submitted bytes nor the `null` an absent member is stated with
/// appears.
///
/// Each row names the member and the INPUT SHAPE it belongs to, `None` where the member is
/// stated the same way in every input that declares one of that name. Which half a clause
/// states follows the member AS ITS OWN INPUT SHAPE DECLARES IT: the record distribution
/// strategy is withheld at the update that sets it alone, while the create that names one at
/// stream creation echoes the value it carried — the same name, the same target shape and the
/// same constraint class, stated differently because they are two members. A channel's name, a
/// channel's ARN, a channel listing's stream filter, a destination's expected bucket owner and
/// a delivery destination's error output prefix
/// are withheld wherever they appear: a refusal of a `ChannelName` or a `ChannelARN` outside
/// its expression — or past its length — of a `StreamFilter` outside its length, and of an
/// `ExpectedBucketOwner` or an `ErrorOutputPrefix` outside its length or its expression names
/// the member and the
/// requirement alone. The expected owner is "the Amazon Web Services account ID of the expected
/// owner of the destination bucket" (`S3StorageConfiguration$ExpectedBucketOwner`), and an
/// account identifier is a value this service keeps out of its error text, whichever
/// configuration of whichever operation carried it. Every other member, the `ConsumerARN` of a
/// consumer operation, the resource ARN a tagging call carries, every other enumerated member
/// (a stream mode, an iterator type, a commitment status) and the metric list an
/// enhanced-monitoring change carries included, is quoted back with the value that was
/// submitted — a LIST member with the list itself, the empty one included — so the set is a
/// property of the MEMBER and not of the constraint class, of the kind of shape or of the
/// request.
///
/// The usual source for this set is the model, which marks a member whose value is not to be
/// disclosed `@sensitive` — `service_common::sensitive_members::WithheldMembers::from_model`
/// answers that for a service, and is what to reach for the moment this model marks one. It
/// cannot answer these rows: this model marks no member `@sensitive`, so the set is this
/// service's recorded behaviour and lives here. The path rule below is the shared one's, so
/// the two cannot disagree about which clause a member's name decides.
const WITHHELD_VALUE_MEMBERS: &[(Option<&str>, &str)] = &[
    (None, "channelARN"),
    (None, "channelName"),
    (None, "errorOutputPrefix"),
    (None, "expectedBucketOwner"),
    (None, "streamFilter"),
    (
        Some("UpdateStreamRecordDistributionStrategyInput"),
        "recordDistributionStrategy",
    ),
];

/// Whether the clause for `violation`, found against the input shape named `input`, states no
/// value.
///
/// TWO rules, and neither is about the class of constraint that was broken:
///
/// * the member is one this front door withholds the value of
///   ([`WITHHELD_VALUE_MEMBERS`]);
/// * the member's value has no TEXT rendering at all — a BLOB, read off the MODEL
///   ([`BLOB_MEMBERS`]) rather than off what the walk stored, so a caller's own string can
///   never be taken for one. A clause about one states the member and the requirement alone,
///   which is how this service already words the blob bound it applies itself
///   ([`crate::state::data_too_long_message`]), so a bound the model carries and one the
///   service applies read alike.
fn withholds_value(input: Option<&str>, violation: &Violation) -> bool {
    blob_member(&violation.path) || withheld_member(input, &violation.path)
}

/// The members of this service's input shapes whose value is a BLOB, as a violation path
/// spells them, read off the generated schemas rather than listed by hand.
///
/// Looked up over the TOP-LEVEL members of every input shape ([`input_schemas`]), the same
/// reading every other use of those schemas makes
/// (`service_common::validation_message::element_constraint_set`): a blob nested inside a
/// structure — a batch entry's own `Data` — is reached by the same member NAME, which is what
/// [`blob_member`] matches on.
static BLOB_MEMBERS: ::std::sync::LazyLock<Vec<String>> = ::std::sync::LazyLock::new(|| {
    let mut members: Vec<String> = input_schemas()
        .iter()
        .flat_map(|schema| Schema::members(schema))
        .filter(|member| member.shape_type() == ::aws_smithy_schema::ShapeType::Blob)
        .filter_map(|member| {
            member
                .member_name()
                .map(::aws_smithy_schema_server::constraints::path::member)
        })
        .collect();
    members.sort();
    members.dedup();
    members
});

/// Whether `path` names a BLOB member, or something inside one.
///
/// ANY segment decides, exactly as [`withheld_member`] reads one: the walk spells a path in
/// lowerCamel with a `<1-based index>.member` step from a collection into one of its elements,
/// so a batch entry's blob (`records.<n>.member.data`) is the same member as the one a
/// single-record write carries.
fn blob_member(path: &str) -> bool {
    path.split('.')
        .any(|segment| BLOB_MEMBERS.iter().any(|member| member == segment))
}

/// Whether the member at `path` of the input shape named `input` is one
/// [`WITHHELD_VALUE_MEMBERS`] names.
///
/// ANY segment decides, not only the last: what sits under such a member is part of that
/// member's value. The validating walk spells a path in lowerCamel, with a `<1-based
/// index>.member` step from a collection into one of its elements, so splitting on `.`
/// reaches every segment of it.
///
/// A row that names an input shape is read only for THAT input, so a seam holding no
/// operation (`None`) withholds exactly the members withheld in every input.
fn withheld_member(input: Option<&str>, path: &str) -> bool {
    path.split('.').any(|segment| {
        WITHHELD_VALUE_MEMBERS.iter().any(|(shape, member)| {
            *member == segment && shape.is_none_or(|shape| input == Some(shape))
        })
    })
}

/// The expressions this service's front door publishes for a value that has to match one,
/// keyed by the expression the model declares (anchors already dropped, see
/// [`stated_expression`]).
///
/// A row exists only where the two differ. The consumer-ARN grammar is one such: the front
/// door publishes it with the leading `^` the whole-value match is written with, so a clause
/// about a `ConsumerARN` quotes an expression that still carries that anchor, while the
/// stream-, channel- and resource-ARN expressions — the resource one listing every class of
/// Kinesis resource a tagging call may name (stream, channel and queue) — are published
/// anchor-free and so keep the model's own expression unanchored. The two NUMERIC grammars are
/// the other kind of row: a sequence number and a hash key are published exactly as the model
/// declares them, the `^`/`$` pair included, so a clause about a `SequenceNumber` member (a
/// starting sequence number, a sequence number for ordering, a starting position's sequence
/// number) or a `HashKey` member (an explicit hash key, a new starting hash key) quotes an
/// expression anchored at both ends — which is the grammar a caller compiling it has to apply
/// to the WHOLE value. Only the expression REPORTED
/// comes from here; which values are ACCEPTED is the model's `@pattern`, which is what the
/// framework's walk checks, so a row can never widen or narrow what the service admits.
const STATED_EXPRESSIONS: &[(&str, &str)] = &[
    (
        r"(arn):aws.*:kinesis:.*:\d{12}:.*stream\/[a-zA-Z0-9_.-]+\/consumer\/[a-zA-Z0-9_.-]+:[0-9]+",
        r"^(arn):aws.*:kinesis:.*:\d{12}:.*stream\/[a-zA-Z0-9_.-]+\/consumer\/[a-zA-Z0-9_.-]+:[0-9]+",
    ),
    // `SequenceNumber` (`smithy_query(query="shape",shape="com.amazonaws.kinesis#SequenceNumber")`).
    (
        r"(0|([1-9]\d{0,128}))",
        r"^(0|([1-9]\d{0,128}))$",
    ),
    // `HashKey` (`smithy_query(query="shape",shape="com.amazonaws.kinesis#HashKey")`).
    (r"(0|([1-9]\d{0,38}))", r"^(0|([1-9]\d{0,38}))$"),
];

/// The expression a clause quotes for the modelled `pattern`: the expression the front door
/// publishes for it ([`STATED_EXPRESSIONS`]), and for one it publishes no differently the
/// model's own without the `^`/`$` pair a model writes around a whole-value match.
///
/// `pub(super)` because a clause stated at a COLLECTION member nests the requirements of the
/// shape its elements or values target, and the layer that builds such a clause from the
/// request ([`crate::service`]) renders the expression in it the same way — one rendering for
/// the service, wherever a clause quotes one.
pub(super) fn stated_expression(pattern: &str) -> String {
    let unanchored = ::service_common::validation::unanchored(pattern);
    STATED_EXPRESSIONS
        .iter()
        .find(|(modelled, _)| *modelled == unanchored)
        .map_or(unanchored, |(_, stated)| (*stated).to_string())
}

#[cfg(test)]
mod tests {
    //! The clause rules this module owns, each over a SET of inputs rather than the one
    //! recorded case. The same rules are pinned on the wire, through real requests, in
    //! `tests/all/constraint_refusal_wording.rs`.

    use super::*;
    use ::aws_smithy_schema_server::constraints::ViolationKind;
    use ::smithy_server_runtime::Service;

    /// This service's Smithy model, as it ships beside this crate. Read at test time rather
    /// than embedded: it is megabytes of JSON that no non-test build needs.
    const MODEL_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/com-amazonaws-kinesis-kinesis-20131202.json"
    );

    /// One violation of `kind` at `path`, carrying `value` as its echo.
    fn violation(path: &str, kind: ViolationKind, value: Option<&str>) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: value.map(str::to_string),
            sensitive: false,
        }
    }

    /// The message [`refusal`] states for one violation found against the input shape `input`
    /// (`None` where the seam holds no operation), with no request to read a list off.
    fn stated_in(input: Option<&Schema>, violation: Violation) -> String {
        refusal(input, &[violation], HashMap::new, HashMap::new)
            .expect("a constraint refusal is stated")
            .message
    }

    /// [`stated_in`] for a violation found against an input shape no row of
    /// [`WITHHELD_VALUE_MEMBERS`] names, which is every rule but that table's.
    fn stated(violation: Violation) -> String {
        stated_in(None, violation)
    }

    /// A `@pattern` is quoted as the front door publishes it: without the whole-value anchors
    /// a model writes the total match with for every expression published anchor-free, and
    /// with the leading one for the consumer-ARN grammar the front door publishes anchored.
    #[test]
    fn a_pattern_is_quoted_as_the_front_door_publishes_it() {
        // (case, modelled pattern, quoted expression). Source: `smithy_query(query="shape",
        // shape="com.amazonaws.kinesis#<Shape>")` for each.
        let rows: [(&str, &str, &str); 7] = [
            ("ChannelName", r"^[a-zA-Z0-9_.-]+$", r"[a-zA-Z0-9_.-]+"),
            (
                "StreamId",
                r"^[a-z0-9]{20}-[a-z0-9]{3}$",
                r"[a-z0-9]{20}-[a-z0-9]{3}",
            ),
            (
                "StreamARN",
                r"^arn:aws.*:kinesis:.*:\d{12}:stream/\S+$",
                r"arn:aws.*:kinesis:.*:\d{12}:stream/\S+",
            ),
            (
                "ConsumerARN",
                r"^(arn):aws.*:kinesis:.*:\d{12}:.*stream\/[a-zA-Z0-9_.-]+\/consumer\/[a-zA-Z0-9_.-]+:[0-9]+$",
                r"^(arn):aws.*:kinesis:.*:\d{12}:.*stream\/[a-zA-Z0-9_.-]+\/consumer\/[a-zA-Z0-9_.-]+:[0-9]+",
            ),
            // The two numeric grammars are published as declared, both anchors included.
            (
                "SequenceNumber",
                r"^(0|([1-9]\d{0,128}))$",
                r"^(0|([1-9]\d{0,128}))$",
            ),
            ("HashKey", r"^(0|([1-9]\d{0,38}))$", r"^(0|([1-9]\d{0,38}))$"),
            // An expression with no anchors at all is quoted as written.
            ("an unanchored expression", r"[a-z]+", r"[a-z]+"),
        ];

        for (case, modelled, quoted) in rows {
            assert_eq!(
                stated_expression(modelled),
                quoted,
                "case {case:?}: expected the expression quoted as {quoted:?}"
            );
        }
    }

    /// Every row of the published-expression table is keyed by an expression this model really
    /// declares, and the resource-ARN expression is reported with every resource class the
    /// front door admits.
    #[test]
    fn a_published_expression_is_keyed_by_one_the_model_declares() {
        let model = std::fs::read_to_string(MODEL_PATH)
            .expect("the model that generated this crate ships beside it");
        for (modelled, stated) in STATED_EXPRESSIONS {
            assert!(
                model.contains(&modelled.replace('\\', "\\\\")),
                "case {modelled:?}: a stated expression is keyed by one the model declares"
            );
            assert_eq!(
                stated_expression(&format!("^{modelled}$")),
                *stated,
                "case {modelled:?}: expected it reported as {stated:?}"
            );
        }
        // The expression itself, whatever the table holds: the classes of Kinesis resource a
        // tagging call may name are a stream, a channel and a queue, which is what the model
        // declares (`smithy_query(query="shape",shape="ResourceARN")`) and so what a clause
        // quotes.
        let modelled = r"^arn:aws.*:kinesis:.*:\d{12}:.*(stream|channel|queue)/\S+$";
        assert!(
            model.contains(&modelled.replace('\\', "\\\\")),
            "case the resource-ARN expression: expected the model to declare {modelled:?}"
        );
        assert_eq!(
            stated_expression(modelled),
            r"arn:aws.*:kinesis:.*:\d{12}:.*(stream|channel|queue)/\S+",
            "the resource-ARN expression names the stream, channel and queue classes"
        );
    }

    /// An enumerated type's value set is listed in the order the front door walks its own
    /// hash table of those values — neither the order the model declares them in nor
    /// lexicographic — whatever the type and whatever member carries it.
    #[test]
    fn an_enum_value_set_is_listed_in_the_front_doors_table_order() {
        // (case, the set as the model declares it, the set as a clause lists it). The declared
        // halves are the model's own: `smithy_query(query="shape",
        // shape="com.amazonaws.kinesis#<Enum>")`. The stated halves follow the one order
        // `service_common::validation_message::in_hashed_enum_order` derives from the values
        // themselves, so no row is a case of its own.
        let rows: [(&str, &[&str], &str); 7] = [
            ("StreamMode", &["PROVISIONED", "ON_DEMAND"], "[ON_DEMAND, PROVISIONED]"),
            (
                "EncryptionType",
                &["NONE", "KMS"],
                "[KMS, NONE]",
            ),
            (
                // Lexicographic and the table's order agree on neither of these two.
                "MinimumThroughputBillingCommitmentInputStatus",
                &["ENABLED", "DISABLED"],
                "[ENABLED, DISABLED]",
            ),
            (
                "MinimumThroughputBillingCommitmentOutputStatus",
                &["ENABLED", "DISABLED", "ENABLED_UNTIL_EARLIEST_ALLOWED_END"],
                "[ENABLED, ENABLED_UNTIL_EARLIEST_ALLOWED_END, DISABLED]",
            ),
            (
                "ShardIteratorType",
                &[
                    "AT_SEQUENCE_NUMBER",
                    "AFTER_SEQUENCE_NUMBER",
                    "TRIM_HORIZON",
                    "LATEST",
                    "AT_TIMESTAMP",
                ],
                "[AFTER_SEQUENCE_NUMBER, LATEST, AT_TIMESTAMP, AT_SEQUENCE_NUMBER, TRIM_HORIZON]",
            ),
            (
                // A set holding two PAIRS of values that share a bucket, so the within-bucket
                // half of the order is exercised too: the later-declared of the two is stated
                // first.
                "ShardFilterType",
                &[
                    "AFTER_SHARD_ID",
                    "AT_TRIM_HORIZON",
                    "FROM_TRIM_HORIZON",
                    "AT_LATEST",
                    "AT_TIMESTAMP",
                    "FROM_TIMESTAMP",
                ],
                "[FROM_TIMESTAMP, AT_TIMESTAMP, AT_TRIM_HORIZON, AT_LATEST, FROM_TRIM_HORIZON, \
                 AFTER_SHARD_ID]",
            ),
            (
                "MetricsName",
                &[
                    "IncomingBytes",
                    "IncomingRecords",
                    "OutgoingBytes",
                    "OutgoingRecords",
                    "WriteProvisionedThroughputExceeded",
                    "ReadProvisionedThroughputExceeded",
                    "IteratorAgeMilliseconds",
                    "ALL",
                ],
                "[ALL, IteratorAgeMilliseconds, IncomingBytes, \
                 WriteProvisionedThroughputExceeded, OutgoingRecords, \
                 ReadProvisionedThroughputExceeded, IncomingRecords, OutgoingBytes]",
            ),
        ];

        for (case, declared, listed) in rows {
            let declared: Vec<String> = declared.iter().map(|value| (*value).to_string()).collect();
            let message = stated(violation(
                "member",
                ViolationKind::EnumValue(declared),
                Some("NOPE"),
            ));
            let expected = format!(
                "1 validation error detected: Value 'NOPE' at 'member' failed to satisfy \
                 constraint: Member must satisfy enum value set: {listed}"
            );
            assert_eq!(
                message, expected,
                "case {case:?}: expected the value set listed as {listed:?}"
            );
        }

        // The same set at the member whose value this front door withholds: the listing is
        // the same and the value half is gone, because which half a clause states follows the
        // member rather than the constraint class. The CREATE that names a strategy at stream
        // creation declares a member of its own, which states the value.
        let strategy_set = || {
            ViolationKind::EnumValue(
                ["AUTO", "USER_PARTITION_KEY"]
                    .iter()
                    .map(|value| (*value).to_string())
                    .collect(),
            )
        };
        let requirement =
            "failed to satisfy constraint: Member must satisfy enum value set: \
             [AUTO, USER_PARTITION_KEY]";
        // (case, the input shape the violation was found against, the clause's subject half)
        let strategy_inputs: [(&str, &'static Schema, String); 2] = [
            (
                "the update that sets the strategy",
                crate::ops::types::UPDATE_STREAM_RECORD_DISTRIBUTION_STRATEGY_INPUT_SCHEMA,
                "Value at 'recordDistributionStrategy'".to_string(),
            ),
            (
                "the create that names one",
                crate::ops::types::CREATE_STREAM_INPUT_SCHEMA,
                "Value 'ROUND_ROBIN' at 'recordDistributionStrategy'".to_string(),
            ),
        ];
        for (case, input, subject) in strategy_inputs {
            let message = stated_in(
                Some(input),
                violation(
                    "recordDistributionStrategy",
                    strategy_set(),
                    Some("ROUND_ROBIN"),
                ),
            );
            assert_eq!(
                message,
                format!("1 validation error detected: {subject} {requirement}"),
                "case {case:?}: expected the clause to open with {subject:?}, got {message:?}"
            );
        }
    }

    /// The value half of a clause: quoted for every member but the withheld ones — the
    /// channel's name, the channel's ARN, the stream filter, and the record distribution
    /// strategy at the input that withholds it — which state the member and the requirement
    /// alone, whatever the constraint class, and whatever the request carried.
    #[test]
    fn the_value_half_is_quoted_except_for_the_withheld_member() {
        // (case, member path, the value the walk recorded, the clause's subject half)
        let rows: [(&str, &str, Option<&str>, &str); 12] = [
            ("a stream name", "streamName", Some("bad name"), "Value 'bad name' at 'streamName'"),
            (
                "a partition key",
                "records.1.member.partitionKey",
                Some("kkk"),
                "Value 'kkk' at 'records.1.member.partitionKey'",
            ),
            (
                "an absent member",
                "resourceARN",
                None,
                "Value null at 'resourceARN'",
            ),
            (
                "the channel name, present",
                "channelName",
                Some("bad channel name!!"),
                "Value at 'channelName'",
            ),
            (
                "the channel name, absent",
                "channelName",
                None,
                "Value at 'channelName'",
            ),
            (
                "the channel ARN, present",
                "channelARN",
                Some("arn:aws:kinesis:us-east-1:000000000000:channel/one/x"),
                "Value at 'channelARN'",
            ),
            (
                "the channel ARN, absent",
                "channelARN",
                None,
                "Value at 'channelARN'",
            ),
            (
                // The consumer's ARN is the contrast: an ARN member outside the withheld set
                // is echoed like any other value.
                "a consumer ARN",
                "consumerARN",
                Some("not-a-consumer-arn"),
                "Value 'not-a-consumer-arn' at 'consumerARN'",
            ),
            (
                // A LIST member of the withheld set: the kind of shape does not decide the
                // value half either, so the stream filter of a channel listing states none.
                "the channel listing's stream filter, quoted",
                "streamFilter",
                Some("[one, two]"),
                "Value at 'streamFilter'",
            ),
            (
                "the channel listing's stream filter, empty",
                "streamFilter",
                Some("[]"),
                "Value at 'streamFilter'",
            ),
            (
                // An enumerated member withheld at the input that declares it: the strategy
                // the update sets states no value, while the create's member of the same name
                // echoes one (the rows above).
                "the record distribution strategy, present",
                "recordDistributionStrategy",
                Some("ROUND_ROBIN"),
                "Value at 'recordDistributionStrategy'",
            ),
            (
                "the record distribution strategy, absent",
                "recordDistributionStrategy",
                None,
                "Value at 'recordDistributionStrategy'",
            ),
        ];

        for (case, path, value, subject) in rows {
            let message = stated_in(
                Some(crate::ops::types::UPDATE_STREAM_RECORD_DISTRIBUTION_STRATEGY_INPUT_SCHEMA),
                violation(path, ViolationKind::MaxLength(8), value),
            );
            let expected = format!(
                "1 validation error detected: {subject} failed to satisfy constraint: Member \
                 must have length less than or equal to 8"
            );
            assert_eq!(
                message, expected,
                "case {case:?}: expected the clause to open with {subject:?}"
            );
        }
    }

    /// A COLLECTION the request carried no element in is quoted as the collection it is — `[]`
    /// for a list, `{}` for a map — restored from the walk's own size summary, which determines
    /// it completely; a summary of any other size has no elements here to render and keeps the
    /// framework's own text, and a withheld member states no value whatever its summary says.
    #[test]
    fn an_empty_collections_clause_quotes_the_collection_it_is() {
        // (case, member path, the summary the walk stored, the clause's subject half)
        let rows: [(&str, &str, &str, &str); 5] = [
            ("an empty list", "shardLevelMetrics", "0 items", "Value '[]' at 'shardLevelMetrics'"),
            ("an empty batch", "records", "0 items", "Value '[]' at 'records'"),
            ("an empty map", "tags", "0 entries", "Value '{}' at 'tags'"),
            (
                // A summary of a collection that DID carry elements: this layer holds no
                // request to render them from, so the clause keeps the framework's text.
                "a list that carried elements",
                "tagKeys",
                "51 items",
                "Value at 'tagKeys'",
            ),
            (
                "an empty list on a member whose value is withheld",
                "streamFilter",
                "0 items",
                "Value at 'streamFilter'",
            ),
        ];

        for (case, path, stored, subject) in rows {
            let message = stated(violation(path, ViolationKind::MinLength(1), Some(stored)));
            let expected = format!(
                "1 validation error detected: {subject} failed to satisfy constraint: Member \
                 must have length greater than or equal to 1"
            );
            assert_eq!(
                message, expected,
                "case {case:?}: expected the clause to open with {subject:?}"
            );
        }
    }

    /// The CLAUSES of one member are stated expression-first, whatever order the walk found
    /// them in, and the members stay where the walk found them.
    #[test]
    fn the_clauses_of_one_member_state_its_expression_first() {
        /// The requirement halves the rows below expect, in the order they are expected in.
        fn stated_clauses(violations: &[Violation]) -> Vec<String> {
            /// How the framework separates a clause's member half from its requirement.
            const SEPARATOR: &str = "failed to satisfy constraint: ";

            let message = refusal(None, violations, HashMap::new, HashMap::new)
                .expect("a constraint refusal is stated")
                .message;
            message
                .split(SEPARATOR)
                .skip(1)
                .map(|requirement| {
                    requirement
                        .split_once("; Value ")
                        .map_or(requirement, |(stated, _)| stated)
                        .to_string()
                })
                .collect()
        }

        let pattern = || ViolationKind::Pattern(r"^[a-zA-Z0-9_.-]+$".to_string());
        let expression = "Member must satisfy regular expression pattern: [a-zA-Z0-9_.-]+";
        let floor = "Member must have length greater than or equal to 1";
        let ceiling = "Member must have length less than or equal to 128";

        // (case, the violations in the order the walk found them, the requirements in the
        // order the clauses state them). The rows differ along which requirement the
        // expression is reported beside, how many clauses one member earns, and how many
        // members one refusal names.
        let rows: Vec<(&str, Vec<Violation>, Vec<&str>)> = vec![
            (
                "a length floor found before the expression",
                vec![
                    violation("streamName", ViolationKind::MinLength(1), Some("")),
                    violation("streamName", pattern(), Some("")),
                ],
                vec![expression, floor],
            ),
            (
                "a length ceiling found before the expression",
                vec![
                    violation("shardId", ViolationKind::MaxLength(128), Some("bad id")),
                    violation("shardId", pattern(), Some("bad id")),
                ],
                vec![expression, ceiling],
            ),
            (
                "the expression found first already",
                vec![
                    violation("streamName", pattern(), Some("")),
                    violation("streamName", ViolationKind::MinLength(1), Some("")),
                ],
                vec![expression, floor],
            ),
            (
                // TWO members: each member's own clauses are ordered, and the members keep
                // the order the walk reported them in.
                "two members, one of them breaking two constraints",
                vec![
                    violation("shardId", ViolationKind::MaxLength(128), Some("bad id")),
                    violation("streamName", ViolationKind::MinLength(1), Some("")),
                    violation("streamName", pattern(), Some("")),
                ],
                vec![ceiling, expression, floor],
            ),
        ];

        for (case, violations, expected) in rows {
            let stated = stated_clauses(&violations);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected the requirements stated as {expected:?}, got {stated:?}"
            );
        }
    }

    /// A clause about a member whose value has no text rendering — a BLOB, read off the model
    /// — states no value at all, whichever member carries it and whatever the walk stored;
    /// every other member's clause quotes what was submitted.
    #[test]
    fn a_blobs_clause_states_no_value() {
        // (case, member path, the rendering the walk stored, the clause's subject half)
        let rows: [(&str, &str, &str, &str); 5] = [
            (
                "a record's data",
                "data",
                "10485761 bytes",
                "Value at 'data'",
            ),
            (
                "a batch entry's data",
                "records.2.member.data",
                "1048577 bytes",
                "Value at 'records.2.member.data'",
            ),
            (
                // Whatever the walk stored: the member is a blob either way, so there is no
                // rendering for its clause to quote.
                "a blob the walk rendered as a buffer",
                "data",
                "[120, 120]",
                "Value at 'data'",
            ),
            (
                // The contrast: a STRING member whose value merely looks like the walk's own
                // summary of a blob is a caller's own text, and is quoted.
                "a string that reads like a byte summary",
                "partitionKey",
                "99999999 bytes",
                "Value '99999999 bytes' at 'partitionKey'",
            ),
            (
                "another string of the same shape",
                "partitionKey",
                "5 bytes",
                "Value '5 bytes' at 'partitionKey'",
            ),
        ];

        for (case, path, stored, subject) in rows {
            let message = stated(violation(path, ViolationKind::MaxLength(16), Some(stored)));
            let expected = format!(
                "1 validation error detected: {subject} failed to satisfy constraint: Member \
                 must have length less than or equal to 16"
            );
            assert_eq!(
                message, expected,
                "case {case:?}: expected the clause to open with {subject:?}"
            );
        }
    }

    /// The constraint set a clause nests at a MAP member is the one the MODEL declares for
    /// that map's VALUE shape, read off this service's own input schemas — so the clause the
    /// seam states for an offending entry lists both of the value shape's bounds.
    #[test]
    fn a_map_members_value_set_is_read_off_the_model() {
        // Every input of this service that declares a `TagMap` member, and the set a clause
        // nests at it: `TagValue` is `@length 0..256`
        // (`smithy_query(query="shape",shape="com.amazonaws.kinesis#TagMap")`).
        let declared = ::service_common::validation_message::element_constraint_set(
            &input_schemas(),
            "tags",
        )
        .expect("the model declares the tag map's value constraints");
        assert_eq!(
            declared,
            vec![ViolationKind::MaxLength(256), ViolationKind::MinLength(0)],
            "expected the tag map's value bounds in the order a clause states them, got \
             {declared:?}"
        );
    }

    /// The blob members a clause states no value for are read off the MODEL: the one blob
    /// shape this service declares, reached through the one member name its inputs carry it
    /// under (`smithy_query(query="operation",operation="PutRecord")` -> `Data` (blob),
    /// `smithy_query(query="shape",shape="com.amazonaws.kinesis#PutRecordsRequestEntry")` ->
    /// `Data`).
    #[test]
    fn the_blob_members_are_read_off_the_model() {
        assert_eq!(
            *BLOB_MEMBERS,
            vec!["data".to_string()],
            "expected the model's blob members, got {:?}",
            *BLOB_MEMBERS
        );
    }

    /// A refusal with nothing to word, and one that is not a constraint failure at all, keep
    /// the framework's own wording.
    #[test]
    fn a_refusal_this_service_does_not_word_keeps_the_frameworks_wording() {
        assert!(
            refusal(None, &[], HashMap::new, HashMap::new).is_none(),
            "case no violations: expected the framework's own wording"
        );
        assert!(
            super::super::EmulatedService::new(std::sync::Arc::new(
                ::engine::InMemoryEngine::new()
            ))
            .override_refusal(&Refusal::Unauthenticated)
            .is_none(),
            "case an unauthenticated caller: expected the framework's own 403 wording"
        );
    }
}
