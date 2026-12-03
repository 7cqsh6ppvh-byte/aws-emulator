// SPDX-License-Identifier: CC0-1.0

//! The ARNs this service MINTS, the identifiers that address its resources
//! through one, and the refusals for an ARN or identifier outside contract.
//!
//! Every ARN here is minted for the region of the request's own SigV4
//! credential scope ([`request_region`]), and that region is the one field of
//! these ARNs a caller chooses — so it is held, before it reaches one, to what
//! EVERY member reporting that ARN admits: the characters of the field it stands
//! in and the length the tightest of those members leaves for it
//! ([`is_arn_region`]).

use super::*;

/// The ARN of a change set, which `StartChangeSet`, `CancelChangeSet`,
/// `DescribeChangeSet` and `ListChangeSets` all report in a member of shape
/// `ARN`: `region` is the region of the request that started it
/// ([`request_region`]), so it is one [`is_arn_region`] admits and the result is
/// inside that shape's `^[a-zA-Z0-9:*/-]+$`.
pub fn change_set_arn(region: &str, change_set_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_NAMESPACE,
        region,
        &format!("{AWS_MARKETPLACE_CATALOG}/ChangeSet/{change_set_id}"),
    )
}

/// The ARN of a catalog entity, reported in a member of shape `ARN` by every
/// entity read: `region` comes from the change set that applied the entity and
/// `entity_type` is one of [`ENTITY_TYPES`], so the result is inside that
/// shape's `^[a-zA-Z0-9:*/-]+$` (see [`change_set_arn`]).
pub fn entity_arn(region: &str, entity_type: &str, entity_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_NAMESPACE,
        region,
        &format!("{AWS_MARKETPLACE_CATALOG}/{entity_type}/{entity_id}"),
    )
}

/// The ARN of an assessment, in the form
/// `DescribeAssessmentRequest$AssessmentIdentifier` documents
/// ("arn:aws:aws-marketplace:us-east-1::AWSMarketplace/Assessment/assessment-12345")
/// and `ARN`'s `^[a-zA-Z0-9:*/-]+$` allows.
pub fn assessment_arn(region: &str, assessment_id: &str) -> String {
    ::engine::emulator_arn(
        ARN_NAMESPACE,
        region,
        &format!("{AWS_MARKETPLACE_CATALOG}/{ASSESSMENT_ARN_RESOURCE_TYPE}/{assessment_id}"),
    )
}

/// True when `value` is an assessment id: [`ASSESSMENT_ID_PREFIX`] followed by at
/// least one alphanumeric character, which is `AssessmentIdentifier`'s
/// `assessment-[a-zA-Z0-9]+` alternative.
pub fn is_assessment_id(value: &str) -> bool {
    match value.strip_prefix(ASSESSMENT_ID_PREFIX) {
        Some(tail) => !tail.is_empty() && tail.chars().all(|c| c.is_ascii_alphanumeric()),
        None => false,
    }
}

/// The fields an ARN of THIS service's namespace carries beside the two fixed
/// ones: its partition, region, account and resource portion.
///
/// The two fixed fields are not members of this struct because a value that does
/// not carry them is no ARN of this service at all, so [`service_arn`] answers
/// `None` for it rather than reporting what they held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceArn<'a> {
    /// The partition field: where, in AWS's own partitioning, the resource lives.
    pub partition: &'a str,
    /// The region field, which an ARN of this service may leave empty.
    pub region: &'a str,
    /// The account field: which account the resource belongs to.
    pub account: &'a str,
    /// Everything after the account field, separators included — the resource
    /// portion [`entity_arn`] and [`change_set_arn`] write as
    /// `<catalog>/<type>/<id>`.
    pub resource: &'a str,
}

