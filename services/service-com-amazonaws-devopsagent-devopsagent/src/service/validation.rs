// SPDX-License-Identifier: CC0-1.0

//! How this service states a request it refuses BEFORE any handler runs.
//!
//! A request that breaks a rule the MODEL declares — a `@required` member absent, a value
//! outside a declared `@length`, `@pattern`, `@range` or enum value set — is refused at the
//! boundary, by the framework's own deserializer and constraint walk, before the
//! operation's `handle` is reached. `ValidationException` is a common error of EVERY
//! operation of this service (`smithy_query(query="digest")` lists it under
//! `common_errors`), and the model gives it a required `message` plus a `fieldList` of
//! `ValidationExceptionField {path, message}` — documented as "a list of specific failures
//! encountered while validating the input", whose `path` is "a JSONPointer expression to
//! the structure member whose value failed to satisfy the modeled constraints". The
//! framework's own refusal body carries an error code and a message and nothing else
//! ([`smithy_server_runtime::Refused`]), so a refusal rendered there can never carry that
//! list.
//!
//! So every modelled operation is served behind [`ModelledValidation`], which collects the
//! violations of a request with the framework's own two steps
//! ([`::service_common::validation::refusing_violations_with_echoes`]) and answers them in
//! this service's modelled shape, and hands every request it does not refuse to the
//! generated operation unchanged.
//!
//! # How this service words one
//!
//! One envelope sentence over one clause per violation:
//!
//! ```text
//! 1 validation error detected. Value at '/assetId' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[a-zA-Z0-9_.-]+$
//! ```
//!
//! The fixed text is `<N> validation error(s) detected. ` followed by the per-field clause,
//! `Value at '<path>' failed to satisfy constraint: <requirement>`. Its variable parts are
//! the violation count, the path — the JSON pointer of the member in the request document,
//! for a member bound to the URI exactly as for one read from the body — and the
//! requirement the member failed. No submitted value is echoed anywhere in it, so a
//! caller's own input never comes back inside a refusal, and the body of a refusal is sized
//! by the model rather than by the request. The same clause, without the envelope, is what
//! each `fieldList` entry states about its own member.
//!
//! A clause about a `@length` states one number of the value besides: the LENGTH the check
//! counted, in front of the member —
//!
//! ```text
//! 1 validation error detected. Value with length 513 at '/path' failed to satisfy constraint: Member must have length between 1 and 512, inclusive
//! ```
//!
//! — which is the one part of its own input a caller cannot read off the request without
//! re-measuring it, and the one number that says by how much the value overran. `@length`
//! counts a string's characters, a collection's elements and a blob's bytes, and a
//! [`Violation`] carries the BOUND rather than the size that broke it, so the number is
//! read off the value ([`::service_common::validation_message::stated_length`], which owns
//! that reading for every service).
//!
//! Every requirement sentence is the framework's own
//! ([`::service_common::validation_message::requirement`]) except where this service says
//! the same requirement in its own words. Two classes differ, and in the same way: a
//! `@length` or `@range` the model bounds on BOTH sides is stated as that whole interval —
//! `Member must have length between <min> and <max>, inclusive`, `Member must be between
//! <min> and <max>, inclusive` — rather than as the single bound the value fell outside,
//! which is all a [`Violation`] carries, so the interval is read off the MODEL
//! ([`window_of`]); and a `@range` states its bound as `Member must be <bound>` where the
//! framework says `Member must have value <bound>`, the bound itself still rendered by the
//! framework.

use std::collections::HashMap;
use std::marker::PhantomData;

use ::service_common::validation::SubmittedEcho;
use aws_smithy_schema::{Schema, ShapeId, TraitMap};
use aws_smithy_schema_server::constraints::{
    self, ElementConstraintsTrait, LengthTrait, RangeTrait,
};
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, ServerHttpProtocol, Service,
    Violation, ViolationKind,
};

use crate::ops::types::{ValidationException, ValidationExceptionField};

