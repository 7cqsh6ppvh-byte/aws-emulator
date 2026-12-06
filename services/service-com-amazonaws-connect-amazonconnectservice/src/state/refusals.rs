// SPDX-License-Identifier: CC0-1.0

//! How this service words the refusals its handlers raise, and the identifier forms it
//! accepts for a request's path labels.
//!
//! One concern, so one file: a refusal's words are part of the API — a client asserts
//! on, logs and routes by them — so each sentence is written ONCE here and every
//! handler that refuses builds it from this module. That is also what keeps the words a
//! refusal takes from the request down to the ones the service really states: a sentence
//! below carries a value from the request only where it is the variable part of that
//! sentence, and the not-found sentence has no variable part at all.
//!
//! Refusal classes live here:
//!
//! * a resource that does not exist: the one fixed sentence [`resource_not_found`] for a
//!   resource INSIDE an instance, for one in the phone-number inventory, and for an
//!   instance identifier this account never held, and [`instance_not_found`] — which
//!   names the instance the request addressed, in the one of the two
//!   [`RetiredInstanceSentence`] forms the addressing operation states — for an operation
//!   whose addressed resource IS an instance whose identifier a delete RETIRED
//!   ([`super::ComAmazonawsConnectAmazonconnectserviceState::missing_instance_refusal`]
//!   is the one place that choice is made); plus the two sentences the operations whose
//!   failures carry the lowercase wire member state — the error shape's own documented
//!   sentence ([`specified_resource_not_found`]) and, for an operation that reports WHICH
//!   kind of resource it could not resolve, [`resource_not_found_of_type`]; for a
//!   resource of ANOTHER service a request referenced by its ARN and that service does not
//!   hold, [`referenced_resource_not_found`]; for a storage-configuration association an
//!   operation was asked to CHANGE and the instance does not hold,
//!   [`storage_config_not_found`]; and, for the metric REPORT endpoints, whose
//!   refusal reports OWNERSHIP of the identifier they addressed rather than the kind of
//!   resource that was missing, [`instance_not_owned`];
//! * a value a member-level constraint refuses, stated in the validation envelope
//!   ([`constraint_violation`] with [`enum_value_set_rule`] / [`at_least_rule`]), which
//!   names the member path and the rule and never the rejected value, and the page-size
//!   sentence [`max_results_below_minimum`] an operation states for that bound instead;
//! * a parameter whose value is not one the service accepts ([`invalid_parameter`]),
//!   which names the offending member;
//! * a value the service cannot read as a member of the set its member admits
//!   ([`invalid_enum_value`]), which names that member and nothing else — not the rejected
//!   value, and not the set of values the member admits;
//! * a value longer (or shorter) than the maximum (minimum) the model declares for it
//!   ([`value_above_maximum_length`] / [`value_below_minimum_length`]), which names the
//!   parameter and the violated bound;
//! * an instance-plane path label the service cannot read as an identifier
//!   ([`instance_label_refusal`]), which is a blank label — a request that addresses
//!   nothing at all ([`invalid_request`]) — or one longer than the identifier's modelled
//!   `@length` maximum ([`instance_id_is_not_valid`]);
//! * a page size below the minimum its member's modelled `@range` declares
//!   ([`page_size_below_minimum`]), which names the member and that minimum.
//!
//! Beside them is the identifier form a path label must have, which lives on
//! [`super::is_resource_id`] beside the minter it is the companion of. A handler asks
//! THAT before it resolves anything, so a label the service could never have minted is
//! answered as the bad parameter it is rather than as a resource that happens not to be
//! there.

use crate::ops::types::{
    InvalidParameterException, InvalidRequestException, ResourceNotFoundException,
};

use super::ComAmazonawsConnectAmazonconnectserviceState;

/// The `Message` a Connect `ResourceNotFoundException` carries for a resource this account
/// never held: one INSIDE an instance, one in the phone-number inventory, or an instance
/// identifier that was never allocated.
///
/// Entirely fixed text — it says neither which kind of resource was missing nor which
/// identifier was asked for — so it is the whole requirement for those classes: an unknown
/// queue, flow, hours of operation or storage association, a phone number this account never
/// claimed, and an instance identifier this account was never given, all state it, and none
/// of them quotes the identifier the request carried. Only an identifier an instance of this
/// account really held, until a delete retired it, is answered by naming that instance
/// ([`instance_not_found`]), in the sentence the addressing operation states
/// ([`RetiredInstanceSentence`]).
pub const RESOURCE_NOT_FOUND_MESSAGE: &str = "Resource not found";

/// Connect's refusal for a request that names a resource this account does not hold.
///
/// Every operation of this service that could not resolve a resource INSIDE an instance, a
/// phone number, or an instance identifier this account never held, words its modelled 404
/// here, whichever resource it was: they are the same refusal in the same words, so the
/// service has exactly one spelling of it. See [`RESOURCE_NOT_FOUND_MESSAGE`] for why this
/// sentence takes nothing from the request, and
/// [`ComAmazonawsConnectAmazonconnectserviceState::missing_instance_refusal`] for the one
/// case that words it differently.
pub fn resource_not_found() -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(RESOURCE_NOT_FOUND_MESSAGE.to_string()),
    }
}

/// The `Message` a Connect `ResourceNotFoundException` carries when an operation that
/// MUTATES an instance's storage configuration cannot resolve the association it was asked
/// to act on: the configuration is named as the kind of resource that is missing.
///
/// Entirely fixed text — it quotes neither the `AssociationId` nor the `InstanceId` nor the
/// resource type the request carried — and it is a DIFFERENT sentence from
/// [`RESOURCE_NOT_FOUND_MESSAGE`], which is what the READS of that same association state:
/// the two are not interchangeable, and which one an operation states follows whether that
/// operation changes the association or only reports it.
pub const STORAGE_CONFIG_NOT_FOUND_MESSAGE: &str = "Storage Config not found";

