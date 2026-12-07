// SPDX-License-Identifier: CC0-1.0

//! The STORED task-definition revision and the projection every task-definition
//! operation reports it through.
//!
//! One record per registered revision ([`TaskDefinitionRecord`]), the members Amazon ECS
//! fills in when it stores one ([`defaulted_container_definitions`]), and the
//! `TaskDefinition` shape read back off it ([`TaskDefinitionRecord::view`]) — so what a
//! registration persists and what every later describe reports are decided in one place.

use super::*;

/// A task-definition revision, as `RegisterTaskDefinition` stored it.
#[derive(Debug, Clone)]
pub struct TaskDefinitionRecord {
    pub arn: String,
    pub family: String,
    pub revision: i32,
    pub status: String,
    pub container_definitions: Vec<ContainerDefinition>,
    /// The network mode the task this revision describes RUNS IN: the one the
    /// registration declared, else the documented default ("If no network mode is
    /// specified, the default is `bridge`"), so every rule keyed on the mode reads one
    /// value.
    pub network_mode: String,
    /// The same member AS THE REGISTRATION DECLARED IT, which is what a read of the
    /// revision reports: `networkMode` targets the `NetworkMode` enum with no `@default`,
    /// so a request that named none leaves the member absent from the projection even
    /// though the task runs in the default mode above.
    pub declared_network_mode: Option<String>,
    pub cpu: Option<String>,
    pub memory: Option<String>,
    pub volumes: Vec<Volume>,
    pub placement_constraints: Vec<TaskDefinitionPlacementConstraint>,
    pub requires_compatibilities: Vec<String>,
    pub task_role_arn: Option<String>,
    pub execution_role_arn: Option<String>,
    pub pid_mode: Option<String>,
    pub ipc_mode: Option<String>,
    pub proxy_configuration: Option<ProxyConfiguration>,
    pub ephemeral_storage: Option<EphemeralStorage>,
    pub runtime_platform: Option<RuntimePlatform>,
    pub enable_fault_injection: Option<bool>,
    /// `TaskDefinition$trustedExecutionConfiguration`: the isolation mode, and the
    /// attestation policy where one was given, as the registration set it — "You set this
    /// configuration when you register a task definition".
    pub trusted_execution_configuration: Option<TrustedExecutionConfiguration>,
    pub tags: Vec<Tag>,
    /// The principal that registered this revision, resolved when the registration ran
    /// — not when it is read back.
    pub registered_by: String,
    pub registered_at: DateTime,
    pub deregistered_at: Option<DateTime>,
    /// "The Unix timestamp for the time when the task definition delete was requested" —
    /// absent until `DeleteTaskDefinitions` asks for one, and kept as the instant THAT
    /// call ran.
    pub delete_requested_at: Option<DateTime>,
}

/// The container-definition collection members a task-definition projection always
/// MATERIALISES: a registration that declared none of them reads back with each member
/// present as an EMPTY LIST, never with the key omitted, so a client may index them
/// unconditionally (`definition["environment"]` is `[]`, not a missing key).
///
/// Recorded ECS behavior, and what AWS's own published `DescribeTaskDefinition` example
/// response shows for a container that declares none of them (`portMappings`,
/// `environment`, `mountPoints`, `volumesFrom` each rendered as `[]`); `systemControls`
/// is the same shape. Members with no empty form are NOT invented: a structure such as
/// `logConfiguration` or a scalar such as `user` stays absent when it was not declared,
/// and a declared value is reported exactly as it was stored.
fn container_definition_view(stored: &ContainerDefinition) -> ContainerDefinition {
    ContainerDefinition {
        port_mappings: Some(stored.port_mappings.clone().unwrap_or_default()),
        environment: Some(stored.environment.clone().unwrap_or_default()),
        mount_points: Some(stored.mount_points.clone().unwrap_or_default()),
        volumes_from: Some(stored.volumes_from.clone().unwrap_or_default()),
        system_controls: Some(stored.system_controls.clone().unwrap_or_default()),
        ..stored.clone()
    }
}

/// Whether a container Amazon ECS stores is ESSENTIAL when the registration said nothing
/// about it. `ContainerDefinition$essential`: "If this parameter is omitted, a container is
/// assumed to be essential." Read where a registration renders the member it stores
/// ([`defaulted_container_definitions`]) and wherever a stored definition is weighed by it,
/// so the default is spelled once.
pub const DEFAULT_CONTAINER_ESSENTIAL: bool = true;

/// `ClientException$message` for a registration whose containers are every one of them
/// dispensable. ONE fixed sentence: it names no container of the list, since what the caller
/// has to change is the list as a whole.
pub const NO_ESSENTIAL_CONTAINER_MESSAGE: &str =
    "Task definition doesn't have any essential container.";