/// The wire error code this service refuses such a request with: its modelled
/// `ValidationException`, which is also the code the framework's own refusal channel picks
/// for this restJson1 service. Restated here because this module renders the whole body.
pub(crate) const VALIDATION_EXCEPTION: &str = "ValidationException";

/// `ValidationException`'s modelled `@httpError`
/// (`smithy_query(query="shape",shape="ValidationException")`).
const VALIDATION_EXCEPTION_STATUS: u16 = 400;

/// The text that separates a clause's subject from the requirement it failed.
const CLAUSE_MARKER: &str = "failed to satisfy constraint: ";

/// The framework's name for a step from a collection into one of its elements.
const COLLECTION_STEP: &str = "member";

/// The path a clause and a `fieldList` entry name the member by: the JSON pointer of that
/// member in the request document, which is what `ValidationExceptionField$path` documents.
///
/// The framework spells a violation's path as the dotted, lowerCamel trail of member names
/// it found the value under (`aws_smithy_schema_server::constraints::path`), which is the
/// same spelling every member of this model's input shapes takes on the wire; the
/// translation from that path to the pointer (the collection step, an element's base, the
/// characters a segment escapes) is [`::service_common::json_pointer::json_pointer`], which
/// owns that rule for every service. Every map this model declares holds SCALAR values
/// (`AgentSpacePreferences`, the tag maps, `metadata`), whose entries the walk reports with
/// the key alone, so no step here has to be told a list position from a caller's key.
fn pointer(path: &str) -> String {
    ::service_common::json_pointer::json_pointer(path)
}

/// The clause one violation states: the member's pointer, the requirement it failed, and —
/// for a `@length` — the length the check counted ([`subject`]).
///
/// It names the member and the rule, and never the value that broke it: the value is the
/// caller's own input, so a refusal that quoted it would both disclose it and grow with it.
fn clause(input_schema: Option<&Schema>, violation: &Violation, echo: &SubmittedEcho) -> String {
    format!(
        "{}at '{}' {CLAUSE_MARKER}{}",
        subject(violation, echo),
        pointer(&violation.path),
        requirement(input_schema, violation)
    )
}

/// What a clause names before the member: for a `@length` violation the LENGTH that check
/// counted, and for every other class nothing of the value at all.
///
/// The number is a measurement of the caller's value and not the value itself, so it is the
/// one thing of the input a clause here states; it is read by
/// [`::service_common::validation_message::stated_length`], the one reading of the
/// validating walk's own renderings, and a value nothing at hand measures states no length
/// rather than a number nothing counted.
fn subject(violation: &Violation, echo: &SubmittedEcho) -> String {
    match ::service_common::validation_message::stated_length(violation, echo) {
        Some(length) => format!("Value with length {length} "),
        None => "Value ".to_string(),
    }
}

/// The requirement half of one violation's clause.
///
/// Every sentence is the framework's own, read back out of the clause it renders for that
/// violation class, so a requirement this service states and one the framework states are
/// the same sentence and a class added upstream is worded rather than unhandled. The
/// exceptions are the two bounded classes — see [`length_requirement`] and
/// [`value_requirement`].
fn requirement(input_schema: Option<&Schema>, violation: &Violation) -> String {
    match &violation.kind {
        ViolationKind::MinLength(_) | ViolationKind::MaxLength(_) => length_requirement(
            window_of(input_schema, &violation.path).length,
            &violation.kind,
        ),
        ViolationKind::MinValue(_) | ViolationKind::MaxValue(_) => value_requirement(
            window_of(input_schema, &violation.path).range,
            &violation.kind,
        ),
        other => shared_requirement(other),
    }
}

/// The requirement the framework words for `kind`, which is the sentence this service states
/// for every class but the two bounded ones.
fn shared_requirement(kind: &ViolationKind) -> String {
    ::service_common::validation_message::requirement(kind.clone())
}

