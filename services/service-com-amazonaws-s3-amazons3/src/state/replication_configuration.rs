// SPDX-License-Identifier: CC0-1.0

//! What a submitted `ReplicationConfiguration` has to SAY before S3 records it.
//!
//! `PutBucketReplication` takes the configuration as its whole payload, so the container the
//! request carries is the one the bucket then replicates under — and S3 refuses, before
//! anything is written, a container that asks for a replication it cannot carry out. This
//! module is the reading of the rules that are decided on the REQUEST alone: the rules whose
//! answer needs the store (a destination bucket that is not there, one that keeps no object
//! versions) stay with the operation, which is the only place that holds it.
//!
//! One place for them, because each rule is one sentence of the published schema and several
//! of them are about the configuration as a WHOLE — the rule ids, the prefixes two rules
//! name — rather than about one member, so they cannot be read member by member where each
//! member is bound.

use crate::ops::types::{
    Destination, Metrics, ReplicationConfiguration, ReplicationRule, ReplicationRuleAndOperator,
    ReplicationRuleFilter, ReplicationRuleNotOperator, ReplicationTimeValue, Tag,
};

/// The refusal a submitted replication configuration earns: the S3 error code, the HTTP
/// status it is rendered with, the sentence beside it, and — for a refusal S3 names the
/// offending member of the request in — the `<ArgumentName>` / `<ArgumentValue>` pair.
///
/// Handed back rather than answered here, because the operation owns its error channel; these
/// fields are everything that channel needs to render the refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicationConfigurationRefusal {
    /// The S3 error code, one of the codes this service publishes for a client fault.
    pub code: &'static str,
    /// The HTTP status that code is rendered with — 400 for every rule read here.
    pub status: u16,
    /// The `<Message>` S3 states the code with.
    pub message: String,
    /// The request field the refusal is ABOUT, as the schema names the element — the
    /// `<ArgumentName>` of S3's `InvalidArgument` document — or `None` for a refusal that
    /// names none. Set only on an `InvalidArgument`, which is the document that carries the
    /// pair.
    pub argument_name: Option<&'static str>,
    /// The value that field carried, as the request spelled it, for the `<ArgumentValue>`
    /// beside [`Self::argument_name`].
    pub argument_value: Option<String>,
}

impl ReplicationConfigurationRefusal {
    /// A configuration S3 cannot carry out: `InvalidRequest`, the code every semantic rule
    /// below is refused under.
    fn invalid_request(message: impl Into<String>) -> Self {
        Self {
            code: super::INVALID_REQUEST_CODE,
            status: super::INVALID_REQUEST_STATUS,
            message: message.into(),
            argument_name: None,
            argument_value: None,
        }
    }

    /// A MEMBER carrying a value that is not one for it: `InvalidArgument`, the code the
    /// member-shaped rules below are refused under.
    fn invalid_argument(message: impl Into<String>) -> Self {
        Self {
            code: super::INVALID_ARGUMENT_CODE,
            status: super::INVALID_ARGUMENT_STATUS,
            message: message.into(),
            argument_name: None,
            argument_value: None,
        }
    }

    /// The same refusal, naming the member it is about in the `<ArgumentName>` /
    /// `<ArgumentValue>` pair S3's `InvalidArgument` document carries beside its sentence:
    /// the sentence states the RULE the value broke, so the pair is what says which member of
    /// a configuration of many rules the caller has to change.
    fn naming(mut self, member: &'static str, value: impl Into<String>) -> Self {
        self.argument_name = Some(member);
        self.argument_value = Some(value.into());
        self
    }

    /// The same refusal, naming in `<ArgumentName>` the member it is about and echoing no
    /// value beside it: the member at fault is a CONTAINER of the configuration rather than a
    /// value the request spelled, so there is nothing for an `<ArgumentValue>` to carry.
    fn naming_member(mut self, member: &'static str) -> Self {
        self.argument_name = Some(member);
        self
    }

    /// A document the published schema does not admit, under that code's own fixed sentence.
    fn malformed_xml() -> Self {
        Self {
            code: super::MALFORMED_XML_CODE,
            status: super::MALFORMED_XML_STATUS,
            message: super::MALFORMED_XML_MESSAGE.to_string(),
            argument_name: None,
            argument_value: None,
        }
    }
}

