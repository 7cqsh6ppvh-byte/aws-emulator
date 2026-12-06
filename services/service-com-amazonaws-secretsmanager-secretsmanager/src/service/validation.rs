// SPDX-License-Identifier: CC0-1.0

//! How this service words the requests the framework refused before any handler ran.
//!
//! The boundary validator finds a value that failed the rules the model declares and hands
//! this service the violations ([`Violation`]: the member path, what it failed, and the value
//! as the walk rendered it), with the lists the request carried where the seam it arrived on
//! has them ([`crate::service`] owns that seam). The envelope over those clauses, each clause
//! itself, the `@pattern` rendering and the grouping of a constraint a list's ELEMENTS broke
//! are the SHARED ones ([`service_common::validation_message`]), so this service cannot word
//! one constraint differently from the next; what lives here is only the six choices that
//! are this service's own, and the first four are made by handing the violations through
//! before that shared rendering runs:
//!
//! * a rejected value is echoed only up to [`MAX_ECHOED_VALUE`] bytes, and a longer one
//!   states that bounded prefix followed by [`ELISION`] — the marker this service's own
//!   recorded clauses carry, which names no byte count (the other marker in the tree,
//!   `... [<n> bytes]`, is what [`service_common::validation::echo_held_to`] keeps). A
//!   caller controls the length of what it sends, and a value that failed a MAXIMUM bound is
//!   by definition longer than the member may hold, so echoing it whole reproduces in a
//!   response body — which a client logs, traces and attaches to a ticket — exactly what the
//!   service refused to store. It holds for the value a clause states at a COLLECTION member
//!   too — the list the request carried there, rendered — since that rendering is no shorter
//!   than the value that broke the rule;
//! * an enumerated type's admitted values are stated in the order THIS SERVICE lists that
//!   set in ([`crate::state::STATED_VALUE_SETS`]), which is a property of the enumerated
//!   type rather than of the member, the operation or the request that carried the value;
//! * a `Name` the service cannot use, and the EMPTY `SecretId` — which names no secret
//!   either — carry the one sentence stating what a name may be built from
//!   ([`crate::state::INVALID_SECRET_NAME_MESSAGE`]), the same sentence the create's own
//!   charset check and the handler-side identifier reading answer with, so one unusable
//!   name reads the same whether the boundary or the handler refused it; and a value past
//!   one of the maximums this
//!   service enforces ITSELF ([`STATED_MAXIMUMS`]), or outside one of the grammars it states
//!   itself ([`STATED_GRAMMARS`]), states that operation's own modelled refusal instead of a
//!   constraint clause \u2014 as does a `SecretId` past the size a `SecretId` may be
//!   ([`crate::state::SECRET_ID_TOO_LONG_MESSAGE`]);
//! * a PAGINATION TOKEN outside the length its shape declares is not a constraint failure at
//!   all ([`next_token_outside_the_declared_length`]): a continuation token is opaque to the
//!   client, so its length is no rule a caller can be held to, and a value this service
//!   cannot resume from is the invalid-token refusal every paginated operation of this model
//!   declares ([`INVALID_TOKEN_CODE`], [`crate::state::INVALID_NEXT_TOKEN_MESSAGE`]) whatever
//!   its length — the same answer the paginated handlers give a token INSIDE that length that
//!   resumes nothing ([`crate::state::decode_next_token`]). Its clause is set aside, so a
//!   request that broke another rule beside it still reads as that rule's refusal;
//! * a constraint one of a LIST member's elements broke is stated at that member, carrying
//!   the element shape's whole declared constraint set ([`element_set`]) and the list the
//!   REQUEST held there, where the framework reports the offending element alone and the one
//!   constraint it broke. The set is read off the model by the member's own name, because a
//!   list member of this model sits inside a structure its input nests as often as directly
//!   on the input; the `@pattern` inside that set is quoted as the MODEL writes it, which is
//!   the rendering a nested set states — a clause stated at a member of its own quotes the
//!   expression this service PUBLISHES for that member's shape ([`PUBLISHED_AS_DECLARED`]),
//!   which for most of them is the unanchored rendering of the same expression;
//! * a rule broken on the KMS key reference a request carries is not a rule this service
//!   checks at all: the reference is handed to KMS, so the refusal is the one that path
//!   answered — the standard report under [`KMS_VALIDATION_PREFIX`], quoting the reference as
//!   the request sent it ([`through_the_kms_path`]).
//!
//! One reading sits beside those: WHICH members a clause states no value for, which is the
//! model's answer rather than a choice ([`WITHHELD_MEMBERS`]).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use ::aws_smithy_runtime_api::http::Response as RtResponse;
use ::aws_smithy_schema::Schema;
use service_common::sensitive_members::WithheldMembers;
use service_common::validation::{list_of_element, unanchored_unless_published_as_declared};
use service_common::validation_message::{element_constraint_set, element_set_requirement};
use smithy_server_runtime::{Refusal, Refused, Violation, ViolationKind};

/// This service's Smithy model: the one source for which of its members are `@sensitive`,
/// and so for which values a clause states none.
///
/// Embedded from the copy this crate's build script writes out of that file: the model's
/// WIRE FACTS, without the entries nothing here reads.
const MODEL_JSON: &str = include_str!(concat!(
    env!("OUT_DIR"),
    "/com-amazonaws-secretsmanager-secretsmanager.json"
));

/// The members of this model whose value a clause WITHHOLDS, read off [`MODEL_JSON`] rather
/// than listed here — this model marks the material a caller submits, `SecretString`,
/// `SecretBinary` and the rotation token.
///
/// Read from the model rather than from the violation's own flag, because the two seams this
/// module serves hand that flag over differently: the walk that collects a request's lists
/// puts a withheld value BACK (`service_common::validation`, which states why) and clears the
/// flag with it, so a decision taken on the flag alone would echo into a response exactly the
/// material the member is marked to keep out of one. The flag is still honoured beside this,
/// so a member the model marks only on one of two inputs of one name keeps its clause.
static WITHHELD_MEMBERS: LazyLock<WithheldMembers> =
    LazyLock::new(|| WithheldMembers::from_model(MODEL_JSON));

/// The error code every constraint refusal of this service travels under, which is also
/// the code the shared rendering answers: a client branches on the code, so rewording a
/// clause must not move it.
const CONSTRAINT_CODE: &str = "ValidationException";

/// The code a parameter refusal of this service travels under: "The parameter name or
/// value is invalid." (`InvalidParameterException`, this service's Smithy model).
const PARAMETER_CODE: &str = "InvalidParameterException";

/// The code a refusal about the REQUEST travels under: "You provided a parameter value
/// that is not valid for the current state of the resource."
/// (`InvalidRequestException`, this service's Smithy model) — the class the batched read's
/// page-size rule is answered in.
const REQUEST_CODE: &str = "InvalidRequestException";

/// The `@pattern` expressions this service publishes EXACTLY as the model writes them,
/// anchors included, keyed by the expression because what a service publishes belongs to the
/// SHAPE and so holds for every member targeting it.
///
/// Two shapes of this model are published that way, each because its own recorded refusal
/// quotes the whole-value form: `RotationTokenType` and `RegionType` — the Region code of a
/// replica (`smithy_query(query="shape",shape="RotationTokenType")`,
/// `smithy_query(query="shape",shape="ReplicaRegionType")`). Every other expression of this
/// model is published without the pair the model writes around it, which is the rendering the
/// shared reading drops ([`unanchored_unless_published_as_declared`], which owns both rules);
/// the rotation window's expression is the one this model's own recordings show in that
/// rendering.
const PUBLISHED_AS_DECLARED: &[&str] = &[r"^[a-zA-Z0-9\-]+$", r"^([a-z]+-)+\d+$"];

/// How a clause of this service quotes a `@pattern` back: the expression this service
/// publishes for the member's shape ([`PUBLISHED_AS_DECLARED`]). The CHECK always used the
/// model's pattern as written.
fn quoted_pattern(regex: &str) -> String {
    unanchored_unless_published_as_declared(regex, PUBLISHED_AS_DECLARED)
}

/// How many bytes of a rejected value a clause of this service echoes before the rest is
/// elided.
const MAX_ECHOED_VALUE: usize = 64;

/// What stands in for the bytes an elided echo leaves out.
const ELISION: &str = " ...";

/// What a refusal this service reached through its KMS path states before the report
/// itself.
///
/// Secrets Manager does not check the KMS key reference a request carries against the rules
/// that shape declares itself: it hands the reference to KMS and states the answer that path
/// came back with, introduced by this fixed text. So a client branching on it can tell a key
/// reference it cannot use from a secret parameter it cannot use, which is the whole point of
/// the prefix.
const KMS_VALIDATION_PREFIX: &str = "KMS validation failed - ";

/// The parameter a report KMS's own validation answered states its clause at.
///
/// A key reference is handed to KMS as the key id of the call this service makes about it, so
/// the member that report names is THAT call's parameter rather than the member of this model
/// the reference arrived in (`DescribeKeyRequest$KeyId` -> `KeyIdType`, the KMS model). The
/// requirement is the same number whichever side counted: KMS bounds its key id at 2048 bytes
/// exactly as this model bounds the member carrying one.
const KMS_KEY_ID_PARAMETER: &str = "keyId";

