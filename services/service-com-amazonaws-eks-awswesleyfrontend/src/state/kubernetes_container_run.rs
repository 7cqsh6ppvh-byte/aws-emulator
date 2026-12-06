// SPDX-License-Identifier: CC0-1.0

//! The CONTAINERS of a pod a node took: the program each one runs, and what the pod
//! reports from having run it.
//!
//! # The rule this module implements
//!
//! A pod's work is its containers' programs. `Container.command` is "entrypoint array
//! ... the container image's ENTRYPOINT is used if this is not provided" and
//! `Container.args` "arguments to the entrypoint", so the two together are the argument
//! vector a container runs — and what the pod reports is what running that vector did.
//! Once the node's kubelet has pulled the images ([`super::kubernetes_image_pull`]) it
//! creates and starts those containers, so `Pod.status.phase` leaves the phase a pod
//! nothing has started is in: it is `Running` while a container of the pod is running,
//! each `status.containerStatuses[].state` carries `running`, and the terminal phase is
//! the one the containers' exit statuses and the pod's `restartPolicy` decide —
//! `Succeeded` where "all containers in the pod have terminated in success", `Failed`
//! where "at least one container has terminated in failure", and neither for a policy
//! that starts a terminated container again. A terminated container reports the status
//! its program exited with beside the reason the runtime words for it:
//! [`TERMINATED_REASON_COMPLETED`] for a program that exited zero and
//! [`TERMINATED_REASON_ERROR`] for one that did not.
//!
//! # How a program is performed — and what "performed" excludes
//!
//! IN THIS PROCESS, and no process is started for it: there is no
//! `std::process::Command` here, no host `PATH` resolution, no host file opened or
//! written, no host environment variable read and no socket. The one session this
//! workspace holds for a caller-declared program does the work
//! ([`::service_common::posix_shell_session`], which the Amazon ECS, AWS Batch and
//! Amazon SageMaker crates drive for their own containers' commands): the GRAMMAR is a
//! parser crate's — it builds a syntax tree and runs nothing — and what answers a
//! command is a FIXED CATALOG of session-local utilities whose whole effect is inside
//! the session itself (its output, its status, its variables and the in-memory tree its
//! file utilities work over). So this is not a shell with the host behind it: a command
//! the catalog does not name, and every command form and expansion the session does not
//! perform, FAILS CLOSED with the status a shell answers for a command it could not run.
//!
//! # What the CONTAINER has around that program
//!
//! What the kubelet put in the container is there for its program: the cluster's own DNS
//! ([`super::kubernetes_cluster_dns`]) is both the resolver configuration written into the
//! container's file system and the lookup client installed beside the session's catalog, so a
//! program that resolves a Service name is answered out of the cluster's own objects. A pod
//! this emulator states no resolver configuration for gets neither, and the lookup client is
//! then a command nothing provides, like any other.
//!
//! Every bound is the emulator's, held in code the program cannot reach: the session's
//! own budget on how many commands one run performs, how long and how deeply nested a
//! line may be, how far a word may expand and how much its tree may hold, beside
//! [`MAX_PROGRAM_WORDS`] and [`MAX_PROGRAM_WORD_BYTES`] on the vector itself,
//! [`MAX_CONTAINERS_PERFORMED_PER_POD`] on how many programs one pod buys, and
//! [`MAX_CONTAINER_RUNS_PER_REQUEST`] on how many pods one request runs the containers
//! of. The work is synchronous and CPU-bound, so it is performed off the request worker
//! ([`settle_due_runs`]), one pod per hop, and the worker serving the request is released
//! while it runs.
//!
//! # What a program WROTE
//!
//! The node keeps a LOG FILE for every container it starts, which is what a client reads
//! back through the pod's `log` subresource ([`super::kubernetes_pod_logs`]): the lines the
//! session reported are recorded on the pod beside what each container's program did,
//! bounded by [`MAX_LOG_LINES_PER_CONTAINER`], [`MAX_LOG_LINE_BYTES`] and
//! [`MAX_LOG_BYTES_PER_POD`] across the whole pod. What something else DELIVERS is that
//! same recording — a pod on AWS Fargate capacity, whose log router delivers what its
//! containers wrote to the destination the cluster's `aws-logging` ConfigMap names
//! ([`super::kubernetes_fargate_logging`]) — so a client reading the log and a destination
//! receiving it cannot disagree about what a container wrote.
//!
//! # A container nothing performed CLAIMS NOTHING
//!
//! Whether the declared vector is one this emulator can perform at all is decided BEFORE
//! anything is performed ([`performable_program`]). A container declaring NO part of a
//! vector of its own runs the program its IMAGE declares — "the container image's
//! ENTRYPOINT is used if this is not provided" — which the REGISTRY that serves that image
//! answers ([`DueRun::with_image_programs`]), so such a container is performed exactly like
//! one whose manifest named that program. A container that declared PART of a vector (its
//! `args` alone, which replace the image's command rather than its entry point), one whose
//! image no registry of this emulator states a program for, and one naming a program the
//! catalog does not hold are all [`ContainerRun::NotPerformed`], which carries no exit
//! status and no output. Nothing ran, so nothing of a run is reported: such a container
//! reports the runtime's own reason for one it could not start
//! ([`super::kubernetes_objects::POD_START_ERROR_REASON`]) and the sentence naming that
//! condition, never an exit status, and the pod ends in the phase Kubernetes reports for
//! containers that terminated without running.
//!
//! # A container its policy starts again
//!
//! `restartPolicy` "Always" starts every container that terminates again and
//! "OnFailure" starts one that terminated in failure again, so under neither does the
//! pod reach a phase a terminated pod reports: the kubelet keeps that container
//! running, which is what such a pod reports. The program is performed ONCE — nothing
//! of a second run is recorded, and no restart count is claimed for one — so what the
//! pod reports is the container running, and the status it exited with is reported only
//! where its policy does not start it again.
//!
//! # When it is performed
//!
//! When the node TAKES the pod, which is the instant its containers are owed their start
//! ([`super::kubernetes_objects::PodObject::concludes_at`]) and the instant the kubelet's
//! pull was made at. It is materialised like every other clock-owed step of this
//! service: the pods whose containers are owed a start and whose images were pulled are
//! read, each one's programs are performed, and the outcome is written back with the
//! events the kubelet recorded for it. It happens ONCE per pod (a pod that already
//! carries an outcome is not run again), and the clock then materialises it — the move
//! into `Running` and the terminal phase one span later are both read off that one
//! recording, so what a pod reports never depends on how quickly anybody called.
//!
//! LOCK ORDER: the programs are performed with NO store of this service held, and off the
//! request worker, which is why this runs before the request to the cluster's API server
//! is served at all ([`super::kubernetes_api::serve`]) rather than inside the routing.

use ::std::sync::{Arc, Mutex};

use ::service_common::posix_shell_session::{
    OutputLimits, SessionConfig, ShellSession, BUILT_IN_COMMANDS, VOLUME_COMMANDS,
};