/// A `@length` violation as this service states it: the declared interval when the model
/// bounds the member on both sides, and otherwise the framework's own sentence for the one
/// bound that failed.
///
/// The two-sided sentence is a statement about the MODEL rather than about the request: the
/// same interval whichever side the value fell outside, which is why it cannot come off the
/// violation — that carries only the bound the value missed.
fn length_requirement(length: Option<LengthTrait>, kind: &ViolationKind) -> String {
    if let Some(LengthTrait {
        min: Some(min),
        max: Some(max),
    }) = length
    {
        return format!("Member must have length between {min} and {max}, inclusive");
    }
    shared_requirement(kind)
}

/// The subject the framework's `@range` sentence states a bound under.
const FRAMEWORK_VALUE_SUBJECT: &str = "Member must have value ";

/// The subject this service states a `@range` bound under.
const VALUE_SUBJECT: &str = "Member must be ";

/// A `@range` violation as this service states it: the declared interval when the model
/// bounds the member on both sides, and otherwise the one bound that failed — under this
/// service's own subject either way.
///
/// The bound's own rendering stays the framework's (an integral bound without a trailing
/// `.0`), read back out of its sentence rather than respelled here, so a bound read off
/// the model and a bound read off a violation agree.
fn value_requirement(range: Option<RangeTrait>, kind: &ViolationKind) -> String {
    if let Some(RangeTrait {
        min: Some(min),
        max: Some(max),
    }) = range
    {
        return format!(
            "{VALUE_SUBJECT}between {} and {}, inclusive",
            render_bound(min),
            render_bound(max)
        );
    }
    let framework = shared_requirement(kind);
    match framework.strip_prefix(FRAMEWORK_VALUE_SUBJECT) {
        Some(bound) => format!("{VALUE_SUBJECT}{bound}"),
        None => framework,
    }
}

/// A `@range` bound as a requirement displays it: an integral bound without a trailing
/// `.0`, a fractional one with its decimals — the rendering the framework's own clause uses
/// for the bound it carries.
///
/// `{bound:.0}` rather than a cast through `i64`: a narrowing cast SATURATES, so a bound
/// whose magnitude is past `i64`'s would advertise `i64::MAX` instead of what the model
/// declares.
fn render_bound(bound: f64) -> String {
    if bound.fract() == 0.0 && bound.is_finite() {
        return format!("{bound:.0}");
    }
    bound.to_string()
}

/// The `@range` and `@length` windows the model declares at one member.
#[derive(Debug, Clone, Copy, Default)]
struct Windows {
    range: Option<RangeTrait>,
    length: Option<LengthTrait>,
}

/// The window the model declares at the member a violation at `path` is about, for a
/// request of the operation whose input `schema` declares it.
///
/// Two places a member can be, and each is answered from the model rather than from a list
/// of names: a member of the operation's own input, which its input schema declares, and an
/// ELEMENT of one of those members, whose own constraints codegen attaches to the
/// collection member as an [`ElementConstraintsTrait`]. A member of a NESTED structure is
/// not reachable from the input schema at all ([`::aws_smithy_schema::Schema::member_name`]
/// carries the member's own name and nothing of the shape it targets), so a violation there
/// states the single bound that failed: a smaller statement than the whole window, never a
/// wrong one. So is a violation reached with no schema beside it (the refusal seam).
fn window_of(schema: Option<&Schema>, path: &str) -> Windows {
    let Some(schema) = schema else {
        return Windows::default();
    };
    if let Some(traits) = member_named(schema, path).and_then(Schema::traits) {
        return windows_in(traits);
    }
    collection_of_element(path)
        .and_then(|collection| member_named(schema, collection))
        .and_then(Schema::traits)
        .and_then(|traits| {
            constraint_trait::<ElementConstraintsTrait>(traits, &ElementConstraintsTrait::TRAIT_ID)
        })
        .map(|element| windows_in(element.inner()))
        .unwrap_or_default()
}

/// The member of `schema` the walk reports under `path`, or `None` when `path` names no
/// member of it (a nested member's, or an element's).
fn member_named<'schema>(schema: &'schema Schema, path: &str) -> Option<&'schema Schema> {
    schema.members().iter().copied().find(|member| {
        member
            .member_name()
            .is_some_and(|name| constraints::path::member(name) == path)
    })
}

