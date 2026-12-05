// SPDX-License-Identifier: CC0-1.0

//! The DEPLOYMENT an update carries out on an environment's instances: how the
//! environment's configuration has it batched, whether the environment keeps
//! answering while it runs, and the event its landing records.
//!
//! `UpdateEnvironment` "deploys a new application version … in the running
//! environment", and HOW it reaches the instances is the environment's own
//! configuration: `aws:elasticbeanstalk:command` `DeploymentPolicy` chooses
//! between deploying to every instance at once and deploying in batches, with
//! `BatchSize` the "percentage or fixed number of Amazon EC2 instances in the
//! Auto Scaling group on which to simultaneously perform deployments" and
//! `BatchSizeType` saying "whether BatchSize is a fixed number of instances or a
//! percentage of them" (`super::configuration_option_catalog`, this service's
//! own published option descriptions).
//!
//! Two things follow from that choice, and both are what a client picks a policy
//! FOR:
//!
//! * a deployment reaches the instances ONE BATCH AT A TIME, so it takes a batch
//!   per batch of instances rather than finishing at the instant it is asked for
//!   ([`DeploymentBatches`]) — each batch is one [`STATUS_TRANSITION_SPAN`], the
//!   span this emulator gives every change the clock owes, so an environment
//!   deploying in four batches is `Updating` for four of them;
//! * `AllAtOnce` takes every instance out of service together, so the
//!   environment answers NOTHING until the deployment finishes, while a batched
//!   policy keeps the instances outside the running batch in service and the
//!   environment goes on answering ([`InFlightDeployment::keeps_serving`]) —
//!   the availability difference the policies exist for.
//!
//! The deployment is recorded on the environment for exactly as long as it is in
//! flight, beside the status change the clock owes for it, and its landing is
//! what records the event Elastic Beanstalk logs for a version that reached the
//! instances ([`VERSION_DEPLOYED_EVENT`]).

use super::*;

/// The event Elastic Beanstalk records for a deployment that has reached the
/// instances a running environment is made of.
///
/// RECORDED behaviour: the model carries no event text, and this is the sentence
/// the service logs, in full — it has no variable part, so a client scanning
/// `DescribeEvents` for a landed deployment matches it as it stands. It is
/// recorded once per deployment that lands an application version, between the
/// `is starting.`/`completed successfully.` pair of the call that asked for it
/// and dated by the instant the deployment landed.
pub const VERSION_DEPLOYED_EVENT: &str =
    "New application version was deployed to running EC2 instances.";

/// The deployment POLICY and its values are the ones this service's own option
/// catalog publishes ([`OPTION_DEPLOYMENT_POLICY`] and [`DEPLOYMENT_POLICIES`]
/// in [`super::configuration_option_catalog`]): this module reads them and
/// declares none of its own, so the set a configuration may put in force and the
/// set carried out here are one list — and a value that catalog does not publish
/// never reaches a stored configuration
/// ([`super::configuration_setting_validation`]). What this module adds is what
/// each of them DOES: how many batches the deployment takes, and whether the
/// environment keeps answering while it runs ([`DeploymentBatches`]).
///
/// How many batches a policy that stands up a replacement set of instances
/// takes: the set is launched, then the traffic moves onto it.
///
/// CHOSEN: Elastic Beanstalk publishes no number of batches for `Immutable` and
/// `TrafficSplitting` — what it documents is that the new version goes onto
/// fresh instances and the traffic is moved over once they are up, which is the
/// two stages counted here.
const REPLACEMENT_SET_BATCHES: usize = 2;

/// How a deployment is batched over an environment's instances: how many batches
/// it takes, and whether the instances outside the running batch keep serving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeploymentBatches {
    /// How many batches the deployment is carried out in — at least one, since a
    /// deployment that reaches no batch of instances is no deployment.
    pub batches: usize,
    /// Whether the environment answers requests WHILE the deployment runs: true
    /// for every policy that leaves instances in service, false for the one that
    /// takes them all out together.
    pub keeps_serving: bool,
}