/// The variable fields of `value` when it is an ARN of this service's own
/// `arnNamespace` — the literal `arn`, then five `:`-separated fields of which
/// the second names [`ARN_NAMESPACE`] — or `None` when it is not one at all.
///
/// This is the one place this service decides what an ARN of its own namespace
/// is, so every surface addressed by one ([`assessment_id_of`],
/// [`is_resource_arn`], [`parse_resource_arn`]) agrees on the question and adds
/// only its OWN further conditions on the fields it gets back: the characters
/// each field may carry, which account owns the resource, or which resource the
/// resource portion names.
///
/// The resource portion is everything after the account field, so a resource
/// carrying `:` of its own stays whole.
///
/// [`arn_resource`] deliberately does NOT go through this: it reports the
/// resource portion of an ARN of ANY namespace, including one this service never
/// minted, so requiring this namespace there would change what it answers.
pub fn service_arn(value: &str) -> Option<ServiceArn<'_>> {
    let mut fields = value.splitn(6, ':');
    let (
        Some("arn"),
        Some(partition),
        Some(ARN_NAMESPACE),
        Some(region),
        Some(account),
        Some(resource),
    ) = (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    )
    else {
        return None;
    };
    Some(ServiceArn {
        partition,
        region,
        account,
        resource,
    })
}

/// The assessment `identifier` names, for an identifier of either form
/// `AssessmentIdentifier` documents: the id itself, or the id at the end of an
/// assessment ARN of `catalog` in this service's own ARN namespace. `None` for
/// anything else, which is what the caller refuses the request for.
///
/// The ARN alternative of the modelled pattern constrains only the SHAPE of an
/// ARN (`arn:<partition>:<service>:<region>:<account>:<type>/Assessment/assessment-…`),
/// so an ARN naming another service's namespace or another catalog satisfies it
/// while naming no assessment of this catalog. The partition, region and account
/// are the caller's: this service serves one catalog, whatever region a caller
/// signs for, so they do not select the record — they are judged for their
/// characters alone.
///
/// Whether the identifier is an ARN of this service's namespace at all is
/// [`service_arn`]'s decision; the extra conditions here are the characters each
/// remaining field may carry — the published ARN alternative states a class for
/// every one of them, so a field outside its class is no identifier of this
/// service however it is read — and that its resource portion names an
/// assessment of `catalog`.
pub fn assessment_id_of<'a>(identifier: &'a str, catalog: &str) -> Option<&'a str> {
    if !(1..=ASSESSMENT_IDENTIFIER_MAX).contains(&identifier.chars().count()) {
        return None;
    }
    if is_assessment_id(identifier) {
        return Some(identifier);
    }
    let fields = service_arn(identifier)?;
    // The partition is a NON-EMPTY run of the identifier's ARN field class
    // (`[a-zA-Z0-9-]+`) and the region a possibly empty one (`[a-zA-Z0-9-]*`):
    // both name where an assessment lives, but a value outside those classes is
    // not an ARN at all, so it is refused for its syntax rather than read as
    // one. The account is digits, the one field this service admits beyond what
    // its own published string spells ([`ASSESSMENT_IDENTIFIER_PATTERN`]).
    if fields.partition.is_empty() || !fields.partition.chars().all(is_assessment_arn_field) {
        return None;
    }
    if !fields.region.chars().all(is_assessment_arn_field) {
        return None;
    }
    if !fields.account.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let id = fields
        .resource
        .strip_prefix(&format!("{catalog}/{ASSESSMENT_ARN_RESOURCE_TYPE}/"))?;
    is_assessment_id(id).then_some(id)
}

/// Whether `c` is one of the characters the ARN alternative of
/// [`ASSESSMENT_IDENTIFIER_PATTERN`] admits inside its partition and region
/// fields: the ASCII letters, digits and `-` of its `[a-zA-Z0-9-]` runs, which is
/// also the class the modelled `@pattern` puts on those two fields
/// (`smithy_query(query="shape", shape="AssessmentIdentifier")`).
fn is_assessment_arn_field(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-'
}