/// Connect's refusal for a storage-configuration association an operation was asked to
/// CHANGE and this instance does not hold — one it was never associated with, one a
/// disassociation already removed, and one addressed under a resource type it does not store
/// ([`STORAGE_CONFIG_NOT_FOUND_MESSAGE`]).
///
/// The storage-config mutations word their modelled 404 here, so the service has exactly one
/// spelling of that refusal. The INSTANCE those operations resolve first is another resource
/// and keeps the service's fixed [`resource_not_found`] sentence, as does a read of the
/// association.
pub fn storage_config_not_found() -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(STORAGE_CONFIG_NOT_FOUND_MESSAGE.to_string()),
    }
}

/// Connect's refusal, on a METRIC REPORT endpoint, for an `InstanceId` the calling account
/// does not hold: the modelled `ResourceNotFoundException` (HTTP 404) carrying
/// `AWS account: <accountId> doesn't own instance <instanceId>`.
///
/// Fixed text (`AWS account: `, ` doesn't own instance `) plus two variable parts — the
/// account the call was signed for, which this emulator presents exactly one of
/// ([`::engine::emulator_account_id`]), and the `InstanceId` the REQUEST carried. The metric
/// report endpoints address an instance and report OWNERSHIP of the identifier rather than
/// the kind of resource that was missing, so one sentence answers every identifier this
/// account does not hold — one it was never given and one a delete retired alike, since
/// neither is owned any more — which is what tells this class from the instance plane's own
/// reads ([`resource_not_found`], [`instance_not_found`]).
pub fn instance_not_owned(account_id: &str, instance_id: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(format!(
            "AWS account: {account_id} doesn't own instance {instance_id}"
        )),
    }
}

/// Which sentence an operation names a RETIRED instance in, since the operations that
/// address an instance do not all word it the same way.
///
/// Both sentences name the kind and carry one variable part — the `InstanceId` the REQUEST
/// carried — and which one an operation states follows the operation, so each of this
/// service's instance-addressing operations picks the form recorded for it and the two
/// templates are written once, here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetiredInstanceSentence {
    /// `Instance <instanceId> not found`: the identifier comes before the words, which is
    /// how the operations addressing the instance RECORD itself state it —
    /// `DescribeInstance`, `DeleteInstance` and the instance-scoped metric reports.
    IdentifierBeforeWords,
    /// `Instance not found: <instanceId>`: the identifier follows the words, which is how
    /// the instance-attribute mutation `UpdateInstanceAttribute` states it.
    IdentifierAfterWords,
}

impl RetiredInstanceSentence {
    /// The sentence itself, with `instance_id` in its one variable part.
    fn message(self, instance_id: &str) -> String {
        match self {
            Self::IdentifierBeforeWords => format!("Instance {instance_id} not found"),
            Self::IdentifierAfterWords => format!("Instance not found: {instance_id}"),
        }
    }
}

/// Connect's refusal for an operation whose ADDRESSED RESOURCE IS AN INSTANCE whose
/// identifier this account held until a delete RETIRED it, in the sentence `sentence` is
/// the form of.
///
/// The identifier did name an instance of this account, so the refusal says WHICH instance is
/// gone. An identifier the account was NEVER given is a different class and takes
/// the fixed [`resource_not_found`] sentence, as does an operation that resolved the instance
/// and then failed to resolve a resource INSIDE it — there the instance is the container
/// rather than the addressed resource. Callers reach the choice between the two through
/// [`ComAmazonawsConnectAmazonconnectserviceState::missing_instance_refusal`] rather than
/// picking a sentence themselves.
pub fn instance_not_found(
    instance_id: &str,
    sentence: RetiredInstanceSentence,
) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(sentence.message(instance_id)),
    }
}

impl ComAmazonawsConnectAmazonconnectserviceState {
    /// The modelled 404 an operation whose ADDRESSED RESOURCE IS AN INSTANCE raises for an
    /// `InstanceId` that resolved to no instance, worded by what this account knows about
    /// that identifier and, when it knows the identifier, in the sentence `sentence` is the
    /// form of.
    ///
    /// One function, so every such operation applies ONE rule: an identifier this account
    /// held until a `DeleteInstance` retired it names the instance that is gone
    /// ([`instance_not_found`], in that operation's own [`RetiredInstanceSentence`]), and an
    /// identifier this account was never given — anything the store never minted, and
    /// anything retired longer ago than the store remembers
    /// ([`super::RETIRED_INSTANCE_RECORD`]) — is the resource it never had, in the
    /// service's fixed not-found sentence ([`resource_not_found`]), which quotes nothing
    /// the request carried whichever operation states it.
    pub fn missing_instance_refusal(
        &self,
        instance_id: &str,
        sentence: RetiredInstanceSentence,
    ) -> ResourceNotFoundException {
        if self.is_retired_instance(instance_id) {
            instance_not_found(instance_id, sentence)
        } else {
            resource_not_found()
        }
    }
}

/// Connect's refusal for a parameter whose value is not one it accepts: the modelled
/// `InvalidParameterException` (HTTP 400) whose message is `Invalid parameter: ` plus
/// the offending member's name, spelled as the model spells it.
///
/// The value itself is never quoted — only the member is named.
pub fn invalid_parameter(member: &str) -> InvalidParameterException {
    InvalidParameterException {
        message: Some(format!("Invalid parameter: {member}")),
    }
}

/// Connect's refusal for a value it cannot read as a member of the set its member admits:
/// the modelled `InvalidRequestException` (HTTP 400) whose message is `Invalid ` plus that
/// member's name, spelled as the model spells it.
///
/// The whole sentence is fixed for one member: neither the rejected value nor the set of
/// values the member admits appears in it. It is the same sentence opening
/// [`page_size_below_minimum`] states for a page size the service cannot act on
/// (`Invalid MaxResults. …`), under the same modelled error — this service words a value
/// it cannot read as an invalid REQUEST, naming the member.
///
/// A value no member of the set matches is refused HERE, by the operation, rather than
/// left to the request boundary — whose generic enum-validation prose names an error shape
/// this service models for no operation and quotes both the rejected value and the whole
/// permitted set back to the caller.
pub fn invalid_enum_value(member: &str) -> InvalidRequestException {
    InvalidRequestException {
        message: Some(format!("Invalid {member}")),
        reason: None,
    }
}

