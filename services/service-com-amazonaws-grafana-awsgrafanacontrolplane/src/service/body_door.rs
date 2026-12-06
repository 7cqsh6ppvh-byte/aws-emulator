// SPDX-License-Identifier: CC0-1.0

//! The layer ahead of this service's handlers that validates a request's JSON BODY, and
//! how a refusal of a value the request carried somewhere ELSE is worded instead.
//!
//! # The rule
//!
//! Amazon Managed Grafana fronts its control plane with a request validator that checks the
//! request BODY against the operation's schema and refuses a body that fails it with the
//! unmodelled code [`BAD_REQUEST_EXCEPTION`] and the fixed sentence
//! [`INVALID_REQUEST_BODY`] — the sentence names the body because the body is what it read.
//! A value the request carries OUTSIDE its body — an `@httpLabel` path segment, an
//! `@httpQuery` parameter, an `@httpHeader` — is not part of what that validator read, so
//! its refusal stays the service's own: the modelled `ValidationException`, carrying the
//! member's own constraint, with this service's sentence for a `@pattern`
//! ([`pattern_refusal`]).
//!
//! Both codes belong to the ENDPOINT rather than to the operation a request addressed: a
//! request is refused by the layer that READ the value, ahead of the code that owns one
//! operation's errors, and a Smithy operation's own `errors` list is not an exhaustive
//! statement of what its endpoint answers. [`BAD_REQUEST_EXCEPTION`] is declared nowhere in
//! this model at all, and [`VALIDATION_EXCEPTION`] is declared by all but two of its
//! operations — see that constant for which two, and why they are refused with it too. What
//! IS a fact about the addressed operation is which half a refused value belongs to, which
//! is the next section.
//!
//! # Why the OPERATION decides, and not the member name
//!
//! Where a value travelled is a fact about the operation that was addressed, not about the
//! member's name: one name can be a body member on one operation and a URI label on
//! another. `CreateWorkspaceApiKey$keyName` is a body member of `POST
//! /workspaces/{workspaceId}/apikeys`, while `DeleteWorkspaceApiKey$keyName` is the
//! `@httpLabel` of `DELETE /workspaces/{workspaceId}/apikeys/{keyName}`, whose request
//! carries no body at all — and `AssociateLicense$grafanaToken` travels in a header.
//! `Service::override_refusal` is handed the violations ALONE — no operation, no request —
//! so it cannot place them, and any list of member names written beside it answers one of
//! the two operations wrongly.
//!
//! None of that placement is this service's to implement: [`::service_common::front_door`]
//! is the fleet's one home for this rule, and the door it hands back reads each violated
//! member's HTTP binding off the input schema of the operation it wraps, so the MODEL
//! decides which half a violation belongs to, per operation. This module holds only the
//! per-service halves — the two wordings this service states, and the table of operations
//! served behind the door.

use ::service_common::front_door::{FrontDoor, BAD_REQUEST_EXCEPTION, INVALID_REQUEST_BODY};
use ::service_common::validation::SubmittedEcho;
use ::smithy_server_runtime::{
    ErasedOperation, Operation, OperationRoutingTable, Refused, Violation, ViolationKind,
};
use ::std::sync::Arc;