use super::kubernetes_cluster_dns::{PodDns, RESOLV_CONF_PATH};
use super::kubernetes_container_aws_cli::{
    self as container_aws_cli, ContainerAwsDelivery, PodContainerAwsCli, ProjectedIdentity,
    ProjectedTokenFile,
};
use super::kubernetes_events::{
    EventObject, RecordedEvent, EVENT_SOURCE_KUBELET, EVENT_TYPE_NORMAL, EVENT_TYPE_WARNING,
    INVOLVED_KIND_POD,
};
use super::kubernetes_fargate_logging::{
    self as fargate_logging, CloudWatchOutput, ContainerOutput, PodLogDelivery,
};
use super::kubernetes_pod_logs::{
    MAX_LOG_BYTES_PER_POD, MAX_LOG_LINES_PER_CONTAINER, MAX_LOG_LINE_BYTES,
};
use super::kubernetes_pod_hostname::PodHostname;
use super::kubernetes_pod_servers::{self, PodServing, StartedServer};
use super::kubernetes_persistent_volumes::{ClaimMount, WrittenVolume};
use super::kubernetes_image_pull::{PullRegistries, PULL_REASON_FAILED};
use super::kubernetes_objects::{
    ClusterObjects, POD_NO_CONTAINER_RUNTIME_MESSAGE, POD_PHASE_FAILED, POD_PHASE_SUCCEEDED,
    POD_START_DELAY,
};
use super::kubernetes_pod_spec::{
    MAX_CONTAINERS_PER_POD, POD_RESTART_POLICY_ALWAYS, POD_RESTART_POLICY_NEVER,
};
use super::pod_identity_plane::{AuthPlane, WebIdentityRedeemers};
use super::ComAmazonawsEksAwswesleyfrontendState as ServiceStore;
use super::*;

/// The status a program that completed its work exits with, which is what tells a
/// container that terminated in success from one that terminated in failure.
const EXIT_SUCCESS: i32 = 0;

/// The `state.terminated.reason` of a container whose program ran to completion and
/// exited [`EXIT_SUCCESS`], and the one of a container whose program exited with any
/// other status — the two reasons a container runtime words a terminated container with.
pub const TERMINATED_REASON_COMPLETED: &str = "Completed";
/// See [`TERMINATED_REASON_COMPLETED`].
pub const TERMINATED_REASON_ERROR: &str = "Error";

/// The `reason` a kubelet records when it CREATED a container of a pod, and the one it
/// records when it STARTED it — the two steps a kubelet takes once an image is pulled.
pub const CONTAINER_REASON_CREATED: &str = "Created";
/// See [`CONTAINER_REASON_CREATED`].
pub const CONTAINER_REASON_STARTED: &str = "Started";

/// How many containers of ONE pod a run performs, and so how many shell sessions one pod
/// manifest buys.
///
/// EMULATOR ceiling, stated where the programs are built rather than only where the
/// manifest is admitted: performing a container's program is CPU-bound work, so how much
/// of it one pod can ask for is bounded here. It is the ceiling the API server already
/// holds a pod's container list to ([`MAX_CONTAINERS_PER_POD`]), so no pod this server
/// admits has a container past it; a container past it would be one nothing was performed
/// for, which claims no status.
pub const MAX_CONTAINERS_PERFORMED_PER_POD: usize = MAX_CONTAINERS_PER_POD;

/// How many words one container's argument vector may carry, and how many bytes one of
/// those words may be.
///
/// EMULATOR ceilings: the words are a caller's, so a vector past either one names no
/// program at all and nothing is performed for it.
pub const MAX_PROGRAM_WORDS: usize = 200;
/// See [`MAX_PROGRAM_WORDS`].
pub const MAX_PROGRAM_WORD_BYTES: usize = 4 * 1024;

/// How many pods one request runs the containers of.
///
/// CHOSEN, under the rule the image pulls one request settles follow
/// ([`super::kubernetes_image_pull`]): performing a caller's program is CPU-bound work
/// and the pods owed one accumulate while nobody calls, so one request never performs
/// more than this many. The rest stay due and are performed by the next request;
/// nothing is lost, and no outcome changes, because each run is recorded against the
/// instant it was owed at.
pub const MAX_CONTAINER_RUNS_PER_REQUEST: usize = 16;

/// How long a container whose program states no time of its own RUNS for before the
/// clock owes the pod the phase its containers' exit statuses decide.
///
/// The move out of `Running` is a clock-owed step like every other one of this service,
/// so it is owed a SPAN: the span is the one this service owes its other asynchronous
/// moves ([`POD_START_DELAY`]) and it is non-zero, so a client that reads the pod as
/// soon as its containers were started still observes the phase a pod whose containers
/// are running is in. A program that states a time of its own
/// ([`ShellSession::slept`]) runs for that time instead, which is longer. The due
/// instant is stored on the pod; nothing sleeps for it.
pub const POD_CONTAINER_RUN_SPAN: Duration = POD_START_DELAY;

/// What ONE container's program did, or the fact that nothing was performed for it.
#[derive(Debug, Clone)]
pub enum ContainerRun {
    /// The declared vector WAS performed: the status it exited with and the time it
    /// stated it took.
    Performed {
        /// The status the program exited with, as the session performed it — the
        /// container's `state.terminated.exitCode`.
        status: i32,
        /// The time the program stated it took ([`ShellSession::slept`]), which is how
        /// long the container RAN for; zero for a program that stated none.
        slept: Duration,
    },
    /// NOTHING was performed for the container: it declared no vector at all, or one
    /// naming a program this emulator provides none of. No status and no output are
    /// claimed, because none was produced.
    NotPerformed,
    /// The container runs software AMAZON EKS itself ships, as a container of an
    /// add-on's own workload ([`super::kubernetes_workloads`]): it is not a program a
    /// caller declared, so there is no caller's vector to perform and none is
    /// performed.
    ///
    /// The node started it, and it keeps running: an add-on the control plane reports
    /// as installed is one whose workload runs in the cluster, so its pods are the
    /// pods of a running workload. No exit status is claimed for it, because its
    /// program has not ended — and nothing of its output is claimed either, because
    /// nothing of it was performed here.
    Shipped,
    /// The declared vector was performed and it STARTED A SERVER, which is a program that
    /// does not return ([`super::kubernetes_pod_servers`]): the container is running that
    /// server, so no exit status is claimed for it either, and the pod is one whose
    /// containers are running for as long as it holds the server.
    Serving {
        /// The server the container's program started, and what keeps it reachable at the
        /// pod's own address — dropped with this record, which is the server stopping.
        server: StartedServer,
    },
}

impl ContainerRun {
    /// The status the program exited with, and `None` for a container nothing was
    /// performed for — and for one whose program has NOT ENDED: software this emulator
    /// ships, and a server the container's own program started.
    #[must_use]
    pub fn exit_status(&self) -> Option<i32> {
        match self {
            Self::Performed { status, .. } => Some(*status),
            Self::NotPerformed | Self::Shipped | Self::Serving { .. } => None,
        }
    }

    /// Whether this container's program has NOT ENDED, which is what a container reported as
    /// still running is read off ([`super::kubernetes_objects`]): software Amazon EKS ships
    /// ([`Self::Shipped`]), and a SERVER the container's own program started
    /// ([`Self::Serving`]), which is a program that does not return.
    #[must_use]
    pub fn is_still_running(&self) -> bool {
        matches!(self, Self::Shipped | Self::Serving { .. })
    }

    /// The server this container is listening with, and `None` for a container that started
    /// none.
    #[must_use]
    pub fn server(&self) -> Option<&StartedServer> {
        match self {
            Self::Serving { server, .. } => Some(server),
            Self::Performed { .. } | Self::NotPerformed | Self::Shipped => None,
        }
    }

    /// The same server, to be PUBLISHED at the pod's address once this run is the pod's
    /// ([`StartedServer::listen`]).
    fn server_mut(&mut self) -> Option<&mut StartedServer> {
        match self {
            Self::Serving { server, .. } => Some(server),
            Self::Performed { .. } | Self::NotPerformed | Self::Shipped => None,
        }
    }

    /// The `state.terminated.reason` a container whose program exited `status` reports:
    /// the two reasons a container runtime words a terminated container with.
    #[must_use]
    pub fn terminated_reason(status: i32) -> &'static str {
        match status {
            EXIT_SUCCESS => TERMINATED_REASON_COMPLETED,
            _ => TERMINATED_REASON_ERROR,
        }
    }

    /// How long the container this run belongs to was running for, and no span at all
    /// for one that never ran and one that has not ended.
    #[must_use]
    pub fn ran_for(&self) -> Duration {
        match self {
            Self::Performed { slept, .. } => (*slept).max(POD_CONTAINER_RUN_SPAN),
            Self::NotPerformed | Self::Shipped | Self::Serving { .. } => Duration::ZERO,
        }
    }
}

