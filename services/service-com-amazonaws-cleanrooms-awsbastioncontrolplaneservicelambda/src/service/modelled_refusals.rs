// SPDX-License-Identifier: CC0-1.0

//! How this service answers a request a MODELLED input constraint refuses: in the
//! `ValidationException` its own model declares, carrying every member that shape has.
//!
//! RULE: `com.amazonaws.cleanrooms#ValidationException` declares `message`, `reason`
//! (`ValidationExceptionReason`) and `fieldList` (a list of `ValidationExceptionField`,
//! each carrying a required `name` and a required `message`) —
//! `smithy_query(query="shape",shape="ValidationException")` reports all three — so every
//! input-validation refusal this service states carries the reason naming the failure's
//! class, one `fieldList` entry per offending member naming that member and restating its
//! constraint sentence, and a `message` that states those sentences inside this API's own
//! "invalid request parameter" envelope. A refusal a HANDLER raises already carries all
//! three (`crate::ops::create_collaboration`, and every other operation that words a rule
//! of its own); this module is the same body for the refusals the request BOUNDARY raises.
//!
//! # Why it has to be applied here
//!
//! A value outside a modelled constraint never reaches a handler: the framework's own walk
//! refuses it and renders that refusal through its pre-dispatch envelope, which carries an
//! error code and ONE message and has no member for anything else
//! (`vendor/smithy-server-runtime/src/pre_dispatch.rs`), and `Service::override_refusal`
//! can replace only those two. A client branching on `reason`, or pointing a form field at
//! `fieldList[].name`, is then handed nothing at all, and the message reads in the generic
//! aggregate form rather than this API's.
//!
//! The seam that CAN answer in a modelled shape is an operation wrapper handed back from
//! `Service::override_operation`: it sees the request before the framework's walk renders
//! anything, so [`InModelledEnvelope`] collects the refusal itself — through
//! `service_common::validation::refusing_violations`, which is the framework's OWN
//! deserializer and constraint walk, so it cannot find a different set of violations from
//! the walk that follows it — and serializes the model's `ValidationException` through this
//! service's own protocol. Nothing else is re-implemented: a request this wrapper does not
//! refuse is handed to the generated `ErasedOperation::run`, which owns deserialize ->
//! validate -> handle -> serialize, telemetry and every modelled error.
//!
//! The CLAUSE each sentence is built from is the framework's own
//! (`aws_smithy_schema_server::constraints::Violation::message`), shared with every other
//! emulated service: what belongs to this service is the envelope those clauses are stated
//! in and the two structured members beside it. One part of the clause is this API's own
//! too — a `@pattern` is quoted as the expression a value has to satisfy, without the
//! `^`/`$` pair a model writes to demand a whole-value match ([`as_stated`], over
//! `service_common::validation::unanchored`, the tree's one home for that rendering). The
//! CHECK still runs the model's pattern as written; only the text advertised back drops the
//! pair.

use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, OperationRoutingTable, Refusal,
    Refused, ServerHttpProtocol, Service, Violation, ViolationKind,
};

use crate::ops::types::{
    ValidationException, ValidationExceptionField, SCHEMA_VALIDATION_EXCEPTION,
};

/// The wire error code (`__type` / `x-amzn-errortype`) of this service's input-validation
/// refusal: the shape the model lists as the common error of every operation
/// (`smithy_query(query="service_info")` reports `ValidationException` as this service's
/// one common error), and the same name a handler-returned one carries.
pub(crate) const VALIDATION_EXCEPTION_CODE: &str = "ValidationException";

/// The status that shape's own `@httpError` declares.
pub(crate) const VALIDATION_EXCEPTION_STATUS: u16 = 400;

/// The fixed opening of the message this API states a bad request parameter with. The
/// clause(s) that follow it name the member, the value it held and the constraint it broke;
/// the sentence then closes with [`SENTENCE_CLOSE`].
const INVALID_PARAMETER_OPENING: &str = "The following request parameter is invalid: ";

/// How two clauses of one message are joined — the separator the shared clause renderer
/// already joins an aggregate with, so a refusal naming two members reads as one sentence.
const CLAUSE_SEPARATOR: &str = "; ";

/// How the sentence closes.
const SENTENCE_CLOSE: &str = ".";

