// SPDX-License-Identifier: CC0-1.0

//! Whether a resource-based policy lets a call reach the resource it REFERENCES.
//!
//! ## The rule this module implements
//!
//! A Clean Rooms ML job start names the resource the job runs — the configured audience model
//! an audience generation job generates an audience from, the trained model an inference job
//! runs predictions with. That reference is RESOLVED, and the policies on the resource it
//! names asked whether they allow the action, before anything is reported about the shape of
//! the request: a reference this endpoint resolves to no resource of its own has no
//! resource-based policy that could allow the call, so it is refused with the modelled
//! `AccessDeniedException` (HTTP 403) — the error that reports insufficient access — and never
//! with the `ValidationException` (HTTP 400) a member outside its modelled constraints
//! produces. The seam that answers such a refusal BEFORE the framework's constraint walk is
//! `crate::service`'s, because the walk has already chosen a status by the time a handler
//! could speak.
//!
//! Nothing is started by a refused call, so a later read reports no such job.
//!
//! ## What every refusal of the class shares
//!
//! The reason — that no policy on the referenced resource admits the action the call asks for
//! — is the same sentence whichever reference failed to resolve
//! ([`denied_by_no_resource_based_policy`]), and the action it names is spelled as a policy
//! spells it ([`iam_action`]). Both are held here, so two refusals of one class cannot be
//! worded differently; what differs is only what each reference states about itself.
//!
//! What a reference states about itself depends on where it came from. A reference the REQUEST
//! supplied for a collaboration-scoped resource is resolved inside one collaboration, and the
//! refusal names the resource's type, the ARN the request carried and the collaboration it was
//! looked for in ([`not_found_in_collaboration_message`]). A reference the request did NOT
//! carry — the association a trained model was trained through, which the model's own record
//! holds — can only be stated through the resource the request DID name
//! ([`association_not_found_message`]).

/// The sentence `stated` closed with WHY the call was not allowed: no resource-based policy on
/// the resource the call referenced admits `action`.
///
/// Every authorization refusal this service words ends in this clause, including the one for a
/// call that names no role to act as ([`super::role_authorization::role_arn_not_present_message`]).
#[must_use]
pub fn denied_by_no_resource_based_policy(stated: &str, action: &str) -> String {
    format!("{stated} because no resource-based policy allows the {action} action")
}

/// The IAM action `operation` asks for, spelled as a policy names it: this service's ARN
/// namespace — its SigV4 signing name, which is the same token — then the operation. The
/// qualification is the shared one (`service_common::iam_authorization::iam_action`), so this
/// service and every other that names an action in a refusal spell it the same way.
#[must_use]
pub fn iam_action(signing_name: &str, operation: &str) -> String {
    ::service_common::iam_authorization::iam_action(signing_name, operation)
}

/// The shape a configured audience model reference belongs to, as a refusal names it.
///
/// `StartAudienceGenerationJobRequest$configuredAudienceModelArn` targets
/// `ConfiguredAudienceModelArn`
/// (`smithy_query(query="operation",operation="StartAudienceGenerationJob")`), and the refusal
/// states the SHAPE the value was supplied for rather than the member it arrived at.
pub const CONFIGURED_AUDIENCE_MODEL_ARN_SHAPE: &str = "ConfiguredAudienceModelArn";

/// The sentence Clean Rooms ML words for an ARN that resolves to no resource this endpoint
/// serves: fixed text with the shape the reference belongs to and the value the request
/// carried, verbatim.
#[must_use]
pub fn invalid_arn_message(shape: &str, arn: &str) -> String {
    format!("Provided {shape}: {arn} is invalid. Please provide a valid arn.")
}

/// The sentence Clean Rooms ML words for a trained model whose configured model algorithm
/// association it cannot resolve: fixed text with the two kinds of resource
/// ([`super::KIND_CONFIGURED_MODEL_ALGORITHM_ASSOCIATION`], [`super::KIND_TRAINED_MODEL`]) and
/// the trained model ARN the request carried, verbatim.
///
/// This is the sentence for an association the request did NOT name — the one the model was
/// trained through, which the model's own record holds — so the only ARN the refusal can state
/// is the trained model's. An association the request DID name is stated by
/// [`not_found_in_collaboration_message`] instead.
#[must_use]
pub fn association_not_found_message(trained_model_arn: &str) -> String {
    format!(
        "{} not found for {} {trained_model_arn}.",
        super::KIND_CONFIGURED_MODEL_ALGORITHM_ASSOCIATION,
        super::KIND_TRAINED_MODEL
    )
}