/// The refusal `configuration` earns on the request alone — or `None` for one every rule read
/// here admits.
///
/// The CONTAINER as it parsed; the rule that is about the elements the caller SPELLED is
/// [`replication_document_refusal`], read over the bytes and answered ahead of this one.
///
/// The FIRST fault in document order answers, the way every other refusal of this service
/// names one.
#[must_use]
pub fn replication_configuration_refusal(
    configuration: &ReplicationConfiguration,
) -> Option<ReplicationConfigurationRefusal> {
    for rule in &configuration.rules {
        if let Some(refusal) = rule_refusal(rule) {
            return Some(refusal);
        }
    }
    overlapping_prefixes(&configuration.rules).map(|(first, second)| {
        ReplicationConfigurationRefusal::invalid_request(overlapping_prefixes_message(
            &first, &second,
        ))
    })
}

/// The refusal ONE rule of a configuration earns, or `None` for a rule every rule read here
/// admits.
fn rule_refusal(rule: &ReplicationRule) -> Option<ReplicationConfigurationRefusal> {
    // "A unique identifier for the rule. The maximum value is 255 characters"
    // (`ReplicationRule$ID`): the identifier is the handle a caller names this rule by, so a
    // value past that bound, or one carrying a character outside the ASCII an identifier is
    // written in, identifies no rule — a value that is not one for the member carrying it,
    // which S3 reports naming that member and echoing what it carried.
    if let Some(id) = rule.id.as_deref() {
        if !id.is_ascii() {
            return Some(
                ReplicationConfigurationRefusal::invalid_argument(NON_ASCII_RULE_ID_MESSAGE)
                    .naming(RULE_ID_ELEMENT, id),
            );
        }
        if id.chars().count() > MAX_RULE_ID_CHARS {
            return Some(
                ReplicationConfigurationRefusal::invalid_argument(rule_id_length_message())
                    .naming(RULE_ID_ELEMENT, id),
            );
        }
    }

    // The two SCHEMAS of a replication rule scope it two ways: the deprecated bare `Prefix`
    // ("an object key name prefix that identifies the object or objects to which the rule
    // applies", `ReplicationRule$Prefix`) is the earlier one, and `Filter` ("a filter that
    // identifies the subset of objects to which the replication rule applies",
    // `ReplicationRuleFilter`) is the later one — the one whose presence decides which schema
    // the configuration is written in ("if you don't specify the `Filter` element, Amazon S3
    // assumes that the replication configuration is the earlier version, V1",
    // `ReplicaModifications`). A rule naming BOTH is written in neither, and scopes itself
    // twice over: a document the published schema does not admit, which is what
    // `MalformedXML` reports under that code's own published sentence.
    if rule.prefix.is_some() && rule.filter.is_some() {
        return Some(ReplicationConfigurationRefusal::malformed_xml());
    }

    // "If your `Filter` includes a `Tag` element, including within a `Not` or `Or` element,
    // the `DeleteMarkerReplication` `Status` must be set to Disabled, because Amazon S3 does
    // not support replicating delete markers for tag-based rules"
    // (`smithy_query(query="doc",shape="DeleteMarkerReplication")`): a rule selecting objects
    // by tag asks for a delete-marker replication S3 does not perform, because a delete
    // marker carries no tags to select it by.
    if rule
        .filter
        .as_ref()
        .is_some_and(filter_names_a_tag_predicate)
        && super::replication::replicates_delete_markers(rule)
    {
        return Some(ReplicationConfigurationRefusal::invalid_request(
            DELETE_MARKERS_WITH_TAG_FILTER_MESSAGE,
        ));
    }

    destination_refusal(&rule.destination).or_else(|| source_selection_refusal(rule))
}

/// The refusal a rule's `Destination` earns for the values its own members carry.
fn destination_refusal(destination: &Destination) -> Option<ReplicationConfigurationRefusal> {
    // "Destination bucket owner account ID. In a cross-account scenario, if you direct Amazon
    // S3 to change replica ownership to the Amazon Web Services account that owns the
    // destination bucket … this is the account ID of the destination bucket owner"
    // (`Destination$Account`): the member states WHOSE the destination is, so a value stating
    // nothing at all — the element the document spelled empty — names no account, and a value
    // that is not the account the destination really belongs to states an ownership it does
    // not have. This emulator serves one account ([`::engine::emulator_account_id`]), which
    // owns every bucket it holds, so that is the one account a destination of this store can
    // be owned by. Either way the refusal names the member and echoes what it carried.
    if let Some(account) = destination.account.as_deref() {
        if account.is_empty() {
            return Some(
                ReplicationConfigurationRefusal::invalid_argument(
                    INVALID_DESTINATION_ACCOUNT_MESSAGE,
                )
                .naming(DESTINATION_ACCOUNT_ELEMENT, account),
            );
        }
        if account != ::engine::emulator_account_id() {
            return Some(
                ReplicationConfigurationRefusal::invalid_argument(FOREIGN_DESTINATION_OWNER_MESSAGE)
                    .naming(DESTINATION_ACCOUNT_ELEMENT, account),
            );
        }
    }
    replication_time_refusal(destination)
}