/// Connect's refusal for a value longer than the `@length` maximum the model declares
/// for its member: `The value for <parameter> must be less than or equal to <maximum>`.
///
/// `parameter` is the name the service publishes for that member, which is not always
/// the member's own name (see [`QUEUE_NAME_PARAMETER`]); `maximum` is the member's own
/// modelled bound, so the sentence states the limit the request actually broke.
pub fn value_above_maximum_length(parameter: &str, maximum: usize) -> InvalidParameterException {
    InvalidParameterException {
        message: Some(format!(
            "The value for {parameter} must be less than or equal to {maximum}"
        )),
    }
}

/// The other end of the same bound as [`value_above_maximum_length`], in the same
/// sentence shape: `The value for <parameter> must be greater than or equal to
/// <minimum>`.
///
/// Only the maximum end of this sentence is grounded in a recorded response; the
/// minimum's wording is the symmetric form of that template. A later recording of a
/// too-short value is what would correct it, and this is the one place it is written.
pub fn value_below_minimum_length(parameter: &str, minimum: usize) -> InvalidParameterException {
    InvalidParameterException {
        message: Some(format!(
            "The value for {parameter} must be greater than or equal to {minimum}"
        )),
    }
}

/// Connect's refusal for a request body it cannot act on: the modelled `InvalidRequestException`
/// (HTTP 400) carrying the fixed sentence `Invalid request body`.
///
/// Entirely fixed text — it names neither the member nor the value — so a value the service
/// cannot read is not reflected back to the caller. It is what an operation states for a value
/// its own members' modelled bounds exclude, where the recorded wire words the whole body as the
/// thing it could not read rather than reporting the member.
pub fn invalid_request_body() -> InvalidRequestException {
    InvalidRequestException {
        message: Some(INVALID_REQUEST_BODY_MESSAGE.to_string()),
        reason: None,
    }
}

/// See [`invalid_request_body`]: the sentence itself is every REST front door's
/// ([`service_common::front_door::INVALID_REQUEST_BODY`]), stated here under this service's own
/// modelled error for the operations whose handler is what reads the value the body carried.
pub const INVALID_REQUEST_BODY_MESSAGE: &str = service_common::front_door::INVALID_REQUEST_BODY;

/// The sentence an operation states for an instance it could not resolve where the refusal
/// names the KIND of resource and nothing else: `Instance not found.`
///
/// Fixed text with no variable part, so the identifier the request carried is not quoted back.
/// It is one of the three sentences this service states for a resource that does not exist, and
/// which one an operation states follows the operation (see [`resource_not_found`] and
/// [`specified_resource_not_found`]).
pub fn addressed_instance_not_found() -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(INSTANCE_NOT_FOUND_MESSAGE.to_string()),
    }
}

/// See [`addressed_instance_not_found`].
pub const INSTANCE_NOT_FOUND_MESSAGE: &str = "Instance not found.";

/// Connect's refusal for a request that carried a parameter the operation requires but nothing
/// in it: `Missing required parameter <member>`, under the modelled `InvalidRequestException`
/// (HTTP 400).
///
/// Fixed text plus one variable part — the member's own name as the model spells it. It is a
/// DIFFERENT sentence from [`missing_mandatory_parameter`], which the operations that state
/// THAT wording answer for a parameter they were not given; both are the same modelled error,
/// and which sentence an operation states follows the operation. This is what the metric report
/// endpoints state for a member that arrived carrying no value they can act on — an empty list
/// where the report needs at least one entry.
pub fn missing_required_parameter(member: &str) -> InvalidRequestException {
    InvalidRequestException {
        message: Some(format!("Missing required parameter {member}")),
        reason: None,
    }
}

/// Connect's refusal for a request that did not carry a parameter the operation requires:
/// `Missing mandatory parameter <member>`.
///
/// Fixed text plus one variable part — the member's own name as the model spells it. A member
/// the service requires is not always one the MODEL marks `@required`, so this sentence is
/// stated for the parameter the operation could not act without, whichever of the two it is.
pub fn missing_mandatory_parameter(member: &str) -> InvalidRequestException {
    InvalidRequestException {
        message: Some(format!("Missing mandatory parameter {member}")),
        reason: None,
    }
}

