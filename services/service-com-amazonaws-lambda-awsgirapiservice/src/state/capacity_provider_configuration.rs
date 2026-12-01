// SPDX-License-Identifier: CC0-1.0

//! The configuration a capacity provider RUNS UNDER, which is what a read of one reports:
//! the values the request stated, and the service's own default for every optional member it
//! left unset.
//!
//! A capacity provider "manages compute resources for Lambda Event Functions", so its
//! scaling, its instance requirements and its telemetry are always in force — a request that
//! names none of them gets Lambda's defaults, not a provider that scales, launches and logs
//! nowhere. A read therefore reports the configuration IN EFFECT rather than an echo of the
//! create request, exactly as a read of a FUNCTION reports its logging configuration
//! ([`super::invocation_logs`]), its architecture ([`super::DEFAULT_ARCHITECTURE`]) and its
//! snapshot setting with the documented defaults.
//!
//! Each default below is stated once, beside what documents it, and read through this one
//! module, so the create's answer, `GetCapacityProvider`, `UpdateCapacityProvider`'s answer
//! and a `ListCapacityProviders` entry cannot disagree about the configuration one provider
//! is running under ([`super::CapacityProviderRecord::reported`] is the single projection
//! they all go through).
//!
//! Only members Lambda holds a default for are filled in: a provider nobody stated a tag
//! propagation or an encryption key for carries neither, because there is no such thing as a
//! default set of propagated tags or a default key — those members stay absent until a caller
//! names them.

use super::{
    CapacityProviderLoggingConfig, CapacityProviderScalingConfig, CapacityProviderTelemetryConfig,
    InstanceRequirements, DEFAULT_ARCHITECTURE, DEFAULT_LOG_LEVEL,
};

/// The `ScalingMode` a capacity provider scales under when the request named none, from the
/// model's `CapacityProviderScalingMode` enum (`smithy_query(query="shape",
/// shape="CapacityProviderScalingMode")`: `Auto | Manual`), whose member is "the scaling mode
/// that determines how the capacity provider responds to changes in demand".
///
/// RECORDED behaviour for the default itself — the model states no default for the member, and
/// AWS is recorded reporting `Auto` for a provider created with no scaling mode of its own
/// (corpus `simparity-wire-aws-v1`, fixtures
/// `lambda-capacity-provider-propagated-tag-key-length-bound` and
/// `list-capacity-providers-state-filter-enum-values`). It is also the only one of the two
/// values that needs no further instruction: the provider answers changes in demand itself
/// until a caller asks for `Manual`.
pub const DEFAULT_CAPACITY_PROVIDER_SCALING_MODE: &str = "Auto";

/// The prefix of the CloudWatch log group a capacity provider logs to by default, from the
/// model's own `CapacityProviderLoggingConfig$LogGroup` documentation: "By default, Lambda
/// capacity providers send logs to a default log group named
/// `/aws/lambda/capacity-provider/<capacity provider name>`."
const DEFAULT_LOG_GROUP_PREFIX: &str = "/aws/lambda/capacity-provider/";

/// The default CloudWatch log group of the capacity provider `name`; see
/// [`DEFAULT_LOG_GROUP_PREFIX`] for the sentence that states it.
///
/// It is the capacity-provider counterpart of [`super::default_log_group`], which is the same
/// reading for a function.
#[must_use]
pub fn capacity_provider_default_log_group(name: &str) -> String {
    format!("{DEFAULT_LOG_GROUP_PREFIX}{name}")
}

/// The `CapacityProviderScalingConfig` a provider is scaling under: the one it was configured
/// with, with [`DEFAULT_CAPACITY_PROVIDER_SCALING_MODE`] where it names no mode.
///
/// The two other members carry no service default — a vCPU ceiling and a set of scaling
/// policies are either configured or not — so they are reported exactly as stored.
#[must_use]
pub fn reported_scaling_config(
    stored: Option<&CapacityProviderScalingConfig>,
) -> CapacityProviderScalingConfig {
    CapacityProviderScalingConfig {
        max_v_cpu_count: stored.and_then(|config| config.max_v_cpu_count),
        scaling_mode: Some(
            stored
                .and_then(|config| config.scaling_mode.clone())
                .filter(|mode| !mode.is_empty())
                .unwrap_or_else(|| DEFAULT_CAPACITY_PROVIDER_SCALING_MODE.to_string()),
        ),
        scaling_policies: stored.and_then(|config| config.scaling_policies.clone()),
    }
}