/// The refusal a destination's S3 Replication Time Control and replication metrics earn.
///
/// S3 RTC is "a container specifying S3 Replication Time Control (S3 RTC), including whether
/// S3 RTC is enabled and the time when all objects and operations on objects must be
/// replicated. Must be specified together with a `Metrics` block"
/// (`Destination$ReplicationTime`) — those metrics are what MEASURE the control, so a control
/// that is ENABLED beside metrics that are not is the same requirement broken as a control
/// named with no metrics at all, and carries that requirement's own sentence
/// ([`REPLICATION_TIME_AND_METRICS_MESSAGE`]); the control also needs the threshold those
/// metrics report against. And the time a `ReplicationTimeValue` states has one published
/// value: "contains an integer specifying time in minutes. Valid value: 15"
/// (`ReplicationTimeValue$Minutes`).
///
/// A container named with the other one MISSING is the same rule read over the absence, which
/// the operation answers where the rest of that destination is read.
///
/// The requirements are read in the order S3 answers them: the THRESHOLD the control is
/// measured against before the agreement between the two containers' statuses, so a
/// destination that breaks both is told about the element it owes rather than about a status
/// it would still have to add that element to.
fn replication_time_refusal(destination: &Destination) -> Option<ReplicationConfigurationRefusal> {
    let control_enabled = destination
        .replication_time
        .as_ref()
        .is_some_and(|time| time.status == REPLICATION_TIME_ENABLED);
    if let Some(time) = destination.replication_time.as_ref() {
        if let Some(refusal) = minutes_refusal(&time.time, INVALID_TIME_MINUTES_MESSAGE) {
            return Some(refusal);
        }
    }
    let metrics = destination.metrics.as_ref()?;
    // The THRESHOLD first: the control is measured against it, so a `Metrics` block that names
    // none leaves the control with nothing to report against however that block's own status
    // reads — which is why S3 answers this requirement for such a destination rather than the
    // agreement between the two statuses (recorded behaviour for a destination whose control is
    // enabled beside metrics that are not and name no threshold).
    if let Some(refusal) = metrics_threshold_refusal(metrics, control_enabled) {
        return Some(refusal);
    }
    if control_enabled && metrics.status != METRICS_ENABLED {
        return Some(ReplicationConfigurationRefusal::invalid_argument(
            METRICS_STATUS_MUST_MATCH_MESSAGE,
        ));
    }
    None
}

/// The refusal a `Metrics` block's `EventThreshold` earns: the threshold the metrics report
/// against ("a container specifying the time threshold for emitting the
/// `s3:Replication:OperationMissedThreshold` event", `Metrics$EventThreshold`), which the
/// control is measured against and so is owed wherever the control is enabled.
///
/// A block that names none while the control is enabled is refused naming the container at
/// fault in `<ArgumentName>` ([`REPLICATION_METRICS_ELEMENT`]): the sentence states the
/// requirement, so the pair is what says WHICH element of a configuration of many rules the
/// caller has to add it to.
fn metrics_threshold_refusal(
    metrics: &Metrics,
    control_enabled: bool,
) -> Option<ReplicationConfigurationRefusal> {
    match metrics.event_threshold.as_ref() {
        Some(threshold) => minutes_refusal(threshold, INVALID_EVENT_THRESHOLD_MINUTES_MESSAGE),
        None => control_enabled.then(|| {
            ReplicationConfigurationRefusal::invalid_argument(EVENT_THRESHOLD_REQUIRED_MESSAGE)
                .naming_member(REPLICATION_METRICS_ELEMENT)
        }),
    }
}