/// What the node's kubelet made of the PROGRAMS one pod's containers run.
///
/// Recorded on the pod when the node took it, so every later read of that pod — its
/// phase, its container statuses and its events — reports the same run.
#[derive(Debug, Clone, Default)]
pub struct PodRunRecord {
    /// What each container's program did, by container name, in the order the pod's spec
    /// declares them.
    pub containers: Vec<(String, ContainerRun)>,
    /// The node's LOG FILE for each container that wrote anything, by container name —
    /// what a read of the pod's `log` subresource answers
    /// ([`super::kubernetes_pod_logs`]) and what the cluster's log router delivers. A
    /// container that wrote nothing has no entry.
    pub output: Vec<(String, ContainerLogFile)>,
}

/// The log file a node keeps for ONE container: what it holds, as the bytes a read of it
/// answers.
///
/// The LINES rather than one text, because a read asks for a count of them
/// (`tailLines`) and each one is bounded on its own; and whether the last of them is
/// NEWLINE-TERMINATED, because a program that ended its output with a newline and one
/// that did not (`printf '%s'`) wrote different bytes, and the bytes are what a client
/// reads.
#[derive(Debug, Clone, Default)]
pub struct ContainerLogFile {
    /// The lines the file holds, in the order the container wrote them: standard output
    /// first and then standard error, which is what one log file of a container carries.
    pub lines: Vec<String>,
    /// Whether the last of those lines is newline-terminated.
    pub newline_terminated: bool,
}

impl PodRunRecord {
    /// PUBLISH the servers this pod's containers started at the pod's own `address`, in
    /// `addresses` — the register every workload of this emulator is reached through
    /// ([`super::kubernetes_pod_servers::StartedServer::listen`]).
    ///
    /// Called where the run is RECORDED on the pod, so the servers listening are the ones of
    /// the record the pod carries; what keeps each of them there is held on that record, so a
    /// pod that is given up leaves nothing listening behind it.
    pub fn listen(
        &mut self,
        address: Option<&str>,
        addresses: Option<&super::kubernetes_pod_servers::ServedAddresses>,
    ) {
        for (_, run) in &mut self.containers {
            if let Some(server) = run.server_mut() {
                server.listen(address, addresses);
            }
        }
    }

    /// What the container `name`'s program did, and `None` for a name this pod declares
    /// no container of.
    #[must_use]
    pub fn of(&self, name: &str) -> Option<&ContainerRun> {
        self.containers
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, run)| run)
    }

    /// The node's log file for the container `name`, and `None` for a container that wrote
    /// nothing — and for a name this pod declares no container of.
    #[must_use]
    pub fn wrote(&self, name: &str) -> Option<&ContainerLogFile> {
        self.output
            .iter()
            .find(|(held, _)| held == name)
            .map(|(_, file)| file)
    }

    /// Whether every container of the pod was STARTED, which is what decides whether the
    /// pod reaches the phase a pod whose containers are running is in at all.
    ///
    /// A pod with a container nothing was performed for has a container that was never
    /// created, so it is not a pod whose containers are running.
    #[must_use]
    pub fn every_container_started(&self) -> bool {
        !self.containers.is_empty()
            && self.containers.iter().all(|(_, run)| {
                matches!(
                    run,
                    ContainerRun::Performed { .. }
                        | ContainerRun::Shipped
                        | ContainerRun::Serving { .. }
                )
            })
    }

    /// How long the pod's containers run for: the longest of them, since the pod's own
    /// containers have all ended only once its last one has.
    #[must_use]
    pub fn ran_for(&self) -> Duration {
        self.containers
            .iter()
            .map(|(_, run)| run.ran_for())
            .max()
            .unwrap_or(POD_CONTAINER_RUN_SPAN)
    }

    /// The terminal `status.phase` this pod reaches under `restart_policy`, and `None`
    /// for a pod that reaches none.
    ///
    /// `Succeeded` is "all containers in the pod have terminated in success, and will not
    /// be restarted" and `Failed` "all containers in the pod have terminated, and at
    /// least one container has terminated in failure" — so the policy decides as much as
    /// the statuses do: "Always" starts every container that terminates again, and
    /// "OnFailure" starts one that terminated in failure again, so under neither does the
    /// pod reach a phase a terminated pod reports.
    ///
    /// A pod with a container that is still running reaches none either: a container
    /// running software Amazon EKS ships ([`ContainerRun::Shipped`]) has no exit
    /// status, so the pod's containers have not all terminated.
    #[must_use]
    pub fn terminal_phase(&self, restart_policy: &str) -> Option<&'static str> {
        let statuses: Vec<i32> = self
            .containers
            .iter()
            .filter_map(|(_, run)| run.exit_status())
            .collect();
        if statuses.is_empty() || statuses.len() != self.containers.len() {
            return None;
        }
        let failed = statuses.iter().any(|status| *status != EXIT_SUCCESS);
        match (failed, restart_policy) {
            (_, POD_RESTART_POLICY_ALWAYS) => None,
            (false, _) => Some(POD_PHASE_SUCCEEDED),
            (true, POD_RESTART_POLICY_NEVER) => Some(POD_PHASE_FAILED),
            // "OnFailure": the container that failed is started again, so the pod stays
            // one whose containers are running.
            (true, _) => None,
        }
    }
}

/// One container of a pod, as the thing that is to be RUN: its name, the argument vector
/// it runs and the environment it runs with.
#[derive(Debug, Clone)]
struct ContainerProgram {
    /// The container's own name, which is what the outcome is recorded under.
    name: String,
    /// The IMAGE it runs, which is what declares its program when the container declares
    /// none ([`DueRun::with_image_programs`]).
    image: String,
    /// The argument vector it runs: `command` followed by `args`, as the container
    /// runtime exec's them. Empty for a container that declares none, and for a vector
    /// past this emulator's own ceilings.
    program: Vec<String>,
    /// Whether the program this container runs is the one its IMAGE declares: it declared
    /// neither half of a vector of its own ([`declares_no_vector`]).
    runs_the_images_program: bool,
    /// The environment variables the container declares, which are the environment its
    /// program is given.
    variables: BTreeMap<String, String>,
    /// The PROJECTED service account tokens this container mounts, as the pod's spec asks
    /// for them ([`super::kubernetes_container_aws_cli::projected_token_files`]): where
    /// each one is readable inside the container and what it is issued for.
    projected: Vec<ProjectedTokenFile>,
    /// Those tokens once the cluster has ISSUED them, as the `(path, token)` pairs the
    /// node's kubelet writes into the container's file system
    /// ([`DueRun::with_projected_tokens`]). Empty until they have been minted, and for a
    /// container that mounts none.
    tokens: Vec<(String, String)>,
    /// The persistent volumes this container MOUNTS: where each one is mounted and what
    /// it holds ([`super::kubernetes_persistent_volumes`]), read off the cluster's own
    /// objects while the store was held. What the program writes under a mount is kept
    /// on the volume rather than on the pod.
    mounts: Vec<ClaimMount>,
}