/// The token a collaboration-scoped lookup names a configured model algorithm association by:
/// the resource TYPE in upper snake case, which is how Clean Rooms ML states the type of a
/// reference it resolved inside a collaboration and did not find.
///
/// It is the type of the reference supplied at
/// `StartTrainedModelInferenceJobRequest$configuredModelAlgorithmAssociationArn`, which targets
/// `ConfiguredModelAlgorithmAssociationArn`
/// (`smithy_query(query="operation",operation="StartTrainedModelInferenceJob")`) — a different
/// vocabulary from the display names a not-found refusal of an ADDRESSED resource uses
/// ([`super::KIND_CONFIGURED_MODEL_ALGORITHM_ASSOCIATION`]), which is why it is spelled here
/// rather than derived from one.
pub const TYPE_TOKEN_CONFIGURED_MODEL_ALGORITHM_ASSOCIATION: &str =
    "CONFIGURED_MODEL_ALGORITHM_ASSOCIATION";

/// The sentence Clean Rooms ML words for a reference the REQUEST supplied that names no
/// resource of its type inside the collaboration the lookup was scoped to: the type's own
/// token, the ARN the request carried, the collaboration the resource was looked for in, and
/// the remediation the caller is left with.
///
/// A collaboration-scoped resource is reachable only through the collaboration it was created
/// in, so the collaboration is part of WHY the lookup failed and the refusal states it; it is
/// read from the membership the call addresses ([`super::membership_collaboration`]), never
/// derived from the ARN the request carried.
#[must_use]
pub fn not_found_in_collaboration_message(
    type_token: &str,
    arn: &str,
    collaboration_identifier: &str,
) -> String {
    format!(
        "{type_token}: {arn} not found in the collaboration: {collaboration_identifier}. \
         Please ensure the arn is correct and that it exists in the collaboration."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resolving a configured audience model reference comes to whether the value names one of
    /// this service's configured audience models at all. The rows span every field of the form
    /// `ConfiguredAudienceModelArn`'s pattern declares — partition, service, region, account
    /// and the resource segment — on both sides of the decision.
    #[test]
    fn a_configured_audience_model_reference_resolves_only_from_that_form() {
        for (case, value, resolves) in [
            (
                "the canonical form",
                "arn:aws:cleanrooms-ml:us-west-2:000000000000:configured-audience-model/model-1",
                true,
            ),
            (
                "another partition, region and account",
                "arn:aws-us-gov:cleanrooms-ml:us-gov-west-1:210987654321:\
                 configured-audience-model/model-2",
                true,
            ),
            (
                "a resource id carrying the punctuation the pattern admits",
                "arn:aws:cleanrooms-ml:eu-west-1:000000000000:configured-audience-model/\
                 team_a/model.v2-final",
                true,
            ),
            (
                "another kind of this service's resource",
                "arn:aws:cleanrooms-ml:us-west-2:000000000000:audience-model/model-1",
                false,
            ),
            (
                "a training dataset of this service",
                "arn:aws:cleanrooms-ml:us-west-2:000000000000:training-dataset/dataset-1",
                false,
            ),
            (
                "another service's resource",
                "arn:aws:cleanrooms:us-west-2:000000000000:configured-audience-model/model-1",
                false,
            ),
            (
                "an account field that is not twelve digits",
                "arn:aws:cleanrooms-ml:us-west-2:12345:configured-audience-model/model-1",
                false,
            ),
            (
                "an empty region field",
                "arn:aws:cleanrooms-ml::000000000000:configured-audience-model/model-1",
                false,
            ),
            (
                "a partition that is not an AWS one",
                "arn:gcp:cleanrooms-ml:us-west-2:000000000000:configured-audience-model/model-1",
                false,
            ),
            (
                "an empty resource id",
                "arn:aws:cleanrooms-ml:us-west-2:000000000000:configured-audience-model/",
                false,
            ),
            (
                "a resource segment of the right kind with no id at all",
                "arn:aws:cleanrooms-ml:us-west-2:000000000000:configured-audience-model",
                false,
            ),
            ("no ARN at all", "configured-audience-model/model-1", false),
            ("the empty value", "", false),
        ] {
            let resolved = super::super::is_configured_audience_model_arn(value);
            assert_eq!(
                resolved, resolves,
                "case {case:?}: expected {resolves} for {value:?}, got {resolved}"
            );
        }
    }

    /// Each sentence is fixed text plus the values the request carried, character for
    /// character, closed by the one clause every refusal of the class ends in. The expected
    /// sentences are spelled out rather than built from the formatters under test, so a
    /// changed template fails here. The rows span the partition, region, account and resource
    /// segments an ARN varies along.
    #[test]
    fn a_refusal_states_the_reference_the_request_carried() {
        for (arn, expected) in [
            (
                "arn:aws:cleanrooms-ml:us-west-2:000000000000:configured-audience-model/absent",
                "Provided ConfiguredAudienceModelArn: \
                 arn:aws:cleanrooms-ml:us-west-2:000000000000:configured-audience-model/absent \
                 is invalid. Please provide a valid arn. because no resource-based policy \
                 allows the cleanrooms-ml:StartAudienceGenerationJob action",
            ),
            (
                "arn:aws-us-gov:cleanrooms-ml:eu-west-1:210987654321:audience-model/wrong.kind",
                "Provided ConfiguredAudienceModelArn: \
                 arn:aws-us-gov:cleanrooms-ml:eu-west-1:210987654321:audience-model/wrong.kind \
                 is invalid. Please provide a valid arn. because no resource-based policy \
                 allows the cleanrooms-ml:StartAudienceGenerationJob action",
            ),
        ] {
            let stated = denied_by_no_resource_based_policy(
                &invalid_arn_message(CONFIGURED_AUDIENCE_MODEL_ARN_SHAPE, arn),
                &iam_action(super::super::ARN_SERVICE, "StartAudienceGenerationJob"),
            );
            assert_eq!(
                stated, expected,
                "case {arn:?}: expected {expected:?}, got {stated:?}"
            );
        }

        for (arn, expected) in [
            (
                "arn:aws:cleanrooms-ml:us-west-2:000000000000:membership/\
                 3e6b1f90-7a2c-4d8e-b4a1-b5130da826ad/trained-model/model-1",
                "Configured Model Algorithm Association not found for Trained Model \
                 arn:aws:cleanrooms-ml:us-west-2:000000000000:membership/\
                 3e6b1f90-7a2c-4d8e-b4a1-b5130da826ad/trained-model/model-1. because no \
                 resource-based policy allows the cleanrooms-ml:StartTrainedModelInferenceJob \
                 action",
            ),
            (
                "arn:aws-cn:cleanrooms-ml:cn-north-1:210987654321:membership/\
                 00000000-0000-4000-8000-000000000001/trained-model/other.model",
                "Configured Model Algorithm Association not found for Trained Model \
                 arn:aws-cn:cleanrooms-ml:cn-north-1:210987654321:membership/\
                 00000000-0000-4000-8000-000000000001/trained-model/other.model. because no \
                 resource-based policy allows the cleanrooms-ml:StartTrainedModelInferenceJob \
                 action",
            ),
        ] {
            let stated = denied_by_no_resource_based_policy(
                &association_not_found_message(arn),
                &iam_action(super::super::ARN_SERVICE, "StartTrainedModelInferenceJob"),
            );
            assert_eq!(
                stated, expected,
                "case {arn:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// A reference the REQUEST supplied for a collaboration-scoped resource is stated with the
    /// resource type's own token, the ARN the request carried and the collaboration the lookup
    /// was scoped to, closed by the one clause every refusal of the class ends in. The
    /// expected sentences are spelled out rather than built from the formatter under test, so
    /// a changed template fails here. The rows span the partition, region, account and
    /// resource segments an ARN varies along, and two collaborations.
    #[test]
    fn a_refusal_states_the_collaboration_a_supplied_reference_was_looked_for_in() {
        for (arn, collaboration, expected) in [
            (
                "arn:aws:cleanrooms-ml:us-west-2:000000000000:membership/\
                 0668a917-ae3e-435d-8bdf-dc7d8d9926b7/configured-model-algorithm-association/\
                 absent",
                "469ea049-e720-4832-bad8-47b933d087c6",
                "CONFIGURED_MODEL_ALGORITHM_ASSOCIATION: \
                 arn:aws:cleanrooms-ml:us-west-2:000000000000:membership/\
                 0668a917-ae3e-435d-8bdf-dc7d8d9926b7/configured-model-algorithm-association/\
                 absent not found in the collaboration: \
                 469ea049-e720-4832-bad8-47b933d087c6. Please ensure the arn is correct and \
                 that it exists in the collaboration. because no resource-based policy allows \
                 the cleanrooms-ml:StartTrainedModelInferenceJob action",
            ),
            (
                "arn:aws-us-gov:cleanrooms-ml:us-gov-west-1:210987654321:membership/\
                 00000000-0000-4000-8000-000000000001/configured-model-algorithm-association/\
                 team_a/assoc.v2-final",
                "11111111-2222-4333-8444-555555555555",
                "CONFIGURED_MODEL_ALGORITHM_ASSOCIATION: \
                 arn:aws-us-gov:cleanrooms-ml:us-gov-west-1:210987654321:membership/\
                 00000000-0000-4000-8000-000000000001/configured-model-algorithm-association/\
                 team_a/assoc.v2-final not found in the collaboration: \
                 11111111-2222-4333-8444-555555555555. Please ensure the arn is correct and \
                 that it exists in the collaboration. because no resource-based policy allows \
                 the cleanrooms-ml:StartTrainedModelInferenceJob action",
            ),
        ] {
            let stated = denied_by_no_resource_based_policy(
                &not_found_in_collaboration_message(
                    TYPE_TOKEN_CONFIGURED_MODEL_ALGORITHM_ASSOCIATION,
                    arn,
                    collaboration,
                ),
                &iam_action(super::super::ARN_SERVICE, "StartTrainedModelInferenceJob"),
            );
            assert_eq!(
                stated, expected,
                "case {arn:?} in {collaboration:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }
}