/// The error code this service's own refusal of a value carries (HTTP 400): the
/// `ValidationException` shape its MODEL declares, which is this endpoint's answer whichever
/// operation the refused request addressed.
///
/// The code is the SERVICE's and is not read off the addressed operation's own `errors`
/// list, which in this model is not an exhaustive statement of what that operation answers:
/// two of its twenty-five operations list no `ValidationException`
/// (`smithy_query(query="digest")`) — `DescribeWorkspaceConfiguration`, whose only declared
/// client error is `ResourceNotFoundException`, and `ListWorkspaces`, which lists no client
/// error at all while binding a `maxResults` the model bounds by a `@range` and a `nextToken`
/// it has to refuse when it issued none. `ListWorkspaces` answers that refusal from the
/// modelled shape too, which is what the widening recorded on its error channel
/// (`crate::ops::list_workspaces`) is for; a value refused outside the body is the same
/// refusal, so it carries this code on those two operations as well, and no wording here is
/// keyed to which operation was addressed.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// How this service's request validator words a BODY it refused: the unmodelled code and
/// the one fixed sentence, which name neither the member nor the value.
///
/// `None` — leaving the request whole to the service behind the door, which refuses it in
/// the modelled `ValidationException` naming each member — when any member the request
/// should have carried was ABSENT. That is not the class this validator has been recorded
/// answering for: its refusal is of a value that was PRESENT and outside a bound the model
/// declares. A body that breaks a class from each side is declined whole, so no refusal is
/// half in one voice and half in the other.
fn body_refusal(refused: &[(Violation, SubmittedEcho)]) -> Option<Refused> {
    let absent = refused
        .iter()
        .any(|(violation, _)| matches!(violation.kind, ViolationKind::MissingRequiredMember));
    (!absent).then(|| Refused {
        code: BAD_REQUEST_EXCEPTION.to_string(),
        message: INVALID_REQUEST_BODY.to_string(),
    })
}

/// How this service words the refusal of a value the request carried OUTSIDE its body whose
/// value is outside the `@pattern` the model declares for it: `The <member> should satisfy
/// the pattern <pattern>.`
///
/// Recorded behaviour: Amazon Managed Grafana states a pattern violation from the member's
/// OWN constraint — it names the member and the pattern the model carries and does NOT echo
/// the rejected value, where the framework's multi-service default quotes the value back.
/// The code and the status stay the modelled `ValidationException` / 400, which is what this
/// service raises for a value it read outside the request body.
fn pattern_refusal(member: &str, pattern: &str) -> Refused {
    Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: format!("The {member} should satisfy the pattern {pattern}."),
    }
}

/// How this service words a refusal of a value the request carried outside its body.
///
/// Only a `@pattern` violation is worded here: that is the constraint this service has been
/// recorded stating in its own form. Every other bound on such a value — a `@length`, a
/// `@range`, an enumerated value set, an absent member — keeps the framework's clause, which
/// names the member and the requirement it broke, under the modelled `ValidationException`
/// the service raises for it. The nested path of an element of a query list
/// (`tagKeys.1.member`) is stated as the walk spells it, which is where AWS reports it.
fn uri_refusal(refused: &[(Violation, SubmittedEcho)]) -> Option<Refused> {
    refused.iter().find_map(|(violation, _)| match &violation.kind {
        ViolationKind::Pattern(pattern) => Some(pattern_refusal(&violation.path, pattern)),
        _ => None,
    })
}

/// Serve `operation` behind this service's front door, under its own modelled name — the
/// routing key the protocol resolves and the generated table is keyed by, read off the
/// operation rather than spelled again here.
fn serve<O: Operation + ErasedOperation + 'static>(
    table: &mut OperationRoutingTable,
    operation: O,
) {
    table.add_operation(
        O::NAME,
        Box::new(FrontDoor::worded(operation, body_refusal).wording_uri(uri_refusal))
            as Box<dyn ErasedOperation>,
    );
}