/// The run one pod's containers are owed at `now`: what to run, and where to record it.
///
/// Written by hand rather than derived: it carries the EKS Auth plane this pod's projected
/// tokens are minted on and the in-process seam its containers' calls travel over, neither
/// of which renders — and the seam holds the emulator's own credentials, which go into no
/// log. What is diagnosable is which pod the run is for.
struct DueRun {
    /// The Region the cluster runs in, which is where a delivery of this pod's output is
    /// addressed when its configuration names no other.
    region: String,
    namespace: String,
    pod_name: String,
    pod_uid: String,
    /// The node that took the pod, which is the host its kubelet records events under.
    node: String,
    /// The instant the node took the pod, which is when its containers were started.
    at: SystemTime,
    containers: Vec<ContainerProgram>,
    /// Whether this pod is a pod of an Amazon EKS ADD-ON's own workload, whose
    /// containers run software Amazon EKS ships rather than a program a caller
    /// declared ([`ContainerRun::Shipped`]).
    shipped_software: bool,
    /// What this pod's containers RESOLVE names through: the resolver configuration the
    /// kubelet writes into each of them and the records the cluster's DNS answers out of,
    /// read off the cluster's objects while the store was held
    /// ([`super::kubernetes_cluster_dns`]).
    dns: PodDns,
    /// The HOSTNAME this pod's containers report, read off the pod's own record
    /// ([`super::kubernetes_pod_hostname`]): the program that answers it is installed in
    /// every container, and the name is in the environment each one runs with.
    hostname: PodHostname,
    /// Where a SERVER one of this pod's containers starts is reached: the pod's own address
    /// and the register this emulator's workloads publish one in, read off the pod and the
    /// engine while the store was held ([`super::kubernetes_pod_servers`]).
    serving: PodServing,
    /// Where what this pod's containers write is DELIVERED, and `None` for a pod nothing
    /// delivers the output of — a pod that is not on Fargate capacity, and one on a cluster
    /// whose `aws-logging` ConfigMap configures no destination
    /// ([`super::kubernetes_fargate_logging`]).
    logs: Option<PodLogDestination>,
    /// The cluster this pod runs in, which is the cluster a pod identity exchange made
    /// from inside one of its containers is addressed to.
    cluster_name: String,
    /// WHO the projected tokens of this pod are issued for: the service account it runs
    /// as and the pod itself, read off the cluster's objects while the store was held.
    /// `None` for a pod whose service account this cluster holds no object for, which
    /// therefore has no identity to issue a token for.
    identity: Option<ProjectedIdentity>,
    /// The PLANE those tokens are minted on and the registry a redeemer of one reads,
    /// taken off the cluster's own plane while the store was held — the minting itself
    /// happens with no store of this service held
    /// ([`DueRun::with_projected_tokens`]).
    auth: Option<AuthPlane>,
    /// See [`DueRun::auth`].
    redeemers: Option<WebIdentityRedeemers>,
    /// The AWS CLI this pod's containers run, whose calls are signed as the credential
    /// each container's own variables resolve
    /// ([`super::kubernetes_container_aws_cli`]). `None` on a thread with no async
    /// runtime to drive such a call on, whose containers then get no such program at all.
    aws: Option<PodContainerAwsCli>,
}

/// See [`DueRun`]: the run prints which pod it is for and nothing it holds a handle to.
impl ::std::fmt::Debug for DueRun {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("DueRun")
            .field("region", &self.region)
            .field("cluster_name", &self.cluster_name)
            .field("namespace", &self.namespace)
            .field("pod_name", &self.pod_name)
            .field("pod_uid", &self.pod_uid)
            .field("node", &self.node)
            .field("containers", &self.containers.len())
            .finish_non_exhaustive()
    }
}

/// Where one pod's output goes: the destinations the cluster's log router is configured
/// with, and the Pod execution role the delivery is made as.
#[derive(Debug, Clone)]
struct PodLogDestination {
    /// `FargateProfile$podExecutionRoleArn` of the profile that selected the pod.
    pod_execution_role: String,
    outputs: Vec<CloudWatchOutput>,
}

impl DueRun {
    /// This run with the program its IMAGE declares filled in for every container that
    /// declares none: "the container image's ENTRYPOINT is used if this is not provided"
    /// (`Container$command`), so such a container runs what the image states, which the
    /// registry that serves that image answers
    /// ([`super::kubernetes_image_pull::PullRegistries::image_declared_program`]).
    ///
    /// A container whose image no registry of this emulator states a program for is left
    /// with the empty vector it had — and so is one that declared PART of a vector of its
    /// own ([`declares_no_vector`]): nothing here knows what either runs, so nothing is
    /// invented for them and they stay containers nothing was performed for.
    ///
    /// The vector is held to the SAME ceilings a vector the manifest named is held to
    /// ([`MAX_PROGRAM_WORDS`], [`MAX_PROGRAM_WORD_BYTES`], applied by
    /// [`within_program_ceilings`]) — an image's configuration is a document a caller
    /// pushed, so what one of them can make this process run is bounded here and not by
    /// what that document says.
    ///
    /// Takes the registries' own stores, so it is called with NO store of this service
    /// held — which is why it happens between reading the due runs and performing them.
    fn with_image_programs(mut self, registries: &PullRegistries) -> Self {
        for container in &mut self.containers {
            if !container.runs_the_images_program {
                continue;
            }
            if let Some(declared) =
                registries.image_declared_program(&container.image, &self.region)
            {
                container.program = within_program_ceilings(declared);
            }
        }
        self
    }

    /// This run with the projected service account TOKENS its containers mount issued for
    /// the identity the pod runs as: what the node's kubelet writes into each container's
    /// file system before the program it holds is started.
    ///
    /// A pod whose service account this cluster holds no object for has no identity to
    /// issue a token for, and so does a container that mounts no such volume: each is left
    /// with the empty set it had, and a program reading that path finds no file — which is
    /// what a projected volume nothing projected into leaves behind.
    ///
    /// Takes the EKS Auth plane's own lock, so it is called with NO store of this service
    /// held — which is why it happens between reading the due runs and performing them.
    fn with_projected_tokens(mut self, now: SystemTime) -> Self {
        let Some(identity) = self.identity.clone() else {
            return self;
        };
        for container in &mut self.containers {
            if container.projected.is_empty() {
                continue;
            }
            container.tokens = container_aws_cli::minted_projected_tokens(
                self.auth.as_ref(),
                &self.cluster_name,
                self.redeemers.as_ref(),
                &identity,
                &container.projected,
                now,
            );
        }
        self
    }

    /// This pod's delivery of `written`, and `None` for a pod nothing delivers the output
    /// of ([`Self::logs`]).
    fn log_delivery(&self, written: Vec<ContainerOutput>) -> Option<PodLogDelivery> {
        let destination = self.logs.clone()?;
        Some(PodLogDelivery {
            region: self.region.clone(),
            namespace: self.namespace.clone(),
            pod_name: self.pod_name.clone(),
            pod_uid: self.pod_uid.clone(),
            pod_execution_role: destination.pod_execution_role,
            outputs: destination.outputs,
            containers: written,
            at: self.at,
        })
    }
}

/// What recording one pod's run came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunRecorded {
    /// This request's run is the one the pod now carries, so this request is the one that
    /// delivers what those containers wrote.
    Recorded,
    /// The pod already carried a run — another request performed its containers while this
    /// one was performing them — or it is no longer the pod this run was for, so the outcome
    /// already recorded is the one that stands and nothing more is owed for it here.
    AlreadyRun,
    /// This cluster's API plane is gone from the store: there is nothing left to record
    /// against.
    PlaneGone,
}