/// The values of the parameters an operation cannot act without, or its refusal for the FIRST of
/// them the request did not carry: `Missing mandatory parameter <member>` naming that one.
///
/// `mandatory` is `(member name, the value the request carried)` in the order the operation JUDGES
/// its parameters in, which is not always the order its input shape declares them; a member whose
/// value holds nothing but whitespace was not carried either. The name is read off the pair that
/// came back empty, so a refusal cannot name a member the request did supply — which is the whole
/// point of the sentence: it tells the caller which parameter to add.
///
/// On success it hands back the values themselves, in the order they were given, so the caller
/// cannot reach for one that was never checked. They are the values the request SENT: only the
/// emptiness test above ignores surrounding whitespace, since an identifier is not trimmed before
/// it is looked up.
pub fn mandatory_parameter_values<'value, const COUNT: usize>(
    mandatory: [(&str, Option<&'value str>); COUNT],
) -> Result<[&'value str; COUNT], InvalidRequestException> {
    for (member, value) in &mandatory {
        if value.is_none_or(|held| held.trim().is_empty()) {
            return Err(missing_mandatory_parameter(member));
        }
    }
    Ok(mandatory.map(|(_, value)| value.unwrap_or_default()))
}

/// The `Message` Connect gives a request it cannot read as addressing anything at all —
/// a `@required` path label that is present but holds nothing but whitespace.
///
/// Entirely fixed text: it names neither the label nor the operation, and quotes nothing
/// the request carried.
pub const INVALID_REQUEST_MESSAGE: &str = "Invalid request";

/// The `Message` Connect's instance plane gives an instance identifier it cannot read as
/// one — a label longer than the identifier's modelled `@length` maximum.
///
/// Also entirely fixed text: the rejected identifier is NOT quoted back.
pub const INSTANCE_ID_NOT_VALID_MESSAGE: &str = "Instance id is not valid";

/// The modelled `@length` maximum of `com.amazonaws.connect#InstanceId`, the shape every
/// `InstanceId` member targets
/// (`smithy_query(query="shape",shape="InstanceId")` -> length min 1 max 100).
pub const INSTANCE_ID_MAX_LENGTH: usize = 100;

/// Connect's refusal for a request whose form it cannot act on: the modelled
/// `InvalidRequestException` (HTTP 400) carrying [`INVALID_REQUEST_MESSAGE`].
pub fn invalid_request() -> InvalidRequestException {
    InvalidRequestException {
        message: Some(INVALID_REQUEST_MESSAGE.to_string()),
        reason: None,
    }
}

/// Connect's refusal for an instance identifier it cannot read as one: the modelled
/// `InvalidRequestException` (HTTP 400) carrying [`INSTANCE_ID_NOT_VALID_MESSAGE`].
pub fn instance_id_is_not_valid() -> InvalidRequestException {
    InvalidRequestException {
        message: Some(INSTANCE_ID_NOT_VALID_MESSAGE.to_string()),
        reason: None,
    }
}

/// How an operation whose addressed resource IS an instance refuses the `InstanceId`
/// path label `label`, or `None` for a label it has to resolve against state.
///
/// One function, so every such operation applies ONE rule in ONE order, ahead of any
/// lookup — which is the point: a label that was never valid has to be answered as the
/// client-input fault it is rather than as a resource that happens to be missing, and
/// only a check in front of the lookup can do that.
///
/// The two classes are the two ends of the identifier's own modelled `@length` bound,
/// each in the sentence Connect states it in:
///
/// * a label holding nothing but whitespace carries no identifier at all, so the request
///   addresses nothing and is the malformed request it is ([`invalid_request`]);
/// * a label longer than [`INSTANCE_ID_MAX_LENGTH`] is not an identifier this service
///   could read, whatever the store holds ([`instance_id_is_not_valid`]).
///
/// Anything between those ends is an identifier as far as the model is concerned, so it
/// is RESOLVED — and answered, when nothing holds it, in the words
/// [`ComAmazonawsConnectAmazonconnectserviceState::missing_instance_refusal`] picks for it,
/// however unlike a minted id it looks. (That is the narrower companion check
/// [`super::is_resource_id`], which the queue plane applies to its own labels in its own
/// wording; the instance plane's recorded refusals are the two above.)
///
/// Both sentences are fixed, so neither refusal carries the label back to the caller.
pub fn instance_label_refusal(label: &str) -> Option<InvalidRequestException> {
    if label.trim().is_empty() {
        return Some(invalid_request());
    }
    if label.chars().count() > INSTANCE_ID_MAX_LENGTH {
        return Some(instance_id_is_not_valid());
    }
    None
}

/// Connect's refusal for a page size below the minimum its member's modelled `@range`
/// declares: `Invalid <member>. <member> should have minimum value of <minimum>.`
///
/// `member` is the page-size member's own name as the model spells it and `minimum` is
/// that member's modelled lower bound, so the sentence states the member the caller sent
/// and the limit the value actually broke. The rejected value itself is not quoted.
pub fn page_size_below_minimum(member: &str, minimum: i32) -> InvalidRequestException {
    InvalidRequestException {
        message: Some(format!(
            "Invalid {member}. {member} should have minimum value of {minimum}."
        )),
        reason: None,
    }
}

/// The `Message` Connect states for a page token that names no position in a scan, which every
/// paginated operation of this service answers for that one cause.
///
/// Entirely fixed text: the rejected token is NOT quoted back, and neither is the member's
/// value, so nothing the caller sent is reflected into the body. The sentence instead states
/// where the value the caller must send comes from — the `NextToken` of the previous response —
/// which is the whole point of it: a cursor the service cannot resume from is asked for again,
/// not corrected in place.
pub const INVALID_NEXT_TOKEN_MESSAGE: &str = "Invalid NextToken. The value of NextToken in the request must be the value of the NextToken returned in the response from the previous request.";

/// Connect's refusal for a `NextToken` that names no position in a scan: the modelled
/// `InvalidParameterException` (HTTP 400) carrying [`INVALID_NEXT_TOKEN_MESSAGE`].
///
/// A page cursor is a PARAMETER the service cannot act on rather than a request whose form it
/// cannot read, so this is the invalid-parameter class every paginated operation of this service
/// that models it answers the cause with — the one an operation whose model omits that shape
/// states as [`invalid_next_token_request`] instead, in the same sentence.
///
/// It lives beside this service's other refusal wordings so the one cause has the one sentence
/// across every paginated operation rather than a copy per operation, and it answers every way a
/// token can fail to name a position: it is not a token this service ever handed out, the window
/// it was issued for has passed, or it was issued for a request carrying different parameters —
/// in each case the caller has to ask for the page again rather than correct the token.
#[must_use]
pub fn invalid_next_token() -> InvalidParameterException {
    InvalidParameterException {
        message: Some(INVALID_NEXT_TOKEN_MESSAGE.to_string()),
    }
}

/// The same refusal of the same cause, in the same sentence, for an operation whose model
/// declares NO `InvalidParameterException`: the modelled `InvalidRequestException` (HTTP 400)
/// carrying [`INVALID_NEXT_TOKEN_MESSAGE`].
///
/// Which of the two 400 shapes an operation answers with follows its own error set, so this is
/// reached only where [`invalid_next_token`]'s shape is not among an operation's modelled
/// errors; the sentence does not change with the shape, because the cause has not changed.
#[must_use]
pub fn invalid_next_token_request() -> InvalidRequestException {
    InvalidRequestException {
        message: Some(INVALID_NEXT_TOKEN_MESSAGE.to_string()),
        reason: None,
    }
}

/// The `Message` a Connect `ResourceNotFoundException` carries on the operations whose
/// refusals carry it in the lowercase wire member (`crate::service::wire`): the error shape's
/// OWN documented sentence
/// (`smithy_query(query="shape",shape="ResourceNotFoundException")` -> doc "The specified
/// resource was not found.").
///
/// Entirely fixed text, with no variable part: it names neither the kind of resource nor the
/// identifier that was asked for. It is a DIFFERENT sentence from
/// [`RESOURCE_NOT_FOUND_MESSAGE`], which is what the instance plane and the resources inside an
/// instance state — the two are not interchangeable, and which one an operation states follows
/// the operation, not the resource.
pub const SPECIFIED_RESOURCE_NOT_FOUND_MESSAGE: &str = "The specified resource was not found.";

/// Connect's refusal for a resource that does not exist, on an operation that states the error
/// shape's own documented sentence ([`SPECIFIED_RESOURCE_NOT_FOUND_MESSAGE`]).
pub fn specified_resource_not_found() -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(SPECIFIED_RESOURCE_NOT_FOUND_MESSAGE.to_string()),
    }
}