/// The collection member a path names an ELEMENT of (`tagKeys.2.member` -> `tagKeys`), or
/// `None` for a path that names no element.
fn collection_of_element(path: &str) -> Option<&str> {
    let (head, position) = path
        .strip_suffix(COLLECTION_STEP)?
        .strip_suffix('.')?
        .rsplit_once('.')?;
    position
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then_some(head)
}

/// The windows a trait map declares.
fn windows_in(traits: &TraitMap) -> Windows {
    Windows {
        range: constraint_trait::<RangeTrait>(traits, &RangeTrait::TRAIT_ID).copied(),
        length: constraint_trait::<LengthTrait>(traits, &LengthTrait::TRAIT_ID).copied(),
    }
}

/// One constraint trait off a trait map, downcast to the type that carries its bounds.
fn constraint_trait<'map, T: 'static>(traits: &'map TraitMap, id: &ShapeId) -> Option<&'map T> {
    traits.get(id)?.as_any().downcast_ref::<T>()
}

/// The modelled `ValidationException` for a set of boundary violations: the envelope
/// sentence over every clause, and one `fieldList` entry per violated member.
///
/// The count is followed by a PERIOD, where the framework's own default follows it with a
/// colon; the count word and the clause separator for several violations are the framework's
/// own ([`::aws_smithy_schema_server::constraints::envelope`] pluralises `validation error`
/// and joins the clauses with `; `), so a refusal of two members is stated the way a refusal
/// of one is rather than in a format invented here.
///
/// `input_schema` is the schema of the operation's input when one is known, which is what
/// the two-sided `@length` interval is read off; `None` states each bound as the framework
/// does.
///
/// `None` when there is nothing to state, i.e. no violation.
pub(crate) fn boundary_exception(
    input_schema: Option<&Schema>,
    violations: &[(Violation, SubmittedEcho)],
) -> Option<ValidationException> {
    if violations.is_empty() {
        return None;
    }
    let clauses: Vec<String> = violations
        .iter()
        .map(|(violation, echo)| clause(input_schema, violation, echo))
        .collect();
    let message = match clauses.as_slice() {
        [one] => format!("1 validation error detected. {one}"),
        many => format!(
            "{} validation errors detected. {}",
            many.len(),
            many.join("; ")
        ),
    };
    let field_list = violations
        .iter()
        .zip(clauses)
        .map(|((violation, _), clause)| ValidationExceptionField {
            path: pointer(&violation.path),
            message: clause,
        })
        .collect();
    Some(ValidationException {
        message,
        field_list: Some(field_list),
    })
}

/// The same refusal for violations reached with no request beside them — the refusal seam,
/// which is handed the violations alone. Each clause then states no length and each
/// requirement the bound the value missed, because neither the value nor the operation's
/// schema is in reach there.
pub(crate) fn seam_exception(violations: &[Violation]) -> Option<ValidationException> {
    let stated: Vec<(Violation, SubmittedEcho)> = violations
        .iter()
        .cloned()
        .map(|violation| (violation, SubmittedEcho::Unrendered))
        .collect();
    boundary_exception(None, &stated)
}

/// The modelled-refusal wrapper for EVERY operation this service serves.
///
/// `ValidationException` is a COMMON error of this service — the model declares it on every
/// operation — so every operation states a request refused before its handler ran the same
/// way, and there is no operation whose boundary refusal may answer in the framework's
/// envelope instead. An operation added to the model later is wrapped by adding one line
/// to the list below.
macro_rules! modelled_validation_table {
    ($($module:ident :: $operation:ident),* $(,)?) => {
        pub(super) fn modelled_validation_table<Eng: Send + Sync + 'static>(
        ) -> HashMap<&'static str, Box<dyn ErasedOperation>> {
            let mut refusals: HashMap<&'static str, Box<dyn ErasedOperation>> = HashMap::new();
            $(
                refusals.insert(
                    <crate::ops::$module::$operation<Eng> as Operation>::NAME,
                    Box::new(ModelledValidation::<crate::ops::$module::$operation<Eng>>::new()),
                );
            )*
            refusals
        }
    };
}