/// The refusal a registration earns when NO container of it is essential, or `None` when at
/// least one is.
///
/// `ContainerDefinition$essential`: "All tasks must have at least one essential container" —
/// the container whose failure stops the task is what makes the task's own end definable, and
/// a task of none could never end by itself. The member is read with the default a
/// registration that omitted it carries ([`DEFAULT_CONTAINER_ESSENTIAL`]), so a list that
/// declares the member nowhere is a list of essential containers, and only one that marks
/// every container `false` is refused. An EMPTY list is left to the rule about the list
/// describing no container at all.
pub fn essential_container_violation(containers: &[ContainerDefinition]) -> Option<String> {
    let any_essential = containers
        .iter()
        .any(|container| container.essential.unwrap_or(DEFAULT_CONTAINER_ESSENTIAL));
    (!containers.is_empty() && !any_essential).then(|| NO_ESSENTIAL_CONTAINER_MESSAGE.to_string())
}

/// The `ContainerDefinition$user` Amazon ECS materialises on a task's LOG ROUTER — the
/// container that carries a `firelensConfiguration`. The FireLens router runs as the root
/// user, which `user` names by its uid, as the recorded registration carries it.
pub const FIRELENS_ROUTER_USER: &str = "0";

/// Whether `network_mode` maps a container port onto the SAME host port — a static
/// mapping.
///
/// `PortMapping$hostPort`: under `awsvpc` and `host` "the hostPort can either be left
/// blank or set to the same value as the containerPort", while `bridge` binds an open
/// host port of its own choosing. Read both where a mapping is rendered and where a
/// registration is checked, so one rule decides both.
pub fn is_static_port_mapping(network_mode: &str) -> bool {
    network_mode == NETWORK_MODE_AWSVPC || network_mode == NETWORK_MODE_HOST
}

/// The `hostPort` and `protocol` Amazon ECS fills in for a port mapping the
/// registration left partly blank, under `network_mode`.
///
/// `PortMapping$protocol`: "The default is tcp." `PortMapping$hostPort`: under `awsvpc`
/// and `host` "the hostPort can either be left blank or set to the same value as the
/// containerPort" (a STATIC mapping), while under `bridge` omitting it "(or set it to 0)"
/// asks for a port out of the ephemeral range (a DYNAMIC mapping), which is picked when
/// the task is placed. A mapping that declares a `containerPortRange` instead carries no
/// single host port — the doc: "leave this field empty" — so nothing is filled in for it.
/// The `none` network mode never reaches here with a mapping: it "cannot specify port
/// mappings", so `RegisterTaskDefinition` refuses one.
fn defaulted_port_mapping(mapping: &PortMapping, network_mode: &str) -> PortMapping {
    let static_mapping = is_static_port_mapping(network_mode);
    let host_port = match (mapping.host_port, mapping.container_port) {
        (Some(declared), _) => Some(declared),
        (None, _) if mapping.container_port_range.is_some() => None,
        (None, Some(container_port)) if static_mapping => Some(container_port),
        (None, Some(_)) => Some(DYNAMIC_HOST_PORT),
        (None, None) => None,
    };
    PortMapping {
        host_port,
        protocol: Some(
            mapping
                .protocol
                .clone()
                .unwrap_or_else(|| DEFAULT_PORT_PROTOCOL.to_string()),
        ),
        ..mapping.clone()
    }
}

/// The container definitions a registration STORES: the caller's own, with the members
/// Amazon ECS fills in at registration time filled in, so every later read of the
/// revision reports the same rendered definition.
///
/// Three members are rendered here: a port mapping's ([`defaulted_port_mapping`]), the
/// `essential` flag every container of the task is weighed by, and the `user` of a LOG
/// ROUTER. `ContainerDefinition$essential`: "If this parameter is omitted, a container is
/// assumed to be essential" — the stored definition carries the RESOLVED value
/// ([`DEFAULT_CONTAINER_ESSENTIAL`]), so a read of the revision reports which containers
/// its task cannot live without instead of leaving each client to apply the default
/// itself. A container that carries a `firelensConfiguration` is the task's log router
/// ("The FireLens configuration for the container. This is used to specify and configure a
/// log router for container logs"), which Amazon ECS runs as root —
/// [`FIRELENS_ROUTER_USER`] — so the registered definition carries that user when the
/// caller named none. Nothing else is invented for a member the caller left out.
pub fn defaulted_container_definitions(
    containers: &[ContainerDefinition],
    network_mode: &str,
) -> Vec<ContainerDefinition> {
    containers
        .iter()
        .map(|container| ContainerDefinition {
            port_mappings: container.port_mappings.as_ref().map(|mappings| {
                mappings
                    .iter()
                    .map(|mapping| defaulted_port_mapping(mapping, network_mode))
                    .collect()
            }),
            essential: Some(container.essential.unwrap_or(DEFAULT_CONTAINER_ESSENTIAL)),
            user: match (&container.user, &container.firelens_configuration) {
                (Some(user), _) => Some(user.clone()),
                (None, Some(_)) => Some(FIRELENS_ROUTER_USER.to_string()),
                (None, None) => None,
            },
            ..container.clone()
        })
        .collect()
}