/// The `InstanceRequirements` a provider launches compute under: the ones it was configured
/// with, with the single architecture entry defaulted to [`super::DEFAULT_ARCHITECTURE`]
/// where it names none.
///
/// `Architectures` is "a list of supported CPU architectures for compute instances", modelled
/// `@length(min: 1, max: 1)` — one architecture, always one in force — and x86_64 is the
/// architecture Lambda documents as its default for the instruction set a workload runs on.
/// The allowed and excluded instance-type sets have no default: "if not specified, all
/// compatible instance types are allowed", which is the absent member itself.
#[must_use]
pub fn reported_instance_requirements(
    stored: Option<&InstanceRequirements>,
) -> InstanceRequirements {
    InstanceRequirements {
        architectures: Some(
            stored
                .and_then(|requirements| requirements.architectures.clone())
                .filter(|architectures| !architectures.is_empty())
                .unwrap_or_else(|| vec![DEFAULT_ARCHITECTURE.to_string()]),
        ),
        allowed_instance_types: stored
            .and_then(|requirements| requirements.allowed_instance_types.clone()),
        excluded_instance_types: stored
            .and_then(|requirements| requirements.excluded_instance_types.clone()),
    }
}

/// The `CapacityProviderTelemetryConfig` a provider's logs are delivered under: the one it was
/// configured with, with the log group defaulted to
/// [`capacity_provider_default_log_group`] and the system log level to
/// [`super::DEFAULT_LOG_LEVEL`] where it names neither.
///
/// Both halves are filters that are always in force — the provider logs somewhere, at some
/// level of detail — so a caller reading a provider back is told the group its records land
/// in and the level they are filtered at, the same way a read of a function reports its own
/// logging configuration ([`super::configured_log_group`],
/// [`super::configured_system_log_level`]). An empty group names no group, so it is the
/// default one too, exactly as it is for a function.
#[must_use]
pub fn reported_telemetry_config(
    stored: Option<&CapacityProviderTelemetryConfig>,
    name: &str,
) -> CapacityProviderTelemetryConfig {
    let logging = stored.and_then(|telemetry| telemetry.logging_config.as_ref());
    CapacityProviderTelemetryConfig {
        logging_config: Some(CapacityProviderLoggingConfig {
            system_log_level: Some(
                logging
                    .and_then(|logging| logging.system_log_level.clone())
                    .filter(|level| !level.is_empty())
                    .unwrap_or_else(|| DEFAULT_LOG_LEVEL.to_string()),
            ),
            log_group: Some(
                logging
                    .and_then(|logging| logging.log_group.clone())
                    .filter(|group| !group.is_empty())
                    .unwrap_or_else(|| capacity_provider_default_log_group(name)),
            ),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the scaling mode in effect is the one configured, and the service default where
    /// none is.
    #[test]
    fn the_scaling_mode_is_the_configured_one_and_otherwise_the_default() {
        // (the case, what was stored, the mode in effect)
        let rows: Vec<(&str, Option<CapacityProviderScalingConfig>, &str)> = vec![
            ("no scaling configuration at all", None, "Auto"),
            (
                "a scaling configuration naming no mode",
                Some(CapacityProviderScalingConfig {
                    max_v_cpu_count: Some(12),
                    scaling_mode: None,
                    scaling_policies: None,
                }),
                "Auto",
            ),
            (
                "a scaling configuration naming the default mode itself",
                Some(CapacityProviderScalingConfig {
                    max_v_cpu_count: None,
                    scaling_mode: Some("Auto".to_string()),
                    scaling_policies: None,
                }),
                "Auto",
            ),
            (
                "a scaling configuration naming the other mode the enum declares",
                Some(CapacityProviderScalingConfig {
                    max_v_cpu_count: None,
                    scaling_mode: Some("Manual".to_string()),
                    scaling_policies: None,
                }),
                "Manual",
            ),
        ];
        for (case, stored, expected) in rows {
            let reported = reported_scaling_config(stored.as_ref());
            assert_eq!(
                reported.scaling_mode.as_deref(),
                Some(expected),
                "case {case:?}: expected the scaling mode {expected:?}, got {:?}",
                reported.scaling_mode
            );
            // Nothing beside the mode is invented: the vCPU ceiling is reported as stored.
            assert_eq!(
                reported.max_v_cpu_count,
                stored.as_ref().and_then(|config| config.max_v_cpu_count),
                "case {case:?}: the vCPU ceiling must be reported exactly as stored"
            );
        }
    }

    /// RULE: the architecture in effect is the one configured, and the documented default
    /// where none is; the instance-type sets carry no default.
    #[test]
    fn the_architecture_is_the_configured_one_and_otherwise_the_documented_default() {
        // (the case, what was stored, the architectures in effect)
        let rows: Vec<(&str, Option<InstanceRequirements>, Vec<&str>)> = vec![
            ("no instance requirements at all", None, vec!["x86_64"]),
            (
                "instance requirements naming no architecture",
                Some(InstanceRequirements {
                    architectures: None,
                    allowed_instance_types: Some(vec!["c7g.large".to_string()]),
                    excluded_instance_types: None,
                }),
                vec!["x86_64"],
            ),
            (
                "instance requirements naming the default architecture itself",
                Some(InstanceRequirements {
                    architectures: Some(vec!["x86_64".to_string()]),
                    allowed_instance_types: None,
                    excluded_instance_types: None,
                }),
                vec!["x86_64"],
            ),
            (
                "instance requirements naming the other architecture the enum declares",
                Some(InstanceRequirements {
                    architectures: Some(vec!["arm64".to_string()]),
                    allowed_instance_types: None,
                    excluded_instance_types: Some(vec!["t2.nano".to_string()]),
                }),
                vec!["arm64"],
            ),
        ];
        for (case, stored, expected) in rows {
            let reported = reported_instance_requirements(stored.as_ref());
            let architectures = reported.architectures.clone().unwrap_or_default();
            assert_eq!(
                architectures, expected,
                "case {case:?}: expected the architectures {expected:?}, got {architectures:?}"
            );
            assert_eq!(
                reported.allowed_instance_types,
                stored
                    .as_ref()
                    .and_then(|requirements| requirements.allowed_instance_types.clone()),
                "case {case:?}: the allowed instance types must be reported exactly as stored"
            );
            assert_eq!(
                reported.excluded_instance_types,
                stored
                    .as_ref()
                    .and_then(|requirements| requirements.excluded_instance_types.clone()),
                "case {case:?}: the excluded instance types must be reported exactly as stored"
            );
        }
    }

    /// RULE: the log group and system log level in effect are the configured ones, and the
    /// documented defaults where none are — including for a member stated as the empty
    /// string, which names neither a group nor a level.
    #[test]
    fn the_telemetry_is_the_configured_one_and_otherwise_the_documented_defaults() {
        /// One telemetry configuration carrying `level` and `group`.
        fn telemetry(level: Option<&str>, group: Option<&str>) -> CapacityProviderTelemetryConfig {
            CapacityProviderTelemetryConfig {
                logging_config: Some(CapacityProviderLoggingConfig {
                    system_log_level: level.map(str::to_string),
                    log_group: group.map(str::to_string),
                }),
            }
        }

        // (the case, what was stored, the level in effect, the group in effect)
        let rows: Vec<(&str, Option<CapacityProviderTelemetryConfig>, &str, &str)> = vec![
            (
                "no telemetry configuration at all",
                None,
                "INFO",
                "/aws/lambda/capacity-provider/orders",
            ),
            (
                "a telemetry configuration with no logging configuration",
                Some(CapacityProviderTelemetryConfig {
                    logging_config: None,
                }),
                "INFO",
                "/aws/lambda/capacity-provider/orders",
            ),
            (
                "a logging configuration naming neither half",
                Some(telemetry(None, None)),
                "INFO",
                "/aws/lambda/capacity-provider/orders",
            ),
            (
                "a logging configuration naming only a group",
                Some(telemetry(None, Some("/custom/orders"))),
                "INFO",
                "/custom/orders",
            ),
            (
                "a logging configuration naming only the highest level of detail",
                Some(telemetry(Some("DEBUG"), None)),
                "DEBUG",
                "/aws/lambda/capacity-provider/orders",
            ),
            (
                "a logging configuration naming the lowest level and a group",
                Some(telemetry(Some("WARN"), Some("orders-logs"))),
                "WARN",
                "orders-logs",
            ),
            (
                "a group stated as the empty string, which names none",
                Some(telemetry(Some("INFO"), Some(""))),
                "INFO",
                "/aws/lambda/capacity-provider/orders",
            ),
        ];
        for (case, stored, level, group) in rows {
            let reported = reported_telemetry_config(stored.as_ref(), "orders");
            let logging = reported
                .logging_config
                .clone()
                .unwrap_or_else(|| panic!("case {case:?}: a provider's logging is always in force"));
            assert_eq!(
                (
                    logging.system_log_level.as_deref(),
                    logging.log_group.as_deref()
                ),
                (Some(level), Some(group)),
                "case {case:?}: expected the level {level:?} and the group {group:?}, got {:?}",
                logging
            );
        }
    }
}