/// The refusal the `ReplicationTimeValue` `value` earns for the minutes it states, which
/// `outside_the_valid_value` is the sentence of — one per container such a value arrives in.
///
/// "Valid value: 15" (`ReplicationTimeValue$Minutes`) is the whole published space of the
/// member, so a value outside it asks for a time S3 does not replicate within, which is a
/// value that is not one for the member carrying it. A container stating NO minutes at all is
/// a different fault: the element the published schema requires inside it is not there, so the
/// DOCUMENT is what did not validate ([`ReplicationConfigurationRefusal::malformed_xml`]).
fn minutes_refusal(
    value: &ReplicationTimeValue,
    outside_the_valid_value: &'static str,
) -> Option<ReplicationConfigurationRefusal> {
    match value.minutes {
        None => Some(ReplicationConfigurationRefusal::malformed_xml()),
        Some(minutes) if minutes != REPLICATION_TIME_MINUTES => Some(
            ReplicationConfigurationRefusal::invalid_argument(outside_the_valid_value),
        ),
        Some(_) => None,
    }
}

/// The refusal a rule's `SourceSelectionCriteria` earns.
///
/// "By default, Amazon S3 doesn't replicate objects that are stored at rest using server-side
/// encryption with KMS keys. To replicate Amazon Web Services KMS-encrypted objects, add the
/// following: `SourceSelectionCriteria`, `SseKmsEncryptedObjects`, `Status`,
/// `EncryptionConfiguration`, and `ReplicaKmsKeyID`" (`PutBucketReplication`'s own
/// documentation): the criteria select those objects, and a replica of one is sealed under a
/// key of the DESTINATION — so a rule that opts in needs that key named, which
/// `EncryptionConfiguration` is what names ("specifies the ID (Key ARN or Alias ARN) of the
/// customer managed Amazon Web Services KMS key … for the destination bucket",
/// `EncryptionConfiguration$ReplicaKmsKeyID`, or the related multi-Region key
/// `EncryptionConfiguration$UseSourceMultiRegionKey` names instead).
///
/// Criteria that do NOT opt in need no key: a container carrying only
/// `ReplicaModifications` ("you can specify this element and set the status to `Enabled` to
/// replicate modifications on replicas", `SourceSelectionCriteria$ReplicaModifications`)
/// selects no KMS-encrypted object, so there is nothing for a destination key to seal.
fn source_selection_refusal(
    rule: &ReplicationRule,
) -> Option<ReplicationConfigurationRefusal> {
    let opted_in = rule
        .source_selection_criteria
        .as_ref()
        .and_then(|criteria| criteria.sse_kms_encrypted_objects.as_ref())
        .is_some_and(|objects| objects.status == SSE_KMS_ENCRYPTED_OBJECTS_ENABLED);
    if !opted_in {
        return None;
    }
    let names_key = rule
        .destination
        .encryption_configuration
        .as_ref()
        .is_some_and(|encryption| {
            encryption.replica_kms_key_id.is_some() || encryption.use_source_multi_region_key.is_some()
        });
    (!names_key).then(|| {
        ReplicationConfigurationRefusal::invalid_request(MISSING_REPLICA_KEY_MESSAGE)
    })
}

/// Whether `filter` selects objects by TAG, wherever the tag travels: the `Tag` a filter
/// names directly, the ones its `And` conjunction carries, and the ones a `Not` exclusion
/// names — "including within a `Not` or `Or` element"
/// (`smithy_query(query="doc",shape="DeleteMarkerReplication")`).
#[must_use]
pub fn filter_names_a_tag_predicate(filter: &ReplicationRuleFilter) -> bool {
    filter.tag.is_some()
        || filter.and.as_ref().is_some_and(and_names_a_tag_predicate)
        || filter.not.as_ref().is_some_and(not_names_a_tag_predicate)
}

/// See [`filter_names_a_tag_predicate`] — the conjunction's half of it.
fn and_names_a_tag_predicate(and: &ReplicationRuleAndOperator) -> bool {
    and.tags.as_ref().is_some_and(|tags| !tags.is_empty())
        || and.not.as_ref().is_some_and(not_names_a_tag_predicate)
}

/// See [`filter_names_a_tag_predicate`] — the exclusion's half of it, which carries a `Tag`
/// of its own or an `Or` of several.
fn not_names_a_tag_predicate(not: &ReplicationRuleNotOperator) -> bool {
    not.tag.is_some()
        || not.or.as_ref().is_some_and(|or| {
            or.tags.as_ref().is_some_and(|tags: &Vec<Tag>| !tags.is_empty())
        })
}