/// The syntax the service publishes for `AssessmentIdentifier`, which it reports
/// in the fault for one outside it: the two forms the member's doc documents
/// ("You can provide either the assessment ID … or the full assessment ARN"),
/// written as two SEPARATELY anchored alternatives joined by `|`, the ARN one
/// carrying no account field.
///
/// It is the service's own string, not the shape's modelled `@pattern`
/// (`smithy_query(query="shape", shape="AssessmentIdentifier")`, which spells
/// the same two forms as one anchored group with an `[0-9]*` account segment):
/// what a refusal quotes is the syntax the SERVICE publishes for the member, so
/// it is written out here rather than interpolated from the model — a caller
/// that pre-validates an identifier against the advertised regex gets the one
/// the service advertises.
///
/// [`assessment_id_of`] is wider than this string on the ARN alternative in ONE
/// field — the account field of an ARN names where an assessment lives, not
/// which one it is, so an ARN carrying one of the digits the modelled `@pattern`
/// admits there (`[0-9]*`) resolves — and stricter on everything the shape of an
/// ARN cannot say: one naming another service's namespace or another catalog
/// names no assessment of this catalog and is refused too. Every OTHER field is
/// held to exactly the class written here, the partition's non-emptiness
/// included.
///
/// The string states no length, so the shape's `@length(min: 1, max: 2048)`
/// ([`ASSESSMENT_IDENTIFIER_MAX`]) is enforced by [`assessment_id_of`] beside it.
pub const ASSESSMENT_IDENTIFIER_PATTERN: &str = concat!(
    r"(^assessment-[a-zA-Z0-9]+$)|(^arn:[a-zA-Z0-9-]+:[a-zA-Z0-9-]+:[a-zA-Z0-9-]*::",
    r"[a-zA-Z0-9-]+/Assessment/assessment-[a-zA-Z0-9]+$)"
);

/// How long an `AssessmentIdentifier` may be: that shape's modelled
/// `@length(min: 1, max: 2048)`, which [`ASSESSMENT_IDENTIFIER_PATTERN`] does
/// not state, so the bound is enforced where the identifier is read.
pub const ASSESSMENT_IDENTIFIER_MAX: usize = 2048;

/// The modelled `ValidationException` payload for an `AssessmentIdentifier` that
/// is neither of the forms [`assessment_id_of`] resolves — built from the
/// request, naming the identifier it rejected and the syntax it accepts.
pub fn invalid_assessment_identifier(identifier: &str) -> ValidationException {
    validation_message(quoting(
        "Requested assessment identifier '",
        identifier,
        &format!("' is invalid. It should match with {ASSESSMENT_IDENTIFIER_PATTERN}."),
    ))
}

/// The modelled `ResourceNotFoundException` payload for an assessment id that
/// names no assessment.
///
/// `AssessmentIdentifier` is `@length(max: 2048)`, the very length a `Message`
/// may be, so the id the sentence names is quoted through [`quoting`]: an
/// identifier a caller may legally send cannot take the fault out of contract.
pub fn assessment_not_found(assessment_id: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: Some(quoting(
            "Requested assessment '",
            assessment_id,
            "' does not exist.",
        )),
    }
}

/// A resource of this catalog, as one of its resource ARNs names it.
///
/// `ListTagsForResource` is documented for "a resource (either an entity or
/// change set)", and [`entity_arn`] / [`change_set_arn`] / [`assessment_arn`]
/// write all three in the one form `<catalog>/<type>/<id>`, so one parse covers
/// them. Which KINDS an operation then acts on is the operation's own: the
/// tagging surface acts on any resource that CARRIES tags — an assessment does,
/// since `StartAssessmentRequest$Tags` applies tags to the assessment it starts
/// — while the resource-policy surface is documented for an entity and acts on
/// that alone
/// ([`ComAmazonawsMarketplacecatalogAwsmpseymourState::policy_key_for`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogResource {
    /// A catalog entity: its `EntityType` and its `ResourceId`.
    Entity { entity_type: String, id: String },
    /// A change set, by its `ResourceId`.
    ChangeSet { id: String },
    /// An assessment, by its `ResourceId`.
    Assessment { id: String },
}