modelled_validation_table!(
    associate_service::AssociateService,
    create_agent_space::CreateAgentSpace,
    create_asset::CreateAsset,
    create_asset_file::CreateAssetFile,
    create_backlog_task::CreateBacklogTask,
    create_chat::CreateChat,
    create_private_connection::CreatePrivateConnection,
    create_trigger::CreateTrigger,
    delete_agent_space::DeleteAgentSpace,
    delete_asset::DeleteAsset,
    delete_asset_file::DeleteAssetFile,
    delete_private_connection::DeletePrivateConnection,
    delete_trigger::DeleteTrigger,
    deregister_service::DeregisterService,
    describe_private_connection::DescribePrivateConnection,
    disable_operator_app::DisableOperatorApp,
    disassociate_service::DisassociateService,
    enable_operator_app::EnableOperatorApp,
    get_account_usage::GetAccountUsage,
    get_agent_space::GetAgentSpace,
    get_asset::GetAsset,
    get_asset_content::GetAssetContent,
    get_asset_file::GetAssetFile,
    get_association::GetAssociation,
    get_backlog_task::GetBacklogTask,
    get_chat::GetChat,
    get_operator_app::GetOperatorApp,
    get_recommendation::GetRecommendation,
    get_service::GetService,
    get_trigger::GetTrigger,
    list_agent_spaces::ListAgentSpaces,
    list_asset_files::ListAssetFiles,
    list_asset_types::ListAssetTypes,
    list_asset_versions::ListAssetVersions,
    list_assets::ListAssets,
    list_associations::ListAssociations,
    list_backlog_tasks::ListBacklogTasks,
    list_chats::ListChats,
    list_executions::ListExecutions,
    list_goals::ListGoals,
    list_journal_records::ListJournalRecords,
    list_pending_messages::ListPendingMessages,
    list_private_connections::ListPrivateConnections,
    list_recommendations::ListRecommendations,
    list_services::ListServices,
    list_tags_for_resource::ListTagsForResource,
    list_triggers::ListTriggers,
    list_webhooks::ListWebhooks,
    register_service::RegisterService,
    tag_resource::TagResource,
    untag_resource::UntagResource,
    update_agent_space::UpdateAgentSpace,
    update_approval_action::UpdateApprovalAction,
    update_asset::UpdateAsset,
    update_asset_file::UpdateAssetFile,
    update_association::UpdateAssociation,
    update_backlog_task::UpdateBacklogTask,
    update_chat::UpdateChat,
    update_goal::UpdateGoal,
    update_operator_app_idp_config::UpdateOperatorAppIdpConfig,
    update_private_connection_certificate::UpdatePrivateConnectionCertificate,
    update_recommendation::UpdateRecommendation,
    update_trigger::UpdateTrigger,
    validate_aws_associations::ValidateAwsAssociations,
);

/// One modelled operation, served so that a request refused BEFORE its handler runs is
/// answered in this service's modelled `ValidationException` — with the `fieldList` the
/// model declares — rather than in the framework's refusal body, which carries an error code
/// and a `message` and nothing else.
///
/// Zero-sized: the wrapper holds no engine and no operation instance. It carries the
/// operation TYPE, which is all it needs — the input shape to read the request into and the
/// input `Schema` to read it against — and hands a request the model accepts to the one
/// operation instance the generated routing table built from the shared engine. There is
/// therefore no second instance of any operation and no second store.
///
/// A request this wrapper does not refuse is READ TWICE, once here and once in the
/// operation's own sequence, because the framework hands no already-built input to an
/// operation. That cost is deliberate and bounded by the body limits the framework already
/// enforces; it is what buys the refusal a shape only the handler side could otherwise have.
struct ModelledValidation<Op> {
    operation: PhantomData<fn() -> Op>,
}