/// The `Message` a Connect `ResourceNotFoundException` carries when the resource it could not
/// resolve belongs to ANOTHER service — the resource a request REFERENCED by its ARN, and whose
/// owning service states it holds no such thing.
///
/// Entirely fixed text, with no variable part: it names neither the service that owns the
/// resource, nor its kind, nor the ARN the request carried, so nothing the caller sent is
/// reflected back. It is a sentence of its own, distinct from the one this service states for a
/// resource of ITS OWN that it could not resolve ([`RESOURCE_NOT_FOUND_MESSAGE`]) and from the
/// error shape's documented sentence ([`SPECIFIED_RESOURCE_NOT_FOUND_MESSAGE`]): the three are
/// not interchangeable.
pub const REFERENCED_RESOURCE_NOT_FOUND_MESSAGE: &str = "Specified resource not found";

/// Connect's refusal for a resource of ANOTHER service a request referenced by its ARN, which
/// that service states it does not hold ([`REFERENCED_RESOURCE_NOT_FOUND_MESSAGE`]).
///
/// Every operation of this service that resolves such a reference before it acts on it words
/// its modelled 404 here, whichever service owns the resource and whichever kind of resource it
/// is, so the service has exactly one spelling of that refusal.
pub fn referenced_resource_not_found() -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(REFERENCED_RESOURCE_NOT_FOUND_MESSAGE.to_string()),
    }
}

/// Connect's refusal for an operation that resolves the resources its input members name and
/// reports the TYPE of the one it could not resolve: `Resource not found of Type: <type>`.
///
/// Fixed text plus one variable part — the resource type of the input member that resolved to
/// nothing, spelled as the model spells that member's target (`ContactId`, `InstanceId`). The
/// rejected identifier itself is never quoted, so a value the caller sent is not reflected
/// back: only which KIND of resource was missing is reported.
pub fn resource_not_found_of_type(resource_type: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(format!("Resource not found of Type: {resource_type}")),
    }
}

/// The envelope Connect's request validation states a member-level constraint violation in:
/// `1 validation error detected: Value at '<member>' failed to satisfy constraint: <rule>`.
///
/// `member` is the path the request named the value under, as the service spells it — for a
/// member bound to the query string, its `@httpQuery` name — and `rule` is the rule it broke
/// ([`enum_value_set_rule`], [`at_least_rule`], [`at_most_rule`],
/// [`length_at_least_rule`]). The rejected VALUE is not part of the sentence: the envelope
/// states where the bad value was and what it had to satisfy, never what the caller sent, so no
/// caller input is reflected back into the error body.
///
/// This is the sentence of the layer in FRONT of the service's own handlers, and the recorded
/// refusals that carry it name that layer's own validation shape in `x-amzn-errortype` rather
/// than one of the operation's modelled errors — which is why a handler answers it through
/// [`crate::scaffolded::Scaffolded::validation`], the channel for a refusal this model declares
/// no shape for, rather than building a modelled error with it.
pub fn constraint_violation(member: &str, rule: &str) -> String {
    format!("1 validation error detected: Value at '{member}' failed to satisfy constraint: {rule}")
}

/// The [`constraint_violation`] rule clause for a value that is not a member of the set its
/// member admits: `Member must satisfy enum value set: [A, B]`.
///
/// `values` is the set the service accepts, in the order it enumerates them, so the sentence
/// tells the caller exactly which values it may send.
pub fn enum_value_set_rule(values: &[&str]) -> String {
    format!("Member must satisfy enum value set: [{}]", values.join(", "))
}

/// The [`constraint_violation`] rule clause for a number below the minimum its member admits:
/// `Member must have value greater than or equal to <minimum>`.
pub fn at_least_rule(minimum: i32) -> String {
    format!("Member must have value greater than or equal to {minimum}")
}

/// The other end of the same bound as [`at_least_rule`], in that layer's symmetric clause:
/// `Member must have value less than or equal to <maximum>`.
pub fn at_most_rule(maximum: i32) -> String {
    format!("Member must have value less than or equal to {maximum}")
}

/// The [`constraint_violation`] rule clause for a collection holding fewer entries than its
/// member admits: `Member must have length greater than or equal to <minimum>`.
pub fn length_at_least_rule(minimum: usize) -> String {
    format!("Member must have length greater than or equal to {minimum}")
}