impl CatalogResource {
    /// The id the ARN named — what a `ResourceNotFoundException` for it names.
    pub fn id(&self) -> &str {
        match self {
            Self::Entity { id, .. } | Self::ChangeSet { id } | Self::Assessment { id } => {
                id.as_str()
            }
        }
    }

    /// The key [`ComAmazonawsMarketplacecatalogAwsmpseymourState::resource_policies`]
    /// holds this resource's policy under: its type and id, so a policy
    /// attached through an ARN written for one region is the policy read back
    /// through an ARN written for another — the resource is the same resource.
    ///
    /// A resource of a kind the resource-policy operations are not documented
    /// for carries no resource-based policy at all, so it has no such key:
    /// `None`.
    pub fn policy_key(&self) -> Option<String> {
        match self {
            Self::Entity { entity_type, id } => Some(format!("{entity_type}/{id}")),
            Self::ChangeSet { .. } | Self::Assessment { .. } => None,
        }
    }
}

/// The resource portion of `arn` — everything after the account field — or the
/// whole value when it has no such field.
pub fn arn_resource(arn: &str) -> &str {
    let mut fields = arn.splitn(6, ':');
    match (
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
        fields.next(),
    ) {
        (Some("arn"), Some(_), Some(_), Some(_), Some(_), Some(resource)) => resource,
        _ => arn,
    }
}

/// The resource ID `arn` names: the last `/`-separated segment of its resource
/// portion, or the whole portion when it carries none.
///
/// A resource ARN of this catalog carries `<catalog>/<type>/<id>` there
/// ([`entity_arn`], [`change_set_arn`]), of which the ID is what names the
/// resource — the catalog and the type say WHERE it lives — so it is the ID that
/// an authorization refusal reports as the resource it refused.
pub fn arn_resource_id(arn: &str) -> &str {
    let resource = arn_resource(arn);
    resource.rsplit('/').next().unwrap_or(resource)
}

/// The syntax the service publishes for a resource ARN, which it reports in the
/// fault for one outside it: the modelled `ResourceARN` `@pattern`
/// (`smithy_query(query="shape", shape="ResourceARN")`), which is the syntax the
/// service's own recorded refusals quote for the member.
pub const RESOURCE_ARN_PATTERN: &str =
    r"^arn:[\w+=/,.@-]+:aws-marketplace:[\w+=/,.@-]*:[0-9]+:[\w+=,.@-]+(/[\w+=,.@-]+)*$";

/// How long a resource ARN may be: the modelled `ResourceARN`
/// `@length(min: 1, max: 255)`, which [`RESOURCE_ARN_PATTERN`] does not state.
const RESOURCE_ARN_MAX: usize = 255;

/// Whether `value` is a resource ARN at all — [`RESOURCE_ARN_PATTERN`] spelled
/// out as a predicate, with the member's modelled `@length` beside it.
///
/// The six fields the pattern names: the literal `arn`, a partition, this
/// service's `arnNamespace`, a region (which may be empty), an account of
/// digits, and a resource of `/`-separated non-empty segments. The first three
/// are [`service_arn`]'s decision; the extra condition here is the characters
/// each remaining field may carry. WHICH resource an ARN inside this syntax
/// names is [`parse_resource_arn`]'s decision; this one says only that the value
/// is an ARN of this service's namespace, which is what a caller is told to
/// satisfy.
pub fn is_resource_arn(value: &str) -> bool {
    if !(1..=RESOURCE_ARN_MAX).contains(&value.chars().count()) {
        return false;
    }
    let field = |c: char| {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '=' | '/' | ',' | '.' | '@' | '-')
    };
    let segment = |c: char| {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '=' | ',' | '.' | '@' | '-')
    };
    let Some(fields) = service_arn(value) else {
        return false;
    };
    if fields.partition.is_empty() || !fields.partition.chars().all(field) {
        return false;
    }
    if !fields.region.chars().all(field) {
        return false;
    }
    if fields.account.is_empty() || !fields.account.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    fields
        .resource
        .split('/')
        .all(|part| !part.is_empty() && part.chars().all(segment))
}