/// The member a KMS key reference of this model is carried in, as the framework spells a
/// member (lowerCamel).
///
/// Every member of this model that targets the KMS key-id shape is named that
/// (`smithy_query(query="shape",shape="KmsKeyIdType")`, reached from `CreateSecret`,
/// `UpdateSecret` and a replica region's own structure), so the rule below is the SHAPE's
/// and holds wherever a request carries one.
const KMS_KEY_MEMBER: &str = "kmsKeyId";

/// Whether `path` names a KMS key reference: the member itself, at whatever depth and
/// position a request carried it — a replica region's key sits inside a list of structures.
fn names_a_kms_key(path: &str) -> bool {
    path.rsplit('.').next() == Some(KMS_KEY_MEMBER)
}

/// The member path `CreateSecret`'s `Name` is reported at, as the framework spells a
/// top-level member (lowerCamel). It is the only member of this service's model at that
/// path, so the name rule below reaches nothing else.
const NAME_PATH: &str = "name";

/// The member path a `SecretId` is reported at, as the framework spells a top-level member
/// (lowerCamel) — the one member of this model at that path, and the member every operation
/// addressed to one secret carries.
const SECRET_ID_PATH: &str = "secretId";

/// The member path a pagination token is reported at, as the framework spells a top-level
/// member (lowerCamel).
///
/// Every member of this model that carries a continuation token is named that and sits
/// directly on its operation's input (`BatchGetSecretValueRequest$NextToken`,
/// `ListSecretsRequest$NextToken`, `ListSecretVersionIdsRequest$NextToken`,
/// `ListResourcePoliciesRequest$NextToken`, all targeting `NextTokenType` — this service's
/// Smithy model), so the rule below is the TOKEN's and holds at every read that pages.
const NEXT_TOKEN_PATH: &str = "nextToken";

/// The code a pagination token this service cannot resume from is refused under
/// (`InvalidNextTokenException`, HTTP 400, "The `NextToken` value is invalid." — this
/// service's Smithy model), which every operation that carries a token models.
const INVALID_TOKEN_CODE: &str = "InvalidNextTokenException";

/// Whether `violation` is a pagination token outside the LENGTH its shape declares.
///
/// A continuation token is opaque: the service mints it, the client hands it back unchanged
/// and reads nothing out of it, so the bound the shape declares describes what this service
/// ISSUES rather than a rule the caller can break. A value outside it is simply one no page
/// can be resumed from, which is the invalid-token refusal — at either end of the bound, since
/// neither end is a contract with the client.
fn next_token_outside_the_declared_length(violation: &Violation) -> bool {
    violation.path == NEXT_TOKEN_PATH
        && matches!(
            violation.kind,
            ViolationKind::MinLength(_) | ViolationKind::MaxLength(_)
        )
}

/// Whether `violation` is a `SecretId` past the size a `SecretId` may be.
///
/// A size limit belongs to the SHAPE the member targets (`SecretIdType`, this service's
/// Smithy model), so it holds at every operation that carries one — and
/// `InvalidParameterException` is one of this service's common errors, so every one of them
/// models the refusal. A `SecretId` BELOW the minimum is not past a size limit and keeps its
/// own answer.
fn secret_id_past_the_size_limit(violation: &Violation) -> bool {
    violation.path == SECRET_ID_PATH && matches!(violation.kind, ViolationKind::MaxLength(_))
}

/// One MAXIMUM this service refuses in its OWN words rather than with the shared
/// constraint clause: the operation whose input declares it, the member path the boundary
/// walk reports it at, the modelled error code the refusal travels under, and the sentence
/// it states.
///
/// Secrets Manager enforces some of its documented parameter limits in the service itself:
/// such a request is answered with one of THAT OPERATION's modelled errors and a sentence
/// stating the rule, so a client that branches on the modelled code to page smaller or to
/// split a document sees it — where the shared `ValidationException` envelope is a code the
/// operation does not model at all, and states the value it refused. Every other bound this
/// model declares keeps that shared clause, so only the maximums the service states itself
/// are listed in [`STATED_MAXIMUMS`].
///
/// A MAXIMUM, not a minimum: each sentence says the value is past a documented ceiling, so
/// it is answered for a value that is too large or too long and never for one below a
/// floor, which keeps its own clause.
struct StatedMaximum {
    operation: &'static str,
    path: &'static str,
    code: &'static str,
    /// The sentence, built where that operation's own refusals are worded.
    message: fn() -> String,
}

/// Every maximum of this service stated that way, keyed by the operation as well as the
/// member: a limit belongs to the parameter of ONE operation, and the same member name on
/// another operation (a page size with a bound of its own) keeps the shared clause.
///
/// The path is the member path with every list POSITION dropped ([`positionless`]), so a
/// member of a list's ELEMENTS is named once however many positions a request carried.
const STATED_MAXIMUMS: &[StatedMaximum] = &[
    // The batched read's id list and its page size: both bound by the one batch that read
    // answers, and both modelled errors of that operation.
    StatedMaximum {
        operation: "BatchGetSecretValue",
        path: "secretIdList",
        code: PARAMETER_CODE,
        message: crate::ops::batch_get_secret_value::too_many_ids_message,
    },
    StatedMaximum {
        operation: "BatchGetSecretValue",
        path: "maxResults",
        code: REQUEST_CODE,
        message: crate::ops::batch_get_secret_value::max_results_above_batch_message,
    },
    // A resource policy document past the size limit Secrets Manager documents for one
    // (`crate::state::RESOURCE_POLICY_CHARS`), at both members that carry such a document —
    // the limit is the DOCUMENT's, so the attach and the pre-flight validation stand or
    // fall by it alike, and neither quotes the document back.
    StatedMaximum {
        operation: "PutResourcePolicy",
        path: "resourcePolicy",
        code: PARAMETER_CODE,
        message: resource_policy_too_long_message,
    },
    StatedMaximum {
        operation: "ValidateResourcePolicy",
        path: "resourcePolicy",
        code: PARAMETER_CODE,
        message: resource_policy_too_long_message,
    },
    // How many values ONE filter carries (`crate::state::FILTER_VALUES_PER_FILTER`), at the
    // batched read alone: that read states its own refusals for a filter's values — this
    // count beside the value's own length and character set — and the sentence names the
    // count instead of quoting the values back. The LISTING is deliberately absent, for the
    // reason the pagination token below is: the count `FilterValuesStringList` admits is a
    // rule the MODEL states about the member, so a filter of the listing carrying more
    // values keeps the shared constraint clause, which names the position the request
    // carried that filter at and the bound it broke — exactly as the listing already
    // answers for the filter LIST's own count, for its page size, and for a filter value's
    // length and character set.
    StatedMaximum {
        operation: "BatchGetSecretValue",
        path: "filters.member.values",
        code: PARAMETER_CODE,
        message: crate::state::too_many_filter_values_message,
    },
    // How long ONE filter value may be (`crate::state::FILTER_VALUE_CHARS`), at the batched
    // read alone: the length is measured where that read states its own refusals for this
    // member, and the sentence names the limit instead of quoting the value back. The listing
    // keeps the shared clause for it, exactly as it does for the value's character set.
    StatedMaximum {
        operation: "BatchGetSecretValue",
        path: "filters.member.values.member",
        code: PARAMETER_CODE,
        message: crate::state::filter_value_too_long_message,
    },
    // A pagination token is deliberately absent from this table: its length is not a rule a
    // caller is held to at all, so a token outside the declared bound is set aside before
    // this table is consulted and answered as the invalid token it is
    // ([`next_token_outside_the_declared_length`]) rather than as one operation's own stated
    // maximum.
];

/// The sentence a document past [`crate::state::RESOURCE_POLICY_CHARS`] is refused with,
/// as a function so [`STATED_MAXIMUMS`] can name it beside the ones that state a bound.
fn resource_policy_too_long_message() -> String {
    crate::state::RESOURCE_POLICY_TOO_LONG_MESSAGE.to_string()
}

/// One DOMAIN of admitted values this service refuses outside of in its OWN words rather
/// than with the shared constraint clause: the operation whose parameter it is, the member
/// path the value is reported at ([`positionless`]), which domain that is ([`Domain`]), the
/// modelled error code the refusal travels under, and the sentence built from the rejected
/// value.
///
/// The counterpart of [`STATED_MAXIMUMS`] for the values a member admits: a value outside
/// the character set or the enumerated set a parameter admits is a parameter the service
/// cannot use, so it is answered with that operation's own modelled error and a sentence
/// naming the value — never with the clause stating the whole declared set, which travels
/// under a code the operation does not model.
///
/// Keyed by the OPERATION as well as the member, exactly as [`STATED_MAXIMUMS`] is: a
/// sentence of this service's own is a property of one operation's parameter, and the same
/// member on another operation states the shared clause instead.
struct StatedGrammar {
    operation: &'static str,
    path: &'static str,
    code: &'static str,
    /// Which DOMAIN the value fell outside, since a member's admitted values are stated
    /// either as a character set or as an enumerated set.
    domain: Domain,
    /// The sentence, built from the value the request carried.
    message: fn(&str) -> String,
}

