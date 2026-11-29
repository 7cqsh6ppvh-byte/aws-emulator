// SPDX-License-Identifier: CC0-1.0

//! The BODY this service answers a request that broke a modelled input constraint with.
//!
//! # The rule
//!
//! A request that violates a modelled input constraint is refused as the error shape the
//! model declares for it, carrying every member that shape marks `@required`. This
//! service's client-input error is `ValidationException`
//! (`smithy_query(query="shape",shape="ValidationException")`, `httpError 400`), and the
//! model marks both `Message` and `Reason` required beside the optional `ErrorList` of
//! `ValidationExceptionError{Code @required, FieldName, Message @required}`. So such a
//! refusal states:
//!
//! * `Reason` = `REQUEST_VALIDATION_FAILED` — the request's own form was rejected, as
//!   opposed to the `BUSINESS_VALIDATION_FAILED` the handlers state for a rule about the
//!   stored resource ([`crate::state::invalid_resource_state`]);
//! * one `ErrorList` entry per violated member: the `ValidationExceptionErrorCode` for the
//!   constraint class that was broken ([`error_code`]), the member reported as the
//!   validation report spells it (lowerCamel, dotted through a nested shape), and the
//!   clause saying what the value failed ([`constraint_clause`]) — a constraint broken by
//!   a list's ELEMENTS being one entry about the LIST member ([`element_entry`]);
//! * `Message` = those entries joined, each as `<Code> <FieldName>:<Message>`.
//!
//! # Why it lives here and not in a handler
//!
//! The framework refuses a modelled constraint BEFORE any handler runs — an absent
//! `@required` member never reaches one at all, because the model makes it non-`Option`
//! on the generated input struct — and the only seam over that refusal,
//! [`smithy_server_runtime::Service::override_refusal`], carries an error code and a
//! sentence and nothing else ([`smithy_server_runtime::Refused`]). It can reword a
//! refusal but not reshape it, so nothing reached through it can carry `Reason` or
//! `ErrorList`. [`ModelledValidation`] is therefore where this service states that
//! refusal, serialized through the model's own `ValidationException` schema.
//!
//! Nothing about the refusal is re-implemented:
//!
//! * the violations come from the framework's own machinery — the protocol's
//!   deserializer and its constraint walk over the built input — through the collecting
//!   half every service that words its own pre-handler refusal shares
//!   ([`service_common::validation::refusing_violations_with_lists`]), so this cannot find
//!   a different set from the walk that runs behind it, and each value is restored to the
//!   bytes the caller sent, which a clause that QUOTES the value needs;
//! * the expression a `@pattern` clause states is that module's rendering of it
//!   ([`service_common::validation::unanchored`]), and a constraint broken by a list's
//!   elements is stated at the list member with the element shape's own constraint set
//!   ([`element_constraint_set`], [`element_set_requirement`]), so neither rule drifts
//!   per crate;
//! * a request this declines is handed to the operation the routing table names, which
//!   still owns deserialize -> validate -> handle -> serialize and every modelled error.
//!
//! The cost is that a request this wrapper does not refuse is read twice, once here and
//! once in the operation's own sequence, because the framework hands no already-built
//! input to an operation. It is bounded by the body the request already carries.

use std::collections::HashMap;
use std::marker::PhantomData;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use service_common::validation::{list_of_element, refusing_violations_with_lists, unanchored};
use service_common::validation_message::{
    element_constraint_set, element_set_requirement, quoting_an_empty_submitted_collection,
};
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, ServerHttpProtocol, Service,
    Violation, ViolationKind,
};

use crate::ops::types::{
    ValidationException, ValidationExceptionError, SCHEMA_VALIDATION_EXCEPTION,
};

/// The wire error code of this service's client-input error, as the model names the
/// shape.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// `ValidationException`'s modelled `@httpError`
/// (`smithy_query(query="shape",shape="ValidationException")`), restated because this
/// module renders the response itself.
const VALIDATION_EXCEPTION_STATUS: u16 = 400;

/// The `ValidationExceptionReason` for a request whose own form was rejected — the
/// reason a modelled-constraint violation carries, as opposed to the
/// `BUSINESS_VALIDATION_FAILED` a rule about the stored resource carries
/// (`smithy_query(query="shape",shape="ValidationExceptionReason")`).
const REQUEST_VALIDATION_FAILED: &str = "REQUEST_VALIDATION_FAILED";