/// Whether `volume` declares a volume configuration of its own — one of the six members
/// `Volume`'s own doc names: "Each volume defined in the volume configuration may only
/// specify a `name` and one of either `configuredAtLaunch`, `dockerVolumeConfiguration`,
/// `efsVolumeConfiguration`, `s3filesVolumeConfiguration`,
/// `fsxWindowsFileServerVolumeConfiguration`, or `host`."
///
/// A nested structure counts as declared whenever it is PRESENT, however many of its own
/// members were left out: the structure is what names the volume's type. The one member
/// that is a flag rather than a structure counts only when it is SET —
/// `configuredAtLaunch` "indicates whether the volume should be configured at launch
/// time", so `false` configures nothing and leaves the configuration empty, which is the
/// reading [`Volume::is_configured_at_launch`] already takes of it wherever a launch
/// decides what it has to configure.
fn declares_a_volume_configuration(volume: &Volume) -> bool {
    volume.host.is_some()
        || volume.docker_volume_configuration.is_some()
        || volume.efs_volume_configuration.is_some()
        || volume.s3files_volume_configuration.is_some()
        || volume.fsx_windows_file_server_volume_configuration.is_some()
        || volume.is_configured_at_launch()
}

/// The volumes a registration STORES: the caller's own, with the configuration Amazon ECS
/// fills in for a volume that declared none filled in, so every later read of the revision
/// reports the same volume definition.
///
/// `Volume`'s own doc: "If an empty volume configuration is specified, by default Amazon
/// ECS uses a host volume" — so a volume that named none of the configurations
/// ([`declares_a_volume_configuration`]) is stored as a BIND MOUNT that names no path on
/// the instance, which is `Volume$host`'s documented empty form ("If the `host` parameter
/// is empty, then the Docker daemon assigns a host path for your data volume"), and
/// `HostVolumeProperties`' only member, `sourcePath`, stays absent. A volume that DID
/// declare a configuration is stored exactly as it was declared, with nothing added to it
/// and nothing dropped from it — an all-default nested structure included, since the
/// structure's PRESENCE is what names the volume's type.
pub fn defaulted_volumes(volumes: &[Volume]) -> Vec<Volume> {
    volumes
        .iter()
        .map(|volume| {
            if declares_a_volume_configuration(volume) {
                volume.clone()
            } else {
                Volume {
                    host: Some(HostVolumeProperties::default()),
                    ..volume.clone()
                }
            }
        })
        .collect()
}

