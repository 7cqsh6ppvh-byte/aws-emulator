// SPDX-License-Identifier: CC0-1.0

//! The CONTAINER INSTANCE record: what one registration of a machine into a cluster holds,
//! and the field set a read of it is gated by.
//!
//! A container instance is the capacity one machine gives one cluster — "the EC2 or external
//! instance that runs the ECS agent" — so this record holds what the registration reported
//! about that machine and what this service has since recorded of it, and
//! [`ContainerInstanceRecord::view`] is the ONE projection every operation that reports an
//! instance goes through ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::container_instance_view`],
//! which hands it the values derived from the rest of the store). Split out of the state root
//! so this resource's record lives with the field set its reads name rather than beside every
//! other record of the service.

use super::*;

/// A container instance, as `RegisterContainerInstance` left it: the EC2 or external
/// instance that runs the ECS agent and offers the cluster its capacity.
#[derive(Debug, Clone)]
pub struct ContainerInstanceRecord {
    pub arn: String,
    /// The container-instance id: the last ARN segment, and what a caller may name
    /// instead of the ARN.
    pub instance_id: String,
    pub cluster_name: String,
    pub ec2_instance_id: String,
    /// The Auto Scaling group the MACHINE this registration is of belongs to, as the account's
    /// Amazon EC2 records hold it on that instance — `None` for a machine no group launched,
    /// which is every instance a caller launched itself.
    ///
    /// Held because it is what the capacity provider this instance belongs to is resolved
    /// from ([`auto_scaling_groups::capacity_provider_of_group`]): a provider is the named
    /// binding onto one group, so the group an instance came up in decides the provider it
    /// reports. Not a member of `ContainerInstance` itself; the group membership is Amazon EC2
    /// Auto Scaling's own record, read here rather than reported.
    pub auto_scaling_group_name: Option<String>,
    /// The PRIVATE IPv4 ADDRESS of the machine this registration is of, as the instance
    /// identity document the agent presented names it — and `None` where the registration
    /// presented none.
    ///
    /// Held because it is the address a task that shares the host's network is reached at:
    /// a task in the `bridge` or `host` network mode holds no interface of its own, so what
    /// a service registry publishes for it is this address and the host port its container
    /// was bound to
    /// ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::cloud_map_registrations`]).
    /// Not a member of `ContainerInstance`: nothing renders it back, and the machine itself
    /// is Amazon EC2's record.
    pub private_ipv4_address: Option<String>,
    pub status: String,
    pub status_reason: Option<String>,
    pub agent_connected: bool,
    pub version_info: Option<VersionInfo>,
    /// `ContainerInstance$agentUpdateStatus`: "The status of the most recent agent update.
    /// If an update wasn't ever requested, this value is `NULL`" — so it stays `None`
    /// until an `UpdateContainerAgent` asks for one.
    pub agent_update_status: Option<String>,
    /// When the accepted agent update falls due, and `None` once the clock has
    /// materialised it. The update is owed by the CLOCK from the instant
    /// `UpdateContainerAgent` accepted it, not by whoever reads the instance next.
    pub agent_update_due_at: Option<SystemTime>,
    /// When this instance's AGENT CONNECTION falls due to time out, and `None` while the
    /// agent is reporting in: the connection is the agent's own and outlives the instant the
    /// machine under it stopped running, so a read taken straight after that still reports
    /// the agent connected and only a read past this instant reports it gone
    /// ([`ec2_capacity::AGENT_CONNECTION_TIMEOUT`]).
    pub agent_connection_lost_due_at: Option<SystemTime>,
    /// `totalResources`, as the agent reported it at registration —
    /// `ContainerInstance$registeredResources` is "the amount of each resource that was
    /// available on the container instance when the container agent registered it".
    pub registered_resources: Vec<Resource>,
    pub attributes: Vec<Attribute>,
    /// The GPU and Neuron devices the agent reported. Recorded because registration is
    /// what reports them; `ContainerInstance` models no member for them, so nothing
    /// renders them back.
    pub platform_devices: Vec<PlatformDevice>,
    pub tags: Vec<Tag>,
    pub registered_at: DateTime,
    pub version: i64,
}