/// The path segment the constraint walk steps from a collection into its element with
/// (`aws_smithy_schema_server::constraints::path`, whose `element`/`entry` both end in it).
const COLLECTION_STEP: &str = "member";

/// The input parameter a `fieldList` entry NAMES: the LEAF member of `path`, which is the
/// member the constraint is declared on.
///
/// The constraint walk spells a violation's position as the dotted trail of member names
/// from the operation input inwards, with a collection step adding the element's position
/// (or a map entry's key) and then [`COLLECTION_STEP`]. A `fieldList` entry names the input
/// PARAMETER rather than the position, so those trailing collection steps are dropped: a
/// value inside a list belongs to the member that holds the list.
fn field_name(path: &str) -> &str {
    let mut segments = path.split('.').rev().peekable();
    while let Some(segment) = segments.peek() {
        // A collection step, and the position or key that precedes it, name no member.
        if *segment == COLLECTION_STEP {
            segments.next();
            segments.next();
            continue;
        }
        break;
    }
    segments.next().unwrap_or(path)
}

/// `violation` as this service STATES it: the same member, value and failed rule, with a
/// `@pattern` quoted the way this API advertises one — the expression alone, without the
/// `^`/`$` pair the model writes around it to demand a whole-value match.
///
/// The drop is `service_common::validation::unanchored`'s, called rather than restated, so
/// this service cannot read the anchors differently from the services that state the same
/// rendering. Every other violation class is stated exactly as the walk reported it.
fn as_stated(violation: &Violation) -> Violation {
    match &violation.kind {
        ViolationKind::Pattern(pattern) => Violation {
            kind: ViolationKind::Pattern(service_common::validation::unanchored(pattern)),
            ..violation.clone()
        },
        // `ViolationKind` is `#[non_exhaustive]`: a class this service renders no differently
        // keeps the shared clause.
        _ => violation.clone(),
    }
}

/// The clause each of `violations` is stated with, in the order the walk found them.
fn stated_clauses(violations: &[Violation]) -> Vec<String> {
    violations
        .iter()
        .map(|violation| as_stated(violation).message())
        .collect()
}

/// The sentence this service states for `clauses`: the fixed opening, the clauses, and the
/// close. `None` when there is nothing to state.
fn invalid_parameter_message(clauses: &[String]) -> Option<String> {
    if clauses.is_empty() {
        return None;
    }
    Some(format!(
        "{INVALID_PARAMETER_OPENING}{}{SENTENCE_CLOSE}",
        clauses.join(CLAUSE_SEPARATOR)
    ))
}

/// The `ValidationException` this service answers `violations` with, or `None` when there
/// is nothing to refuse.
///
/// `reason` is `FIELD_VALIDATION_FAILED`: every violation here is a member of the request
/// that failed its declared rule, which is the one class of the model's four
/// (`ValidationExceptionReason`: FIELD_VALIDATION_FAILED | INVALID_CONFIGURATION |
/// INVALID_QUERY | IAM_SYNCHRONIZATION_DELAY) that names an input field — the other three
/// are raised by handlers that know the configuration, the query or the role they are about.
/// `fieldList` carries one entry per violation, in the order the walk found them, each
/// naming the input parameter ([`field_name`]) and restating that violation's own clause;
/// two violations that would state the identical entry state it once.
pub(crate) fn constraint_validation_exception(
    violations: &[Violation],
) -> Option<ValidationException> {
    let clauses = stated_clauses(violations);
    let message = invalid_parameter_message(&clauses)?;
    let mut field_list: Vec<ValidationExceptionField> = Vec::new();
    for (violation, clause) in violations.iter().zip(clauses) {
        let entry = ValidationExceptionField {
            name: field_name(&violation.path).to_string(),
            message: clause,
        };
        if !field_list
            .iter()
            .any(|held| held.name == entry.name && held.message == entry.message)
        {
            field_list.push(entry);
        }
    }
    Some(ValidationException {
        message: Some(message),
        reason: Some(crate::state::VALIDATION_REASON_FIELD_VALIDATION_FAILED.to_string()),
        field_list: Some(field_list),
    })
}