/// The `ValidationExceptionErrorCode` for each constraint class, or `None` for a class
/// this service has no code for — [`ViolationKind`] is `#[non_exhaustive]`, so one can be
/// added upstream, and a refusal carrying such a class is declined whole rather than
/// coded by guess ([`request_validation_exception`]).
///
/// Every code below is a value of the modelled enum
/// (`smithy_query(query="shape",shape="ValidationExceptionErrorCode")`): a member the
/// request left out is `REQUIRED_FIELD_MISSING`; a value over or under a `@length` bound
/// is reported as a count of values, `TOO_MANY_VALUES` / `NOT_ENOUGH_VALUES`; a value
/// outside a `@range` is `INVALID_VALUE`; a string outside its `@pattern` is
/// `INVALID_STRING_FORMAT`; a value outside an enumerated set is `INVALID_ENUM_VALUE`;
/// and a repeated element of a `@uniqueItems` collection is `DUPLICATE_KEY_VALUE`.
fn error_code(kind: &ViolationKind) -> Option<&'static str> {
    Some(match kind {
        ViolationKind::MissingRequiredMember => "REQUIRED_FIELD_MISSING",
        ViolationKind::MinLength(_) => "NOT_ENOUGH_VALUES",
        ViolationKind::MaxLength(_) => "TOO_MANY_VALUES",
        ViolationKind::MinValue(_) | ViolationKind::MaxValue(_) => "INVALID_VALUE",
        ViolationKind::Pattern(_) => "INVALID_STRING_FORMAT",
        ViolationKind::EnumValue(_) => "INVALID_ENUM_VALUE",
        ViolationKind::UniqueItems => "DUPLICATE_KEY_VALUE",
        _ => return None,
    })
}

/// What the value had to satisfy, as the AWS validation report states it.
///
/// A `@pattern` is reported as the expression a value must satisfy rather than as the
/// anchored text the model spells it with ([`unanchored`]): Smithy's `@pattern` is an
/// unanchored find, so the anchors are the model's way of making the match total rather
/// than part of what a client may send.
fn requirement(kind: &ViolationKind) -> Option<String> {
    Some(match kind {
        ViolationKind::MissingRequiredMember => "Member must not be null".to_string(),
        ViolationKind::MinLength(min) => {
            format!("Member must have length greater than or equal to {min}")
        }
        ViolationKind::MaxLength(max) => {
            format!("Member must have length less than or equal to {max}")
        }
        ViolationKind::MinValue(min) => {
            format!("Member must have value greater than or equal to {min}")
        }
        ViolationKind::MaxValue(max) => {
            format!("Member must have value less than or equal to {max}")
        }
        ViolationKind::Pattern(pattern) => format!(
            "Member must satisfy regular expression pattern: {}",
            unanchored(pattern)
        ),
        ViolationKind::EnumValue(allowed) => {
            format!("Member must satisfy enum value set: [{}]", allowed.join(", "))
        }
        ViolationKind::UniqueItems => "Member must have unique values".to_string(),
        _ => return None,
    })
}

/// One violation as the clause a `ValidationExceptionError` carries: the value the
/// request sent, the member it sat at, and the requirement it failed.
///
/// Two details are rules of how the report is BUILT rather than of the model it is built
/// from:
///
/// * an absent member is reported as the null it was, which is a fact about the request's
///   shape rather than a rendering of a value anyone sent;
/// * a value the walk itself withheld — a `@sensitive` member's, and a collection's,
///   which the walk records as a count of its elements rather than as its contents — is
///   left out of the clause, so the clause never quotes text no caller sent.
fn constraint_clause(violation: &Violation) -> Option<String> {
    let requirement = requirement(&violation.kind)?;
    let path = &violation.path;
    let quoted = violation
        .value
        .as_deref()
        .filter(|_| !violation.sensitive && !is_collection_size(violation));
    Some(match quoted {
        Some(shown) => {
            format!("Value '{shown}' at '{path}' failed to satisfy constraint: {requirement}")
        }
        // An absent member is reported as the null it was.
        None if matches!(violation.kind, ViolationKind::MissingRequiredMember) => {
            format!("Value null at '{path}' failed to satisfy constraint: {requirement}")
        }
        // A value the walk withheld: the clause names the member and the requirement and
        // stops there.
        None => format!("Value at '{path}' failed to satisfy constraint: {requirement}"),
    })
}