impl DeploymentBatches {
    /// How the configuration `settings` has a deployment to `instances`
    /// instances batched.
    ///
    /// The policy decides the shape; `BatchSize` and `BatchSizeType` decide how
    /// many instances one batch of a batched policy covers — a fixed count, or a
    /// percentage of the group, rounded UP so a batch is never empty and the
    /// whole group is covered. An environment the store holds no instances for
    /// is deployed in one batch: there is nothing to divide.
    pub fn of(settings: &[ConfigurationOptionSetting], instances: usize) -> Self {
        let policy = deployment_policy(settings);
        let batched = batch_size(settings, instances);
        let rolling_batches = instances.div_ceil(batched.max(1)).max(1);
        match policy.as_str() {
            DEPLOYMENT_POLICY_ROLLING => Self {
                batches: rolling_batches,
                keeps_serving: true,
            },
            DEPLOYMENT_POLICY_ROLLING_WITH_ADDITIONAL_BATCH => Self {
                // The additional batch is launched beside the group, so it is one
                // batch more than the rolling deployment itself.
                batches: rolling_batches.saturating_add(1),
                keeps_serving: true,
            },
            DEPLOYMENT_POLICY_IMMUTABLE | DEPLOYMENT_POLICY_TRAFFIC_SPLITTING => Self {
                batches: REPLACEMENT_SET_BATCHES,
                keeps_serving: true,
            },
            // "Deploy the new version to all instances simultaneously": one
            // batch, and no instance is left in service while it runs. The
            // documented default, and what a value the catalog does not publish
            // falls back to.
            _ => Self {
                batches: 1,
                keeps_serving: false,
            },
        }
    }

    /// How long the deployment takes: one [`STATUS_TRANSITION_SPAN`] per batch,
    /// which is what makes a batched deployment observable while it runs.
    pub fn duration(&self) -> Duration {
        STATUS_TRANSITION_SPAN.saturating_mul(u32::try_from(self.batches).unwrap_or(1).max(1))
    }
}

/// The deployment policy `settings` puts in force, lower-cased comparisons
/// aside: the value the configuration carries, or
/// [`DEPLOYMENT_POLICY_ALL_AT_ONCE`] — the option's documented default — for a
/// configuration that states none.
fn deployment_policy(settings: &[ConfigurationOptionSetting]) -> String {
    option_value(settings, NAMESPACE_COMMAND, OPTION_DEPLOYMENT_POLICY)
        .map(str::trim)
        .filter(|policy| !policy.is_empty())
        .unwrap_or(DEPLOYMENT_POLICY_ALL_AT_ONCE)
        .to_string()
}

/// How many instances ONE batch of a batched deployment covers, for the
/// configuration `settings` over `instances` instances.
///
/// `BatchSizeType` says which of the two `BatchSize` is: a `Fixed` count of
/// instances, or a `Percentage` of the group — the option's documented default,
/// whose own default is the whole group. A percentage is rounded UP, so a batch
/// is never empty, and a count is held to at least one instance for the same
/// reason.
fn batch_size(settings: &[ConfigurationOptionSetting], instances: usize) -> usize {
    let stated = option_value(settings, NAMESPACE_COMMAND, OPTION_BATCH_SIZE)
        .and_then(|value| value.trim().parse::<usize>().ok());
    let percentage = option_value(settings, NAMESPACE_COMMAND, OPTION_BATCH_SIZE_TYPE)
        .map(str::trim)
        .is_none_or(|kind| kind.eq_ignore_ascii_case(BATCH_SIZE_TYPE_PERCENTAGE));
    let size = match (percentage, stated) {
        (true, Some(share)) => {
            let share = share.min(usize::try_from(MAX_PUBLISHED_BATCH_SIZE).unwrap_or(100));
            (instances * share).div_ceil(100)
        }
        // The default batch size is the whole of the group ("deploy to all of
        // the instances at once"), which is one batch however many there are.
        (true, None) => instances,
        (false, Some(count)) => count,
        (false, None) => instances,
    };
    size.max(1)
}

/// The deployment an environment is CARRYING OUT: how it is batched, and the
/// application version it lands where it lands one.
///
/// Held on the environment for exactly as long as the status change the clock
/// owes for the update, so what the environment ANSWERS while it deploys and
/// what its landing RECORDS are read off one record.
#[derive(Debug, Clone)]
pub struct InFlightDeployment {
    /// How the environment's configuration has this deployment batched.
    pub batches: DeploymentBatches,
    /// The application version this deployment lands, for a deployment that
    /// carries one — `UpdateEnvironment(VersionLabel=…)`, which "deploys the
    /// named application version to the environment". `None` for an update that
    /// deploys only a configuration change, which lands no new release and so
    /// records no deployment event.
    pub version_label: Option<String>,
}