/// Perform the programs of every pod of the cluster keyed `key` whose containers the
/// clock already owes their start, recording each outcome and the events the kubelet
/// recorded for it — and delivering what those containers wrote to the destination the
/// cluster's log router is configured with ([`super::kubernetes_fargate_logging`]).
///
/// Performing a caller's own program is synchronous, CPU-BOUND work, so it is performed
/// OFF the request worker ([`::tokio::task::spawn_blocking`]) — one pod per hop, so the
/// worker serving the request is handed back between pods and the request's own deadline,
/// a health check and a shutdown all have an await point to land on while a program is
/// being performed. No store of this service is held across that hop either (see the
/// module docs), nor across the delivery that follows it.
///
/// Idempotent: a pod that already carries an outcome is left exactly as it was, so
/// running this again — which every later request does — changes nothing a caller sees,
/// and its output is delivered once, by the request whose run the pod carries.
pub async fn settle_due_runs(
    state: &::engine::ServiceState<ServiceStore>,
    key: &(String, String),
    now: SystemTime,
) {
    // The router of this cluster, read and RELEASED: the delivery asks the other services'
    // stores and goes over the in-process callback, which is never done with this service's
    // lock held. The REGISTRIES come with it, because the program a container whose pod
    // declares none runs is the one its image declares, which those registries answer
    // ([`DueRun::with_image_programs`]) — also with no store of this service held.
    let (router, registries) = {
        let store = state.lock();
        match store.kubernetes_api.get(key) {
            Some(plane) => (
                Some(plane.fargate_logs.clone()),
                Some(plane.registry.clone()),
            ),
            None => (None, None),
        }
    };
    let mut due = due_runs(state, key, now);
    due.truncate(MAX_CONTAINER_RUNS_PER_REQUEST);
    for run in due {
        let run = match registries.as_ref() {
            Some(registries) => run.with_image_programs(registries),
            None => run,
        };
        let performed = ::tokio::task::spawn_blocking(move || {
            // The projected service account tokens this pod's containers mount, ISSUED:
            // the kubelet writes them into each container before it starts the program it
            // holds, so an AWS SDK in that container reads a real token at the path the
            // pod's own variables name. Minting SIGNS each token and takes the EKS Auth
            // plane's lock, which is CPU-bound work with no await point in it — so it
            // happens on this blocking hop beside the programs rather than on the request
            // worker, and never while this service's store is held.
            let run = run.with_projected_tokens(now);
            let outcome = attempt(&run);
            (run, outcome)
        })
        .await;
        // A fault of this process rather than of the request — the work could not be
        // performed at all — so nothing is recorded for it and the next request attempts
        // it again.
        let Ok((run, (record, events, written, left))) = performed else {
            return;
        };
        match record_run(state, key, &run, record, events, left) {
            RunRecorded::Recorded => {}
            RunRecorded::AlreadyRun => continue,
            RunRecorded::PlaneGone => return,
        }
        // The lines those containers wrote, delivered as the pod's own log router delivers
        // them — once, by the request that recorded the run above.
        if let (Some(router), Some(delivery)) = (router.as_ref(), run.log_delivery(written)) {
            router.deliver(&delivery).await;
        }
    }
}

/// Record what one pod's containers did, and the events its node's kubelet recorded.
///
/// The record this request performed is the pod's only if the pod is still there and carries
/// none: a pod whose containers another request performed while this one was performing them
/// keeps THAT outcome ([`RunRecorded::AlreadyRun`]), and this one's is given up — which is also
/// what stops the server it started, because the handle that keeps one listening is taken only
/// for the record that stands ([`StartedServer::listen`]).
fn record_run(
    state: &::engine::ServiceState<ServiceStore>,
    key: &(String, String),
    run: &DueRun,
    record: PodRunRecord,
    events: Vec<EventObject>,
    written_volumes: Vec<WrittenVolume>,
) -> RunRecorded {
    let mut store = state.lock();
    let Some(plane) = store.kubernetes_api.get_mut(key) else {
        return RunRecorded::PlaneGone;
    };
    // The register a server of this cluster's pods is published in, taken before the pod is
    // borrowed to record the run against it.
    let addresses = plane.serving.clone();
    let Some(pod) = plane
        .objects
        .namespaces
        .get_mut(&run.namespace)
        .and_then(|namespace| namespace.pods.get_mut(&run.pod_name))
    else {
        return RunRecorded::AlreadyRun;
    };
    // The pod may have been read — and its containers run — by another request while this
    // one was performing them; the outcome already recorded is the one that stands.
    if pod.run.is_some() || pod.uid != run.pod_uid {
        return RunRecorded::AlreadyRun;
    }
    let address = pod.address.as_ref().map(|held| held.address.clone());
    pod.run = Some(record);
    // The servers this pod's containers started are LISTENING at the pod's own address, now
    // that this record is the pod's: what keeps each of them there is held on the record, so a
    // pod that is given up leaves nothing listening behind it.
    if let Some(held) = pod.run.as_mut() {
        held.listen(address.as_deref(), addresses.as_ref());
    }
    for event in events {
        plane.objects.record_event(&run.namespace, event);
    }
    // What those containers left on the volumes they mounted, stored on the VOLUMES: the
    // files are the volume's own, so the next pod that mounts the same claim reads them
    // ([`super::kubernetes_persistent_volumes`]).
    plane.objects.store_volume_writes(written_volumes);
    RunRecorded::Recorded
}

/// The pods of that cluster whose containers are owed their start at `now` and whose
/// kubelet has not run them yet — at most [`MAX_CONTAINER_RUNS_PER_REQUEST`] of them, the
/// rest staying due for the next request.
///
/// A pod whose image the registry REFUSED is not one of them: its containers were never
/// created, so there is no program of theirs to perform
/// ([`super::kubernetes_image_pull`]). Neither is a pod whose pull has not been made yet
/// — the image is fetched before the container is created, so the order is the kubelet's.
/// [`next_due_pod_step`] states the same reading as an INSTANT, which is what the clock
/// that settles these steps with nobody looking waits for.
fn due_runs(
    state: &::engine::ServiceState<ServiceStore>,
    key: &(String, String),
    now: SystemTime,
) -> Vec<DueRun> {
    let store = state.lock();
    let Some(plane) = store.kubernetes_api.get(key) else {
        return Vec::new();
    };
    // The destinations this cluster's log router is configured with, read ONCE per pass:
    // one ConfigMap configures the router of the whole cluster.
    let outputs = plane
        .objects
        .namespaces
        .get(fargate_logging::OBSERVABILITY_NAMESPACE)
        .and_then(|held| held.config_maps.get(fargate_logging::LOGGING_CONFIG_MAP))
        .map(|configuration| fargate_logging::cloudwatch_outputs(&configuration.data))
        .unwrap_or_default();
    let mut due = Vec::new();
    for (namespace, held) in &plane.objects.namespaces {
        for (pod_name, pod) in &held.pods {
            if due.len() >= MAX_CONTAINER_RUNS_PER_REQUEST {
                return due;
            }
            if pod.run.is_some() {
                continue;
            }
            match &pod.pull {
                Some(pull) if pull.stopped_the_pod() => continue,
                Some(_) => {}
                None => continue,
            }
            let Some(at) = pod.concludes_at.filter(|at| now >= *at) else {
                continue;
            };
            let Some(node) = pod.node_name.clone() else {
                continue;
            };
            // The persistent volumes this pod mounts, and what each of them holds. A
            // pod whose claims are not all BOUND yet has no storage to mount, so the
            // kubelet has not created its containers: it stays due and is run once the
            // cluster has bound them ([`super::kubernetes_persistent_volumes`]).
            let Some(mounts) = plane.objects.pod_claim_mounts(namespace, &pod.spec) else {
                continue;
            };
            // ONLY a pod on Fargate capacity has a log router beside it, and the role the
            // delivery is made as is the Pod execution role of the profile that selected
            // it — which is the role that capacity was provisioned under.
            let logs = plane
                .objects
                .fargate_nodes
                .values()
                .find(|fargate| {
                    fargate.namespace == *namespace
                        && fargate.pod_name == *pod_name
                        && fargate.pod_uid == pod.uid
                })
                .filter(|_| !outputs.is_empty())
                .map(|fargate| PodLogDestination {
                    pod_execution_role: fargate.pod_execution_role.clone(),
                    outputs: outputs.clone(),
                });
            due.push(DueRun {
                region: key.0.clone(),
                namespace: namespace.clone(),
                pod_name: pod_name.clone(),
                pod_uid: pod.uid.clone(),
                node,
                at,
                containers: pod_container_programs(&pod.spec, &mounts),
                // A pod of an add-on's own workload runs software Amazon EKS ships,
                // not a program a caller declared.
                shipped_software: plane
                    .objects
                    .pod_runs_shipped_software(namespace, pod_name),
                dns: PodDns::of(&plane.objects, namespace, &pod.spec),
                // The name this pod's containers report as their own, which is the pod's
                // own name unless its spec states another.
                hostname: PodHostname::of(namespace, pod_name, &pod.spec),
                // Where a server this pod's containers start is reached: the address the
                // cluster's networking plugin gave the pod, which is the address a client of
                // this cluster's workloads reaches it at.
                serving: PodServing::new(
                    pod.address.as_ref().map(|held| held.address.clone()),
                ),
                logs,
                cluster_name: key.1.clone(),
                // WHO the projected tokens of this pod are issued for: the account the pod
                // runs as, as the stored object of that name resolves it — the uid a token's
                // own claim carries beside the name. A pod whose account this cluster holds
                // no object for has no identity to issue one for.
                identity: held
                    .service_accounts
                    .get(&pod.service_account_name)
                    .map(|account| ProjectedIdentity {
                        namespace: namespace.clone(),
                        service_account: pod.service_account_name.clone(),
                        service_account_uid: account.uid.clone(),
                        pod_name: pod_name.clone(),
                        pod_uid: pod.uid.clone(),
                    }),
                auth: plane.auth.clone(),
                redeemers: plane.web_identity.clone(),
                // The AWS CLI this pod's containers run, reaching the account's services
                // over the same in-process callback every other cross-service call of this
                // cluster's data plane goes over.
                aws: PodContainerAwsCli::new(
                    plane.callback.clone(),
                    &key.0,
                    &key.1,
                    pod_name,
                ),
            });
        }
    }
    due
}