impl TaskDefinitionRecord {
    /// The launch types this revision was validated against — `TaskDefinition$
    /// compatibilities`: "Amazon ECS validates the task definition parameters with
    /// those supported by the launch type."
    ///
    /// Derived from the STORED revision and reported in [`COMPATIBILITY_ORDER`]: a launch
    /// type is reported when the revision's parameters meet that launch type's documented
    /// requirements — Fargate needs `awsvpc` ("For Amazon ECS tasks on Fargate, the awsvpc
    /// network mode is required") plus task-level `cpu` and `memory` ("This field is
    /// required for Fargate"); the external (on-premises) launch type has neither `awsvpc`
    /// networking nor the service-to-service networking a NAMED port mapping is addressed
    /// through ([`TaskDefinitionRecord::names_a_port_mapping`]); EC2 supports every network
    /// mode ("For Amazon ECS tasks on
    /// Amazon EC2 Linux instances, any network mode can be used"); and
    /// Fargate additionally
    /// needs a principal for every image fetch the revision's containers need authenticating
    /// ([`TaskDefinitionRecord::pull_needs_execution_role`]), because a Fargate task runs
    /// on capacity Amazon ECS owns and so has no container instance whose own role the
    /// agent could pull under. The capacity Amazon ECS provisions and operates for a
    /// cluster has its own arm beside those ([`TaskDefinitionRecord::admits_managed_instances`]).
    ///
    /// The launch types this list is drawn from are [`COMPATIBILITY_ORDER`], every member
    /// of the `Compatibility` enum. Which launch types a PLACEMENT may name
    /// outright is a further and narrower question ([`PLACEMENT_LAUNCH_TYPES`]), decided
    /// where a `launchType` is checked ([`validate_launch_type`]).
    ///
    /// What the REGISTRATION asked to be validated against (`requiresCompatibilities`) is
    /// reported separately and unchanged: the derived list neither adds a launch type the
    /// revision's parameters do not support nor withholds one they do, so it is never an
    /// echo of the request — and it does not read which capacity providers the account
    /// happens to hold either.
    pub fn compatibilities(&self) -> Vec<String> {
        let awsvpc = self.runs_awsvpc();
        COMPATIBILITY_ORDER
            .iter()
            .filter(|launch_type| match **launch_type {
                // Every revision is validated against the capacity of the caller's own
                // account, whatever network mode it declares ("For Amazon ECS tasks on
                // Amazon EC2 Linux instances, any network mode can be used").
                "EC2" => true,
                "EXTERNAL" => !awsvpc && !self.names_a_port_mapping(),
                "FARGATE" => {
                    awsvpc
                        && self.cpu.is_some()
                        && self.memory.is_some()
                        && !self.pull_needs_execution_role()
                        // And none of its members asks for capacity Fargate has none of
                        // ([`TaskDefinitionRecord::needs_capacity_fargate_lacks`]).
                        && !self.needs_capacity_fargate_lacks()
                }
                "MANAGED_INSTANCES" => self.admits_managed_instances(),
                // Every launch type is classified above by its own documented
                // requirements, so one added to [`COMPATIBILITY_ORDER`] later has to be
                // classified deliberately rather than inheriting a neighbour's rule.
                _ => false,
            })
            .map(|launch_type| (*launch_type).to_string())
            .collect()
    }

    /// Whether the task this revision describes runs with its own elastic network interface
    /// — the `awsvpc` network mode, the one the launch-type arms above and
    /// [`TaskDefinitionRecord::admits_managed_instances`] each read, so the mode is
    /// compared in one place.
    ///
    /// Read off the mode the task RUNS IN rather than the one the registration declared, so
    /// a revision that declared none is weighed as the documented default it runs under ("If
    /// no network mode is specified, the default is `bridge`").
    pub fn runs_awsvpc(&self) -> bool {
        self.network_mode == NETWORK_MODE_AWSVPC
    }

    /// Whether a container of this revision NAMES a port mapping of its own.
    ///
    /// `PortMapping$name` is "the name that you use in the `serviceConnectConfiguration` and
    /// the `vpcLatticeConfigurations` of a service" — a mapping is given one so that the
    /// service-to-service networking Amazon ECS operates can address it. That networking is
    /// served to tasks on capacity Amazon Web Services runs, not to the on-premises
    /// instances the EXTERNAL launch type places on, so a revision naming a mapping is one
    /// those instances cannot run it as registered: RECORDED behaviour is that such a
    /// revision reports EC2 alone where an otherwise identical one reports the external
    /// launch type beside it.
    pub fn names_a_port_mapping(&self) -> bool {
        self.container_definitions
            .iter()
            .flat_map(|container| container.port_mappings.iter().flatten())
            .any(|mapping| {
                mapping
                    .name
                    .as_deref()
                    .is_some_and(|name| !name.trim().is_empty())
            })
    }

    /// Whether this revision was validated against the capacity Amazon ECS provisions and
    /// operates for a cluster — ECS Managed Instances.
    ///
    /// Two conditions, both read off the STORED revision:
    ///
    /// * its task runs under `awsvpc` networking. A task on that capacity is allocated its
    ///   own elastic network interface in the caller's VPC, which is what the mode is for
    ///   ("If the network mode is `awsvpc`, the task is allocated an elastic network
    ///   interface"), so a revision whose task runs in any other mode — the documented
    ///   default, `bridge`, `host` or `none` — is not validated against it.
    /// * it asks for no storage only Fargate presents a task with. Task-level ephemeral
    ///   storage "is used to expand the total amount of ephemeral storage available,
    ///   beyond the default amount, for tasks hosted on Fargate", and its own doc names the
    ///   Fargate platform versions a task declaring it needs, so a revision that asks for it
    ///   was validated against that capacity's storage and not against the instances Amazon
    ///   ECS provisions here. RECORDED behaviour: an `awsvpc` revision that declares none
    ///   reports this launch type, and one that declares it does not.
    ///
    /// What the registration PINNED in `requiresCompatibilities` is not read: that member is
    /// what the registration asked to be VALIDATED against, while this list is what the
    /// revision's own parameters support — recorded `awsvpc` revisions pinned to Fargate
    /// alone report this launch type beside it. Nothing here reads the account's own capacity
    /// providers either: which launch types a revision was validated against is a property of
    /// the revision
    /// ([`ComAmazonawsEcsAmazonec2containerservicev20141113State::holds_managed_instances_capacity`]
    /// is the different question of whether such capacity exists).
    pub fn admits_managed_instances(&self) -> bool {
        self.runs_awsvpc() && self.ephemeral_storage.is_none()
    }