impl ContainerInstanceRecord {
    /// The `ContainerInstance` every container-instance operation reports, built from
    /// what is stored and from `hosted`, the RUNNING/PENDING split of the tasks placed on
    /// this instance — which is why the one projection every operation goes through is
    /// [`ComAmazonawsEcsAmazonec2containerservicev20141113State::container_instance_view`],
    /// the reader that counts them.
    ///
    /// `remainingResources` is "the remaining CPU and memory that wasn't already
    /// allocated to tasks": the registered set less what the tasks placed on this
    /// instance reserve, which the store reads off those tasks and hands in
    /// ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::remaining_instance_resources`]),
    /// so the remainder cannot drift from the task records that exist.
    ///
    /// `healthStatus` stays absent: nothing runs an agent health check here, so there is
    /// no check result to report. `agentUpdateStatus` is reported only once an update was
    /// requested ("If an update wasn't ever requested, this value is NULL").
    pub(super) fn view(
        &self,
        fields: ContainerInstanceFields,
        hosted: ServiceTally,
        remaining: Vec<Resource>,
        capacity_provider_name: Option<String>,
    ) -> ContainerInstance {
        ContainerInstance {
            container_instance_arn: Some(self.arn.clone()),
            ec2_instance_id: Some(self.ec2_instance_id.clone()),
            // "The capacity provider that's associated with the container instance": the
            // provider whose Auto Scaling group launched this machine, which the one
            // projection's reader resolves for it
            // ([`auto_scaling_groups::capacity_provider_of_group`]).
            capacity_provider_name,
            version: self.version,
            version_info: self.version_info.clone(),
            remaining_resources: Some(remaining),
            registered_resources: Some(self.registered_resources.clone()),
            status: Some(self.status.clone()),
            status_reason: self.status_reason.clone(),
            agent_connected: self.agent_connected,
            // "The number of tasks on the container instance that are in the RUNNING
            // status" and the same for `PENDING`: read off the tasks placed on this
            // instance, so a counter cannot drift from the task records that exist.
            running_tasks_count: hosted.running,
            pending_tasks_count: hosted.pending,
            agent_update_status: self.agent_update_status.clone(),
            attributes: Some(self.attributes.clone()),
            registered_at: Some(self.registered_at),
            // Attachments are created for a trunk elastic network interface, which this
            // emulator never provisions, so a registered instance has none.
            attachments: Some(Vec::new()),
            tags: if fields.tags {
                Some(self.tags.clone())
            } else {
                None
            },
            health_status: None,
            // "This field is present only for container instances that support GPU
            // sharing": nothing here shares a GPU between containers, so a registered
            // instance reports no GPU state rather than an empty list.
            gpu_devices: None,
        }
    }

    /// Whether this instance counts towards the cluster's registered capacity.
    /// `Cluster$registeredContainerInstancesCount`: "This includes container instances
    /// in both ACTIVE and DRAINING status."
    pub fn is_registered(&self) -> bool {
        self.status == CONTAINER_INSTANCE_ACTIVE || self.status == CONTAINER_INSTANCE_DRAINING
    }

    /// Whether a task may be placed on this instance now. "Only instances connected to an
    /// agent can accept task placement requests", and a `DRAINING` instance is one Amazon
    /// ECS is taking out of service ("prevents new tasks from being scheduled for
    /// placement on the container instance"), so neither is capacity a placement can use.
    pub fn accepts_task_placement(&self) -> bool {
        self.status == CONTAINER_INSTANCE_ACTIVE && self.agent_connected
    }

    /// The agent version this instance reported when it registered, if it reported one at
    /// all. A blank version names none: `MissingVersionException` is exactly the condition
    /// "Amazon ECS can't determine the current version of the ... container agent".
    pub fn reported_agent_version(&self) -> Option<&str> {
        self.version_info
            .as_ref()
            .and_then(|info| info.agent_version.as_deref())
            .map(str::trim)
            .filter(|version| !version.is_empty())
    }

    /// Whether an agent update accepted for this instance has not finished yet
    /// ([`AGENT_UPDATE_IN_FLIGHT`]).
    pub fn agent_update_in_flight(&self) -> bool {
        self.agent_update_status
            .as_deref()
            .is_some_and(|status| AGENT_UPDATE_IN_FLIGHT.contains(&status))
    }
}

/// Which optional container-instance fields a response carries, as
/// `DescribeContainerInstances$include` (the `ContainerInstanceField` enum: `TAGS`,
/// `CONTAINER_INSTANCE_HEALTH`) selects them.
#[derive(Debug, Clone, Copy, Default)]
pub struct ContainerInstanceFields {
    pub tags: bool,
}

impl ContainerInstanceFields {
    /// Every optional field — what the operation that REGISTERED the instance returns,
    /// since the caller just supplied them and `RegisterContainerInstance` has no
    /// `include` member to narrow them with.
    pub fn all() -> Self {
        Self { tags: true }
    }

    /// The fields the `include` list of a describe request asks for. Unknown entries
    /// cannot reach here: `include` targets the closed `ContainerInstanceField` enum.
    ///
    /// `CONTAINER_INSTANCE_HEALTH` selects nothing: no health check runs in this
    /// emulator, so `ContainerInstance$healthStatus` has no result to carry.
    pub fn from_include(include: Option<&Vec<String>>) -> Self {
        let mut fields = Self::default();
        for field in include.into_iter().flatten() {
            if field == "TAGS" {
                fields.tags = true;
            }
        }
        fields
    }
}