/// The [`constraint_violation`] rule clause for a member the request left out where the service
/// requires a value: `Member must not be null`.
pub fn not_null_rule() -> String {
    "Member must not be null".to_string()
}

/// The path the validation layer names a member of one ELEMENT of a list by:
/// `<member>.<position>.member.<child>`, where `position` counts the elements from one.
///
/// The convention is the layer's own, and it is the same one the request boundary's walk builds
/// for a nested violation (`keySchema.2.member.keyType`), so a refusal this service states for
/// an element's member points a caller at the same place the boundary would.
pub fn element_member_path(member: &str, position: usize, child: &str) -> String {
    format!("{member}.{position}.member.{child}")
}

/// Connect's refusal for a `MaxResults` below the minimum its member's modelled `@range`
/// declares, on an operation that states its own sentence for that bound rather than the
/// validation envelope: `MaxResults must be at least <minimum>`.
///
/// `minimum` is the member's modelled lower bound (`MaxResult100`, `@range` min 1), so the
/// sentence states the limit the value actually broke; the rejected value is not quoted. This
/// is a different sentence from [`page_size_below_minimum`], which is what the instance
/// plane's own listings state — an operation states the one its own wire carries.
pub fn max_results_below_minimum(minimum: i32) -> InvalidParameterException {
    InvalidParameterException {
        message: Some(format!("MaxResults must be at least {minimum}")),
    }
}

/// The other end of the same bound, in the same operation's own words: `MaxResults cannot
/// exceed <maximum>`.
///
/// `maximum` is the member's modelled upper bound (`MaxResult100`, `@range` max 100). An
/// operation that states THIS sentence refuses a page size past the bound rather than trimming
/// the page to it, which is what tells it from the instance plane's own listings (see
/// [`super::LIST_INSTANCES_MAX_RESULTS_MAX`], where the maximum bounds the page the service
/// builds and not the request).
pub fn max_results_above_maximum(maximum: i32) -> InvalidParameterException {
    InvalidParameterException {
        message: Some(format!("MaxResults cannot exceed {maximum}")),
    }
}

/// The modelled `@range` bounds of `com.amazonaws.connect#MaxResult100`, the shape the page
/// size of these operations targets
/// (`smithy_query(query="shape",shape="MaxResult100")` -> range min 1 max 100).
pub const MAX_RESULT_100_MINIMUM: i32 = 1;
/// See [`MAX_RESULT_100_MINIMUM`].
pub const MAX_RESULT_100_MAXIMUM: i32 = 100;

/// The parameter name Connect publishes for a queue's `Name` member: the member is
/// `Name`, but the service calls it `QueueName` when it refuses one — so a refusal of
/// that member names `QueueName`, while a refusal of a path label names the label
/// (`InstanceId`, `QueueId`).
pub const QUEUE_NAME_PARAMETER: &str = "QueueName";
/// The modelled `@length` bound of `com.amazonaws.connect#CommonNameLength127`, the
/// shape `CreateQueue`'s `Name` targets
/// (`smithy_query(query="operation",operation="CreateQueue")` -> length min 1 max 127).
pub const QUEUE_NAME_MIN_LENGTH: usize = 1;
/// See [`QUEUE_NAME_MIN_LENGTH`].
pub const QUEUE_NAME_MAX_LENGTH: usize = 127;

#[cfg(test)]
mod tests {
    use super::*;

    /// The not-found sentence for a resource this account never held is fixed: it is the
    /// same string whatever was asked for. Each sentence for a RETIRED instance names that
    /// instance, in its own form.
    #[test]
    fn the_not_found_messages_name_only_an_instance() {
        assert_eq!(
            resource_not_found().message.as_deref(),
            Some("Resource not found")
        );
        for instance_id in [
            "11111111-2222-3333-4444-555555555555",
            "support",
            &"i".repeat(INSTANCE_ID_MAX_LENGTH),
        ] {
            for (sentence, expected) in [
                (
                    RetiredInstanceSentence::IdentifierBeforeWords,
                    format!("Instance {instance_id} not found"),
                ),
                (
                    RetiredInstanceSentence::IdentifierAfterWords,
                    format!("Instance not found: {instance_id}"),
                ),
            ] {
                let actual = instance_not_found(instance_id, sentence).message;
                assert_eq!(
                    actual.as_deref(),
                    Some(expected.as_str()),
                    "case {instance_id:?} in {sentence:?}: expected {expected:?}, got {actual:?}"
                );
            }
        }
    }

    /// Which sentence an instance-addressing operation states follows what the store knows
    /// about the identifier, and then which form that operation words a retired instance
    /// in: an identifier the store retired names that instance in the operation's form, and
    /// every identifier it never held takes the one fixed sentence whichever operation asks.
    #[test]
    fn the_instance_refusal_follows_what_the_store_knows_of_the_identifier() {
        let retired = "a1b2c3d4-5e6f-4a7b-8c9d-0e1f2a3b4c5d";
        let mut store = ComAmazonawsConnectAmazonconnectserviceState::default();
        store.retire_instance(retired);

        let cases: Vec<(&str, String, bool)> = vec![
            ("the identifier a delete retired", retired.to_string(), true),
            (
                "another identifier of the minted form",
                "7f3c9b21-0d4e-4a86-9c15-2b6f8e5d1a30".to_string(),
                false,
            ),
            (
                "the retired identifier in upper case",
                retired.to_ascii_uppercase(),
                false,
            ),
            ("a name, not an identifier", "support".to_string(), false),
            (
                "the longest identifier the model admits",
                "i".repeat(INSTANCE_ID_MAX_LENGTH),
                false,
            ),
        ];
        for (case, instance_id, is_retired) in cases {
            for sentence in [
                RetiredInstanceSentence::IdentifierBeforeWords,
                RetiredInstanceSentence::IdentifierAfterWords,
            ] {
                let expected = if is_retired {
                    sentence.message(&instance_id)
                } else {
                    RESOURCE_NOT_FOUND_MESSAGE.to_string()
                };
                let actual = store
                    .missing_instance_refusal(&instance_id, sentence)
                    .message;
                assert_eq!(
                    actual.as_deref(),
                    Some(expected.as_str()),
                    "case {case:?} in {sentence:?}: expected {expected:?}, got {actual:?}"
                );
            }
        }
    }