/// Whether a `@length` violation's value is the walk's stand-in for a COLLECTION's size
/// rather than something the caller sent: that bound is checked on the collection member
/// itself, and where the collecting walk could not rebuild what the member held — a map,
/// a value with no text rendering — the violation keeps the framework's summary of it
/// (`<n> items`, `<n> entries`), which is text no caller sent, so a clause does not quote
/// it.
fn is_collection_size(violation: &Violation) -> bool {
    if !matches!(
        violation.kind,
        ViolationKind::MinLength(_) | ViolationKind::MaxLength(_)
    ) {
        return false;
    }
    let Some((count, unit)) = violation.value.as_deref().and_then(|v| v.split_once(' ')) else {
        return false;
    };
    matches!(unit, "items" | "entries")
        && !count.is_empty()
        && count.bytes().all(|byte| byte.is_ascii_digit())
}

/// `violations` as the modelled `ValidationException` for a request whose form was
/// rejected.
///
/// Two statings are applied before a clause is written, so each one reads as AWS writes
/// it:
///
/// * a constraint broken by a list's ELEMENTS is stated at the LIST member, with the
///   value that member held and the element shape's whole declared constraint set nested
///   inside the element-set wrapper ([`element_requirements`]) — so two offending elements
///   of one list are ONE entry about one member, rather than two about synthetic
///   `<n>.member` paths;
/// * an EMPTY collection outside its own `@length` is quoted as the empty collection it
///   was, which the walk's size summary determines completely
///   ([`quoting_an_empty_submitted_collection`]).
///
/// `submitted_lists` are the lists the request carried, keyed by the member path the walk
/// reports them at ([`service_common::validation::submitted_lists`]), and
/// `element_requirements` states the nested requirement for a list member.
///
/// `None` declines the refusal, which leaves it to the framework's own path (worded
/// through [`crate::service::EmulatedService::override_refusal`]) rather than answering a
/// body this service cannot fill: that happens for no violations at all, for a constraint
/// class this service has no code or wording for, and for a violation naming no member,
/// which `FieldName` has no value for.
pub(crate) fn request_validation_exception(
    violations: Vec<Violation>,
    submitted_lists: &HashMap<String, String>,
    element_requirements: &dyn Fn(&str) -> Option<String>,
) -> Option<ValidationException> {
    if violations.is_empty() {
        return None;
    }
    let mut error_list: Vec<ValidationExceptionError> = Vec::new();
    for violation in violations {
        let stated = match element_entry(&violation, submitted_lists, element_requirements) {
            Some(grouped) => grouped,
            None => entry(&quoting_an_empty_submitted_collection(violation))?,
        };
        // Two elements of one list break the same member: one member, one entry.
        let held_already = error_list.iter().any(|held| {
            held.code == stated.code
                && held.field_name == stated.field_name
                && held.message == stated.message
        });
        if !held_already {
            error_list.push(stated);
        }
    }
    Some(ValidationException {
        message: summary(&error_list),
        reason: REQUEST_VALIDATION_FAILED.to_string(),
        error_list: Some(error_list),
    })
}

/// A violation of a constraint on a list's ELEMENT shape, stated at the LIST member: the
/// value that member held, and the element shape's whole declared set as the requirement.
///
/// `None` when the violation is not a list element's, or when the element shape's set is
/// not known for that member — then the violation keeps its own clause at its own path,
/// which is the fail-safe direction: a guessed set would state a requirement not known to
/// be true of the request.
fn element_entry(
    violation: &Violation,
    submitted_lists: &HashMap<String, String>,
    element_requirements: &dyn Fn(&str) -> Option<String>,
) -> Option<ValidationExceptionError> {
    let collection = list_of_element(&violation.path)?;
    let requirement = element_requirements(collection)?;
    let message = match submitted_lists.get(collection) {
        Some(shown) => {
            format!("Value '{shown}' at '{collection}' failed to satisfy constraint: {requirement}")
        }
        // The walk could not collect the list in full, so there is no list to quote: the
        // clause states the member and the requirement and stops there.
        None => format!("Value at '{collection}' failed to satisfy constraint: {requirement}"),
    };
    Some(ValidationExceptionError {
        field_name: Some(collection.to_string()),
        message,
        // The member whose value is invalid is the LIST, whatever the element broke.
        code: ELEMENT_CONSTRAINT_CODE.to_string(),
        })
}

/// The `ValidationExceptionErrorCode` a clause stated at a LIST member for a constraint
/// its elements broke carries: the value of that member is what is invalid, so it is
/// coded as an invalid value rather than as whichever class the element broke.
const ELEMENT_CONSTRAINT_CODE: &str = "INVALID_VALUE";