/// Every modelled operation of this service, each served behind the shared front door and
/// keyed by its own modelled name, so the rule is applied by ONE code path rather than per
/// operation.
///
/// An operation that binds nothing to its body — a read or a delete whose only members are
/// path labels — simply never has a body violation to find, which the door reads off that
/// operation's input schema, so it is served here too and nothing has to decide which
/// operations to list. The one operation whose handler is still scaffolded is served here
/// for the same reason: a request it refuses before reaching a handler is refused by the
/// same rule as every other.
pub(super) fn table<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) -> OperationRoutingTable {
    let mut table = OperationRoutingTable::new();
    serve(
        &mut table,
        crate::ops::associate_license::AssociateLicense::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::create_workspace::CreateWorkspace::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::create_workspace_api_key::CreateWorkspaceApiKey::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::create_workspace_service_account::CreateWorkspaceServiceAccount::new(
            Arc::clone(engine),
        ),
    );
    serve(
        &mut table,
        crate::ops::create_workspace_service_account_token::CreateWorkspaceServiceAccountToken::new(
            Arc::clone(engine),
        ),
    );
    serve(
        &mut table,
        crate::ops::delete_workspace::DeleteWorkspace::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::delete_workspace_api_key::DeleteWorkspaceApiKey::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::delete_workspace_service_account::DeleteWorkspaceServiceAccount::new(
            Arc::clone(engine),
        ),
    );
    serve(
        &mut table,
        crate::ops::delete_workspace_service_account_token::DeleteWorkspaceServiceAccountToken::new(
            Arc::clone(engine),
        ),
    );
    serve(
        &mut table,
        crate::ops::describe_workspace::DescribeWorkspace::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::describe_workspace_authentication::DescribeWorkspaceAuthentication::new(
            Arc::clone(engine),
        ),
    );
    serve(
        &mut table,
        crate::ops::describe_workspace_configuration::DescribeWorkspaceConfiguration::new(
            Arc::clone(engine),
        ),
    );
    serve(
        &mut table,
        crate::ops::disassociate_license::DisassociateLicense::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::list_permissions::ListPermissions::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::list_tags_for_resource::ListTagsForResource::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::list_versions::ListVersions::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::list_workspace_service_account_tokens::ListWorkspaceServiceAccountTokens::new(
            Arc::clone(engine),
        ),
    );
    serve(
        &mut table,
        crate::ops::list_workspace_service_accounts::ListWorkspaceServiceAccounts::new(Arc::clone(
            engine,
        )),
    );
    serve(
        &mut table,
        crate::ops::list_workspaces::ListWorkspaces::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::tag_resource::TagResource::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::untag_resource::UntagResource::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::update_permissions::UpdatePermissions::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::update_workspace::UpdateWorkspace::new(Arc::clone(engine)),
    );
    serve(
        &mut table,
        crate::ops::update_workspace_authentication::UpdateWorkspaceAuthentication::new(
            Arc::clone(engine),
        ),
    );
    serve(
        &mut table,
        crate::ops::update_workspace_configuration::UpdateWorkspaceConfiguration::new(Arc::clone(
            engine,
        )),
    );
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The violations one request broke, as the door hands them to a wording.
    type Refused = Vec<(Violation, SubmittedEcho)>;

    /// One row of the body table: the case, what the body broke, and whether the request
    /// validator words that refusal.
    type BodyRow = (&'static str, Refused, bool);

    /// One row of the outside-the-body table: the case, what the request broke, and the
    /// message this service states for it, if it states one of its own.
    type UriRow = (&'static str, Refused, Option<String>);

    /// One violation of `kind` at `path`, as the walk hands it over with the value the
    /// caller sent.
    fn violation(path: &str, kind: ViolationKind) -> (Violation, SubmittedEcho) {
        (
            Violation {
                path: path.to_string(),
                kind,
                value: Some("submitted".to_string()),
                sensitive: false,
            },
            SubmittedEcho::Rendered("submitted".to_string()),
        )
    }

    /// RULE: a body carrying a value outside a bound the model declares is refused by the
    /// request validator, and a body MISSING a member is left to the service, which states
    /// each absent member itself.
    ///
    /// The rows span the constraint classes a body member of this model can break — a
    /// `@length` on either side, a `@range` on either side, a `@pattern`, an enumerated
    /// value set — plus absence alone and absence alongside a class the validator does
    /// answer for.
    #[test]
    fn the_request_validator_answers_for_a_value_it_was_sent() {
        // (case, the violations one body broke, whether the validator words the refusal)
        let rows: Vec<BodyRow> = vec![
            (
                "a name past its length maximum",
                vec![violation("keyName", ViolationKind::MaxLength(100))],
                true,
            ),
            (
                "an empty name, below its length minimum",
                vec![violation("name", ViolationKind::MinLength(1))],
                true,
            ),
            (
                "a lifetime past its range maximum",
                vec![violation(
                    "secondsToLive",
                    ViolationKind::MaxValue("2592000".to_string()),
                )],
                true,
            ),
            (
                "a lifetime below its range minimum",
                vec![violation(
                    "secondsToLive",
                    ViolationKind::MinValue("1".to_string()),
                )],
                true,
            ),
            (
                "a workspace name outside its pattern",
                vec![violation(
                    "workspaceName",
                    ViolationKind::Pattern("^[a-zA-Z0-9-._~]{1,255}$".to_string()),
                )],
                true,
            ),
            (
                "a value outside an enumerated type's value set",
                vec![violation(
                    "permissionType",
                    ViolationKind::EnumValue(vec!["CUSTOMER_MANAGED".to_string()]),
                )],
                true,
            ),
            (
                "two values outside their bounds at once",
                vec![
                    violation("keyName", ViolationKind::MaxLength(100)),
                    violation("secondsToLive", ViolationKind::MaxValue("2592000".to_string())),
                ],
                true,
            ),
            (
                "a required member the body leaves out",
                vec![violation("keyRole", ViolationKind::MissingRequiredMember)],
                false,
            ),
            (
                "an absent member beside a value outside its bound",
                vec![
                    violation("keyRole", ViolationKind::MissingRequiredMember),
                    violation("keyName", ViolationKind::MaxLength(100)),
                ],
                false,
            ),
        ];

        for (case, refused, answered) in rows {
            let actual = body_refusal(&refused);
            assert_eq!(
                actual.is_some(),
                answered,
                "case {case:?}: expected the request validator to word this refusal: \
                 {answered}, got {actual:?}"
            );
            if let Some(chosen) = actual {
                assert_eq!(
                    (chosen.code.as_str(), chosen.message.as_str()),
                    (BAD_REQUEST_EXCEPTION, INVALID_REQUEST_BODY),
                    "case {case:?}: expected the validator's own code and sentence"
                );
            }
        }
    }

    /// RULE: a value the request carried outside its body keeps the modelled
    /// `ValidationException`, worded from the member's own constraint — this service's own
    /// sentence for a `@pattern`, and the framework's clause for every other class.
    ///
    /// The rows span the URI bindings this service uses (a path label, a query parameter, an
    /// element of a query list) and the classes such a value can break.
    #[test]
    fn a_value_outside_the_body_is_refused_in_the_modelled_wording() {
        // (case, the violations one request broke, the message this service states)
        let pattern = "^g-[0-9a-f]{10}$";
        let rows: Vec<UriRow> = vec![
            (
                "a workspace id label outside its pattern",
                vec![violation(
                    "workspaceId",
                    ViolationKind::Pattern(pattern.to_string()),
                )],
                Some(format!("The workspaceId should satisfy the pattern {pattern}.")),
            ),
            (
                "a workspace id QUERY parameter outside the same pattern",
                vec![violation(
                    "workspaceId",
                    ViolationKind::Pattern(pattern.to_string()),
                )],
                Some(format!("The workspaceId should satisfy the pattern {pattern}.")),
            ),
            (
                "a key name label past its length maximum",
                vec![violation("keyName", ViolationKind::MaxLength(100))],
                None,
            ),
            (
                "a page size past its range maximum",
                vec![violation(
                    "maxResults",
                    ViolationKind::MaxValue("100".to_string()),
                )],
                None,
            ),
            (
                "a tag key in the query list past its length maximum",
                vec![violation("tagKeys.1.member", ViolationKind::MaxLength(128))],
                None,
            ),
            (
                "a header past its length maximum",
                vec![violation("grafanaToken", ViolationKind::MaxLength(36))],
                None,
            ),
            (
                "an enumerated label outside its value set",
                vec![violation(
                    "licenseType",
                    ViolationKind::EnumValue(vec!["ENTERPRISE".to_string()]),
                )],
                None,
            ),
        ];

        for (case, refused, expected) in rows {
            let actual = uri_refusal(&refused);
            assert_eq!(
                actual.as_ref().map(|chosen| chosen.message.clone()),
                expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
            if let Some(chosen) = actual {
                assert_eq!(
                    chosen.code, VALIDATION_EXCEPTION,
                    "case {case:?}: expected the modelled code, got {:?}",
                    chosen.code
                );
            }
        }
    }
}