/// The modelled `ValidationException` payload for a resource ARN outside
/// [`RESOURCE_ARN_PATTERN`] — built from the request, naming the value it
/// rejected and the syntax a resource ARN has to satisfy.
///
/// Every operation addressed by a resource ARN refuses a malformed one this way,
/// before it decides whether the ARN names a resource of this catalog: the
/// member is judged by the handler rather than at the boundary
/// (`skip_validation` on each of those inputs), so the refusal carries the
/// modelled `ValidationException` and its 422 rather than the protocol's status.
pub fn invalid_resource_arn(arn: &str) -> ValidationException {
    validation_message(quoting(
        "Requested resource arn '",
        arn,
        &format!("' is invalid. It should match with {RESOURCE_ARN_PATTERN}."),
    ))
}

/// The resource of THIS service `arn` names, or `None` when `arn` names none.
///
/// A resource ARN this service can act on is one it mints: this account, this
/// `arnNamespace`, and a resource portion of the `<catalog>/<type>/<id>` form
/// [`entity_arn`] and [`change_set_arn`] write. Every other well-formed ARN
/// names a resource outside this catalog, which no identity or resource policy
/// of this catalog can grant an action on — so the caller is not authorized to
/// act on it rather than it being absent.
///
/// The partition and region fields are not constrained: they name where the
/// resource lives, not what it is, and the modelled `ResourceARN` pattern
/// already bounds their characters.
///
/// Whether the value is an ARN of this service's namespace at all is
/// [`service_arn`]'s decision; the extra conditions here are the account and the
/// form of the resource portion.
pub fn parse_resource_arn(arn: &str) -> Option<CatalogResource> {
    let fields = service_arn(arn)?;
    if fields.account != ::engine::emulator_account_id() {
        return None;
    }
    let mut segments = fields.resource.split('/');
    let (Some(AWS_MARKETPLACE_CATALOG), Some(resource_type), Some(id), None) = (
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
    ) else {
        return None;
    };
    if id.is_empty() {
        return None;
    }
    Some(match resource_type {
        CHANGE_SET_RESOURCE_TYPE => CatalogResource::ChangeSet { id: id.to_string() },
        ASSESSMENT_ARN_RESOURCE_TYPE => CatalogResource::Assessment { id: id.to_string() },
        entity_type => CatalogResource::Entity {
            entity_type: entity_type.to_string(),
            id: id.to_string(),
        },
    })
}

/// The one fault a resource ARN outside contract raises, as the two modelled
/// payloads [`check_resource_arn`] can answer with.
///
/// It carries the payload rather than a code so that the caller only has to put
/// it in the matching variant of its OWN modelled error enum ([`ResourceArnFault::lift`]):
/// which of the two faults a value raises, and in which order the two are
/// decided, is settled once in [`check_resource_arn`].
#[derive(Debug, Clone)]
pub enum ResourceArnFault {
    /// The value is outside [`RESOURCE_ARN_PATTERN`], so it is no resource ARN
    /// at all: the modelled `ValidationException` and its 422.
    Validation(ValidationException),
    /// The value is a well-formed resource ARN naming no resource of this
    /// catalog in this account: the modelled `AccessDeniedException` and its 403.
    AccessDenied(AccessDeniedException),
}

impl ResourceArnFault {
    /// This fault as the caller's own modelled error, built by the variant
    /// constructor the caller names for each of the two payloads.
    pub fn lift<E>(
        self,
        validation: impl FnOnce(ValidationException) -> E,
        access_denied: impl FnOnce(AccessDeniedException) -> E,
    ) -> E {
        match self {
            Self::Validation(fault) => validation(fault),
            Self::AccessDenied(fault) => access_denied(fault),
        }
    }
}