/// The two prefixes of a configuration whose rules OVERLAP, or `None` for one whose rules
/// each cover their own subset of the bucket.
///
/// Read over the rules written in the EARLIER schema — the ones scoped by the deprecated bare
/// `Prefix` ([`super::replication::written_in_earlier_schema`]) — because that schema has
/// nothing that says which of two rules covering one object wins: `Priority` "indicates which
/// rule has precedence whenever two or more replication rules conflict"
/// (`ReplicationRule$Priority`) and belongs to the later schema, which is why a rule of it may
/// overlap another. The prefixes compared are the ones those rules STATE, which is the member
/// that schema scopes a rule with; two of them overlap when one is a prefix of the other, a
/// prefix stated EMPTY ("to include all objects in a bucket, specify an empty string",
/// `ReplicationRule$Prefix`) overlapping every one.
///
/// The FIRST pair in document order, so a configuration is told about the first conflict it
/// names. Every pair of those rules is compared, which is work bounded by the rule COUNT the
/// operation has already refused a configuration past
/// ([`super::MAX_REPLICATION_RULES`], checked before this runs) and by the prefixes the one
/// payload carried.
#[must_use]
pub fn overlapping_prefixes(rules: &[ReplicationRule]) -> Option<(String, String)> {
    let scoped: Vec<&str> = rules
        .iter()
        .filter(|rule| super::replication::written_in_earlier_schema(rule))
        .filter_map(|rule| rule.prefix.as_deref())
        .collect();
    for (index, prefix) in scoped.iter().enumerate() {
        for other in scoped.iter().skip(index + 1) {
            if prefix.starts_with(*other) || other.starts_with(*prefix) {
                return Some(((*prefix).to_string(), (*other).to_string()));
            }
        }
    }
    None
}

/// The refusal the DOCUMENT `document` earns for an element the published schema declares at
/// most once inside its container being named there TWICE, or `None` for a document that
/// names each of them once.
///
/// A codec reading a document binds such a member to the last value it reads, so a container
/// repeating one parses to exactly what a container naming it once parses to: the repetition
/// is only visible in the bytes. Judged per CONTAINER, because the schema declares each
/// element inside the container it may appear in — a `Prefix` inside a `Filter` and another
/// inside that filter's `And` are two different elements, each named once.
///
/// [`REPEATABLE_REPLICATION_ELEMENTS`] are the elements of this document the schema declares a
/// LIST of, which may be named as often as the list has entries. The one repetition S3 answers
/// with a sentence of its OWN is a filter conjunction naming two prefixes
/// ([`AND_OPERATOR_ONE_PREFIX_MESSAGE`]) — the conjunction is "a container for specifying rule
/// filters" (`ReplicationRuleFilter$And`) whose `Prefix` is one member and whose `Tags` is the
/// list, so a second prefix inside it asks for a selection the container cannot express;
/// every other repetition is a document that does not validate against the published schema.
///
/// The WORK this walk does is bounded in all three of its factors, because every one of them
/// is a caller's to choose: at most [`MAX_REPLICATION_DOCUMENT_ELEMENTS`] elements are read,
/// nested at most [`MAX_REPLICATION_DOCUMENT_DEPTH`] deep, with at most
/// [`MAX_REPLICATION_DOCUMENT_SIBLING_NAMES`] distinct child names remembered per container —
/// so the walk is linear in the elements it reads and each element costs a bounded comparison.
/// A document past any of the three is past the shape the published schema declares for this
/// payload, which is what `MalformedXML` reports.
///
/// Read on the request's own bytes before this service's store is reached, so no caller's
/// payload is walked while the store's guard is held.
#[must_use]
pub fn replication_document_refusal(document: &[u8]) -> Option<ReplicationConfigurationRefusal> {
    let mut reader = ::quick_xml::Reader::from_reader(document);
    // One entry per element still open: its own name, and the child names already named
    // inside it.
    let mut open: Vec<(String, Vec<String>)> = Vec::new();
    let mut read = 0usize;
    loop {
        let (name, descends) = match reader.read_event() {
            // Bytes no XML reader can walk are not this rule's business: the document is
            // judged against the schema by the boundary that parses it.
            Ok(::quick_xml::events::Event::Eof) | Err(_) => return None,
            Ok(::quick_xml::events::Event::Start(start)) => (
                String::from_utf8_lossy(start.local_name().as_ref()).into_owned(),
                true,
            ),
            Ok(::quick_xml::events::Event::Empty(start)) => (
                String::from_utf8_lossy(start.local_name().as_ref()).into_owned(),
                false,
            ),
            Ok(::quick_xml::events::Event::End(_)) => {
                open.pop();
                continue;
            }
            Ok(_) => continue,
        };
        read += 1;
        if read > MAX_REPLICATION_DOCUMENT_ELEMENTS || open.len() >= MAX_REPLICATION_DOCUMENT_DEPTH
        {
            return Some(ReplicationConfigurationRefusal::malformed_xml());
        }
        match named_twice(&mut open, &name) {
            SiblingName::PastTheCeiling => {
                return Some(ReplicationConfigurationRefusal::malformed_xml())
            }
            SiblingName::NamedTwice => {
                let inside_a_conjunction = open
                    .last()
                    .is_some_and(|(container, _)| container == AND_OPERATOR_ELEMENT);
                return Some(match (inside_a_conjunction, name.as_str()) {
                    (true, PREFIX_ELEMENT) => ReplicationConfigurationRefusal::invalid_request(
                        AND_OPERATOR_ONE_PREFIX_MESSAGE,
                    ),
                    _ => ReplicationConfigurationRefusal::malformed_xml(),
                });
            }
            SiblingName::Noted => {}
        }
        if descends {
            open.push((name, Vec::new()));
        }
    }
}