impl InFlightDeployment {
    /// The deployment an update deploying `option_settings` to an environment of
    /// `instances` instances carries out, landing `version_label` where the
    /// request named one.
    ///
    /// The settings are the ones the update DEPLOYS — the configuration this
    /// deployment is carrying out — so a call that chooses a deployment policy
    /// and deploys a version together is carried out under the policy it chose.
    pub fn of(
        option_settings: &[ConfigurationOptionSetting],
        instances: usize,
        version_label: Option<&str>,
    ) -> Self {
        Self {
            batches: DeploymentBatches::of(option_settings, instances),
            version_label: version_label.map(str::to_string),
        }
    }

    /// Whether the environment answers requests while this deployment runs.
    pub fn keeps_serving(&self) -> bool {
        self.batches.keeps_serving
    }

    /// The event this deployment's LANDING records, or `None` for one that lands
    /// no application version: a configuration-only update records the pair of
    /// bookends its call always records and nothing between them.
    pub fn landing_event(&self) -> Option<&'static str> {
        self.version_label
            .as_ref()
            .map(|_| VERSION_DEPLOYED_EVENT)
    }
}

impl Environment {
    /// Whether this environment is OUT OF SERVICE: it is carrying out a
    /// deployment that took every one of its instances out together, so nothing
    /// is left to answer a request until the deployment finishes.
    ///
    /// "AllAtOnce: deploy the new version to all instances simultaneously" —
    /// every instance is updated at the same time, so the application is
    /// unavailable for the duration; a batched policy keeps the instances
    /// outside the running batch in service, and this is then false.
    ///
    /// Asked of a deployment still IN FLIGHT, which is one whose status change
    /// the clock still owes: the record is cleared as that change is
    /// materialised, so an environment that is `Ready` again is in service
    /// whatever policy brought it there.
    pub fn is_out_of_service(&self) -> bool {
        self.pending_status.is_some()
            && self
                .in_flight_deployment
                .as_ref()
                .is_some_and(|deployment| !deployment.keeps_serving())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One configuration over one instance count, and the batching it has.
    struct Row<'a> {
        case: &'a str,
        policy: Option<&'a str>,
        batch_size: Option<&'a str>,
        batch_size_type: Option<&'a str>,
        instances: usize,
        batches: usize,
        keeps_serving: bool,
    }

    fn setting(namespace: &str, name: &str, value: &str) -> ConfigurationOptionSetting {
        ConfigurationOptionSetting {
            resource_name: None,
            namespace: Some(namespace.to_string()),
            option_name: Some(name.to_string()),
            value: Some(value.to_string()),
        }
    }

