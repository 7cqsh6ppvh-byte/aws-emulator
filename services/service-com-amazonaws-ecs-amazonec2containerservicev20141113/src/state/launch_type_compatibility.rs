// SPDX-License-Identifier: CC0-1.0

//! Which members of a placement the INFRASTRUCTURE it names can serve.
//!
//! # The rule this module implements
//!
//! A `launchType` is "The infrastructure that you run your service on", and the rest of the
//! request says how that infrastructure is to be used. Some of those members only mean
//! something on one of them, so a request pairing them with another is a request Amazon ECS
//! cannot carry out — and it is refused BEFORE anything is created, with the sentence that
//! names the rule it broke:
//!
//! * `FARGATE` is capacity Amazon ECS owns and places on itself. There are no container
//!   instances of the caller's to deploy one task per — which is what the daemon scheduler
//!   does ("The daemon scheduling strategy deploys exactly one task on each active container
//!   instance") — so `schedulingStrategy` `DAEMON` cannot be served on it
//!   ([`DAEMON_ON_FARGATE_MESSAGE`]).
//! * And there are no candidates of the caller's to choose BETWEEN either, so the two members
//!   that say which host a task goes on — `placementConstraints` ("a constraint on task
//!   placement") and `placementStrategy` ("The task placement strategy for a task or
//!   service") — cannot be served on it either; each is refused in its own words
//!   ([`PLACEMENT_STRATEGY_ON_FARGATE_MESSAGE`], [`PLACEMENT_CONSTRAINTS_ON_FARGATE_MESSAGE`]).
//! * A `platformVersion` is "The platform version that your tasks in the service are running
//!   on. A platform version is specified only for tasks using the Fargate launch type", so a
//!   request that names one beside any other launch type names a version of a platform its
//!   tasks never run on ([`platform_version_launch_type_message`]).
//!
//! Keyed on the launch type the REQUEST names, which is what each of those refusals names
//! too: a placement that names a `capacityProviderStrategy` instead says where its tasks run
//! through providers rather than through this member, and no recorded refusal of this API
//! words any of these three rules about one.
//!
//! Nothing here writes and nothing here reads the store: these are questions about ONE
//! request's own members, so every operation that carries them answers them the same way and
//! answers them before it touches anything ([`launch_type_compatibility_violation`]).

use super::*;

/// `InvalidParameterException$message` for a service that asks for the daemon scheduler on
/// Fargate.
///
/// One fixed sentence — the condition is the PAIR of members, so neither value is
/// interpolated — closing on the member the caller has to change, as the recorded refusal of
/// such a create does.
pub const DAEMON_ON_FARGATE_MESSAGE: &str =
    "The daemon scheduling strategy does not support the FARGATE launch type. Change the \
     launch type and try again";

/// `InvalidParameterException$message` for a placement that ORDERS the hosts its tasks take
/// while naming the launch type whose hosts are not the caller's to choose among.
///
/// One fixed sentence, naming none of the entries the request carried: the member says the
/// same thing however many of them it holds.
pub const PLACEMENT_STRATEGY_ON_FARGATE_MESSAGE: &str =
    "Placement strategies are not supported with FARGATE launch type.";

/// `InvalidParameterException$message` for a placement that NARROWS the hosts its tasks take
/// while naming that same launch type — the other of the two members, in the words the
/// recorded refusal of a create that carried it uses.
pub const PLACEMENT_CONSTRAINTS_ON_FARGATE_MESSAGE: &str =
    "Placement constraints are not supported with FARGATE launch type.";

/// `InvalidParameterException$message` for a placement that names a `platformVersion` beside
/// a launch type whose tasks run on no Fargate platform.
///
/// The one variable part is the launch type the request named, which is the member the caller
/// has to change; the version it carried is not in the sentence, since no value of it would
/// have been accepted beside that launch type.
pub fn platform_version_launch_type_message(launch_type: &str) -> String {
    format!("The platform version must be null when specifying an {launch_type} launch type.")
}