    /// A parameter refusal names the member and nothing else.
    #[test]
    fn a_parameter_refusal_names_the_member() {
        for member in ["InstanceId", "QueueId"] {
            let expected = format!("Invalid parameter: {member}");
            let actual = invalid_parameter(member).message;
            assert_eq!(
                actual.as_deref(),
                Some(expected.as_str()),
                "member {member:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// A refusal of a value the service cannot read names the member and nothing else, in
    /// the same sentence opening a page-size refusal takes.
    #[test]
    fn an_enum_refusal_names_the_member() {
        for member in ["AttributeType", "ResourceType"] {
            let expected = format!("Invalid {member}");
            let actual = invalid_enum_value(member).message;
            assert_eq!(
                actual.as_deref(),
                Some(expected.as_str()),
                "member {member:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// A length refusal names the published parameter and the violated bound.
    #[test]
    fn a_length_refusal_names_the_parameter_and_the_bound() {
        let above = value_above_maximum_length(QUEUE_NAME_PARAMETER, QUEUE_NAME_MAX_LENGTH).message;
        assert_eq!(
            above.as_deref(),
            Some("The value for QueueName must be less than or equal to 127"),
            "got {above:?}"
        );
        let below = value_below_minimum_length(QUEUE_NAME_PARAMETER, QUEUE_NAME_MIN_LENGTH).message;
        assert_eq!(
            below.as_deref(),
            Some("The value for QueueName must be greater than or equal to 1"),
            "got {below:?}"
        );
    }

    /// A path label is acceptable exactly when it has the identifier form this service
    /// mints; anything else is refused, including a value the modelled `@length` bound
    /// would have admitted.
    #[test]
    fn a_path_label_is_an_identifier_of_the_minted_form() {
        let id = "11111111-2222-3333-4444-555555555555";
        let cases: Vec<(&str, String, bool)> = vec![
            ("a minted identifier", id.to_string(), true),
            // The form is case-insensitive, so an upper-case label is an identifier —
            // just not one of the lower-case ids this service mints, so it resolves to
            // no resource rather than being refused as a parameter.
            ("upper-case hex", id.to_ascii_uppercase(), true),
            ("empty", String::new(), false),
            ("a name, not an identifier", "support".to_string(), false),
            ("a truncated id", id[..8].to_string(), false),
            (
                "the right groups, a non-hex character",
                "1111111z-2222-3333-4444-555555555555".to_string(),
                false,
            ),
            (
                "the right characters, the wrong groups",
                "11111111-2222-3333-4444555555555555".to_string(),
                false,
            ),
            // Inside the modelled `InstanceId` bound (1..100 characters) and outside it:
            // neither is an identifier.
            ("one character", "a".to_string(), false),
            ("100 characters", "i".repeat(100), false),
            ("101 characters", "i".repeat(101), false),
            (
                "a resource ARN",
                format!("arn:aws:connect:us-east-1:123456789012:instance/{id}/queue/{id}"),
                false,
            ),
        ];
        for (case, label, accepted) in cases {
            let actual = super::super::is_resource_id(&label);
            assert_eq!(
                actual, accepted,
                "case {case:?}: expected accepted={accepted}, got {actual}"
            );
        }
    }

    /// An instance-plane label is placed in one of three classes, in one order: blank
    /// (the malformed request), longer than the identifier's modelled `@length` maximum
    /// (the identifier the service cannot read), or a label it resolves against state.
    #[test]
    fn an_instance_label_is_refused_by_its_class() {
        let id = "11111111-2222-3333-4444-555555555555";
        let cases: Vec<(&str, String, Option<&str>)> = vec![
            ("a minted identifier", id.to_string(), None),
            ("upper-case hex", id.to_ascii_uppercase(), None),
            ("empty", String::new(), Some(INVALID_REQUEST_MESSAGE)),
            ("one space", " ".to_string(), Some(INVALID_REQUEST_MESSAGE)),
            (
                "several spaces",
                "   ".to_string(),
                Some(INVALID_REQUEST_MESSAGE),
            ),
            ("a tab", "\t".to_string(), Some(INVALID_REQUEST_MESSAGE)),
            // Inside the modelled bound, so resolved however unlike a minted id it
            // looks: the instance plane states no refusal for these.
            ("a name, not an identifier", "support".to_string(), None),
            ("a truncated id", id[..8].to_string(), None),
            ("one character, the modelled minimum", "a".to_string(), None),
            (
                "an identifier with whitespace around it",
                format!(" {id} "),
                None,
            ),
            // Both sides of the modelled maximum.
            (
                "the modelled maximum length",
                "i".repeat(INSTANCE_ID_MAX_LENGTH),
                None,
            ),
            (
                "one past the modelled maximum",
                "i".repeat(INSTANCE_ID_MAX_LENGTH + 1),
                Some(INSTANCE_ID_NOT_VALID_MESSAGE),
            ),
            (
                "far past the modelled maximum",
                "i".repeat(INSTANCE_ID_MAX_LENGTH * 3),
                Some(INSTANCE_ID_NOT_VALID_MESSAGE),
            ),
        ];
        for (case, label, expected) in cases {
            let actual = instance_label_refusal(&label).and_then(|refusal| refusal.message);
            assert_eq!(
                actual.as_deref(),
                expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// A page-size refusal names the member the caller sent and the minimum its model
    /// declares, and quotes no value.
    #[test]
    fn a_page_size_refusal_names_the_member_and_the_minimum() {
        for (member, minimum, expected) in [
            (
                "MaxResults",
                1,
                "Invalid MaxResults. MaxResults should have minimum value of 1.",
            ),
            (
                "PageSize",
                5,
                "Invalid PageSize. PageSize should have minimum value of 5.",
            ),
        ] {
            let actual = page_size_below_minimum(member, minimum).message;
            assert_eq!(
                actual.as_deref(),
                Some(expected),
                "member {member:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// The not-found sentence an operation that reports WHICH kind of resource it could not
    /// resolve states: fixed text plus the resource type, and never the identifier asked for.
    #[test]
    fn a_typed_not_found_names_the_resource_type_and_no_identifier() {
        for resource_type in ["ContactId", "InstanceId", "DataTableId"] {
            let expected = format!("Resource not found of Type: {resource_type}");
            let actual = resource_not_found_of_type(resource_type).message;
            assert_eq!(
                actual.as_deref(),
                Some(expected.as_str()),
                "type {resource_type:?}: expected {expected:?}, got {actual:?}"
            );
        }
        let documented = specified_resource_not_found().message;
        assert_eq!(
            documented.as_deref(),
            Some("The specified resource was not found."),
            "got {documented:?}"
        );
    }

    /// The sentence a resource of ANOTHER service that a request referenced carries: fixed
    /// text with no variable part, and a sentence of its own — none of this service's other
    /// not-found sentences is the same string.
    #[test]
    fn a_referenced_resource_not_found_is_its_own_fixed_sentence() {
        let actual = referenced_resource_not_found().message;
        assert_eq!(
            actual.as_deref(),
            Some("Specified resource not found"),
            "got {actual:?}"
        );
        for other in [
            RESOURCE_NOT_FOUND_MESSAGE,
            SPECIFIED_RESOURCE_NOT_FOUND_MESSAGE,
            INSTANCE_NOT_FOUND_MESSAGE,
        ] {
            assert_ne!(
                REFERENCED_RESOURCE_NOT_FOUND_MESSAGE, other,
                "the referenced-resource sentence is not {other:?}"
            );
        }
    }

    /// The sentence a storage-configuration association an operation was asked to CHANGE
    /// carries: fixed text with no variable part, and a sentence of its own — none of this
    /// service's other not-found sentences is the same string.
    #[test]
    fn a_storage_config_not_found_is_its_own_fixed_sentence() {
        let actual = storage_config_not_found().message;
        assert_eq!(
            actual.as_deref(),
            Some("Storage Config not found"),
            "got {actual:?}"
        );
        for other in [
            RESOURCE_NOT_FOUND_MESSAGE,
            SPECIFIED_RESOURCE_NOT_FOUND_MESSAGE,
            REFERENCED_RESOURCE_NOT_FOUND_MESSAGE,
            INSTANCE_NOT_FOUND_MESSAGE,
        ] {
            assert_ne!(
                STORAGE_CONFIG_NOT_FOUND_MESSAGE, other,
                "the storage-configuration sentence is not {other:?}"
            );
        }
    }

    /// The validation envelope names the member path and the rule it broke, and NEVER the
    /// rejected value — whatever the rule and however long the value was.
    #[test]
    fn the_validation_envelope_states_the_member_and_the_rule_only() {
        let cases: Vec<(&str, &str, String, String)> = vec![
            (
                "an off-enum value set",
                "status",
                enum_value_set_rule(&["INITIATED", "PASSED"]),
                "1 validation error detected: Value at 'status' failed to satisfy constraint: \
                 Member must satisfy enum value set: [INITIATED, PASSED]"
                    .to_string(),
            ),
            (
                "a one-member value set",
                "channel",
                enum_value_set_rule(&["VOICE"]),
                "1 validation error detected: Value at 'channel' failed to satisfy constraint: \
                 Member must satisfy enum value set: [VOICE]"
                    .to_string(),
            ),
            (
                "a number below its range minimum",
                "maxResults",
                at_least_rule(MAX_RESULT_100_MINIMUM),
                "1 validation error detected: Value at 'maxResults' failed to satisfy \
                 constraint: Member must have value greater than or equal to 1"
                    .to_string(),
            ),
            (
                "a number above its range maximum",
                "maxResults",
                at_most_rule(MAX_RESULT_100_MAXIMUM),
                "1 validation error detected: Value at 'maxResults' failed to satisfy \
                 constraint: Member must have value less than or equal to 100"
                    .to_string(),
            ),
            (
                "a collection below its length minimum",
                "values",
                length_at_least_rule(1),
                "1 validation error detected: Value at 'values' failed to satisfy constraint: \
                 Member must have length greater than or equal to 1"
                    .to_string(),
            ),
            (
                "another modelled minimum",
                "pageSize",
                at_least_rule(5),
                "1 validation error detected: Value at 'pageSize' failed to satisfy constraint: \
                 Member must have value greater than or equal to 5"
                    .to_string(),
            ),
        ];
        for (case, member, rule, expected) in cases {
            let actual = constraint_violation(member, &rule);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// The page-size sentences these operations state name the modelled bound and nothing the
    /// caller sent.
    #[test]
    fn the_max_results_sentences_name_the_modelled_bounds() {
        for minimum in [MAX_RESULT_100_MINIMUM, 5] {
            let expected = format!("MaxResults must be at least {minimum}");
            let actual = max_results_below_minimum(minimum).message;
            assert_eq!(
                actual.as_deref(),
                Some(expected.as_str()),
                "minimum {minimum}: expected {expected:?}, got {actual:?}"
            );
        }
        for maximum in [MAX_RESULT_100_MAXIMUM, 10] {
            let expected = format!("MaxResults cannot exceed {maximum}");
            let actual = max_results_above_maximum(maximum).message;
            assert_eq!(
                actual.as_deref(),
                Some(expected.as_str()),
                "maximum {maximum}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