    /// RULE: a deployment is carried out one batch of instances at a time — the
    /// policy and the batch size the environment's configuration states decide
    /// how many batches that is — and the environment keeps answering while it
    /// runs unless the policy takes every instance out of service at once.
    #[test]
    fn a_deployment_is_batched_by_the_configuration_in_force() {
        // The rows span what the rule generalises over: every policy the
        // catalog publishes, a configuration that states none, both batch size
        // types, a batch size that divides the group and one that does not, a
        // size past the group, and an environment with no instances at all.
        let rows: &[Row<'_>] = &[
            Row {
                case: "the default configuration",
                policy: None,
                batch_size: None,
                batch_size_type: None,
                instances: 4,
                batches: 1,
                keeps_serving: false,
            },
            Row {
                case: "all at once",
                policy: Some(DEPLOYMENT_POLICY_ALL_AT_ONCE),
                batch_size: Some("1"),
                batch_size_type: Some("Fixed"),
                instances: 4,
                batches: 1,
                keeps_serving: false,
            },
            Row {
                case: "rolling, one instance at a time",
                policy: Some(DEPLOYMENT_POLICY_ROLLING),
                batch_size: Some("1"),
                batch_size_type: Some("Fixed"),
                instances: 4,
                batches: 4,
                keeps_serving: true,
            },
            Row {
                case: "rolling, two instances at a time over three",
                policy: Some(DEPLOYMENT_POLICY_ROLLING),
                batch_size: Some("2"),
                batch_size_type: Some("Fixed"),
                instances: 3,
                batches: 2,
                keeps_serving: true,
            },
            Row {
                case: "rolling, a quarter of the group at a time",
                policy: Some(DEPLOYMENT_POLICY_ROLLING),
                batch_size: Some("25"),
                batch_size_type: Some("Percentage"),
                instances: 8,
                batches: 4,
                keeps_serving: true,
            },
            Row {
                case: "rolling, a third of a group that thirds unevenly",
                policy: Some(DEPLOYMENT_POLICY_ROLLING),
                batch_size: Some("30"),
                batch_size_type: Some("Percentage"),
                instances: 10,
                batches: 4,
                keeps_serving: true,
            },
            Row {
                case: "rolling, a batch larger than the group",
                policy: Some(DEPLOYMENT_POLICY_ROLLING),
                batch_size: Some("20"),
                batch_size_type: Some("Fixed"),
                instances: 3,
                batches: 1,
                keeps_serving: true,
            },
            Row {
                case: "rolling with an additional batch",
                policy: Some(DEPLOYMENT_POLICY_ROLLING_WITH_ADDITIONAL_BATCH),
                batch_size: Some("1"),
                batch_size_type: Some("Fixed"),
                instances: 2,
                batches: 3,
                keeps_serving: true,
            },
            Row {
                case: "immutable",
                policy: Some(DEPLOYMENT_POLICY_IMMUTABLE),
                batch_size: None,
                batch_size_type: None,
                instances: 4,
                batches: REPLACEMENT_SET_BATCHES,
                keeps_serving: true,
            },
            Row {
                case: "traffic splitting",
                policy: Some(DEPLOYMENT_POLICY_TRAFFIC_SPLITTING),
                batch_size: None,
                batch_size_type: None,
                instances: 4,
                batches: REPLACEMENT_SET_BATCHES,
                keeps_serving: true,
            },
            Row {
                case: "rolling over an environment holding no instance",
                policy: Some(DEPLOYMENT_POLICY_ROLLING),
                batch_size: Some("1"),
                batch_size_type: Some("Fixed"),
                instances: 0,
                batches: 1,
                keeps_serving: true,
            },
        ];
        for row in rows {
            let mut settings = Vec::new();
            if let Some(policy) = row.policy {
                settings.push(setting(
                    NAMESPACE_COMMAND,
                    OPTION_DEPLOYMENT_POLICY,
                    policy,
                ));
            }
            if let Some(size) = row.batch_size {
                settings.push(setting(NAMESPACE_COMMAND, OPTION_BATCH_SIZE, size));
            }
            if let Some(kind) = row.batch_size_type {
                settings.push(setting(NAMESPACE_COMMAND, OPTION_BATCH_SIZE_TYPE, kind));
            }
            let batched = DeploymentBatches::of(&settings, row.instances);
            assert_eq!(
                batched.batches, row.batches,
                "case {:?}: expected {} batch(es), got {:?}",
                row.case, row.batches, batched
            );
            assert_eq!(
                batched.keeps_serving, row.keeps_serving,
                "case {:?}: expected keeps_serving {}, got {:?}",
                row.case, row.keeps_serving, batched
            );
            // The deployment takes one transition span per batch, so a batched
            // one is observable while it runs.
            assert_eq!(
                batched.duration(),
                STATUS_TRANSITION_SPAN * u32::try_from(row.batches).unwrap_or(1),
                "case {:?}: expected one transition span per batch, got {:?}",
                row.case,
                batched.duration()
            );
        }
    }

    /// RULE: a deployment records the landing event exactly when it lands an
    /// application version.
    #[test]
    fn only_a_deployment_landing_a_version_records_the_landing_event() {
        let settings = Vec::new();
        let with_version = InFlightDeployment::of(&settings, 1, Some("v2"));
        assert_eq!(
            with_version.landing_event(),
            Some(VERSION_DEPLOYED_EVENT),
            "case \"a version deployment\": expected the landing event, got {:?}",
            with_version.landing_event()
        );
        let configuration_only = InFlightDeployment::of(&settings, 1, None);
        assert_eq!(
            configuration_only.landing_event(),
            None,
            "case \"a configuration-only update\": expected no landing event, got {:?}",
            configuration_only.landing_event()
        );
    }
}