/// How this service states a refusal the FRAMEWORK still renders, or `None` to keep the
/// framework's own wording.
///
/// [`InModelledEnvelope`] answers an input-constraint refusal in the modelled shape before
/// this seam is reached, so what is left here is the refusal that reaches the framework's
/// walk anyway. Wording it from the same violations keeps the two paths from disagreeing;
/// the seam carries only a code and a message, so `reason` and `fieldList` cannot travel
/// with it. An authentication refusal keeps the framework's wording: it is not an
/// input-constraint failure, and it names no member.
pub(crate) fn refused_constraint(refusal: &Refusal) -> Option<Refused> {
    let Refusal::Invalid(violations) = refusal else {
        return None;
    };
    let clauses = stated_clauses(violations);
    Some(Refused {
        code: VALIDATION_EXCEPTION_CODE.to_string(),
        message: invalid_parameter_message(&clauses)?,
    })
}

/// One modelled operation, served with the refusals it owes stated in this service's own
/// `ValidationException`.
///
/// The cost is DELIBERATE: a request that IS refused is read twice, once here and once by
/// the walk, because the framework hands no already-built input to an operation. Both reads
/// are the framework's own, over bytes its body limits already bound.
pub struct InModelledEnvelope<O> {
    operation: O,
}

impl<O> InModelledEnvelope<O> {
    /// Wrap one operation, already constructed from the shared engine.
    pub fn new(operation: O) -> Self {
        Self { operation }
    }
}

impl<O> ErasedOperation for InModelledEnvelope<O>
where
    O: Operation + ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The protocol is read, used and dropped before the await below: it is reached
            // through `&dyn ErasedServiceDefinition`, which is not `Sync`, and this future
            // is.
            {
                let protocol = served_protocol(svc);
                let violations =
                    service_common::validation::refusing_violations::<O>(protocol, req);
                if let Some(refusal) = validation_exception(protocol, &violations) {
                    return refusal;
                }
            }
            self.operation.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not change
    /// which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

/// The protocol the framework's own dispatch sequence reads this service's requests with:
/// the author's `Service::override_protocol` where it states one — this service states none
/// — else the model-derived codec. The SAME codec, so a value this wrapper reads is the
/// value the walk behind it reads.
fn served_protocol(svc: &dyn Service) -> &dyn ServerHttpProtocol {
    svc.override_protocol()
        .unwrap_or_else(|| svc.definition().protocol())
}

/// This service's answer to `violations`: the modelled `ValidationException` at the status
/// its shape declares, serialized through the model's own schema — so the body carries the
/// modelled members, the `__type` discriminator and the `x-amzn-errortype` header restJson1
/// resolves an error SHAPE from, exactly as a handler-returned one does.
///
/// `None` when there is nothing to refuse, and when the error could not be serialized at
/// all — which leaves the framework's walk to refuse the request in its own envelope rather
/// than answering a 400 that drops the diagnosis.
fn validation_exception(
    protocol: &dyn ServerHttpProtocol,
    violations: &[Violation],
) -> Option<RtResponse> {
    let refused = constraint_validation_exception(violations)?;
    protocol
        .serialize_error(
            &refused,
            &SCHEMA_VALIDATION_EXCEPTION,
            VALIDATION_EXCEPTION_CODE,
            VALIDATION_EXCEPTION_STATUS,
        )
        .ok()
}

/// Wire one `crate::ops::<module>::<Operation>` per line into `table`, each wrapped in
/// [`InModelledEnvelope`] and keyed by its operation shape name — the routing key
/// `ServerHttpProtocol::routing_key` resolves and the generated table is keyed by.
macro_rules! wrap_operations {
    ($table:expr, $engine:expr, $($module:ident :: $operation:ident),+ $(,)?) => {
        $(
            $table.add_operation(
                stringify!($operation),
                ::std::boxed::Box::new(InModelledEnvelope::new(
                    crate::ops::$module::$operation::new(::std::sync::Arc::clone(&$engine)),
                )) as ::std::boxed::Box<dyn ErasedOperation>,
            );
        )+
    };
}