/// The constraints the ELEMENT shape of the list member `collection` declares, as the
/// nested requirement a clause states at that member, or `None` when `Op`'s input shape
/// declares none for it.
///
/// The set is the element shape's WHOLE declared set rather than the one constraint that
/// happened to fail, read off the operation's own input schema
/// ([`element_constraint_set`]), and nested by the one wrapper that owns that sentence
/// ([`element_set_requirement`]).
fn element_requirements<Op: Operation>(collection: &str) -> Option<String> {
    let declared = element_constraint_set(&[Op::INPUT_SCHEMA], collection)?;
    let requirements = declared
        .iter()
        .map(requirement)
        .collect::<Option<Vec<_>>>()?;
    Some(element_set_requirement(&requirements))
}

/// One violation as an `ErrorList` entry, or `None` when this service cannot state it —
/// see [`request_validation_exception`].
fn entry(violation: &Violation) -> Option<ValidationExceptionError> {
    if violation.path.is_empty() {
        return None;
    }
    Some(ValidationExceptionError {
        field_name: Some(violation.path.clone()),
        message: constraint_clause(violation)?,
        code: error_code(&violation.kind)?.to_string(),
    })
}

/// The top-level `Message`: every entry as `<Code> <FieldName>:<Message>`.
///
/// The entries are what the message summarises, so the two halves of the body cannot
/// disagree — and a refusal of several members reads as the list it is. `FieldName` is
/// always set on an entry this module builds ([`entry`]), so the summary names the member
/// each clause is about.
fn summary(error_list: &[ValidationExceptionError]) -> String {
    error_list
        .iter()
        .map(|error| {
            format!(
                "{} {}:{}",
                error.code,
                error.field_name.as_deref().unwrap_or_default(),
                error.message
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// One modelled operation, served so that a request refused BEFORE its handler runs is
/// answered in this service's modelled `ValidationException` — see the module docs.
///
/// Zero-sized: the wrapper holds no engine and no operation instance. It carries the
/// operation TYPE, which is all it needs — the input shape to read the request into and
/// the input `Schema` to read it against — and hands a request it does not refuse to the
/// one operation instance the generated routing table built from the shared engine. There
/// is therefore no second instance of any operation and no second store.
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
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let started = std::time::Instant::now();
            // The protocol is read, used and dropped inside this one block:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding it across the
            // await below would make this future non-`Send`.
            let refused = {
                let protocol = svc.definition().protocol();
                refusal_response::<Op>(protocol, req)
            };
            if let Some(response) = refused {
                // The row the framework sequence would have recorded for this request,
                // so a refused one is not a hole in the telemetry series.
                record_refusal::<Op>(ctx, started.elapsed());
                return response;
            }
            // Nothing to state: the request is served by the generated operation, which
            // runs the whole framework sequence (deserialize, validate, handle,
            // serialize) plus its telemetry over the same bytes. Reached through the
            // routing table rather than through `override_operation`, which would route
            // straight back here.
            match svc.definition().routing_table().get(Op::NAME) {
                Some(operation) => operation.run(svc, req, ctx).await,
                // Unreachable in practice: this wrapper is only reachable under the key
                // the generated table registered. Answer the framework's own
                // no-such-operation response rather than inventing one.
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

/// The modelled refusal of `req` before `Op`'s handler runs, rendered in this service's
/// protocol envelope, or `None` when the request earns none here.
fn refusal_response<Op: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Option<RtResponse> {
    let (violations, submitted_lists) = refusing_violations_with_lists::<Op>(protocol, req);
    let refused = request_validation_exception(
        violations,
        &submitted_lists,
        &element_requirements::<Op>,
    )?;
    match protocol.serialize_error(
        &refused,
        &SCHEMA_VALIDATION_EXCEPTION,
        VALIDATION_EXCEPTION,
        VALIDATION_EXCEPTION_STATUS,
    ) {
        Ok(response) => Some(response),
        // A refusal that will not serialize leaves the request to the framework, which
        // refuses it in its own envelope — the very divergence this wrapper removes, so
        // it is traced rather than passed over silently.
        Err(error) => {
            tracing::warn!(
                operation = Op::NAME,
                %error,
                "this service's modelled refusal would not serialize; it falls back to \
                 the framework's own envelope"
            );
            None
        }
    }
}

/// Record the refusal answered above as the operation row the framework sequence would
/// have recorded: the same classification (from the refusal's status and error shape),
/// the same folded handle (this service's signing name and the operation's own name), and
/// the same already-sanitized request metadata. Everything is gated on a client
/// collecting, exactly as the framework gates it.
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

/// The modelled-refusal wrapper for EVERY operation this service serves, keyed by the
/// routing key the model names that operation by ([`Operation::NAME`], the same key the
/// generated routing table uses).
///
/// Every operation, because `ValidationException` is a COMMON error of this service — the
/// model declares it on all 63 (`smithy_query(query="service_info")`: `common_errors`) —
/// so each one owes the same body for a request refused before its handler ran, and an
/// operation left out would answer the framework's `message`-only envelope instead. Built
/// once, never per request; each entry is zero-sized, so this is a table of NAMES rather
/// than a second set of operations. An operation added to the model later is wrapped by
/// adding one line here.
pub(super) fn modelled_validation_table<Eng: Send + Sync + 'static>(
) -> HashMap<&'static str, Box<dyn ErasedOperation>> {
    let mut refusals: HashMap<&'static str, Box<dyn ErasedOperation>> = HashMap::new();
    register::<crate::ops::accept_engagement_invitation::AcceptEngagementInvitation<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::assign_opportunity::AssignOpportunity<Eng>>(&mut refusals);
    register::<crate::ops::associate_opportunity::AssociateOpportunity<Eng>>(&mut refusals);
    register::<crate::ops::create_customer_account::CreateCustomerAccount<Eng>>(&mut refusals);
    register::<crate::ops::create_engagement::CreateEngagement<Eng>>(&mut refusals);
    register::<crate::ops::create_engagement_context::CreateEngagementContext<Eng>>(&mut refusals);
    register::<crate::ops::create_engagement_invitation::CreateEngagementInvitation<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::create_opportunity::CreateOpportunity<Eng>>(&mut refusals);
    register::<crate::ops::create_resource_snapshot::CreateResourceSnapshot<Eng>>(&mut refusals);
    register::<crate::ops::create_resource_snapshot_job::CreateResourceSnapshotJob<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::delete_customer_account::DeleteCustomerAccount<Eng>>(&mut refusals);
    register::<crate::ops::delete_resource_snapshot_job::DeleteResourceSnapshotJob<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::disassociate_opportunity::DisassociateOpportunity<Eng>>(&mut refusals);
    register::<crate::ops::get_aws_opportunity_summary::GetAwsOpportunitySummary<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::get_customer_account::GetCustomerAccount<Eng>>(&mut refusals);
    register::<crate::ops::get_customer_account_bulk_job::GetCustomerAccountBulkJob<Eng>>(
        &mut refusals,
    );
    register::<
        crate::ops::get_customer_account_bulk_job_report_url::GetCustomerAccountBulkJobReportUrl<
            Eng,
        >,
    >(&mut refusals);
    register::<crate::ops::get_customer_account_statistics::GetCustomerAccountStatistics<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::get_engagement::GetEngagement<Eng>>(&mut refusals);
    register::<crate::ops::get_engagement_invitation::GetEngagementInvitation<Eng>>(&mut refusals);
    register::<crate::ops::get_opportunity::GetOpportunity<Eng>>(&mut refusals);
    register::<crate::ops::get_opportunity_bulk_job_report_url::GetOpportunityBulkJobReportUrl<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::get_prospecting_from_engagement_task::GetProspectingFromEngagementTask<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::get_resource_snapshot::GetResourceSnapshot<Eng>>(&mut refusals);
    register::<crate::ops::get_resource_snapshot_job::GetResourceSnapshotJob<Eng>>(&mut refusals);
    register::<crate::ops::get_selling_system_settings::GetSellingSystemSettings<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_customer_account_bulk_job_results::ListCustomerAccountBulkJobResults<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_customer_account_bulk_jobs::ListCustomerAccountBulkJobs<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_engagement_by_accepting_invitation_tasks::ListEngagementByAcceptingInvitationTasks<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_engagement_from_opportunity_tasks::ListEngagementFromOpportunityTasks<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_engagement_groups::ListEngagementGroups<Eng>>(&mut refusals);
    register::<crate::ops::list_engagement_invitations::ListEngagementInvitations<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_engagement_members::ListEngagementMembers<Eng>>(&mut refusals);
    register::<crate::ops::list_engagement_resource_associations::ListEngagementResourceAssociations<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_engagements::ListEngagements<Eng>>(&mut refusals);
    register::<crate::ops::list_opportunities::ListOpportunities<Eng>>(&mut refusals);
    register::<crate::ops::list_opportunity_bulk_job_results::ListOpportunityBulkJobResults<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_opportunity_bulk_jobs::ListOpportunityBulkJobs<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_opportunity_from_engagement_tasks::ListOpportunityFromEngagementTasks<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_prospecting_from_engagement_tasks::ListProspectingFromEngagementTasks<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_resource_snapshot_jobs::ListResourceSnapshotJobs<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::list_resource_snapshots::ListResourceSnapshots<Eng>>(&mut refusals);
    register::<crate::ops::list_solutions::ListSolutions<Eng>>(&mut refusals);
    register::<crate::ops::list_tags_for_resource::ListTagsForResource<Eng>>(&mut refusals);
    register::<crate::ops::put_selling_system_settings::PutSellingSystemSettings<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::reject_engagement_invitation::RejectEngagementInvitation<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::search_customer_accounts::SearchCustomerAccounts<Eng>>(&mut refusals);
    register::<crate::ops::search_engagements::SearchEngagements<Eng>>(&mut refusals);
    register::<crate::ops::search_opportunities::SearchOpportunities<Eng>>(&mut refusals);
    register::<crate::ops::start_customer_account_bulk_job::StartCustomerAccountBulkJob<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::start_engagement_by_accepting_invitation_task::StartEngagementByAcceptingInvitationTask<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::start_engagement_from_opportunity_task::StartEngagementFromOpportunityTask<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::start_opportunity_bulk_job::StartOpportunityBulkJob<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::start_opportunity_from_engagement_task::StartOpportunityFromEngagementTask<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::start_prospecting_from_engagement_task::StartProspectingFromEngagementTask<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::start_resource_snapshot_job::StartResourceSnapshotJob<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::stop_resource_snapshot_job::StopResourceSnapshotJob<Eng>>(
        &mut refusals,
    );
    register::<crate::ops::submit_opportunity::SubmitOpportunity<Eng>>(&mut refusals);
    register::<crate::ops::tag_resource::TagResource<Eng>>(&mut refusals);
    register::<crate::ops::untag_resource::UntagResource<Eng>>(&mut refusals);
    register::<crate::ops::update_customer_account::UpdateCustomerAccount<Eng>>(&mut refusals);
    register::<crate::ops::update_engagement_context::UpdateEngagementContext<Eng>>(&mut refusals);
    register::<crate::ops::update_opportunity::UpdateOpportunity<Eng>>(&mut refusals);
    refusals
}

/// Register one operation's modelled-refusal wrapper under the key the model names that
/// operation by, read off the operation itself so the table cannot be keyed by a
/// hand-typed name that drifts from the model.
fn register<Op: Operation>(refusals: &mut HashMap<&'static str, Box<dyn ErasedOperation>>) {
    refusals.insert(Op::NAME, Box::new(ModelledValidation::<Op>::new()));
}

#[cfg(test)]
mod tests {
    //! Which body a violation set becomes. What reaches the wire, for which request, is
    //! pinned over the router in
    //! `tests/all/opportunity_lifecycle/modelled_validation_refusals.rs`.

    use super::*;

    /// A violation of `kind` at `path`, for the value a request sent.
    fn violation(path: &str, kind: ViolationKind, value: Option<&str>) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: value.map(str::to_string),
            sensitive: false,
        }
    }

    /// The refusal `violations` state for a request that carried no list.
    fn refusal(violations: Vec<Violation>) -> Option<ValidationException> {
        request_validation_exception(violations, &HashMap::new(), &|_| None)
    }

    /// Every constraint class this service codes fills `Message`, `Reason` and one
    /// `ErrorList` entry naming the member the clause is about, and the code is a value
    /// of the modelled enum.
    #[test]
    fn every_constraint_class_fills_the_modelled_members() {
        let classes = [
            (ViolationKind::MissingRequiredMember, "REQUIRED_FIELD_MISSING"),
            (ViolationKind::MinLength(1), "NOT_ENOUGH_VALUES"),
            (ViolationKind::MaxLength(128), "TOO_MANY_VALUES"),
            (ViolationKind::MinValue("1".to_string()), "INVALID_VALUE"),
            (ViolationKind::MaxValue("100".to_string()), "INVALID_VALUE"),
            (
                ViolationKind::Pattern("^O[0-9]{1,19}$".to_string()),
                "INVALID_STRING_FORMAT",
            ),
            (
                ViolationKind::EnumValue(vec!["AWS".to_string()]),
                "INVALID_ENUM_VALUE",
            ),
            (ViolationKind::UniqueItems, "DUPLICATE_KEY_VALUE"),
        ];
        for (kind, code) in classes {
            let refused = refusal(vec![violation("taskName", kind.clone(), Some("value"))])
                .unwrap_or_else(|| panic!("case {kind:?}: must be refused"));
            assert_eq!(
                refused.reason, REQUEST_VALIDATION_FAILED,
                "case {kind:?}: expected the request-validation reason, got {:?}",
                refused.reason
            );
            let entries = refused.error_list.as_deref().unwrap_or_default();
            let [entry] = entries else {
                panic!("case {kind:?}: expected one entry, got {entries:?}");
            };
            assert_eq!(
                (entry.code.as_str(), entry.field_name.as_deref()),
                (code, Some("taskName")),
                "case {kind:?}: expected code {code} on taskName, got {entry:?}"
            );
            assert!(
                crate::ops::types::VALIDATION_EXCEPTION_ERROR_CODE_VALUES
                    .contains(&entry.code.as_str()),
                "case {kind:?}: {:?} is not a modelled error code",
                entry.code
            );
            assert_eq!(
                refused.message,
                format!("{code} taskName:{}", entry.message),
                "case {kind:?}: expected the entry joined into the summary, got {:?}",
                refused.message
            );
        }
    }

    /// The clause each class states, over the value shapes a violation carries: a value
    /// the caller sent, an absent member, and a collection the walk could only record as
    /// a count of its elements.
    #[test]
    fn the_clause_states_the_value_and_the_requirement() {
        let cases: Vec<(&str, Violation, &str)> = vec![
            (
                "an absent required member",
                violation("identifier", ViolationKind::MissingRequiredMember, None),
                "Value null at 'identifier' failed to satisfy constraint: Member must not be null",
            ),
            (
                "a string past its length maximum",
                violation("taskName", ViolationKind::MaxLength(128), Some("tttt")),
                "Value 'tttt' at 'taskName' failed to satisfy constraint: Member must have \
                 length less than or equal to 128",
            ),
            (
                "an integer past its range maximum",
                violation(
                    "maxResults",
                    ViolationKind::MaxValue("100".to_string()),
                    Some("101"),
                ),
                "Value '101' at 'maxResults' failed to satisfy constraint: Member must have \
                 value less than or equal to 100",
            ),
            (
                "an integer below its range minimum",
                violation(
                    "maxResults",
                    ViolationKind::MinValue("1".to_string()),
                    Some("0"),
                ),
                "Value '0' at 'maxResults' failed to satisfy constraint: Member must have value \
                 greater than or equal to 1",
            ),
            (
                "a string outside its pattern, reported unanchored",
                violation(
                    "identifier",
                    ViolationKind::Pattern("^O[0-9]{1,19}$".to_string()),
                    Some("opp-1"),
                ),
                "Value 'opp-1' at 'identifier' failed to satisfy constraint: Member must satisfy \
                 regular expression pattern: O[0-9]{1,19}",
            ),
            (
                "a collection whose contents the walk could not rebuild",
                violation("tags", ViolationKind::MaxLength(200), Some("201 items")),
                "Value at 'tags' failed to satisfy constraint: Member must have length less \
                 than or equal to 200",
            ),
        ];
        for (case, violation, expected) in cases {
            assert_eq!(
                constraint_clause(&violation).as_deref(),
                Some(expected),
                "case {case}: unexpected clause for {violation:?}"
            );
        }
    }

    /// A request breaking several constraints carries one entry per violated member, and
    /// the summary lists them all.
    #[test]
    fn several_violations_are_one_entry_each() {
        let refused = refusal(vec![
            violation("identifier", ViolationKind::MissingRequiredMember, None),
            violation("taskName", ViolationKind::MaxLength(128), Some("tttt")),
        ])
        .expect("two violations are a refusal");
        let entries = refused.error_list.as_deref().unwrap_or_default();
        assert_eq!(
            entries
                .iter()
                .map(|entry| (entry.code.as_str(), entry.field_name.as_deref()))
                .collect::<Vec<_>>(),
            vec![
                ("REQUIRED_FIELD_MISSING", Some("identifier")),
                ("TOO_MANY_VALUES", Some("taskName")),
            ],
            "expected one entry per violated member, got {entries:?}"
        );
        for entry in entries {
            assert!(
                refused.message.contains(&entry.message),
                "expected the summary to carry every clause, got {:?}",
                refused.message
            );
        }
    }

    /// A refusal this body cannot state keeps the framework's own wording.
    #[test]
    fn a_refusal_this_body_cannot_state_is_declined() {
        assert!(
            refusal(Vec::new()).is_none(),
            "expected no violations to state nothing"
        );
        assert!(
            refusal(vec![violation(
                "",
                ViolationKind::MaxLength(1),
                Some("xx")
            )])
            .is_none(),
            "expected a violation naming no member to be declined"
        );
    }

    /// A `@sensitive` member's value is never quoted back, whichever class it broke.
    #[test]
    fn a_withheld_value_is_not_quoted() {
        let mut withheld = violation("clientToken", ViolationKind::MaxLength(255), None);
        withheld.sensitive = true;
        assert_eq!(
            constraint_clause(&withheld).as_deref(),
            Some(
                "Value at 'clientToken' failed to satisfy constraint: Member must have length \
                 less than or equal to 255"
            ),
            "expected the clause to name the member and the requirement only"
        );
    }

    /// A constraint broken by a list's ELEMENTS is stated at the LIST member: the value
    /// that member held, the element shape's whole set as the requirement, and one entry
    /// however many elements broke it.
    #[test]
    fn a_broken_element_is_stated_at_the_list_member() {
        let submitted = HashMap::from([(
            "identifiers".to_string(),
            "[eng-1, eng-2]".to_string(),
        )]);
        let element_set = |collection: &str| {
            (collection == "identifiers").then(|| {
                element_set_requirement(&[
                    "Member must satisfy regular expression pattern: eng-[0-9a-z]{14}".to_string(),
                ])
            })
        };
        let refused = request_validation_exception(
            vec![
                violation(
                    "identifiers.1.member",
                    ViolationKind::Pattern("^eng-[0-9a-z]{14}$".to_string()),
                    Some("eng-1"),
                ),
                violation(
                    "identifiers.2.member",
                    ViolationKind::Pattern("^eng-[0-9a-z]{14}$".to_string()),
                    Some("eng-2"),
                ),
            ],
            &submitted,
            &element_set,
        )
        .expect("a broken element is a refusal");
        let entries = refused.error_list.as_deref().unwrap_or_default();
        let [entry] = entries else {
            panic!("expected both elements to state one entry, got {entries:?}");
        };
        assert_eq!(
            (
                entry.code.as_str(),
                entry.field_name.as_deref(),
                entry.message.as_str()
            ),
            (
                "INVALID_VALUE",
                Some("identifiers"),
                "Value '[eng-1, eng-2]' at 'identifiers' failed to satisfy constraint: Member \
                 must satisfy constraint: [Member must satisfy regular expression pattern: \
                 eng-[0-9a-z]{14}]"
            ),
            "expected the clause stated at the list member, got {entry:?}"
        );
    }

    /// A list element whose element set this service cannot read keeps its own clause at
    /// its own path, rather than a requirement guessed for it.
    #[test]
    fn an_unknown_element_set_keeps_the_elements_own_clause() {
        let refused = refusal(vec![violation(
            "identifiers.1.member",
            ViolationKind::Pattern("^eng-[0-9a-z]{14}$".to_string()),
            Some("eng-1"),
        )])
        .expect("a broken element is a refusal");
        let entries = refused.error_list.as_deref().unwrap_or_default();
        let [entry] = entries else {
            panic!("expected one entry, got {entries:?}");
        };
        assert_eq!(
            (entry.code.as_str(), entry.field_name.as_deref()),
            ("INVALID_STRING_FORMAT", Some("identifiers.1.member")),
            "expected the element's own clause, got {entry:?}"
        );
    }

    /// An EMPTY collection outside its own `@length` is quoted as the empty collection it
    /// was: the walk's size summary determines it completely.
    #[test]
    fn an_empty_collection_is_quoted_as_the_empty_collection() {
        let refused = refusal(vec![violation(
            "tags",
            ViolationKind::MinLength(1),
            Some("0 items"),
        )])
        .expect("an empty collection outside its bound is a refusal");
        let entries = refused.error_list.as_deref().unwrap_or_default();
        let [entry] = entries else {
            panic!("expected one entry, got {entries:?}");
        };
        assert_eq!(
            entry.message,
            "Value '[]' at 'tags' failed to satisfy constraint: Member must have length greater \
             than or equal to 1",
            "expected the empty list quoted, got {entry:?}"
        );
    }
}