/// The kind of domain a [`StatedGrammar`] row answers for: the characters a `@pattern`
/// admits, or the values an enumerated type admits. Both are "this value is not one the
/// member may carry", which is why one table states them.
#[derive(PartialEq, Eq)]
enum Domain {
    /// A `@pattern` the value falls outside.
    CharacterSet,
    /// An enumerated type's admitted values the value is not one of.
    EnumeratedSet,
}

impl Domain {
    /// Whether `kind` is a value outside this domain.
    fn broken_by(&self, kind: &ViolationKind) -> bool {
        match self {
            Self::CharacterSet => matches!(kind, ViolationKind::Pattern(_)),
            Self::EnumeratedSet => matches!(kind, ViolationKind::EnumValue(_)),
        }
    }
}

/// Every domain of this service stated that way: the two members of a `Filter` of the
/// BATCHED READ — the values, whose `@pattern` (`FilterValueStringType`, this service's
/// Smithy model) is the character set a search value may be built from, and the key, whose
/// enumerated type (`FilterNameStringType`) is the attributes a selection may be made on.
///
/// The batched read only: the listing reports both of those members with the shared
/// constraint clause — nesting the element shape's whole declared set for the values, and
/// stating the whole admitted set for the key — which is what its own recordings show, so
/// its rows are deliberately absent rather than forgotten.
const STATED_GRAMMARS: &[StatedGrammar] = &[
    StatedGrammar {
        operation: "BatchGetSecretValue",
        path: "filters.member.values.member",
        code: PARAMETER_CODE,
        domain: Domain::CharacterSet,
        message: crate::state::invalid_filter_value_message,
    },
    // The KEY of a `Filter` of the same read, whose enumerated set
    // (`FilterNameStringType`, this service's Smithy model) is the attributes a selection
    // may be made on: a key outside it names no attribute, so the batched read states its
    // own parameter refusal naming that key. The listing is deliberately absent here for
    // the same reason as above — its own recordings state the shared clause nesting the
    // whole admitted set for this member.
    StatedGrammar {
        operation: "BatchGetSecretValue",
        path: "filters.member.key",
        code: PARAMETER_CODE,
        domain: Domain::EnumeratedSet,
        message: crate::state::invalid_filter_key_message,
    },
];

/// `path` with every list POSITION dropped: `filters.1.member.values` reads
/// `filters.member.values`, and a top-level member is unchanged.
///
/// A rule this service states for a member states it for that member wherever a request
/// carried it, so the tables above are keyed by the path a member is reported at with the
/// positions of the lists above it left out.
fn positionless(path: &str) -> String {
    let steps: Vec<&str> = path
        .split('.')
        .filter(|step| !step.bytes().all(|byte| byte.is_ascii_digit()))
        .collect();
    steps.join(".")
}

/// Whether `kind` is a value past a MAXIMUM the model declares — too long, or too large.
fn past_a_maximum(kind: &ViolationKind) -> bool {
    matches!(
        kind,
        ViolationKind::MaxLength(_) | ViolationKind::MaxValue(_)
    )
}

/// How `operation` states a maximum one of `violations` broke, or `None` when it states
/// none — which leaves the shared constraint clause to answer.
fn stated_maximum(operation: Option<&str>, violations: &[Violation]) -> Option<Refused> {
    let operation = operation?;
    let stated = STATED_MAXIMUMS.iter().find(|maximum| {
        maximum.operation == operation
            && violations.iter().any(|violation| {
                positionless(&violation.path) == maximum.path && past_a_maximum(&violation.kind)
            })
    })?;
    Some(Refused {
        code: stated.code.to_string(),
        message: (stated.message)(),
    })
}

/// How this service states a grammar one of `violations` broke ([`STATED_GRAMMARS`]), or
/// `None` when it states none — which leaves the shared constraint clause to answer.
///
/// The sentence names the value the request carried AS SENT, not held to the bound a
/// constraint clause echoes under: that bound is a property of the clause this service's
/// recordings show it in, and this sentence is the one AWS states with the value copied from
/// the request. The value is still bounded — the member's own declared maximum, and the
/// ceiling the collecting walk restores an echo under
/// (`service_common::validation::MAX_RESTORED_ECHO`) — so one request cannot size the
/// response it is refused with.
///
/// A violation whose value no walk could carry keeps the shared CLAUSE instead: this
/// sentence is nothing but the fixed text and that value, so a refusal that could only state
/// an empty one tells a caller less than the clause naming the member and its whole
/// constraint set.
fn stated_grammar(operation: Option<&str>, violations: &[Violation]) -> Option<Refused> {
    let operation = operation?;
    let (stated, violation) = STATED_GRAMMARS
        .iter()
        .filter(|grammar| grammar.operation == operation)
        .find_map(|grammar| {
            let broken = violations.iter().find(|violation| {
                positionless(&violation.path) == grammar.path
                    && grammar.domain.broken_by(&violation.kind)
            })?;
            Some((grammar, broken))
        })?;
    let value = violation.value.as_deref().filter(|value| !value.is_empty())?;
    Some(Refused {
        code: stated.code.to_string(),
        message: (stated.message)(value),
    })
}

/// One list member whose EMPTY value this service refuses in its OWN words, with a sentence
/// naming a SIBLING member of the same structure: the operation whose parameter it is, the
/// list's member path ([`positionless`]), the sibling member whose value the sentence states,
/// the modelled error code the refusal travels under, and the sentence.
///
/// The third counterpart of [`STATED_MAXIMUMS`], for the MINIMUM end of a collection: a list
/// the request left empty carries no value for what it was supposed to select, so the service
/// states it as a parameter it cannot use and names the member that says what the empty list
/// was FOR — which no violation carries, since the violation is about the list.
struct StatedEmptyList {
    operation: &'static str,
    path: &'static str,
    /// The sibling member the sentence names, as the walk spells a member of the same
    /// structure — the last step of its own path.
    names: &'static str,
    code: &'static str,
    /// The sentence, built from that sibling's value.
    message: fn(&str) -> String,
}

/// Every empty collection of this service stated that way: the `Values` of a `Filter` of the
/// BATCHED READ, modelled `@length` 1..10 (`FilterValuesStringList`, this service's Smithy
/// model), so an empty list is below the count the member requires.
///
/// A filter with no values selects nothing for the attribute its `Key` names, so the read is
/// refused as a parameter naming that key. The batched read only, exactly as the two tables
/// above: the listing states the shared clause for this member.
const STATED_EMPTY_LISTS: &[StatedEmptyList] = &[StatedEmptyList {
    operation: "BatchGetSecretValue",
    path: "filters.member.values",
    names: "key",
    code: PARAMETER_CODE,
    message: crate::state::invalid_filter_values_for_key_message,
}];

/// `path` with its last step replaced by `member`: the path of the SIBLING member `member` of
/// the structure the member at `path` belongs to, with the positions the request carried left
/// as they are — `filters.1.member.values` reads `filters.1.member.key`.
fn sibling_path(path: &str, member: &str) -> Option<String> {
    let (enclosing, _) = path.rsplit_once('.')?;
    Some(format!("{enclosing}.{member}"))
}

/// How this service states an EMPTY list one of `violations` reports
/// ([`STATED_EMPTY_LISTS`]), or `None` when it states none — which leaves the shared
/// constraint clause to answer.
///
/// `leaves` yields the values the REQUEST carried, keyed by the path the walk reports each at:
/// the sentence names a SIBLING of the member the violation is about, which the violation
/// itself cannot carry. A request that carried no value at that sibling — or a body no leaf
/// could be read from — keeps the shared clause, since the sentence is nothing but its fixed
/// text and that value.
fn stated_empty_list(
    operation: Option<&str>,
    violations: &[Violation],
    leaves: impl FnOnce() -> Vec<(String, String)>,
) -> Option<Refused> {
    let operation = operation?;
    let (stated, violation) = STATED_EMPTY_LISTS
        .iter()
        .filter(|empty| empty.operation == operation)
        .find_map(|empty| {
            let broken = violations.iter().find(|violation| {
                positionless(&violation.path) == empty.path
                    && matches!(violation.kind, ViolationKind::MinLength(_))
            })?;
            Some((empty, broken))
        })?;
    let sibling = sibling_path(&violation.path, stated.names)?;
    let named = leaves()
        .into_iter()
        .find(|(path, value)| *path == sibling && !value.is_empty())?
        .1;
    Some(Refused {
        code: stated.code.to_string(),
        message: (stated.message)(&named),
    })
}

/// How this service words `refusal`, or `None` to keep the framework's own wording — for the
/// seam that is handed the violations ALONE, with no request to read a list out of.
pub(super) fn reword(refusal: &Refusal) -> Option<Refused> {
    reword_quoting(None, refusal, HashMap::new, Vec::new)
}