/// How many elements one replication configuration document may name, how deeply they may
/// nest, and how many DISTINCT child names one container of it may have.
///
/// This emulator's own ceilings on the work ONE call may do, not AWS quotas: every one of the
/// three is a caller's to choose, and the cost of the walk above is their product. Each is set
/// well above what the published schema admits — a configuration of the
/// [`super::MAX_REPLICATION_RULES`] rules S3 allows, each naming every element its rule's
/// closure declares, stays inside all three — so a document past one of them is past that
/// schema rather than at a limit a caller would meet.
pub const MAX_REPLICATION_DOCUMENT_ELEMENTS: usize = 64 * super::MAX_REPLICATION_RULES;

/// See [`MAX_REPLICATION_DOCUMENT_ELEMENTS`] — the schema's own deepest nesting is the eight
/// containers from `ReplicationConfiguration` down to a `Tag`'s `Key` inside a filter's `Or`.
pub const MAX_REPLICATION_DOCUMENT_DEPTH: usize = 12;

/// See [`MAX_REPLICATION_DOCUMENT_ELEMENTS`] — the container of this schema declaring the most
/// members is `ReplicationRule`, with nine.
pub const MAX_REPLICATION_DOCUMENT_SIBLING_NAMES: usize = 16;

/// The elements the one repetition with a sentence of its own is about, spelled as the schema
/// names each (`ReplicationRuleFilter$And` and `ReplicationRuleAndOperator$Prefix`).
const AND_OPERATOR_ELEMENT: &str = "And";
/// See [`AND_OPERATOR_ELEMENT`].
const PREFIX_ELEMENT: &str = "Prefix";

/// What noting one element's name inside its container said about that container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SiblingName {
    /// The container had not named it: it is noted now.
    Noted,
    /// The container had already named it — the repetition this walk is about.
    NamedTwice,
    /// The container has already named [`MAX_REPLICATION_DOCUMENT_SIBLING_NAMES`] distinct
    /// children, which is more than any container of the published schema declares.
    PastTheCeiling,
}

/// Note `name` as named inside the container it arrived in, reporting what that container had
/// already said about it — and nothing at all for an element the schema declares a LIST of
/// there.
fn named_twice(open: &mut [(String, Vec<String>)], name: &str) -> SiblingName {
    let Some((container, named)) = open.last_mut() else {
        return SiblingName::Noted;
    };
    if REPEATABLE_REPLICATION_ELEMENTS
        .iter()
        .any(|(parent, child)| *parent == container.as_str() && *child == name)
    {
        return SiblingName::Noted;
    }
    if named.iter().any(|held| held == name) {
        return SiblingName::NamedTwice;
    }
    if named.len() >= MAX_REPLICATION_DOCUMENT_SIBLING_NAMES {
        return SiblingName::PastTheCeiling;
    }
    named.push(name.to_string());
    SiblingName::Noted
}