/// The `ResourceArn` check every operation addressed by one runs before it reads
/// or writes anything: the resource the ARN names, or the one fault to raise for
/// it.
///
/// `ResourceArn` is judged here rather than at the boundary (`skip_validation`
/// on each of those inputs), so each refusal carries its modelled error and that
/// error's own status rather than the protocol's.
///
/// The two faults are decided in this order, and this is the one place either
/// decision is made, so every operation addressed by a resource ARN classifies
/// the same value the same way:
///
/// 1. a value outside the syntax the member publishes ([`is_resource_arn`]) is
///    no resource ARN at all, so it is refused for its SYNTAX, quoting that
///    syntax ([`invalid_resource_arn`]), before the ARN is read for the resource
///    it names;
/// 2. authorization is then evaluated on the ARN BEFORE anything is looked up:
///    an ARN naming no resource of this catalog in this account
///    ([`parse_resource_arn`]) is one no identity or resource policy of this
///    catalog can grant `operation` on, so the caller is not authorized to act
///    on it ([`access_denied`]) rather than it being absent.
///
/// `operation` is the operation's own name, which the authorization refusal
/// names as the IAM action it denied.
///
/// Whether the resource the ARN names EXISTS, and whether this operation acts on
/// resources of that KIND at all, stay with the operation: they are answered
/// from the store, which this check does not read.
pub fn check_resource_arn(
    operation: &str,
    resource_arn: &str,
) -> Result<CatalogResource, ResourceArnFault> {
    if !is_resource_arn(resource_arn) {
        return Err(ResourceArnFault::Validation(invalid_resource_arn(
            resource_arn,
        )));
    }
    parse_resource_arn(resource_arn).ok_or_else(|| {
        ResourceArnFault::AccessDenied(access_denied(operation, resource_arn))
    })
}

/// The region this request was signed for — what the ARNs it mints name.
///
/// A request's credential scope is the CALLER's own, and the region field in it
/// is bounded by nothing but being non-empty, while every ARN minted from it is
/// reported in members of two shapes — `ARN` and, through the tagging surface,
/// `ResourceARN` ([`MINTED_ARN_MAX`]). So a scope naming a region a minted ARN
/// cannot carry ([`is_arn_region`]) is attributed to
/// [`DEFAULT_REGION`], exactly as a request carrying no scope at all is: the
/// region a record stores, and every ARN built from it, stays inside EVERY shape
/// that reports it.
///
/// Total: the scope is parsed by the server's own `Option`-answering parser, so
/// an absent, empty or malformed header resolves to the constant rather than
/// failing.
pub fn request_region(parts: &::http::request::Parts) -> String {
    ::emulator_server::sigv4_credential_scope(&parts.headers)
        .map(|scope| scope.region)
        .filter(|region| is_arn_region(region))
        .unwrap_or_else(|| DEFAULT_REGION.to_string())
}

/// How long a member of shape `ARN` may carry one: that shape's
/// `@length(min: 1, max: 2048)` (`smithy_query(query="shape", shape="ARN")`),
/// which is the bound on the change set, entity and assessment members a minted
/// ARN is reported in.
const ARN_MAX: usize = 2048;

/// How long an ARN this service MINTS may be: the TIGHTEST of the modelled
/// `@length` maxima of the shapes the members carrying one target.
///
/// A minted ARN is reported in members of shape `ARN` ([`ARN_MAX`]) AND in
/// `ListTagsForResourceResponse$ResourceArn`, which targets `ResourceARN`
/// ([`RESOURCE_ARN_MAX`]) — the same shape the tagging and resource-policy
/// surface takes a resource ARN back through ([`is_resource_arn`]). So the
/// tighter bound is the one every minted ARN has to satisfy: an ARN past it
/// would be answered in a member that forbids it, and then refused as input by
/// the very operation that reported it.
const MINTED_ARN_MAX: usize = if ARN_MAX < RESOURCE_ARN_MAX {
    ARN_MAX
} else {
    RESOURCE_ARN_MAX
};