/// How this service words `refusal`, or `None` to keep the framework's own wording.
///
/// `operation` is the modelled operation the request named, or `None` where the seam does
/// not know it: a limit this service enforces itself belongs to one operation's parameter
/// ([`STATED_MAXIMUMS`]), so a refusal whose operation is unknown keeps the shared clause.
///
/// `lists` yields every list of scalar elements the REQUEST carried, keyed by the member path
/// the walk reports that list at and already rendered
/// (`service_common::validation::submitted_lists`) — the value a clause stated at a list
/// member needs and no violation carries. It is a closure because it is only read for a
/// violation found on a list ELEMENT, so a refusal that has none never walks the request
/// again, and the request-less seam passes one that yields nothing.
///
/// `leaves` yields the values the request carried keyed by the path each is reported at
/// (`service_common::validation::submitted_request_leaves`), for the one sentence of this
/// service built from a member the violation is NOT about ([`STATED_EMPTY_LISTS`]); a closure
/// for the same reason, and the request-less seam passes one that yields nothing there too.
pub(super) fn reword_quoting(
    operation: Option<&str>,
    refusal: &Refusal,
    lists: impl FnOnce() -> HashMap<String, String>,
    leaves: impl FnOnce() -> Vec<(String, String)>,
) -> Option<Refused> {
    let Refusal::Invalid(found) = refusal else {
        return None;
    };
    // A pagination token outside the length its shape declares is set aside before anything
    // else is read: that length describes the tokens this service ISSUES, not a rule a client
    // can break, so such a value is an invalid token and never a constraint clause
    // ([`next_token_outside_the_declared_length`]). Only when nothing ELSE was broken is the
    // request refused for the token — a request that also broke a rule of its own is stated
    // as that rule's refusal, exactly as it would be with no token in it. The rest of this
    // walk reads the violations as they were FOUND unless one was set aside, so a refusal
    // with no token in it copies nothing.
    let kept: Option<Vec<Violation>> = found
        .iter()
        .any(next_token_outside_the_declared_length)
        .then(|| {
            found
                .iter()
                .filter(|violation| !next_token_outside_the_declared_length(violation))
                .cloned()
                .collect()
        });
    if kept.as_ref().is_some_and(Vec::is_empty) {
        return Some(Refused {
            code: INVALID_TOKEN_CODE.to_string(),
            message: crate::state::INVALID_NEXT_TOKEN_MESSAGE.to_string(),
        });
    }
    let violations: &[Violation] = kept.as_deref().unwrap_or(found);
    // A documented limit this service enforces itself is answered with the operation's own
    // modelled error and the sentence stating that limit ([`STATED_MAXIMUMS`]), never with
    // the shared constraint clause: the clause carries a code the operation does not model
    // and echoes the value the service refused.
    if let Some(stated) = stated_maximum(operation, violations) {
        return Some(stated);
    }
    // A value outside the character set a parameter admits is answered the same way, with
    // the sentence naming that value ([`STATED_GRAMMARS`]).
    if let Some(stated) = stated_grammar(operation, violations) {
        return Some(stated);
    }
    // A collection the request left EMPTY is answered the same way, with the sentence naming
    // the member that says what it was for ([`STATED_EMPTY_LISTS`]).
    if let Some(stated) = stated_empty_list(operation, violations, leaves) {
        return Some(stated);
    }
    // A `SecretId` past the size a `SecretId` may be is refused for its SIZE, with the
    // sentence naming that member — the same answer a handler that reads the identifier
    // itself gives one that REACHES the limit without breaking the modelled bound
    // ([`crate::state::unusable_secret_id`]), so an over-long identifier reads alike on
    // either side of the model's own ceiling wherever that handler-side reading is in
    // place.
    if violations.iter().any(secret_id_past_the_size_limit) {
        return Some(Refused {
            code: PARAMETER_CODE.to_string(),
            message: crate::state::SECRET_ID_TOO_LONG_MESSAGE.to_string(),
        });
    }
    // A name outside what a name may be is one refusal with one sentence, whichever bound
    // it fell outside. An ABSENT name is not an unusable one — it is a member the shape
    // requires — so it keeps the shared "must not be null" clause.
    if violations.iter().any(unusable_identifier) {
        return Some(Refused {
            code: CONSTRAINT_CODE.to_string(),
            message: crate::state::INVALID_SECRET_NAME_MESSAGE.to_string(),
        });
    }
    // A rule broken on the KMS key reference a request carries is the answer this service's
    // KMS path came back with, under that path's own prefix ([`through_the_kms_path`]).
    if let Some(stated) = through_the_kms_path(violations) {
        return Some(stated);
    }
    let stated: Vec<Violation> = violations.iter().map(as_stated).collect();
    // Read only for a violation one of a list's elements earned: a refusal with none never
    // walks the request a second time.
    let lists = if stated
        .iter()
        .any(|violation| list_of_element(&violation.path).is_some())
    {
        lists()
    } else {
        HashMap::new()
    };
    // The collection a grouped clause quotes is held to what a clause of this service
    // echoes ([`echoed`]), exactly as the value half of every other clause is: a collection
    // the caller sent is no shorter than the element that broke the rule.
    stated_clauses(&stated, |collection| {
        lists.get(collection).map(|list| echoed(list))
    })
}

/// The report `stated` states, as this service renders one: the envelope, the member paths,
/// the `@pattern` rendering, the grouping over a list's elements and every requirement's
/// wording are the SHARED ones, and `quoted_collection` answers the one value the violations
/// cannot carry — the collection a grouped clause quotes.
///
/// The one rendering call of this service, so the two refusals worded here — the report every
/// broken rule earns, and the one the KMS path came back with — cannot word a clause two
/// ways.
///
/// A `@sensitive` member's value is withheld, which the runtime schemas cannot say: the model
/// does ([`WITHHELD_MEMBERS`]), and the walk records on the violation what it withheld
/// itself. The shared rendering takes that decision by member path, so both readings are
/// stated over paths.
fn stated_clauses(
    stated: &[Violation],
    quoted_collection: impl Fn(&str) -> Option<String>,
) -> Option<Refused> {
    let withheld: HashSet<String> = stated
        .iter()
        .filter(|violation| violation.sensitive)
        .map(|violation| violation.path.clone())
        .collect();
    service_common::validation_message::aws_validation_refusal_over_elements_stating_quoting_withholding(
        &Refusal::Invalid(stated.to_vec()),
        quoted_pattern,
        quoted_collection,
        |path| withheld.contains(path) || WITHHELD_MEMBERS.withholds_value(path),
        element_set,
    )
}

/// How this service states a rule broken on the KMS key reference a request carries
/// ([`names_a_kms_key`]), or `None` when `violations` are not about one alone — which leaves
/// the report every broken rule earns to answer.
///
/// Secrets Manager hands that reference to KMS instead of checking it against the rules its
/// shape declares, so the refusal is the one that path answered: the standard report, stated
/// at the KMS call's own parameter and quoting the reference as the request sent it
/// ([`as_answered_by_kms`]), introduced by [`KMS_VALIDATION_PREFIX`].
///
/// Only when EVERY violation is about such a reference: a request that broke a rule on
/// another member is refused by the rules this service checks for itself, which run before
/// any key reference is handed over, so that refusal is the plain report and never reaches
/// the KMS path at all.
fn through_the_kms_path(violations: &[Violation]) -> Option<Refused> {
    if violations.is_empty()
        || !violations
            .iter()
            .all(|violation| names_a_kms_key(&violation.path))
    {
        return None;
    }
    let stated: Vec<Violation> = violations.iter().map(as_answered_by_kms).collect();
    // No list to quote: a KMS key reference is a string, so no clause about one is stated at
    // a collection member.
    let refused = stated_clauses(&stated, |_| None)?;
    Some(Refused {
        message: format!("{KMS_VALIDATION_PREFIX}{}", refused.message),
        code: refused.code,
    })
}

/// What every element of the list member `collection` has to satisfy, as the clause stated at
/// that member nests it — or `None` for a member whose elements this model declares no
/// constraints for (a list of structures), which keeps the framework's own per-element clause.
///
/// The set is the element shape's WHOLE declared set, read off the model because the refusal
/// carries only the constraints that FAILED, and looked up by the member's OWN name in the
/// shape that declares it — the LAST step of the path the clause is stated at, since a list
/// member of this model sits either directly on an operation input (`secretIdList`) or inside
/// a structure an input nests (`filters.1.member.values`), which is why the set cannot be
/// looked up by that path. The reading, the sentences and the nesting are the shared ones.
fn element_set(collection: &str) -> Option<String> {
    let member = collection.rsplit('.').next()?;
    let requirements: Vec<String> = element_constraint_set(&shapes(), member)?
        .into_iter()
        .map(service_common::validation_message::requirement)
        .collect();
    Some(element_set_requirement(&requirements))
}