    /// Whether an image this revision's containers run can be fetched only AS the task
    /// execution role, which the revision names none of.
    ///
    /// Amazon ECS pulls an image held in Amazon ECR as "the task execution role that grants
    /// the Amazon ECS container agent permission to make Amazon Web Services API calls on
    /// your behalf" (`TaskDefinition$executionRoleArn`), since that registry serves a pull
    /// only to an authenticated principal ([`needs_execution_role_to_pull`]). On capacity of
    /// the caller's own the agent falls back on the container instance's own IAM role, so
    /// such a revision still runs there; Amazon ECS's own capacity has no such instance,
    /// which is why this is read where a FARGATE compatibility is derived and where a
    /// registration that REQUIRES Fargate is checked.
    pub fn pull_needs_execution_role(&self) -> bool {
        self.execution_role_arn.is_none() && self.pull_needs_authentication()
    }

    /// The `TaskDefinition` every task-definition operation returns, built from what is
    /// stored — never from the request asking for it. The container definitions go
    /// through [`container_definition_view`], so the collections ECS materialises come
    /// back as empty lists rather than as missing keys.
    pub fn view(&self) -> TaskDefinition {
        TaskDefinition {
            task_definition_arn: Some(self.arn.clone()),
            container_definitions: Some(
                self.container_definitions
                    .iter()
                    .map(container_definition_view)
                    .collect(),
            ),
            family: Some(self.family.clone()),
            task_role_arn: self.task_role_arn.clone(),
            execution_role_arn: self.execution_role_arn.clone(),
            // The mode the registration DECLARED, not the one its task runs in: the
            // member carries no default of its own to materialise.
            network_mode: self.declared_network_mode.clone(),
            revision: self.revision,
            volumes: Some(self.volumes.clone()),
            status: Some(self.status.clone()),
            requires_attributes: self.requires_attributes(),
            placement_constraints: Some(self.placement_constraints.clone()),
            compatibilities: Some(self.compatibilities()),
            runtime_platform: self.runtime_platform.clone(),
            // "The task launch types the task definition was validated against" is
            // `compatibilities`, which Amazon ECS DERIVES; `requiresCompatibilities` is
            // what the REGISTRATION asked for, so a registration that asked for nothing
            // surfaces nothing rather than an explicit empty list the caller never sent.
            requires_compatibilities: (!self.requires_compatibilities.is_empty())
                .then(|| self.requires_compatibilities.clone()),
            cpu: self.cpu.clone(),
            memory: self.memory.clone(),
            inference_accelerators: None,
            pid_mode: self.pid_mode.clone(),
            ipc_mode: self.ipc_mode.clone(),
            proxy_configuration: self.proxy_configuration.clone(),
            registered_at: Some(self.registered_at),
            deregistered_at: self.deregistered_at,
            delete_requested_at: self.delete_requested_at,
            // "The principal that registered the task definition", as it was resolved
            // when the registration ran.
            registered_by: Some(self.registered_by.clone()),
            ephemeral_storage: self.ephemeral_storage.clone(),
            enable_fault_injection: self.enable_fault_injection,
            // The configuration the registration set, reported back as it was stored.
            trusted_execution_configuration: self.trusted_execution_configuration.clone(),
            // The status the revision held before THIS call is a property of a call that
            // moved it, not of the stored revision, so a projection that moved nothing
            // reports none ([`TaskDefinitionRecord::transition_view`]).
            previous_status: None,
        }
    }

    /// The same projection, as the response of a call that MOVED this revision's status
    /// reports it: `previousStatus` is the status the revision held when the call arrived,
    /// beside the `status` it holds now.
    ///
    /// `previous_status` is read before the call writes, so a call that found the revision
    /// already in the status it was asked to move it to reports that status at both members
    /// — which is what tells a caller a repeat from the transition it asked for.
    pub fn transition_view(&self, previous_status: &str) -> TaskDefinition {
        TaskDefinition {
            previous_status: Some(previous_status.to_string()),
            ..self.view()
        }
    }
}
