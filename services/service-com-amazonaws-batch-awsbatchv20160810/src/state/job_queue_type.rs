// SPDX-License-Identifier: CC0-1.0

//! The TYPE of a job queue: which orchestration the work it dispatches runs through.
//!
//! `JobQueueDetail$jobQueueType` is "the type of job queue. For service jobs that run on
//! SageMaker Training, this value is `SAGEMAKER_TRAINING`. For regular container jobs, this
//! value is `EKS`, `ECS`, or `ECS_FARGATE` depending on the compute environment." The
//! member is OPTIONAL on the create, so a queue created without it still has a type: the
//! one the environments it orders give it
//! ([`ComAmazonawsBatchAwsbatchv20160810State::derived_job_queue_type`]), settled where the
//! queue is created because no update carries a member for it.
//!
//! A queue orders compute environments OR service environments, never both
//! (`serviceEnvironmentOrder`: "A job queue can't have both a `serviceEnvironmentOrder` and
//! a `computeEnvironmentOrder` field"), so one of the two decides:
//!
//! * a queue over SERVICE environments dispatches service jobs to the service that runs
//!   them, so its type is the type of that environment;
//! * a queue over COMPUTE environments runs container jobs, so its type is what the
//!   environment places them through: the orchestration an environment orchestrated with
//!   Amazon EKS reports ([`orchestration_type`]), else the `CRType` of the compute
//!   resources Batch manages for it — the Fargate pair ([`FARGATE_COMPUTE_TYPES`]) placing
//!   jobs as Fargate tasks, `ECS_MANAGED_INSTANCES` placing them on Amazon ECS Managed
//!   Instances, and Amazon EC2 capacity (`EC2`, `SPOT`, and an environment Batch manages no
//!   compute resources for) placing them as plain Amazon ECS tasks.
//!
//! "Compute environments are tried in ascending order" (`ComputeEnvironmentOrder`), so the
//! derivation reads the environment the queue would place a job on FIRST — and all of a
//! queue's environments share one orchestration anyway ("All of the compute environments
//! must be either Amazon EC2 … or Fargate … Amazon EC2 and Fargate compute environments
//! can't be mixed").

use super::*;

/// `JobQueueType` of a queue whose container jobs run as Amazon ECS tasks on Amazon EC2
/// capacity. One of the model's `JobQueueType` values
/// (`smithy_query(query="shape", shape="JobQueueType")`).
pub const JOB_QUEUE_TYPE_ECS: &str = "ECS";

/// `JobQueueType` of a queue whose container jobs run as Fargate tasks.
pub const JOB_QUEUE_TYPE_ECS_FARGATE: &str = "ECS_FARGATE";

/// `JobQueueType` of a queue whose container jobs run on Amazon ECS Managed Instances.
pub const JOB_QUEUE_TYPE_ECS_MANAGED_INSTANCES: &str = "ECS_MANAGED_INSTANCES";

/// `JobQueueType` of a queue whose container jobs run on Amazon EKS.
pub const JOB_QUEUE_TYPE_EKS: &str = "EKS";

/// The `OrchestrationType` of a compute environment: EKS for one created with an
/// `eksConfiguration`, else ECS.
///
/// `ComputeEnvironmentDetail$containerOrchestrationType` is "the orchestration type of the
/// compute environment. The valid values are `ECS` (default) or `EKS`", and
/// `eksConfiguration` is "the configuration for the Amazon EKS cluster that supports the
/// Batch compute environment. Only specify this parameter if the
/// `containerOrchestrationType` is `EKS`" — so the cluster configuration the environment
/// was created with is what tells the two apart. Takes the member rather than the whole
/// record so the derivation is reachable from a reader that has already taken the
/// environment's other fields apart.
pub fn orchestration_type(eks_configuration: Option<&EksConfiguration>) -> &'static str {
    if eks_configuration.is_some() {
        ORCHESTRATION_TYPE_EKS
    } else {
        ORCHESTRATION_TYPE_ECS
    }
}

/// The `JobQueueType` a queue that places its container jobs through `environment`
/// reports.
pub fn job_queue_type_of_compute_environment(environment: &ComputeEnvironment) -> &'static str {
    if orchestration_type(environment.eks_configuration.as_ref()) == ORCHESTRATION_TYPE_EKS {
        return JOB_QUEUE_TYPE_EKS;
    }
    let Some(resources) = environment.compute_resources.as_ref() else {
        // An environment Batch manages no compute resources for runs its jobs as Amazon ECS
        // tasks on capacity the account keeps, which is the ECS queue type.
        return JOB_QUEUE_TYPE_ECS;
    };
    if is_fargate_compute_type(&resources.r#type) {
        return JOB_QUEUE_TYPE_ECS_FARGATE;
    }
    if resources.r#type == JOB_QUEUE_TYPE_ECS_MANAGED_INSTANCES {
        return JOB_QUEUE_TYPE_ECS_MANAGED_INSTANCES;
    }
    JOB_QUEUE_TYPE_ECS
}

impl ComAmazonawsBatchAwsbatchv20160810State {
    /// The `JobQueueType` of a queue that orders these environments, or `None` when it
    /// orders none at all.
    ///
    /// The orders are the STORED ones — each entry already normalised to the ARN of the
    /// environment it resolved to — so the derivation reads the environment the queue is
    /// actually attached to, whichever form named it at the create.
    pub fn derived_job_queue_type(
        &self,
        compute_environment_order: &[ComputeEnvironmentOrder],
        service_environment_order: &[ServiceEnvironmentOrder],
    ) -> Option<String> {
        if let Some(environment) = self.first_service_environment_of(service_environment_order) {
            // A service queue's type is the type of the environment it dispatches to: the
            // value `ServiceEnvironmentType` and `JobQueueType` name alike
            // (`SAGEMAKER_TRAINING`). An environment whose type names no queue type at all
            // is still a queue for SERVICE jobs, which is the type
            // `SubmitServiceJob$jobQueue` documents.
            let environment_type = environment.environment_type.as_str();
            return Some(
                if crate::ops::types::JOB_QUEUE_TYPE_VALUES.contains(&environment_type) {
                    environment_type.to_string()
                } else {
                    JOB_QUEUE_TYPE_SAGEMAKER_TRAINING.to_string()
                },
            );
        }
        let environment = self.first_compute_environment_of(compute_environment_order)?;
        Some(job_queue_type_of_compute_environment(environment).to_string())
    }

    /// The compute environment a queue ordering `entries` would place a job on first: the
    /// lowest `order` whose entry still resolves to an environment this service holds.
    fn first_compute_environment_of(
        &self,
        entries: &[ComputeEnvironmentOrder],
    ) -> Option<&ComputeEnvironment> {
        let mut ordered: Vec<&ComputeEnvironmentOrder> = entries.iter().collect();
        ordered.sort_by_key(|entry| entry.order);
        ordered
            .into_iter()
            .find_map(|entry| self.compute_environment(&entry.compute_environment))
    }

    /// The service environment a queue ordering `entries` would dispatch to: the lowest
    /// `order` whose entry still resolves to an environment this service holds, which is
    /// how [`Self::first_compute_environment_of`] reads the other order a queue carries.
    fn first_service_environment_of(
        &self,
        entries: &[ServiceEnvironmentOrder],
    ) -> Option<&ServiceEnvironment> {
        let mut ordered: Vec<&ServiceEnvironmentOrder> = entries.iter().collect();
        ordered.sort_by_key(|entry| entry.order);
        ordered
            .into_iter()
            .find_map(|entry| self.service_environment(&entry.service_environment))
    }
}
