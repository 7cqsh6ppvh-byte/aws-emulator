// SPDX-License-Identifier: CC0-1.0

//! What `Ref` returns for one of the AWS Batch types a stack provisions and what `Fn::GetAtt`
//! reads off it — one concern of [`super`], carried here so that family's rows live together
//! and that file stays inside the line bound this project holds a file to.
//!
//! Every type of this family publishes the same pair: "Ref returns the … ARN", and ONE
//! `Fn::GetAtt` attribute carrying that same ARN. The ARN is what AWS Batch itself mints from
//! the Region, the account and the resource's name (`compute_environment_arn`, `job_queue_arn`,
//! `job_definition_arn`, `service_environment_arn`, `scheduling_policy_arn`,
//! `consumable_resource_arn` and `quota_share_arn` in that service's own state module), which is
//! why the identity a declaration is resolved against is computable here at all — and the arms
//! of [`crate::state::provisioner`] that create each resource re-point it at the ARN that
//! service really answered.
//!
//! Two of the seven carry more than the resource's own name in that ARN:
//!
//! * a JOB DEFINITION is identified by its name AND a revision ("the revision of the job
//!   definition", one past the highest the account already holds under the name), so the ARN
//!   ends `:<revision>`. Nothing in a template decides it, so the revision here is the FIRST
//!   one — what a name no revision is registered under yet gets — and the identity in force is
//!   the one AWS Batch answered ([`identity_is_service_assigned`] names the type, and
//!   [`crate::state::provisioner::batch_job_definitions`] registers the revision);
//! * a QUOTA SHARE is identified UNDER the job queue it allocates capacity in
//!   (`job-queue/<queue>/quota-share/<share>`, the only identifier `DescribeQuotaShare` takes),
//!   so the ARN is built around the queue the declaration points at — its `JobQueue` property,
//!   evaluated through the template's intrinsics like every other declared value, whose `Ref` is
//!   that queue's own ARN — and the identity really in force is the one AWS Batch answered
//!   ([`crate::state::provisioner::batch_share_policies`] creates the share and reports it).

use super::*;

/// The `Fn::GetAtt` attribute each of the four types whose ARN is a plain
/// `<kind>/<name>` publishes, beside the ARN resource kind that carries the name.
///
/// Source: each type's own "Return values" section, paired with the ARN forms AWS Batch mints
/// (`smithy_query(query="service_info")` of that model gives the `batch` ARN namespace).
const BATCH_PLAIN_ROWS: &[(&str, &str, &str)] = &[
    (
        BATCH_COMPUTE_ENVIRONMENT,
        "ComputeEnvironmentArn",
        "compute-environment",
    ),
    (BATCH_JOB_QUEUE, "JobQueueArn", "job-queue"),
    (
        BATCH_SERVICE_ENVIRONMENT,
        "ServiceEnvironmentArn",
        "service-environment",
    ),
    (
        BATCH_SCHEDULING_POLICY,
        crate::state::provisioner::SCHEDULING_POLICY_ARN_ATTRIBUTE,
        "scheduling-policy",
    ),
];

/// The property an `AWS::Batch::QuotaShare` names the job queue it is created on by, and the
/// segment AWS Batch nests the share under inside that queue's ARN.
const QUOTA_SHARE_QUEUE_PROPERTY: &str = "JobQueue";

/// What `Ref` returns for a resource of one of these types, and what `Fn::GetAtt` reads off it.
///
/// `attributes` is the map the caller is building for the resource, so a row here adds to the
/// one map every row of that table adds to. A type this family does not carry keeps the
/// identifier the naming rules computed, which is the same default [`super::return_values`]
/// gives every type it has no row for.
pub(super) fn batch_return_values(
    resource_type: &str,
    region: &str,
    name: &str,
    properties: &Value,
    scope: &Scope<'_>,
    budget: &mut Budget,
    mut attributes: BTreeMap<String, String>,
) -> (String, BTreeMap<String, String>) {
    // The four whose ARN is the Region, the account and the resource's own name: the pair is
    // the same for each, so the row is the attribute's name beside the ARN's resource kind.
    if let Some((_, attribute, kind)) = BATCH_PLAIN_ROWS
        .iter()
        .find(|(published, _, _)| *published == resource_type)
    {
        let arn = ::emulator_server::emulator_arn(
            BATCH_ARN_NAMESPACE,
            region,
            &format!("{kind}/{name}"),
        );
        attributes.insert((*attribute).to_string(), arn.clone());
        return (arn, attributes);
    }
    match resource_type {
        // "Ref returns the job definition ARN"; Fn::GetAtt: JobDefinitionArn — revision and
        // all, which is this module's own docs' first exception.
        BATCH_JOB_DEFINITION => {
            let arn = ::emulator_server::emulator_arn(
                BATCH_ARN_NAMESPACE,
                region,
                &format!("job-definition/{name}:{FIRST_JOB_DEFINITION_REVISION}"),
            );
            attributes.insert("JobDefinitionArn".to_string(), arn.clone());
            (arn, attributes)
        }
        // "Ref returns the consumable resource ARN"; Fn::GetAtt: ConsumableResourceArn. That
        // ARN is the identifier `DescribeConsumableResource` takes and the one a job
        // definition's `ConsumableResourceList` names the resource by, so a definition of the
        // same stack resolves `!Ref` of the resource beside it
        // ([`crate::state::provisioner::batch_consumable_resources`] creates it).
        BATCH_CONSUMABLE_RESOURCE => {
            let arn = ::emulator_server::emulator_arn(
                BATCH_ARN_NAMESPACE,
                region,
                &format!("consumable-resource/{name}"),
            );
            attributes.insert(
                crate::state::provisioner::CONSUMABLE_RESOURCE_ARN_ATTRIBUTE.to_string(),
                arn.clone(),
            );
            (arn, attributes)
        }
        // "Ref returns the quota share ARN"; Fn::GetAtt: QuotaShareArn — the second exception,
        // nested under the queue the declaration points at
        // ([`crate::state::provisioner::batch_share_policies`] creates the share and reports
        // the ARN really in force).
        BATCH_QUOTA_SHARE => {
            let queue = properties
                .get(QUOTA_SHARE_QUEUE_PROPERTY)
                .and_then(|value| text(value, scope, 0, budget))
                .unwrap_or_default();
            let arn = ::emulator_server::emulator_arn(
                BATCH_ARN_NAMESPACE,
                region,
                &format!(
                    "job-queue/{}/quota-share/{name}",
                    crate::state::provisioner::batch_resource_name(&queue)
                ),
            );
            attributes.insert(
                crate::state::provisioner::QUOTA_SHARE_ARN_ATTRIBUTE.to_string(),
                arn.clone(),
            );
            (arn, attributes)
        }
        _ => (name.to_string(), attributes),
    }
}