/// The refusal a placement earns when a member it carries cannot be served on the launch type
/// it names, or `None` when every member it carries can.
///
/// `scheduling_strategy` is the strategy the request resolves to (`REPLICA` where it names
/// none) and is `None` for a call that has no such member at all; `platform_version`,
/// `placement_constraints` and `placement_strategy` are what the REQUEST carried, so a call
/// that leaves a member out is judged on what the service already holds for it rather than
/// being refused for a pairing it did not ask for.
///
/// The ONE place this service words these three refusals, so `CreateService`, `UpdateService`
/// and `RunTask` cannot drift apart over the same pairing. Weighed before any store is
/// locked: AWS creates nothing for a request it refuses.
pub fn launch_type_compatibility_violation(
    launch_type: Option<&str>,
    scheduling_strategy: Option<&str>,
    platform_version: Option<&str>,
    placement_constraints: &[PlacementConstraint],
    placement_strategy: &[PlacementStrategy],
) -> Option<String> {
    let launch_type = launch_type?;
    if launch_type == LAUNCH_TYPE_FARGATE {
        if scheduling_strategy == Some(SCHEDULING_DAEMON) {
            return Some(DAEMON_ON_FARGATE_MESSAGE.to_string());
        }
        if !placement_strategy.is_empty() {
            return Some(PLACEMENT_STRATEGY_ON_FARGATE_MESSAGE.to_string());
        }
        if !placement_constraints.is_empty() {
            return Some(PLACEMENT_CONSTRAINTS_ON_FARGATE_MESSAGE.to_string());
        }
        return None;
    }
    requested_platform_version(platform_version)
        .map(|_| platform_version_launch_type_message(launch_type))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One `placementConstraints` entry, so a row can say that the request carried one.
    fn constraint() -> PlacementConstraint {
        PlacementConstraint {
            r#type: Some(PLACEMENT_CONSTRAINT_MEMBER_OF.to_string()),
            expression: Some("attribute:ecs.os-type == linux".to_string()),
        }
    }

    /// One `placementStrategy` entry, for the same reason.
    fn strategy() -> PlacementStrategy {
        PlacementStrategy {
            r#type: Some(PLACEMENT_STRATEGY_SPREAD.to_string()),
            field: Some(SPREAD_FIELD_INSTANCE_ID.to_string()),
        }
    }

    /// Each member that only one infrastructure can serve, against each launch type a
    /// placement may name.
    #[test]
    fn a_member_is_refused_by_the_launch_type_that_cannot_serve_it() {
        let empty_constraints: Vec<PlacementConstraint> = Vec::new();
        let empty_strategies: Vec<PlacementStrategy> = Vec::new();
        for launch_type in PLACEMENT_LAUNCH_TYPES {
            let fargate = launch_type == LAUNCH_TYPE_FARGATE;
            let daemon = launch_type_compatibility_violation(
                Some(launch_type),
                Some(SCHEDULING_DAEMON),
                None,
                &empty_constraints,
                &empty_strategies,
            );
            assert_eq!(
                daemon,
                fargate.then(|| DAEMON_ON_FARGATE_MESSAGE.to_string()),
                "case {launch_type:?}: unexpected refusal of the daemon scheduler, got {daemon:?}"
            );
            for (case, constraints, strategies, expected) in [
                (
                    "constraints",
                    vec![constraint()],
                    Vec::new(),
                    PLACEMENT_CONSTRAINTS_ON_FARGATE_MESSAGE,
                ),
                (
                    "strategies",
                    Vec::new(),
                    vec![strategy()],
                    PLACEMENT_STRATEGY_ON_FARGATE_MESSAGE,
                ),
                (
                    "both",
                    vec![constraint()],
                    vec![strategy()],
                    PLACEMENT_STRATEGY_ON_FARGATE_MESSAGE,
                ),
            ] {
                let placed = launch_type_compatibility_violation(
                    Some(launch_type),
                    Some(SCHEDULING_REPLICA),
                    None,
                    &constraints,
                    &strategies,
                );
                assert_eq!(
                    placed,
                    fargate.then(|| expected.to_string()),
                    "case {launch_type:?} with {case}: unexpected refusal of the placement \
                     policy, got {placed:?}"
                );
            }
            let platform = launch_type_compatibility_violation(
                Some(launch_type),
                Some(SCHEDULING_REPLICA),
                Some("1.4.0"),
                &empty_constraints,
                &empty_strategies,
            );
            assert_eq!(
                platform,
                (!fargate).then(|| platform_version_launch_type_message(launch_type)),
                "case {launch_type:?}: unexpected refusal of a platform version, got {platform:?}"
            );
        }
    }

    /// A placement that carries NONE of those members is refused by no launch type, and a
    /// blank platform version names no platform so it is not one either.
    #[test]
    fn a_placement_that_names_none_of_them_is_not_refused() {
        for launch_type in PLACEMENT_LAUNCH_TYPES {
            for platform_version in [None, Some(""), Some("   ")] {
                let violation = launch_type_compatibility_violation(
                    Some(launch_type),
                    Some(SCHEDULING_REPLICA),
                    platform_version,
                    &[],
                    &[],
                );
                assert!(
                    violation.is_none(),
                    "case {launch_type:?} with {platform_version:?}: expected no refusal, got \
                     {violation:?}"
                );
            }
        }
    }

    /// A placement that names NO launch type says where its tasks run some other way, so
    /// none of these three rules is about it.
    #[test]
    fn a_placement_that_names_no_launch_type_is_not_refused() {
        let violation = launch_type_compatibility_violation(
            None,
            Some(SCHEDULING_DAEMON),
            Some("1.4.0"),
            &[constraint()],
            &[strategy()],
        );
        assert!(
            violation.is_none(),
            "expected no refusal where the request names no launch type, got {violation:?}"
        );
    }
}