/// Every shape of this service a list member can be looked up in: each operation INPUT, and
/// each structure an input nests that declares a list member of its own.
///
/// All of them, not the ones one report happened to cite: an element constraint set is a
/// property of the shape that declares the member, so leaving one out would silently state
/// less than the model declares about that member's elements. Regenerate the input half with
/// `grep -h 'const INPUT_SCHEMA' src/ops/*.rs`; the nested half is the structures those
/// inputs reach that declare a list member — `Filter`'s `Values`
/// (`smithy_query(query="shape",shape="Filter")`), the only one in this model.
fn shapes() -> Vec<&'static Schema> {
    use crate::ops::types as t;
    vec![
        t::BATCH_GET_SECRET_VALUE_INPUT_SCHEMA,
        t::CANCEL_ROTATE_SECRET_INPUT_SCHEMA,
        t::CREATE_SECRET_INPUT_SCHEMA,
        t::DELETE_RESOURCE_POLICY_INPUT_SCHEMA,
        t::DELETE_SECRET_INPUT_SCHEMA,
        t::DESCRIBE_SECRET_INPUT_SCHEMA,
        t::GET_RANDOM_PASSWORD_INPUT_SCHEMA,
        t::GET_RESOURCE_POLICY_INPUT_SCHEMA,
        t::GET_SECRET_VALUE_INPUT_SCHEMA,
        t::LIST_SECRETS_INPUT_SCHEMA,
        t::LIST_SECRET_VERSION_IDS_INPUT_SCHEMA,
        t::PUT_RESOURCE_POLICY_INPUT_SCHEMA,
        t::PUT_SECRET_VALUE_INPUT_SCHEMA,
        t::REMOVE_REGIONS_FROM_REPLICATION_INPUT_SCHEMA,
        t::REPLICATE_SECRET_TO_REGIONS_INPUT_SCHEMA,
        t::RESTORE_SECRET_INPUT_SCHEMA,
        t::ROTATE_SECRET_INPUT_SCHEMA,
        t::STOP_REPLICATION_TO_REPLICA_INPUT_SCHEMA,
        t::TAG_RESOURCE_INPUT_SCHEMA,
        t::UNTAG_RESOURCE_INPUT_SCHEMA,
        t::UPDATE_SECRET_INPUT_SCHEMA,
        t::UPDATE_SECRET_VERSION_STAGE_INPUT_SCHEMA,
        t::VALIDATE_RESOURCE_POLICY_INPUT_SCHEMA,
        &t::Filter::SCHEMA,
    ]
}

/// Whether `violation` is an identifier that names nothing this service could hold: a
/// `Name` that failed one of the rules a name has to satisfy, or a `SecretId` BELOW its
/// minimum — the EMPTY identifier, which is neither an ARN nor a name, exactly as the
/// handler-side reading of an identifier has it
/// ([`crate::state::unusable_secret_id`], whose `NotAName` answer carries this very
/// sentence). An ABSENT member is not an unusable one, so it keeps the shared clause.
fn unusable_identifier(violation: &Violation) -> bool {
    match violation.path.as_str() {
        NAME_PATH => matches!(
            violation.kind,
            ViolationKind::MinLength(_) | ViolationKind::MaxLength(_) | ViolationKind::Pattern(_)
        ),
        SECRET_ID_PATH => matches!(violation.kind, ViolationKind::MinLength(_)),
        _ => false,
    }
}

/// `violation` as this service states it: the admitted values of an enumerated type in the
/// order this service lists them, and the echoed value held to what a clause may carry.
fn as_stated(violation: &Violation) -> Violation {
    let ordered = service_common::validation_message::in_stated_enum_order(
        violation,
        crate::state::STATED_VALUE_SETS,
    );
    Violation {
        value: ordered.value.as_deref().map(echoed),
        ..ordered
    }
}

/// `value` as a clause of this service may echo it ([`MAX_ECHOED_VALUE`], [`ELISION`]).
fn echoed(value: &str) -> String {
    service_common::validation::echo_elided_with(value, MAX_ECHOED_VALUE, ELISION).into_owned()
}

/// `violation` as the report KMS's own validation answered states it: at the parameter that
/// report names ([`KMS_KEY_ID_PARAMETER`]) rather than at the member of this model the
/// reference arrived in, and quoting the value as the REQUEST sent it rather than held to the
/// bound a clause of this service's own echoes under ([`echoed`]) — the report is relayed as
/// it came back rather than re-rendered, and it is this service's own renderer that holds an
/// echo to that bound.
///
/// The value is still bounded — it reaches this module under the ceiling the collecting walk
/// restores an echo up to (`service_common::validation::MAX_RESTORED_ECHO`), a constant of
/// that walk rather than of the request — and a value that reached it ALREADY elided by the
/// framework (the seam that is handed the violations without the request they were found in,
/// whose echo carries the framework's own byte-count marker) is held to this service's bound
/// instead, so no message states that marker.
fn as_answered_by_kms(violation: &Violation) -> Violation {
    let value = violation.value.as_deref().map(|value| {
        if service_common::validation::named_byte_count(value).is_some() {
            echoed(value)
        } else {
            value.to_string()
        }
    });
    Violation {
        path: KMS_KEY_ID_PARAMETER.to_string(),
        value,
        ..violation.clone()
    }
}

/// The error shapes a refusal this service words ITSELF can name: the modelled classes the
/// tables above, the `SecretId` size reading and the pagination-token reading answer with.
/// Each is a shape of this model, which is what makes the member rule below theirs.
const MODELLED_REFUSAL_SHAPES: &[&str] = &[PARAMETER_CODE, REQUEST_CODE, INVALID_TOKEN_CODE];

/// The member the framework's pre-handler renderer states a refusal's sentence in: its own
/// synthetic shape's, which every boundary refusal travels under whatever code the service
/// chose for it.
const RENDERED_MESSAGE_MEMBER: &str = "message";

/// The member a shape of THIS model states its sentence in: every error shape this model
/// declares names it `Message` (`InvalidParameterException$Message`,
/// `InvalidRequestException$Message`, … — this service's Smithy model), and the envelope
/// writes a member under the name its shape gives it.
const MODELLED_MESSAGE_MEMBER: &str = "Message";