/// The EARLIEST instant at which a pod of `objects` is owed a step of its own clock — its
/// image pull or its containers' start — and `None` when no pod of the cluster is owed one.
///
/// The same reading [`due_runs`] and
/// [`super::kubernetes_image_pull::settle_due_pulls`] take of which pods are still owed
/// something, answered as the instant the next of those steps falls due: a pod the node has
/// taken is owed its pull, and once that pull was served its containers are owed their
/// start, while a pod whose pull the registry refused is owed nothing more and neither is
/// one whose containers have run.
///
/// It is what the clock of a cluster's pods waits for
/// ([`super::kubernetes_api::drive_pod_clock`]), so the steps a pod is owed are taken whether
/// or not a client looks again — a pod's containers run on AWS because the pod was admitted,
/// not because somebody read it.
#[must_use]
pub fn next_due_pod_step(objects: &ClusterObjects) -> Option<SystemTime> {
    objects
        .namespaces
        .values()
        .flat_map(|held| held.pods.values())
        .filter(|pod| pod.node_name.is_some())
        .filter(|pod| match &pod.pull {
            // The pull itself is still owed.
            None => true,
            // A pull the registry refused leaves the pod's containers uncreated, so nothing
            // more of this pod is owed.
            Some(pull) if pull.stopped_the_pod() => false,
            // The images are there: the containers' start is owed until it has been made.
            Some(_) => pod.run.is_none(),
        })
        .filter_map(|pod| pod.concludes_at)
        .min()
}