impl<Op> ModelledValidation<Op> {
    const fn new() -> Self {
        Self {
            operation: PhantomData,
        }
    }
}

impl<Op: Operation> ErasedOperation for ModelledValidation<Op> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r aws_smithy_runtime_api::http::Request,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, aws_smithy_runtime_api::http::Response> {
        Box::pin(async move {
            let started = std::time::Instant::now();
            // The protocol is read, used and dropped inside this one block:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding it across the await
            // below would make this future non-`Send`.
            let refused = {
                let protocol: &dyn ServerHttpProtocol = svc.definition().protocol();
                // The framework's own two steps, in its order: read the request into the
                // operation's input shape, then walk the constraint traits over what was
                // read. A failure that is not a refusal — a body the codec cannot read at
                // all — yields no violation and keeps the framework's own rendering. Each
                // violation comes paired with how a clause can state the value it is about,
                // which is where a `@length` clause reads the length it states from.
                let violations =
                    ::service_common::validation::refusing_violations_with_echoes::<Op>(
                        protocol, req,
                    );
                match boundary_exception(Some(Op::INPUT_SCHEMA), &violations) {
                    Some(modelled) => match protocol.serialize_error(
                        &modelled,
                        &crate::ops::types::SCHEMA_VALIDATION_EXCEPTION,
                        VALIDATION_EXCEPTION,
                        VALIDATION_EXCEPTION_STATUS,
                    ) {
                        Ok(response) => Some(response),
                        // A refusal that will not serialize leaves the request to the
                        // framework, which refuses it in its own envelope — the very
                        // divergence this wrapper removes, so it is logged rather than
                        // passed over silently.
                        Err(error) => {
                            tracing::warn!(
                                operation = Op::NAME,
                                %error,
                                "this service's modelled refusal would not serialize; it \
                                 falls back to the framework's own envelope"
                            );
                            None
                        }
                    },
                    None => None,
                }
            };
            if let Some(response) = refused {
                // The row the framework sequence would have recorded for this request, so a
                // refused one is not a hole in the telemetry series.
                record_refusal::<Op>(ctx, started.elapsed());
                return response;
            }
            // Nothing to state: the request is served by the generated operation, which runs
            // the whole framework sequence (deserialize, validate, handle, serialize) plus
            // its telemetry over the same bytes. Reached through the routing table rather
            // than through `override_operation`, which would route straight back here.
            match svc.definition().routing_table().get(Op::NAME) {
                Some(operation) => operation.run(svc, req, ctx).await,
                // Unreachable in practice: this wrapper is only reachable under the key the
                // generated table registered. Answer the framework's own no-such-operation
                // response rather than inventing one.
                None => svc.definition().routing_error_response(req),
            }
        })
    }

    /// `None` — the framework reads the schemes off the MODELLED operation the request's
    /// routing key names (the generated table's instance), which is what the model bakes
    /// them on, so wrapping an operation cannot change which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        None
    }
}

/// Record the refusal answered above as the operation row the framework sequence would have
/// recorded, so a request refused by the wrapper is not a hole in the telemetry series: the
/// same classification (from the refusal's status and error shape), the same folded handle
/// (this service's signing name and the operation's own name), and the same already-sanitized
/// request metadata. Everything is gated on a client collecting, exactly as the framework
/// gates it.
fn record_refusal<Op: Operation>(ctx: &OperationContext<'_>, latency: std::time::Duration) {
    if !emulator_telemetry::recording_active() {
        return;
    }
    let handle =
        emulator_telemetry::OperationHandle::folded(ctx.identity().signing_name_static(), Op::NAME);
    emulator_telemetry::record_generated_operation_with_handle(
        &handle,
        latency,
        Some(emulator_telemetry::OperationFailure::classify(
            VALIDATION_EXCEPTION_STATUS,
            VALIDATION_EXCEPTION,
        )),
        smithy_server_runtime::RequestTelemetry::from_headers(&ctx.parts().headers).into_metadata(),
    );
}