/// The elements of a replication configuration document the schema declares a LIST of, each
/// with the container it is a list IN, so that container may name it as often as the list has
/// entries: `ReplicationConfiguration$Rules` is `xmlFlattened` with `xmlName` `Rule`, the
/// `TagSet` of a filter's conjunction with `xmlName` `Tag`, and an exclusion's `Or` carries a
/// list of each (`smithy_query(query="shape",shape="ReplicationConfiguration")`,
/// `smithy_query(query="shape",shape="ReplicationRuleAndOperator")` and
/// `smithy_query(query="shape",shape="ReplicationRuleOrOperator")`).
pub const REPEATABLE_REPLICATION_ELEMENTS: [(&str, &str); 4] = [
    ("ReplicationConfiguration", "Rule"),
    ("And", "Tag"),
    ("Or", "Tag"),
    ("Or", "Prefix"),
];

/// The longest `ReplicationRule$ID` a configuration may name: "a unique identifier for the
/// rule. The maximum value is 255 characters" (that member's own documentation).
pub const MAX_RULE_ID_CHARS: usize = 255;

/// The `<Message>` S3 refuses an `ID` past [`MAX_RULE_ID_CHARS`] with: the published bound,
/// spelled as the first length the member does NOT admit, and nothing of the request.
#[must_use]
pub fn rule_id_length_message() -> String {
    format!("ID must be less than {} characters", MAX_RULE_ID_CHARS + 1)
}

/// The `<Message>` S3 refuses an `ID` carrying a character outside ASCII with: the
/// requirement itself, as fixed text naming the member and the character class an identifier
/// is written in.
///
/// The sentence AWS words this refusal with is not recovered: the recorded unit compares the
/// message and withholds what it expects, so this states the requirement in the wording family
/// the recordings did confirm for this operation. The CODE, the status and the refusal itself
/// are the recorded ones; the open wording is filed as its own report
/// (`issues/things-that-do-not-work/…-s3-two-putbucketreplication-refusal-sentences-are-not-aws-wording.md`).
pub const NON_ASCII_RULE_ID_MESSAGE: &str = "ID must only contain ASCII characters";

/// The members an `InvalidArgument` of this configuration names in its `<ArgumentName>`,
/// spelled as the schema names the element (`ReplicationRule$ID` and `Destination$Account`).
pub const RULE_ID_ELEMENT: &str = "ID";
/// See [`RULE_ID_ELEMENT`].
pub const DESTINATION_ACCOUNT_ELEMENT: &str = "Account";

/// The `<Message>` S3 refuses a tag-based rule asking for its delete markers to be replicated
/// with: the requirement the `DeleteMarkerReplication` container publishes, as fixed text.
pub const DELETE_MARKERS_WITH_TAG_FILTER_MESSAGE: &str =
    "Delete marker replication is not supported if any Tag filter is specified. Please refer \
     to S3 Developer Guide for more information.";

/// The `<Message>` S3 refuses a destination whose `Account` is no account id with: the
/// requirement itself, as fixed text naming the member and what it has to carry. Which value
/// was not an account travels in the refusal's `<ArgumentName>` / `<ArgumentValue>` pair
/// ([`DESTINATION_ACCOUNT_ELEMENT`]).
pub const INVALID_DESTINATION_ACCOUNT_MESSAGE: &str = "Account must contain a valid AccountId";

/// The `<Message>` S3 refuses a destination whose `Account` names an account that does not own
/// the destination bucket with: a sentence stating that the owner differs from the one the
/// member named, fixed text naming the member and nothing of the request.
pub const FOREIGN_DESTINATION_OWNER_MESSAGE: &str =
    "The destination bucket owner is different from the one specified in Account";

/// The `ReplicationTimeStatus` of a control that IS enabled
/// (`smithy_query(query="shape",shape="com.amazonaws.s3#ReplicationTimeStatus")` publishes
/// `[Enabled, Disabled]`).
pub const REPLICATION_TIME_ENABLED: &str = "Enabled";

/// The `MetricsStatus` of metrics that ARE enabled (same two values,
/// `smithy_query(query="shape",shape="com.amazonaws.s3#MetricsStatus")`).
pub const METRICS_ENABLED: &str = "Enabled";

/// The `SseKmsEncryptedObjectsStatus` that OPTS IN to replicating the objects stored under
/// SSE-KMS (`smithy_query(query="shape",shape="com.amazonaws.s3#SseKmsEncryptedObjectsStatus")`
/// publishes `[Enabled, Disabled]`).
pub const SSE_KMS_ENCRYPTED_OBJECTS_ENABLED: &str = "Enabled";

/// The minutes a `ReplicationTimeValue` may state: "Valid value: 15"
/// (`ReplicationTimeValue$Minutes`) — the whole published space of the member.
pub const REPLICATION_TIME_MINUTES: i32 = 15;