/// The containers an admitted pod's spec declares, as the programs they run — in the
/// pod's own order, which is the order the kubelet starts them in, and at most
/// [`MAX_CONTAINERS_PERFORMED_PER_POD`] of them.
fn pod_container_programs(
    spec: &::serde_json::Value,
    mounts: &[ClaimMount],
) -> Vec<ContainerProgram> {
    spec.get("containers")
        .and_then(::serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .take(MAX_CONTAINERS_PERFORMED_PER_POD)
        .map(|container| {
            let name = container
                .get("name")
                .and_then(::serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            ContainerProgram {
                image: container
                    .get("image")
                    .and_then(::serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                program: declared_program(container),
                runs_the_images_program: declares_no_vector(container),
                variables: declared_variables(container),
                // The projected service account tokens this container mounts, as the pod's
                // own volumes ask for them: a source naming no lifetime of its own is
                // projected for the window this service's API server issues such a token
                // for.
                projected: container_aws_cli::projected_token_files(
                    spec,
                    container,
                    Duration::from_secs(super::kubernetes_pod_identity::PROJECTED_TOKEN_SECONDS),
                ),
                tokens: Vec::new(),
                // The volumes THIS container mounts, out of the pod's: one container of
                // a pod can mount a claim another does not.
                mounts: mounts
                    .iter()
                    .filter(|mount| mount.container == name)
                    .cloned()
                    .collect(),
                name,
            }
        })
        .collect()
}

/// Whether `container` declares NO part of an argument vector of its own — neither
/// `command` nor `args` — which is the container whose program is the one its IMAGE
/// declares, whole ([`DueRun::with_image_programs`]).
///
/// The two members override different halves of that program: `command` is the
/// "entrypoint array ... the container image's ENTRYPOINT is used if this is not provided"
/// and `args` the "arguments to the entrypoint. The container image's CMD is used if this
/// is not provided". What a registry answers here is the image's program as ONE vector —
/// its entry point followed by its command — so a container that replaces only the second
/// half cannot be served out of it: such a container is one nothing was performed for,
/// rather than one reported as having run the image's own program with the arguments the
/// manifest declared thrown away.
fn declares_no_vector(container: &::serde_json::Value) -> bool {
    ["command", "args"].iter().all(|member| {
        container
            .get(*member)
            .and_then(::serde_json::Value::as_array)
            .is_none_or(|declared| declared.is_empty())
    })
}

/// The argument vector a container runs: its `command` ("entrypoint array") followed by
/// its `args` ("arguments to the entrypoint"), which is the order the container runtime
/// exec's them in.
///
/// Empty when it declares no `command` — a container running the program its IMAGE
/// declares, which the registry serving that image answers for
/// ([`DueRun::with_image_programs`]) — and empty too for a vector past this
/// emulator's own ceilings ([`MAX_PROGRAM_WORDS`], [`MAX_PROGRAM_WORD_BYTES`]).
fn declared_program(container: &::serde_json::Value) -> Vec<String> {
    let words = |member: &str| -> Vec<String> {
        container
            .get(member)
            .and_then(::serde_json::Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .filter_map(::serde_json::Value::as_str)
            .take(MAX_PROGRAM_WORDS.saturating_add(1))
            .map(str::to_string)
            .collect()
    };
    let mut program = words("command");
    // `args` are the arguments of an entry point, so a container that declares none has
    // no program of its own whatever its `args` say: "the container image's ENTRYPOINT is
    // used if this is not provided", which the registry serving the image answers for
    // ([`DueRun::with_image_programs`]).
    if program.is_empty() {
        return Vec::new();
    }
    program.extend(words("args"));
    within_program_ceilings(program)
}

/// `program` when it is within this emulator's own ceilings on an argument vector, and the
/// EMPTY vector when it is not ([`MAX_PROGRAM_WORDS`], [`MAX_PROGRAM_WORD_BYTES`]).
///
/// The ONE place those ceilings are applied, so a vector reaches the session through them
/// whichever side it came from: the manifest's own `command`/`args`, and the program an
/// image's configuration declares — a document a caller pushed to a registry, so a vector
/// past them names no program at all rather than one this process is made to carry.
fn within_program_ceilings(program: Vec<String>) -> Vec<String> {
    if program.len() > MAX_PROGRAM_WORDS
        || program
            .iter()
            .any(|word| word.len() > MAX_PROGRAM_WORD_BYTES)
    {
        return Vec::new();
    }
    program
}

/// The environment variables a container declares: `env` is "list of environment
/// variables to set in the container", each entry a `name` and the `value` it holds. An
/// entry whose value comes from somewhere else (`valueFrom`) states no value here, and is
/// given as the empty value a variable with no value has.
fn declared_variables(container: &::serde_json::Value) -> BTreeMap<String, String> {
    container
        .get("env")
        .and_then(::serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|entry| {
            let name = entry
                .get("name")
                .and_then(::serde_json::Value::as_str)
                .filter(|name| !name.is_empty())?;
            let value = entry
                .get("value")
                .and_then(::serde_json::Value::as_str)
                .unwrap_or_default();
            Some((name.to_string(), value.to_string()))
        })
        .collect()
}

/// The command name the session would be given for `program`, when that name is one the
/// session's catalog performs — and `None` for a vector naming a program it provides none
/// for, which is a program nothing starts.
///
/// A container's command names its program by path (`/bin/sh`) and the catalog names a
/// utility by the name `PATH` resolution would find it under, so the final path component
/// is the command name. The catalog is the session's own: its built-in utilities, the
/// text filters it performs, and the file utilities a session working over a tree
/// provides (which is how `sh -c` is performed) — beside the programs the pod's own
/// ENVIRONMENT installs into the container: the resolver a pod with cluster DNS runs
/// ([`super::kubernetes_cluster_dns`]), the static web SERVERS a container's command
/// starts ([`super::kubernetes_pod_servers`]) and the AWS CLI a container reaches the
/// account's services with ([`super::kubernetes_container_aws_cli`]).
#[must_use]
pub fn performable_program<'a>(
    program: &'a [String],
    dns: &PodDns,
    hostname: &PodHostname,
) -> Option<&'a str> {
    let executable = program.first()?;
    let name = executable.rsplit('/').next().unwrap_or(executable);
    let performed = BUILT_IN_COMMANDS.contains(&name)
        || VOLUME_COMMANDS.contains(&name)
        || ::service_common::posix_shell_text_filters::TEXT_FILTER_COMMANDS.contains(&name)
        || dns.performs(name)
        || container_aws_cli::is_the_aws_cli(name)
        || hostname.performs(name)
        || kubernetes_pod_servers::starts_a_server(program);
    performed.then_some(name)
}

/// Perform `program` — a container's argument vector — and report what it did, or that
/// nothing was performed for it, beside the LINES it wrote.
///
/// Pure computation over the caller's own words: the session starts no process, opens no
/// host file and reaches no network, and the work it performs is bounded by that
/// session's own bounds.
///
/// The lines are always kept, because the node keeps a log file for every container it
/// starts and that file is what a client reads back ([`super::kubernetes_pod_logs`]) and
/// what the cluster's log router delivers. What one container's file holds is bounded by
/// [`MAX_LOG_LINES_PER_CONTAINER`] and [`MAX_LOG_LINE_BYTES`], and what one POD's
/// containers hold together by [`MAX_LOG_BYTES_PER_POD`], applied as the outcome is
/// recorded ([`within_pod_log_budget`]).
///
/// A program that STARTED A SERVER did not return ([`super::kubernetes_pod_servers`]): the
/// container is running that server, so the outcome is [`ContainerRun::Serving`] rather than
/// an exit status, and what the program wrote before starting it is the log file it left.
///
/// `mounts` are the PERSISTENT VOLUMES this container mounts: the files each one holds are
/// put in the session's tree under the directory it is mounted at, so the program reads what
/// the pods before it wrote, and what it leaves there is answered back
/// ([`WrittenVolume`]) for the volume to keep. A mount the container declared READ-ONLY
/// keeps nothing: the volume is not written through it.
///
/// `hostname` is the name the pod's containers report as their own
/// ([`super::kubernetes_pod_hostname`]): the program that answers it is installed beside
/// the shell's catalog, and the name is in the environment the program runs with.
///
/// `aws` is what the node's kubelet put in the container to reach AWS with
/// ([`ContainerAwsDelivery`]): the projected service account tokens it wrote into the
/// container's file system, and the AWS CLI the program's own calls are made with.
#[must_use]
pub fn run_declared_program(
    program: &[String],
    variables: &BTreeMap<String, String>,
    dns: &PodDns,
    serving: &PodServing,
    aws: ContainerAwsDelivery<'_>,
    hostname: &PodHostname,
    mounts: &[ClaimMount],
) -> (ContainerRun, ContainerLogFile, Vec<WrittenVolume>) {
    let Some(name) = performable_program(program, dns, hostname) else {
        return (
            ContainerRun::NotPerformed,
            ContainerLogFile::default(),
            Vec::new(),
        );
    };
    let mut words: Vec<&str> = vec![name];
    words.extend(program.iter().skip(1).map(String::as_str));
    let line = ::shell_words::join(words);
    let config = SessionConfig {
        output: Some(OutputLimits {
            lines: MAX_LOG_LINES_PER_CONTAINER,
            line_bytes: MAX_LOG_LINE_BYTES,
        }),
        ..SessionConfig::default()
    };
    // A container has storage of its own — its writable layer and the volumes the pod
    // mounts into it — so the session performs the file utilities over its own tree,
    // which is also what makes `sh -c` a program it can run. What the node keeps for the
    // container is ONE log file carrying both of its descriptors in the order it wrote
    // them, so the session is told that its caller's API is one stream.
    //
    // The environment it runs with is the container's own, with the HOSTNAME the kubelet
    // writes into every container of the pod beside it — a variable the container
    // declared itself is left as the manifest declared it.
    let mut environment = variables.clone();
    let (variable, value) = hostname.variable();
    environment.entry(variable).or_insert(value);
    let mut session = ShellSession::new(environment, config)
        .with_file_utilities()
        .reporting_one_stream();
    // What the volumes the pod mounts into this container HOLD, put in that tree at the
    // path each one is mounted at: the files are the volume's own
    // ([`super::kubernetes_persistent_volumes`]), so a program reads what the pod before
    // it left on the same claim.
    for mount in mounts {
        for (path, contents) in &mount.files {
            let _ = session.put_file(&mounted_path(&mount.mount_path, path), contents);
        }
    }
    // What the pod's own ENVIRONMENT installs into the container, beside the shell's catalog:
    // the static web SERVERS a container's command starts
    // ([`super::kubernetes_pod_servers`]) and the resolver the kubelet configured it with
    // ([`super::kubernetes_cluster_dns`]) — a pod this emulator states no resolver
    // configuration for gets the servers alone. What this container STARTED is recorded where
    // both the session and this function reach it, because a server does not return and the
    // kubelet has to report the container that is running it.
    let started: Arc<Mutex<Vec<StartedServer>>> = Arc::new(Mutex::new(Vec::new()));
    let servers = serving.programs(Arc::clone(&started));
    // The program that answers the pod's own hostname, which every container of a pod has.
    let programs = ::service_common::posix_shell_session::layered(servers, hostname.programs());
    let programs = match dns.programs() {
        Some(resolver) => ::service_common::posix_shell_session::layered(programs, resolver),
        None => programs,
    };
    // ... and the AWS CLI, whose calls are signed as the credential this container's own
    // variables resolve ([`super::kubernetes_container_aws_cli`]). It is asked LAST, so a
    // name the pod's own environment already provides stays that program's.
    let programs = match aws.cli {
        Some(cli) => ::service_common::posix_shell_session::layered(programs, cli.programs()),
        None => programs,
    };
    session = session.with_environment_programs(programs);
    if let Some(written) = dns.resolv_conf() {
        let _ = session.put_file(RESOLV_CONF_PATH, &written);
    }
    // The projected service account tokens the node's kubelet wrote into this container,
    // readable at the paths the pod's own volume mounts make them readable at — which is
    // what the credential-delivery variables the admission wrote point at.
    for (path, token) in aws.tokens {
        let _ = session.put_file(path, token);
    }
    let status = session.run(&line);
    // An `exit` the program performed is the status it ended with, the way a shell takes
    // it.
    let status = session.exit_status().unwrap_or(status);
    // Standard ERROR is kept beside standard output, IN THE ORDER the program wrote them:
    // the log file the node keeps for a container carries both of its descriptors, so a
    // client reading it sees a diagnostic where the program wrote it rather than after
    // everything else ([`ShellSession::reporting_one_stream`]). The one stream is held to
    // the per-container line ceiling, which bounds what is KEPT.
    let mut written: Vec<String> = session.output().to_vec();
    // Whether the file's last byte is a newline is the last write's answer, which that one
    // stream carries.
    let newline_terminated = session.output_ends_with_newline();
    let truncated = written.len() > MAX_LOG_LINES_PER_CONTAINER;
    written.truncate(MAX_LOG_LINES_PER_CONTAINER);
    // The SERVER this container's program started, if it started one: such a program does not
    // return, so the container is running it rather than having exited with a status.
    let server = started
        .lock()
        .ok()
        .and_then(|mut started| started.pop());
    let outcome = match server {
        Some(server) => ContainerRun::Serving { server },
        None => ContainerRun::Performed {
            status,
            slept: session.slept(),
        },
    };
    // What the program LEFT on each volume it mounted, taken off the session's tree
    // before it is dropped: the files under the mount point, by their path under it.
    let left = volume_writes(&session, mounts);
    (
        outcome,
        ContainerLogFile {
            lines: written,
            // A file that holds only the leading lines of what the container wrote ends at
            // the end of a line, whatever the write that was cut off ended with.
            newline_terminated: newline_terminated || truncated,
        },
        left,
    )
}

/// The path inside the container at which the file `path` of a volume mounted at
/// `mount_path` is reached: the mount point and the file's own path under it.
#[must_use]
fn mounted_path(mount_path: &str, path: &str) -> String {
    format!("{mount_path}/{}", path.trim_start_matches('/'))
}

/// What the session's program left on each of the volumes `mounts`: the files under
/// each mount point, by their path under it.
///
/// A mount the container declared READ-ONLY answers nothing: the volume is not written
/// through such a mount, so what the program put under that path stays inside the
/// container.
#[must_use]
fn volume_writes(session: &ShellSession, mounts: &[ClaimMount]) -> Vec<WrittenVolume> {
    mounts
        .iter()
        .filter(|mount| !mount.read_only)
        .map(|mount| {
            let prefix = format!("{}/", mount.mount_path);
            WrittenVolume {
                volume_name: mount.volume_name.clone(),
                files: session
                    .tree_files()
                    .into_iter()
                    .filter_map(|(path, contents)| {
                        path.strip_prefix(&prefix)
                            .filter(|under| !under.is_empty())
                            .map(|under| (under.to_string(), contents.to_string()))
                    })
                    .collect(),
            }
        })
        .collect()
}

/// The leading lines of `lines` that fit in what is `left` of one pod's log budget,
/// taking what they weigh out of it ([`MAX_LOG_BYTES_PER_POD`]).
///
/// Once the budget is spent nothing more of that pod is kept: a manifest declaring many
/// containers therefore cannot multiply the per-container ceiling.
fn within_pod_log_budget(lines: Vec<String>, left: &mut usize) -> Vec<String> {
    let mut kept = Vec::new();
    for line in lines {
        if line.len() > *left {
            *left = 0;
            break;
        }
        *left -= line.len();
        kept.push(line);
    }
    kept
}

/// Run every container of `run`, in the pod's own order, and answer what each one did
/// beside the events the node's kubelet recorded, the lines each container wrote and what
/// each one LEFT on the volumes it mounted.
fn attempt(
    run: &DueRun,
) -> (
    PodRunRecord,
    Vec<EventObject>,
    Vec<ContainerOutput>,
    Vec<WrittenVolume>,
) {
    let mut record = PodRunRecord::default();
    let mut events = Vec::new();
    let mut written = Vec::new();
    let mut left: Vec<WrittenVolume> = Vec::new();
    // What the node's log file for each container of this pod holds, which is what a read
    // of the pod's log answers and what a delivery carries: as many bytes as one pod's
    // files hold together, and no more.
    let mut budget = MAX_LOG_BYTES_PER_POD;
    for container in &run.containers {
        // A container of an add-on's own workload is started by the node and keeps
        // running: there is no caller's vector to perform for it, so none is
        // performed and nothing of a run is claimed beyond the fact that it was
        // started ([`ContainerRun::Shipped`]).
        let (outcome, file) = if run.shipped_software {
            (ContainerRun::Shipped, ContainerLogFile::default())
        } else {
            let (outcome, file, wrote) = run_declared_program(
                &container.program,
                &container.variables,
                &run.dns,
                &run.serving,
                ContainerAwsDelivery {
                    tokens: &container.tokens,
                    cli: run.aws.as_ref(),
                },
                &run.hostname,
                &container.mounts,
            );
            left.extend(wrote);
            (outcome, file)
        };
        match outcome {
            ContainerRun::Performed { .. }
            | ContainerRun::Shipped
            | ContainerRun::Serving { .. } => {
                // The two steps a kubelet records for a container whose image it has:
                // it creates the container and then starts it.
                for reason in [CONTAINER_REASON_CREATED, CONTAINER_REASON_STARTED] {
                    events.push(kubelet_event(
                        run,
                        &container.name,
                        reason,
                        format!("{reason} container {}", container.name),
                        EVENT_TYPE_NORMAL,
                    ));
                }
            }
            // The program the image holds is the one this container needed, and this
            // emulator starts no image: the container was never created, which is the
            // condition the kubelet records against it.
            ContainerRun::NotPerformed => events.push(kubelet_event(
                run,
                &container.name,
                PULL_REASON_FAILED,
                format!("Error: {POD_NO_CONTAINER_RUNTIME_MESSAGE}"),
                EVENT_TYPE_WARNING,
            )),
        }
        record.containers.push((container.name.clone(), outcome));
        let ContainerLogFile {
            lines,
            newline_terminated,
        } = file;
        let lines_held = lines.len();
        let held = within_pod_log_budget(lines, &mut budget);
        if !held.is_empty() {
            // The ONE recording of what this container wrote: the pod carries it, so a
            // read of its log answers it, and the delivery below carries the same lines.
            record.output.push((
                container.name.clone(),
                ContainerLogFile {
                    lines: held.clone(),
                    // A file cut short by the pod's budget ends at the end of a line.
                    newline_terminated: newline_terminated || held.len() < lines_held,
                },
            ));
            written.push(ContainerOutput {
                name: container.name.clone(),
                lines: held,
            });
        }
    }
    (record, events, written, left)
}

/// One event the node's kubelet recorded about a container of the pod `run` is for.
fn kubelet_event(
    run: &DueRun,
    container: &str,
    reason: &str,
    message: String,
    event_type: &str,
) -> EventObject {
    EventObject::of(RecordedEvent {
        involved_kind: INVOLVED_KIND_POD,
        involved_name: &run.pod_name,
        involved_uid: &run.pod_uid,
        // "If referring to a piece of an object instead of an entire object": the
        // container the step was for, in the form a kubelet names one.
        field_path: Some(format!("spec.containers{{{container}}}")),
        reason,
        message,
        event_type,
        component: EVENT_SOURCE_KUBELET,
        host: Some(run.node.clone()),
        at: run.at,
    })
}