/// Every operation of this service, each served behind [`InModelledEnvelope`] and built
/// from the SAME shared engine the generated table's copy is built from, so a wrapped
/// operation reads and writes the one store.
///
/// Every operation, not only the ones a recording exercised: the refusal a modelled
/// constraint owes is the same refusal whichever operation declared the member, and
/// `ValidationException` is this service's common error, declared on all of them.
pub fn in_modelled_envelope<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
) -> OperationRoutingTable {
    let mut table = OperationRoutingTable::new();
    wrap_operations!(
        table,
        engine,
        batch_get_collaboration_analysis_template::BatchGetCollaborationAnalysisTemplate,
        batch_get_schema::BatchGetSchema,
        batch_get_schema_analysis_rule::BatchGetSchemaAnalysisRule,
        create_analysis_template::CreateAnalysisTemplate,
        create_collaboration::CreateCollaboration,
        create_collaboration_change_request::CreateCollaborationChangeRequest,
        create_configured_audience_model_association::CreateConfiguredAudienceModelAssociation,
        create_configured_table::CreateConfiguredTable,
        create_configured_table_analysis_rule::CreateConfiguredTableAnalysisRule,
        create_configured_table_association::CreateConfiguredTableAssociation,
        create_configured_table_association_analysis_rule::CreateConfiguredTableAssociationAnalysisRule,
        create_id_mapping_table::CreateIdMappingTable,
        create_id_namespace_association::CreateIdNamespaceAssociation,
        create_intermediate_table::CreateIntermediateTable,
        create_intermediate_table_analysis_rule::CreateIntermediateTableAnalysisRule,
        create_membership::CreateMembership,
        create_privacy_budget_template::CreatePrivacyBudgetTemplate,
        delete_analysis_template::DeleteAnalysisTemplate,
        delete_collaboration::DeleteCollaboration,
        delete_configured_audience_model_association::DeleteConfiguredAudienceModelAssociation,
        delete_configured_table::DeleteConfiguredTable,
        delete_configured_table_analysis_rule::DeleteConfiguredTableAnalysisRule,
        delete_configured_table_association::DeleteConfiguredTableAssociation,
        delete_configured_table_association_analysis_rule::DeleteConfiguredTableAssociationAnalysisRule,
        delete_id_mapping_table::DeleteIdMappingTable,
        delete_id_namespace_association::DeleteIdNamespaceAssociation,
        delete_intermediate_table::DeleteIntermediateTable,
        delete_intermediate_table_analysis_rule::DeleteIntermediateTableAnalysisRule,
        delete_member::DeleteMember,
        delete_membership::DeleteMembership,
        delete_privacy_budget_template::DeletePrivacyBudgetTemplate,
        disallow_intermediate_table::DisallowIntermediateTable,
        get_analysis_log_export::GetAnalysisLogExport,
        get_analysis_template::GetAnalysisTemplate,
        get_collaboration::GetCollaboration,
        get_collaboration_analysis_template::GetCollaborationAnalysisTemplate,
        get_collaboration_change_request::GetCollaborationChangeRequest,
        get_collaboration_configured_audience_model_association::GetCollaborationConfiguredAudienceModelAssociation,
        get_collaboration_id_namespace_association::GetCollaborationIdNamespaceAssociation,
        get_collaboration_privacy_budget_template::GetCollaborationPrivacyBudgetTemplate,
        get_configured_audience_model_association::GetConfiguredAudienceModelAssociation,
        get_configured_table::GetConfiguredTable,
        get_configured_table_analysis_rule::GetConfiguredTableAnalysisRule,
        get_configured_table_association::GetConfiguredTableAssociation,
        get_configured_table_association_analysis_rule::GetConfiguredTableAssociationAnalysisRule,
        get_id_mapping_table::GetIdMappingTable,
        get_id_namespace_association::GetIdNamespaceAssociation,
        get_intermediate_table::GetIntermediateTable,
        get_intermediate_table_analysis_rule::GetIntermediateTableAnalysisRule,
        get_membership::GetMembership,
        get_privacy_budget_template::GetPrivacyBudgetTemplate,
        get_protected_job::GetProtectedJob,
        get_protected_query::GetProtectedQuery,
        get_schema::GetSchema,
        get_schema_analysis_rule::GetSchemaAnalysisRule,
        list_analysis_log_exports::ListAnalysisLogExports,
        list_analysis_templates::ListAnalysisTemplates,
        list_collaboration_analysis_templates::ListCollaborationAnalysisTemplates,
        list_collaboration_change_requests::ListCollaborationChangeRequests,
        list_collaboration_configured_audience_model_associations::ListCollaborationConfiguredAudienceModelAssociations,
        list_collaboration_id_namespace_associations::ListCollaborationIdNamespaceAssociations,
        list_collaboration_privacy_budget_templates::ListCollaborationPrivacyBudgetTemplates,
        list_collaboration_privacy_budgets::ListCollaborationPrivacyBudgets,
        list_collaborations::ListCollaborations,
        list_configured_audience_model_associations::ListConfiguredAudienceModelAssociations,
        list_configured_table_associations::ListConfiguredTableAssociations,
        list_configured_tables::ListConfiguredTables,
        list_id_mapping_tables::ListIdMappingTables,
        list_id_namespace_associations::ListIdNamespaceAssociations,
        list_intermediate_table_versions::ListIntermediateTableVersions,
        list_intermediate_tables::ListIntermediateTables,
        list_members::ListMembers,
        list_memberships::ListMemberships,
        list_privacy_budget_templates::ListPrivacyBudgetTemplates,
        list_privacy_budgets::ListPrivacyBudgets,
        list_protected_jobs::ListProtectedJobs,
        list_protected_queries::ListProtectedQueries,
        list_schemas::ListSchemas,
        list_tags_for_resource::ListTagsForResource,
        populate_id_mapping_table::PopulateIdMappingTable,
        populate_intermediate_table::PopulateIntermediateTable,
        preview_privacy_impact::PreviewPrivacyImpact,
        start_analysis_log_export::StartAnalysisLogExport,
        start_protected_job::StartProtectedJob,
        start_protected_query::StartProtectedQuery,
        tag_resource::TagResource,
        untag_resource::UntagResource,
        update_analysis_template::UpdateAnalysisTemplate,
        update_collaboration::UpdateCollaboration,
        update_collaboration_change_request::UpdateCollaborationChangeRequest,
        update_configured_audience_model_association::UpdateConfiguredAudienceModelAssociation,
        update_configured_table::UpdateConfiguredTable,
        update_configured_table_analysis_rule::UpdateConfiguredTableAnalysisRule,
        update_configured_table_association::UpdateConfiguredTableAssociation,
        update_configured_table_association_analysis_rule::UpdateConfiguredTableAssociationAnalysisRule,
        update_id_mapping_table::UpdateIdMappingTable,
        update_id_namespace_association::UpdateIdNamespaceAssociation,
        update_intermediate_table::UpdateIntermediateTable,
        update_intermediate_table_analysis_rule::UpdateIntermediateTableAnalysisRule,
        update_membership::UpdateMembership,
        update_privacy_budget_template::UpdatePrivacyBudgetTemplate,
        update_protected_job::UpdateProtectedJob,
        update_protected_query::UpdateProtectedQuery,
    );
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One violation of `kind` at `path`, for a value the request carried.
    fn broke(path: &str, kind: ViolationKind) -> Violation {
        Violation {
            path: path.to_owned(),
            kind,
            value: Some("3".to_owned()),
            sensitive: false,
        }
    }

    /// RULE: a `fieldList` entry names the input PARAMETER the constraint is declared on —
    /// the leaf member of the violation's path, with no collection position or step. The
    /// rows span the positions this model's constrained members sit at: a top-level member,
    /// a member of a nested structure, a member reached through a union, a list member whose
    /// own bound failed, an element of such a list, a member of an element, and a map entry.
    #[test]
    fn a_field_list_entry_names_the_leaf_member() {
        let rows: [(&str, &str); 7] = [
            ("membershipIdentifier", "membershipIdentifier"),
            ("jobParameters.analysisTemplateArn", "analysisTemplateArn"),
            ("computeConfiguration.worker.number", "number"),
            ("allowedColumns", "allowedColumns"),
            ("allowedColumns.2.member", "allowedColumns"),
            ("members.1.member.accountId", "accountId"),
            ("tags.team.member", "tags"),
        ];
        for (path, expected) in rows {
            let named = field_name(path);
            assert_eq!(
                named, expected,
                "case {path:?}: expected the entry to name {expected:?}, got {named:?}"
            );
        }
    }

    /// RULE: the body carries all three modelled members — the sentence inside this API's
    /// opening, the reason naming the failure's class, and one entry per offending member.
    #[test]
    fn a_refusal_body_carries_the_message_reason_and_field_list() {
        let refused = constraint_validation_exception(&[broke(
            "computeConfiguration.worker.number",
            ViolationKind::MinValue("4".to_owned()),
        )])
        .expect("one violation is a refusal");
        assert_eq!(
            refused.message.as_deref(),
            Some(
                "The following request parameter is invalid: Value '3' at \
                 'computeConfiguration.worker.number' failed to satisfy constraint: Member \
                 must have value greater than or equal to 4."
            ),
            "the sentence must open with this API's fixed text and close with a period, got {:?}",
            refused.message
        );
        assert_eq!(
            refused.reason.as_deref(),
            Some("FIELD_VALIDATION_FAILED"),
            "a member-constraint failure is a field validation failure, got {:?}",
            refused.reason
        );
        let reported: Vec<(&str, &str)> = refused
            .field_list
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|entry| (entry.name.as_str(), entry.message.as_str()))
            .collect();
        assert_eq!(
            reported,
            vec![(
                "number",
                "Value '3' at 'computeConfiguration.worker.number' failed to satisfy \
                 constraint: Member must have value greater than or equal to 4"
            )],
            "expected one entry naming the member and restating its clause, got {reported:?}"
        );
    }

    /// RULE: every offending member gets its own entry, and the sentence states every
    /// clause; an entry repeated identically is stated once.
    #[test]
    fn every_offending_member_is_reported() {
        let refused = constraint_validation_exception(&[
            broke("maxResults", ViolationKind::MinValue("1".to_owned())),
            broke("membershipIdentifier", ViolationKind::MinLength(36)),
            broke("maxResults", ViolationKind::MinValue("1".to_owned())),
        ])
        .expect("three violations are a refusal");
        let names: Vec<&str> = refused
            .field_list
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["maxResults", "membershipIdentifier"],
            "expected one entry per distinct offending member, got {names:?}"
        );
        let message = refused.message.unwrap_or_default();
        assert_eq!(
            message,
            "The following request parameter is invalid: Value '3' at 'maxResults' failed to \
             satisfy constraint: Member must have value greater than or equal to 1; Value '3' \
             at 'membershipIdentifier' failed to satisfy constraint: Member must have length \
             greater than or equal to 36; Value '3' at 'maxResults' failed to satisfy \
             constraint: Member must have value greater than or equal to 1.",
            "expected every clause in the one sentence, got {message:?}"
        );
    }

    /// RULE: a `@pattern` is advertised as the expression a value has to satisfy, without
    /// the `^`/`$` pair the model writes around it. The rows span what the rendering
    /// generalises over: an expression wrapped in both anchors, one anchored at one end
    /// only, and one carrying no anchor at all.
    #[test]
    fn a_pattern_is_quoted_without_the_whole_value_anchors() {
        let rows: [(&str, &str); 3] = [
            // `AnalysisTemplateArn`'s pattern, as `smithy_query(query="shape",
            // shape="ProtectedJobParameters")` reports it.
            (
                r"^arn:aws[-a-z]*:cleanrooms:[\w]{2}-[\w]{4,9}-[\d]:[\d]{12}:membership/[\d\w-]+/analysistemplate/[\d\w-]+$",
                r"arn:aws[-a-z]*:cleanrooms:[\w]{2}-[\w]{4,9}-[\d]:[\d]{12}:membership/[\d\w-]+/analysistemplate/[\d\w-]+",
            ),
            ("^[0-9a-f]{8}", "^[0-9a-f]{8}"),
            (r"[\d]{12}", r"[\d]{12}"),
        ];
        for (declared, expected) in rows {
            let stated = as_stated(&broke("member", ViolationKind::Pattern(declared.to_owned())));
            let expected_clause = format!(
                "Value '3' at 'member' failed to satisfy constraint: Member must satisfy \
                 regular expression pattern: {expected}"
            );
            assert_eq!(
                stated.message(),
                expected_clause,
                "case {declared:?}: expected {expected_clause:?}, got {:?}",
                stated.message()
            );
        }
    }

    /// A request that broke no rule is no refusal.
    #[test]
    fn no_violation_is_no_refusal() {
        assert!(
            constraint_validation_exception(&[]).is_none(),
            "no violation must state no refusal"
        );
        assert_eq!(
            refused_constraint(&Refusal::Unauthenticated),
            None,
            "an authentication refusal is not this service's to word"
        );
    }
}