/// The `<Message>` S3 refuses a `ReplicationTime` whose `Time` states minutes outside
/// [`REPLICATION_TIME_MINUTES`] with: fixed text about the VALUE, naming neither the value the
/// request carried nor the one value the member admits.
pub const INVALID_TIME_MINUTES_MESSAGE: &str = "Invalid time minute value";

/// The same for the minutes a `Metrics` block's `EventThreshold` states, which is its own
/// sentence: the two containers are two members, and the refusal says which one was not a time
/// S3 replicates within.
pub const INVALID_EVENT_THRESHOLD_MINUTES_MESSAGE: &str = "Invalid event threshold minute value";

/// The `<Message>` S3 refuses a destination that asks for S3 Replication Time Control without
/// the metrics that measure it with: the requirement itself, as fixed text naming the two
/// containers and both ways to satisfy it. Nothing of the request is in it.
///
/// ONE sentence for the requirement however a destination breaks it — naming one container
/// without the other, which the operation reads over the absence, and naming both with the
/// control enabled beside metrics that are not — so the two layers cannot word one refusal two
/// ways.
pub const REPLICATION_TIME_AND_METRICS_MESSAGE: &str =
    "Replication destination must contain both ReplicationTime and Metrics or neither.";

/// The `<Message>` S3 refuses a destination whose S3 RTC is enabled beside metrics that are
/// not with: the requirement itself, as fixed text naming the two containers whose statuses
/// have to agree — the metrics measure the control, so a control nothing measures and metrics
/// that measure no control are both asked for by one such destination.
///
/// The sentence AWS words this refusal with is not recovered either, for the reason
/// [`NON_ASCII_RULE_ID_MESSAGE`] gives and under the same report.
pub const METRICS_STATUS_MUST_MATCH_MESSAGE: &str =
    "Metrics must be enabled when ReplicationTime is enabled";

/// The same for a destination whose metrics name no `EventThreshold` while its S3 RTC is
/// enabled: fixed text naming the container and the element it owes.
pub const EVENT_THRESHOLD_REQUIRED_MESSAGE: &str =
    "ReplicationMetrics must contain an event threshold";

/// The `<ArgumentName>` that refusal names the member at fault in: the REPLICATION METRICS of
/// the destination, as S3 names that container in an argument refusal — the name its own
/// sentence ([`EVENT_THRESHOLD_REQUIRED_MESSAGE`]) states the requirement of, rather than the
/// `Metrics` the document spells the element with.
pub const REPLICATION_METRICS_ELEMENT: &str = "ReplicationMetrics";

/// The `<Message>` S3 refuses a rule opting in to SSE-KMS objects with no replica key with:
/// the requirement itself, as fixed text naming both members that satisfy it.
pub const MISSING_REPLICA_KEY_MESSAGE: &str =
    "ReplicaKmsKeyID or UseSourceMultiRegionKey must be specified in EncryptionConfiguration \
     when SseKmsEncryptedObjects is enabled.";

/// The `<Message>` S3 refuses a configuration two of whose rules cover overlapping prefixes
/// with.
///
/// Fixed text but for the two prefixes it names, which are the rules' own, taken from the
/// request: the sentence states that an overlap was found and says nothing else about the
/// configuration — which rules carry the prefixes is no part of it.
#[must_use]
pub fn overlapping_prefixes_message(first: &str, second: &str) -> String {
    format!("Found overlapping prefixes '{first}' and '{second}'")
}

/// The `<Message>` S3 refuses a filter conjunction naming more than one `Prefix` with: the
/// requirement itself, as fixed text naming the container and the element it may carry one of.
pub const AND_OPERATOR_ONE_PREFIX_MESSAGE: &str = "An And operator may only contain one 'Prefix'.";

/// The `<Message>` S3 refuses a tag predicate of a replication filter whose `Key` carries no
/// characters with: fixed text naming the half of the predicate that was empty.
///
/// A tag predicate matches ONE key to one value ("the rule applies only to objects that have
/// the tag in their tag set", `ReplicationRuleFilter$Tag`), so a predicate with no key selects
/// nothing. The model refuses the value at the request boundary (`Tag$Key` is `@required` with
/// `length {min 1}`), and this is the sentence that refusal carries for this family
/// (`crate::service::published_refusal`).
pub const EMPTY_TAG_KEY_MESSAGE: &str = "Tag key cannot be empty.";