/// `resp` as this service answers a refusal it worded itself: a body naming one of this
/// model's OWN error shapes ([`MODELLED_REFUSAL_SHAPES`]) states its sentence in the member
/// that shape declares, which is where every answer this service's handlers serialize states
/// one — so a client reading that member finds the sentence whichever layer refused the
/// request.
///
/// The synthetic `ValidationException` a constraint clause travels under is not a shape of
/// this model, so its body keeps the lowercase member the renderer wrote; and the status, the
/// `__type`, every other member and the whole success path stay with the renderer that owns
/// them (the rewrite itself is the tree's shared one,
/// [`::service_common::error_detail_member`]).
pub(super) fn with_stated_message_member(resp: RtResponse) -> RtResponse {
    ::service_common::error_detail_member::with_renamed_detail_member(
        resp,
        MODELLED_REFUSAL_SHAPES,
        RENDERED_MESSAGE_MEMBER,
        MODELLED_MESSAGE_MEMBER,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A violation of `path` carrying `value`, as the framework's walk records one.
    fn violation(path: &str, kind: ViolationKind, value: Option<&str>) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: value.map(str::to_string),
            sensitive: false,
        }
    }

    /// The message this service words for one violation.
    fn said(violation: Violation) -> String {
        reword(&Refusal::Invalid(vec![violation]))
            .expect("this service words every constraint class it is handed")
            .message
    }

    /// [`crate::state::FILTER_VALUE_CHARS`] as a violation states a declared bound.
    fn filter_value_chars() -> i64 {
        i64::try_from(crate::state::FILTER_VALUE_CHARS).expect("a declared bound is small")
    }

    /// What `operation` answers one violation with.
    fn answered(operation: &str, violation: Violation) -> Refused {
        answered_carrying(operation, violation, &[])
    }

    /// What `operation` answers one violation with, for a request that carried `leaves` —
    /// the values a sentence built from another member of the request is read from.
    fn answered_carrying(
        operation: &str,
        violation: Violation,
        leaves: &[(&str, &str)],
    ) -> Refused {
        let carried: Vec<(String, String)> = leaves
            .iter()
            .map(|(path, value)| ((*path).to_string(), (*value).to_string()))
            .collect();
        reword_quoting(
            Some(operation),
            &Refusal::Invalid(vec![violation]),
            HashMap::new,
            || carried,
        )
        .expect("this service words every constraint class it is handed")
    }

    /// RULE: a maximum this service enforces ITSELF is stated as that operation's own
    /// modelled refusal with the sentence stating the limit, while every other declared
    /// bound — the same member name on an operation with a bound of its own, and the
    /// MINIMUM end of the same member — keeps the shared constraint clause.
    ///
    /// The rows run over both limits, over both members a policy document reaches, over
    /// the two constraint classes a maximum is declared in (`@range` and `@length`), and
    /// over the two contrasts.
    #[test]
    fn a_maximum_the_service_states_itself_is_that_operations_own_refusal() {
        let policy = crate::state::RESOURCE_POLICY_TOO_LONG_MESSAGE.to_string();
        let rows: Vec<(&str, &str, Violation, &str, String)> = vec![
            (
                "the batched read's page size",
                "BatchGetSecretValue",
                violation(
                    "maxResults",
                    ViolationKind::MaxValue("20".to_string()),
                    Some("21"),
                ),
                REQUEST_CODE,
                crate::ops::batch_get_secret_value::max_results_above_batch_message(),
            ),
            (
                "the batched read's id list",
                "BatchGetSecretValue",
                violation("secretIdList", ViolationKind::MaxLength(20), Some("[a, b]")),
                PARAMETER_CODE,
                crate::ops::batch_get_secret_value::too_many_ids_message(),
            ),
            (
                "an attached policy document",
                "PutResourcePolicy",
                violation(
                    "resourcePolicy",
                    ViolationKind::MaxLength(20480),
                    Some("{\"Version\""),
                ),
                PARAMETER_CODE,
                policy.clone(),
            ),
            (
                "a validated policy document",
                "ValidateResourcePolicy",
                violation(
                    "resourcePolicy",
                    ViolationKind::MaxLength(20480),
                    Some("{\"Version\""),
                ),
                PARAMETER_CODE,
                policy,
            ),
        ];
        for (case, operation, broken, code, message) in rows {
            let value = broken.value.clone();
            let stated = answered(operation, broken);
            assert_eq!(
                (stated.code.as_str(), stated.message.as_str()),
                (code, message.as_str()),
                "case {case:?}: expected the operation's own refusal, got {stated:?}"
            );
            if let Some(value) = value {
                assert!(
                    !stated.message.contains(&value),
                    "case {case:?}: expected the sentence to carry no part of the value, got \
                     {:?}",
                    stated.message
                );
            }
        }

        // The contrasts: the listing's page size has a maximum of its own that this service
        // does not state itself, and the MINIMUM end of a member whose maximum it does
        // state is not that sentence either.
        let listing = answered(
            "ListSecrets",
            violation(
                "maxResults",
                ViolationKind::MaxValue("100".to_string()),
                Some("101"),
            ),
        );
        assert_eq!(
            listing.code, CONSTRAINT_CODE,
            "case \"the listing's page size\": expected the shared clause, got {listing:?}"
        );
        let below = answered(
            "BatchGetSecretValue",
            violation(
                "maxResults",
                ViolationKind::MinValue("1".to_string()),
                Some("0"),
            ),
        );
        assert_eq!(
            below.code, CONSTRAINT_CODE,
            "case \"a page size below its minimum\": expected the shared clause, got {below:?}"
        );
    }

    #[test]
    fn a_value_within_the_echo_bound_is_stated_as_sent() {
        let value = "d".repeat(MAX_ECHOED_VALUE);
        let stated = said(violation(
            "description",
            ViolationKind::MaxLength(2048),
            Some(value.as_str()),
        ));
        let expected = format!(
            "1 validation error detected: Value '{value}' at 'description' failed to satisfy \
             constraint: Member must have length less than or equal to 2048"
        );
        assert_eq!(
            stated, expected,
            "case \"at the echo bound\": expected {expected:?}, got {stated:?}"
        );
    }

    #[test]
    fn a_value_past_the_echo_bound_is_stated_elided() {
        let stated = said(violation(
            "tags.1.member.key",
            ViolationKind::MaxLength(128),
            Some("k".repeat(MAX_ECHOED_VALUE + 1).as_str()),
        ));
        let expected = format!(
            "1 validation error detected: Value '{}{ELISION}' at 'tags.1.member.key' failed to \
             satisfy constraint: Member must have length less than or equal to 128",
            "k".repeat(MAX_ECHOED_VALUE)
        );
        assert_eq!(
            stated, expected,
            "case \"one past the echo bound\": expected {expected:?}, got {stated:?}"
        );
    }

    /// RULE: a clause quotes the expression this service PUBLISHES for the member's shape —
    /// the whole-value form for the shapes it publishes that way
    /// ([`PUBLISHED_AS_DECLARED`]), and the unanchored rendering of the model's text for
    /// every other.
    ///
    /// The rows run over both renderings, over the shapes this model declares a `@pattern`
    /// on, over the depth the member sits at (a top-level member, one inside a structure and
    /// one inside a list's element) and over a `@sensitive` member (whose clause states the
    /// expression and no value) beside one that is not.
    #[test]
    fn a_pattern_is_stated_as_the_service_publishes_that_shapes_expression() {
        let rows: Vec<(&str, &str, &str, Option<&str>, String)> = vec![
            (
                "the rotation token's expression, published as declared",
                "rotationToken",
                r"^[a-zA-Z0-9\-]+$",
                None,
                format!(
                    "1 validation error detected: Value at 'rotationToken' failed to satisfy \
                     constraint: Member must satisfy regular expression pattern: {}",
                    r"^[a-zA-Z0-9\-]+$"
                ),
            ),
            (
                "a replica Region's code, published as declared",
                "addReplicaRegions.1.member.region",
                r"^([a-z]+-)+\d+$",
                Some("us-east-1a"),
                format!(
                    "1 validation error detected: Value 'us-east-1a' at \
                     'addReplicaRegions.1.member.region' failed to satisfy constraint: Member \
                     must satisfy regular expression pattern: {}",
                    r"^([a-z]+-)+\d+$"
                ),
            ),
            (
                "a rotation window, published without the pair",
                "rotationRules.duration",
                "^[0-9]+h$",
                Some("1x"),
                "1 validation error detected: Value '1x' at 'rotationRules.duration' failed to \
                 satisfy constraint: Member must satisfy regular expression pattern: [0-9]+h"
                    .to_string(),
            ),
        ];
        for (case, path, pattern, value, expected) in rows {
            let stated = said(violation(
                path,
                ViolationKind::Pattern(pattern.to_string()),
                value,
            ));
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE: a maximum or a grammar this service states itself is keyed by the member a
    /// violation is reported at WITHOUT the positions of the lists above it, so the rule
    /// holds at every position a request carried that member in.
    #[test]
    fn a_member_of_a_lists_elements_is_named_without_its_position() {
        for (case, path, expected) in [
            ("a top-level member", "nextToken", "nextToken"),
            (
                "a member inside a list's element",
                "filters.1.member.values",
                "filters.member.values",
            ),
            (
                "an element of that member",
                "filters.10.member.values.3.member",
                "filters.member.values.member",
            ),
        ] {
            let stated = positionless(path);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE: a filter carrying more values than one filter admits is answered with the
    /// BATCHED READ's own modelled refusal and the sentence stating the rule — whatever
    /// position the request carried the filter at — while the same count on a paginated
    /// LISTING's own input keeps the shared constraint clause.
    #[test]
    fn a_filter_past_its_ceiling_states_the_batched_reads_own_refusal() {
        for (case, broken) in [
            (
                "a filter of the batched read carrying too many values",
                violation(
                    "filters.1.member.values",
                    ViolationKind::MaxLength(10),
                    Some("[a, b]"),
                ),
            ),
            (
                "a later filter of the batched read carrying too many values",
                violation(
                    "filters.3.member.values",
                    ViolationKind::MaxLength(10),
                    Some("[a, b]"),
                ),
            ),
        ] {
            let stated = answered("BatchGetSecretValue", broken);
            assert_eq!(
                (stated.code.as_str(), stated.message.as_str()),
                (
                    PARAMETER_CODE,
                    crate::state::too_many_filter_values_message().as_str()
                ),
                "case {case:?}: expected the operation's own refusal, got {stated:?}"
            );
        }
        // The contrast: the LISTING keeps the shared clause for the very same count,
        // whatever position the request carried the filter at.
        for (case, broken) in [
            (
                "a filter of the listing carrying too many values",
                violation(
                    "filters.1.member.values",
                    ViolationKind::MaxLength(10),
                    Some("[a, b]"),
                ),
            ),
            (
                "a later filter of the listing carrying too many values",
                violation(
                    "filters.3.member.values",
                    ViolationKind::MaxLength(10),
                    Some("[a, b]"),
                ),
            ),
        ] {
            let stated = answered("ListSecrets", broken);
            assert_eq!(
                stated.code, CONSTRAINT_CODE,
                "case {case:?}: expected the shared clause, got {stated:?}"
            );
        }
    }

    /// RULE: a pagination token outside the length its shape declares is the invalid-token
    /// refusal, never a constraint clause — the length describes the tokens this service
    /// issues rather than a rule a client can break — and the token's clause is set aside, so
    /// a request that broke a rule of its own beside it still reads as that rule's refusal.
    ///
    /// The rows run over both ends of the declared bound, over every operation that pages
    /// (and over the seam that does not know which one it is), and over a token beside
    /// another broken rule.
    #[test]
    fn a_pagination_token_outside_the_declared_length_is_an_invalid_token() {
        // Both ends of `NextTokenType`'s `@length` 1..4096 (this service's Smithy model), as
        // the walk reports each.
        let outside = [
            (
                "a token past the declared maximum",
                violation("nextToken", ViolationKind::MaxLength(4096), Some("QQQQ")),
            ),
            (
                "a token below the declared minimum",
                violation("nextToken", ViolationKind::MinLength(1), Some("")),
            ),
        ];
        for operation in [
            "BatchGetSecretValue",
            "ListSecrets",
            "ListSecretVersionIds",
            "ListResourcePolicies",
        ] {
            for (case, broken) in outside.clone() {
                let stated = answered(operation, broken);
                assert_eq!(
                    (stated.code.as_str(), stated.message.as_str()),
                    (INVALID_TOKEN_CODE, crate::state::INVALID_NEXT_TOKEN_MESSAGE),
                    "case {case:?} at {operation}: expected the invalid-token refusal, got \
                     {stated:?}"
                );
            }
        }
        // The seam that is handed the violations with no operation to name states the same
        // refusal: which token a read cannot resume from is not a property of the operation.
        for (case, broken) in outside.clone() {
            let stated = reword(&Refusal::Invalid(vec![broken]))
                .expect("a token outside the declared length is worded");
            assert_eq!(
                (stated.code.as_str(), stated.message.as_str()),
                (INVALID_TOKEN_CODE, crate::state::INVALID_NEXT_TOKEN_MESSAGE),
                "case {case:?} with no operation named: expected the invalid-token refusal, \
                 got {stated:?}"
            );
        }
        // Beside another broken rule the request is stated as THAT rule's refusal: the
        // token's clause is set aside rather than answered over the rest.
        for (case, broken) in outside {
            let stated = reword(&Refusal::Invalid(vec![
                broken,
                violation("description", ViolationKind::MaxLength(2048), Some("d")),
            ]))
            .expect("a request with another broken rule is worded");
            assert_eq!(
                (stated.code.as_str(), stated.message.as_str()),
                (
                    CONSTRAINT_CODE,
                    "1 validation error detected: Value 'd' at 'description' failed to satisfy \
                     constraint: Member must have length less than or equal to 2048"
                ),
                "case {case:?} beside another broken rule: expected the other rule's clause \
                 alone, got {stated:?}"
            );
        }
    }

    /// RULE: a filter value outside the character set a search value may be built from is
    /// the BATCHED READ's own parameter refusal naming the value as the request sent it, not
    /// a constraint clause — and the same member of another operation keeps the clause,
    /// because a sentence of this service's own belongs to one operation's parameter.
    #[test]
    fn a_filter_value_outside_its_grammar_names_that_value() {
        let pattern = || ViolationKind::Pattern(r"^\!?[a-zA-Z0-9 :_@\/\+\=\.\-\!]*$".to_string());
        // Past the bound a constraint CLAUSE of this service echoes under, which this
        // sentence is not held to: AWS copies the value from the request.
        let long = format!("{}#", "x".repeat(MAX_ECHOED_VALUE));
        let rows: Vec<(&str, Violation, String)> = vec![
            (
                "a value carrying a character outside the set",
                violation("filters.1.member.values.1.member", pattern(), Some("tag#")),
                crate::state::invalid_filter_value_message("tag#"),
            ),
            (
                "a later value of a later filter",
                violation("filters.2.member.values.3.member", pattern(), Some("a*")),
                crate::state::invalid_filter_value_message("a*"),
            ),
            (
                "a value longer than a clause would echo",
                violation(
                    "filters.1.member.values.1.member",
                    pattern(),
                    Some(long.as_str()),
                ),
                crate::state::invalid_filter_value_message(&long),
            ),
        ];
        for (case, broken, message) in rows {
            let stated = answered("BatchGetSecretValue", broken);
            assert_eq!(
                (stated.code.as_str(), stated.message.as_str()),
                (PARAMETER_CODE, message.as_str()),
                "case {case:?}: expected the parameter refusal, got {stated:?}"
            );
        }
        // The contrast: a filter value whose value no walk could carry keeps the shared
        // clause, since this sentence is nothing but its fixed text and that value.
        let unquotable = answered(
            "BatchGetSecretValue",
            violation("filters.1.member.values.1.member", pattern(), None),
        );
        assert_eq!(
            unquotable.code, CONSTRAINT_CODE,
            "case \"a filter value no clause could quote\": expected the shared clause, got \
             {unquotable:?}"
        );
        // A filter value past its LENGTH is the same class of refusal, stating the limit it
        // passed rather than the value: the batched read measures that member itself.
        let long_value = answered(
            "BatchGetSecretValue",
            violation(
                "filters.1.member.values.1.member",
                ViolationKind::MaxLength(filter_value_chars()),
                Some("x"),
            ),
        );
        assert_eq!(
            (long_value.code.as_str(), long_value.message.as_str()),
            (
                PARAMETER_CODE,
                crate::state::filter_value_too_long_message().as_str()
            ),
            "case \"a filter value past its maximum\": expected the parameter refusal, got \
             {long_value:?}"
        );
        // The contrast: the LISTING measures neither, so the same value past the same bound
        // keeps the shared clause there.
        let listed_long = answered(
            "ListSecrets",
            violation(
                "filters.1.member.values.1.member",
                ViolationKind::MaxLength(filter_value_chars()),
                Some("x"),
            ),
        );
        assert_eq!(
            listed_long.code, CONSTRAINT_CODE,
            "case \"a long filter value of the listing\": expected the shared clause, got \
             {listed_long:?}"
        );
        // The contrast: the LISTING states no sentence of its own for this member, so the
        // same value outside the same grammar keeps the shared clause there.
        let listed = answered(
            "ListSecrets",
            violation("filters.1.member.values.1.member", pattern(), Some("tag#")),
        );
        assert_eq!(
            listed.code, CONSTRAINT_CODE,
            "case \"a filter value of the listing\": expected the shared clause, got {listed:?}"
        );
    }

    /// RULE: a filter KEY outside the enumerated set the member admits is the BATCHED READ's
    /// own parameter refusal naming the key the request sent, not a constraint clause — and
    /// the same member of the listing keeps the clause, because a sentence of this service's
    /// own belongs to one operation's parameter.
    ///
    /// The rows run over the position of the offending filter in the list and over the form
    /// the rejected key takes; the contrasts run over the other operation carrying the member,
    /// another constraint class on the same member, and a key no clause could quote.
    #[test]
    fn a_filter_key_outside_its_enumerated_set_names_that_key() {
        // `FilterNameStringType`'s admitted values, as the model declares them
        // (`smithy_query(query="shape",shape="FilterNameStringType")`).
        let domain = || {
            ViolationKind::EnumValue(
                crate::ops::types::FILTER_NAME_STRING_TYPE_VALUES
                    .iter()
                    .map(|value| (*value).to_string())
                    .collect(),
            )
        };
        for (case, broken, key) in [
            (
                "a key spelled with another separator",
                violation("filters.1.member.key", domain(), Some("tag_value")),
                "tag_value",
            ),
            (
                "a key of another case, at a later filter",
                violation("filters.3.member.key", domain(), Some("Name")),
                "Name",
            ),
        ] {
            let stated = answered("BatchGetSecretValue", broken);
            assert_eq!(
                (stated.code.as_str(), stated.message.as_str()),
                (
                    PARAMETER_CODE,
                    crate::state::invalid_filter_key_message(key).as_str()
                ),
                "case {case:?}: expected the parameter refusal, got {stated:?}"
            );
        }
        // The contrast: the LISTING states no sentence of its own for this member either, so
        // the same key outside the same set keeps the shared clause there.
        let listed = answered(
            "ListSecrets",
            violation("filters.1.member.key", domain(), Some("tag_value")),
        );
        assert_eq!(
            listed.code, CONSTRAINT_CODE,
            "case \"a filter key of the listing\": expected the shared clause, got {listed:?}"
        );
        // The contrast: a key past its LENGTH is not outside the enumerated set, so it keeps
        // the shared clause stating the bound it broke.
        let long_key = answered(
            "BatchGetSecretValue",
            violation(
                "filters.1.member.key",
                ViolationKind::MaxLength(10),
                Some("tag_value"),
            ),
        );
        assert_eq!(
            long_key.code, CONSTRAINT_CODE,
            "case \"a filter key past a length bound\": expected the shared clause, got \
             {long_key:?}"
        );
        // The contrast: a key no walk could quote keeps the shared CLAUSE, which names the
        // member and the whole admitted set, since this sentence is nothing but its fixed
        // text and that key.
        let unquotable = answered(
            "BatchGetSecretValue",
            violation("filters.1.member.key", domain(), None),
        );
        assert_eq!(
            unquotable.code, CONSTRAINT_CODE,
            "case \"a filter key no clause could quote\": expected the shared clause, got \
             {unquotable:?}"
        );
    }

    /// RULE: a filter the request left with NO values selects nothing for the attribute its
    /// key names, so the batched read refuses it as a parameter naming that key — while the
    /// listing keeps the shared clause, and a filter whose key the request did not carry
    /// keeps it too, since the sentence is nothing but its fixed text and that key.
    #[test]
    fn a_filter_carrying_no_values_names_the_key_it_selects_on() {
        let empty = || ViolationKind::MinLength(1);
        for (case, path, key) in [
            (
                "the first filter of the list",
                "filters.1.member.values",
                "name",
            ),
            (
                "a later filter of the list",
                "filters.3.member.values",
                "tag-key",
            ),
        ] {
            let sibling = path.replace("values", "key");
            let stated = answered_carrying(
                "BatchGetSecretValue",
                violation(path, empty(), Some("[]")),
                &[(sibling.as_str(), key)],
            );
            assert_eq!(
                (stated.code.as_str(), stated.message.as_str()),
                (
                    PARAMETER_CODE,
                    crate::state::invalid_filter_values_for_key_message(key).as_str()
                ),
                "case {case:?}: expected the parameter refusal, got {stated:?}"
            );
        }
        // The contrast: the LISTING states no sentence of its own for this member.
        let listed = answered_carrying(
            "ListSecrets",
            violation("filters.1.member.values", empty(), Some("[]")),
            &[("filters.1.member.key", "name")],
        );
        assert_eq!(
            listed.code, CONSTRAINT_CODE,
            "case \"an empty filter of the listing\": expected the shared clause, got {listed:?}"
        );
        // The contrast: a request that carried no key for that filter keeps the clause.
        let keyless = answered(
            "BatchGetSecretValue",
            violation("filters.1.member.values", empty(), Some("[]")),
        );
        assert_eq!(
            keyless.code, CONSTRAINT_CODE,
            "case \"an empty filter with no key\": expected the shared clause, got {keyless:?}"
        );
    }

    #[test]
    fn an_enum_clause_states_the_admitted_set_in_the_order_the_service_states_it() {
        // `FilterNameStringType`, as the model declares it
        // (`smithy_query(query="shape",shape="FilterNameStringType")`); the clause states
        // the same values in the order recorded behaviour shows this service listing them.
        let declared = [
            "description",
            "name",
            "tag-key",
            "tag-value",
            "primary-region",
            "owning-service",
            "all",
        ];
        let stated = said(violation(
            "filters.1.member.key",
            ViolationKind::EnumValue(declared.iter().map(|value| value.to_string()).collect()),
            Some("secret-name"),
        ));
        assert_eq!(
            stated,
            "1 validation error detected: Value 'secret-name' at 'filters.1.member.key' failed \
             to satisfy constraint: Member must satisfy enum value set: [all, owning-service, \
             name, tag-key, description, tag-value, primary-region]",
            "case \"a set the service states an order for\": got {stated:?}"
        );
    }

    #[test]
    fn an_enum_clause_states_a_set_the_service_pins_no_order_of_as_the_model_declares_it() {
        // `StatusType`, the replication status an answer reports
        // (`smithy_query(query="shape",shape="StatusType")`): this service's recordings show
        // no order of its own for it, so the clause states the set exactly as the violation
        // presented it.
        let declared = ["InProgress", "Failed", "InSync"];
        let stated = said(violation(
            "status",
            ViolationKind::EnumValue(declared.iter().map(|value| value.to_string()).collect()),
            Some("Sideways"),
        ));
        assert_eq!(
            stated,
            "1 validation error detected: Value 'Sideways' at 'status' failed to satisfy \
             constraint: Member must satisfy enum value set: [InProgress, Failed, InSync]",
            "case \"a set with no stated order\": got {stated:?}"
        );
    }

    /// RULE: an enumerated type this service states an order for is stated in THAT order
    /// wherever the value was carried — `SortOrderType`'s set reads `[desc, asc]`, which is
    /// neither the order the model declares nor the sorted one.
    #[test]
    fn the_sort_order_set_is_stated_in_the_order_the_service_lists_it() {
        let declared: Vec<String> = crate::ops::types::SORT_ORDER_TYPE_VALUES
            .iter()
            .map(|value| (*value).to_string())
            .collect();
        let stated = said(violation(
            "sortOrder",
            ViolationKind::EnumValue(declared),
            Some("ASC"),
        ));
        assert_eq!(
            stated,
            "1 validation error detected: Value 'ASC' at 'sortOrder' failed to satisfy \
             constraint: Member must satisfy enum value set: [desc, asc]",
            "case \"the sort order set\": got {stated:?}"
        );
    }

    /// RULE: the same holds for `SortByType`, whose set reads
    /// `[last-accessed-date, name, created-date, last-changed-date]` — again neither the
    /// model's declaration order nor the sorted one.
    #[test]
    fn the_sort_by_set_is_stated_in_the_order_the_service_lists_it() {
        let declared: Vec<String> = crate::ops::types::SORT_BY_TYPE_VALUES
            .iter()
            .map(|value| (*value).to_string())
            .collect();
        let stated = said(violation(
            "sortBy",
            ViolationKind::EnumValue(declared),
            Some("updated-date"),
        ));
        assert_eq!(
            stated,
            "1 validation error detected: Value 'updated-date' at 'sortBy' failed to satisfy \
             constraint: Member must satisfy enum value set: [last-accessed-date, name, \
             created-date, last-changed-date]",
            "case \"the sort key set\": got {stated:?}"
        );
    }

    #[test]
    fn an_absent_member_is_stated_as_the_null_it_was() {
        let stated = said(violation(
            "secretId",
            ViolationKind::MissingRequiredMember,
            None,
        ));
        assert_eq!(
            stated,
            "1 validation error detected: Value null at 'secretId' failed to satisfy constraint: \
             Member must not be null",
            "case \"an absent member\": got {stated:?}"
        );
    }

    #[test]
    fn a_sensitive_members_value_is_withheld() {
        let mut withheld = violation("secretString", ViolationKind::MaxLength(65536), None);
        withheld.sensitive = true;
        let stated = said(withheld);
        assert_eq!(
            stated,
            "1 validation error detected: Value at 'secretString' failed to satisfy constraint: \
             Member must have length less than or equal to 65536",
            "case \"a sensitive member\": got {stated:?}"
        );
    }

    /// RULE: the values a clause withholds are exactly the members this model marks
    /// `@sensitive` — the material a caller submits — read off the model rather than listed,
    /// so a clause can never echo one back into a response whichever seam stated it.
    #[test]
    fn the_withheld_members_are_the_submitted_material() {
        let mut names: Vec<&str> = WITHHELD_MEMBERS
            .names()
            .iter()
            .map(String::as_str)
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            vec!["rotationToken", "secretBinary", "secretString"],
            "case \"this model's sensitive input members\": got {names:?}"
        );
        for path in [
            "secretString",
            "secretBinary",
            "rotationToken",
            "secretValues.1.member.secretString",
        ] {
            assert!(
                WITHHELD_MEMBERS.withholds_value(path),
                "case {path:?}: expected the value to be withheld"
            );
        }
        for path in ["name", "description", "filters.1.member.values"] {
            assert!(
                !WITHHELD_MEMBERS.withholds_value(path),
                "case {path:?}: expected the value to be stated"
            );
        }
    }

    #[test]
    fn several_violations_are_counted_and_joined() {
        let refusal = Refusal::Invalid(vec![
            violation("maxResults", ViolationKind::MaxValue("100".to_string()), Some("101")),
            violation("description", ViolationKind::MaxLength(2048), Some("d")),
        ]);
        let stated = reword(&refusal).expect("two violations are worded").message;
        assert_eq!(
            stated,
            "2 validation errors detected: Value '101' at 'maxResults' failed to satisfy \
             constraint: Member must have value less than or equal to 100; Value 'd' at \
             'description' failed to satisfy constraint: Member must have length less than or \
             equal to 2048",
            "case \"two violations\": got {stated:?}"
        );
    }

    #[test]
    fn an_unusable_name_carries_the_one_sentence_for_a_name() {
        for (case, kind) in [
            ("a name past its maximum", ViolationKind::MaxLength(512)),
            ("an empty name", ViolationKind::MinLength(1)),
        ] {
            let stated = said(violation(NAME_PATH, kind, Some("n")));
            assert_eq!(
                stated,
                crate::state::INVALID_SECRET_NAME_MESSAGE,
                "case {case:?}: expected the name sentence, got {stated:?}"
            );
        }
    }

    #[test]
    fn an_absent_name_keeps_the_shared_required_member_clause() {
        let stated = said(violation(
            NAME_PATH,
            ViolationKind::MissingRequiredMember,
            None,
        ));
        assert_eq!(
            stated,
            "1 validation error detected: Value null at 'name' failed to satisfy constraint: \
             Member must not be null",
            "case \"an absent Name\": got {stated:?}"
        );
    }

    #[test]
    fn a_multibyte_value_is_elided_on_a_character_boundary() {
        // "é" is two bytes, so a run of them has no boundary at an odd byte offset.
        let value = "é".repeat(MAX_ECHOED_VALUE);
        let shown = echoed(&value);
        assert!(
            shown.ends_with(ELISION) && shown.len() <= MAX_ECHOED_VALUE + ELISION.len(),
            "case \"a multi-byte value\": expected a bounded elision, got {shown:?}"
        );
    }
}