/// The longest of `values`, in characters — every value measured here is ASCII,
/// so its byte length is its character count.
const fn longest(values: &[&str]) -> usize {
    let mut max = 0;
    let mut index = 0;
    while index < values.len() {
        if values[index].len() > max {
            max = values[index].len();
        }
        index += 1;
    }
    max
}

/// The widest resource TYPE segment one of these ARNs carries: the change set
/// and assessment types these builders write
/// ([`CHANGE_SET_RESOURCE_TYPE`], [`ASSESSMENT_ARN_RESOURCE_TYPE`]), or, for an
/// entity, its `EntityType` — which is one of the types this catalog has
/// ([`ENTITY_TYPES`], the set `is_entity_type_reference` holds a change's
/// `Entity$Type` to) and so not the whole [`ENTITY_MEMBER_MAX`] that member may
/// be.
const MINTED_RESOURCE_TYPE_MAX: usize = {
    let fixed = longest(&[CHANGE_SET_RESOURCE_TYPE, ASSESSMENT_ARN_RESOURCE_TYPE]);
    let entity = longest(ENTITY_TYPES);
    if fixed > entity {
        fixed
    } else {
        entity
    }
};

/// The widest ID one of these ARNs carries: a kind prefix and
/// [`MINTED_ID_DIGITS`] hex digits, which is every id this service mints.
///
/// The id in one of these ARNs is always a minted one — a change set's and an
/// assessment's are minted where the resource is created, and an entity's is
/// either minted with the entity or the id of an entity this catalog already
/// holds — so no caller-chosen value stands here.
const MINTED_ID_MAX: usize = longest(&[
    CHANGE_SET_ID_PREFIX,
    ENTITY_ID_PREFIX,
    ASSESSMENT_ID_PREFIX,
]) + MINTED_ID_DIGITS;

/// How long the region field of a minted ARN may be: what [`MINTED_ARN_MAX`]
/// leaves for it once the longest ARN this service mints has taken its other
/// fields — the literal `arn`, the `aws` partition the emulator mints in
/// (`::engine::emulator_arn`), this service's [`ARN_NAMESPACE`], the account id,
/// and the widest resource these builders write
/// (`<catalog>/<type>/<id>`, at [`MINTED_RESOURCE_TYPE_MAX`] and
/// [`MINTED_ID_MAX`]).
const ARN_REGION_MAX: usize = MINTED_ARN_MAX
    - ("arn:aws:".len()
        + ARN_NAMESPACE.len()
        + ":".len()
        + ":".len()
        + ::engine::EMULATOR_ACCOUNT_ID.len()
        + ":".len()
        + AWS_MARKETPLACE_CATALOG.len()
        + "/".len()
        + MINTED_RESOURCE_TYPE_MAX
        + "/".len()
        + MINTED_ID_MAX);

/// Whether an ARN this service mints can name `region`: a non-empty region of at
/// most [`ARN_REGION_MAX`] of the ASCII letters, digits and `-` that `ARN`'s
/// `^[a-zA-Z0-9:*/-]+$` and `ResourceARN`'s `[\w+=/,.@-]*` region field both
/// admit INSIDE one of an ARN's fields.
///
/// The three characters of the wider class left out are the `:` that separates
/// an ARN's fields, the `/` that separates its resource segments and the `*` of a
/// wildcard: a region carrying one of them would not name a region in the field
/// it stands in, so the region a published region name is spelled with — letters,
/// digits and `-` — is the whole class a minted ARN can take here.
///
/// A member whose boundary validation this service replaces with a predicate of
/// its own is still bounded by it, length included ([`ENTITY_MEMBER_MAX`]); the
/// region reaches no boundary validator at all, so this predicate is what keeps
/// every ARN built from it inside the TIGHTEST shape any member reports one in
/// ([`MINTED_ARN_MAX`]) — which is also what keeps a minted ARN addressable: the
/// resource it names is reachable through the very ARN this service answered for
/// it.
pub fn is_arn_region(region: &str) -> bool {
    (1..=ARN_REGION_MAX).contains(&region.chars().count())
        && region
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
}
