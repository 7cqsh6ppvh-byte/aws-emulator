// SPDX-License-Identifier: CC0-1.0

//! The LAUNCH CONFIGURATION DEFAULTS concern of this service's state: the volume
//! defaults one source server's launches are configured from, which
//! `GetLaunchConfigurationDefaults` reports and `UpdateLaunchConfigurationDefaults`
//! writes.
//!
//! The defaults belong to the SOURCE SERVER they configure — the operations address them
//! by `sourceServerID` and by nothing else — so they are held on the server's own record
//! rather than in a second map keyed the same way. A server nothing has written defaults
//! for carries the service's own: the model's `smallVolumeMaxSize` default of 0 and no
//! volume configuration.

use super::*;

/// The volume defaults one source server's launches are configured from: everything the
/// model's `LaunchConfigurationDefaults`-shaped responses report besides the
/// `sourceServerID` that addresses them.
#[derive(Debug, Clone, Default)]
pub struct LaunchConfigurationDefaults {
    /// The model's `smallVolumeMaxSize` (`PositiveInteger`, range 0.., default 0): the
    /// size up to which a volume takes the small-volume configuration.
    pub small_volume_max_size: i64,
    pub small_volume_configuration: Option<SourceServerVolumeConfiguration>,
    pub large_volume_configuration: Option<SourceServerVolumeConfiguration>,
}

/// A volume configuration as its wire member: the configuration, or absent when none of
/// its fields is set — the rule the model states on both members
/// (`smithy_query(query="operation",operation="GetLaunchConfigurationDefaults")`:
/// "Omitted when none of its fields is set").
///
/// Applied where the defaults are WRITTEN, so the record carries the absence the rule
/// gives rather than an empty structure, and every later read reports it.
pub fn volume_configuration_or_absent(
    configuration: Option<SourceServerVolumeConfiguration>,
) -> Option<SourceServerVolumeConfiguration> {
    configuration.filter(|configuration| {
        configuration.volume_type.is_some()
            || configuration.iops.is_some()
            || configuration.throughput.is_some()
            || configuration.volume_initialization_rate.is_some()
            || configuration.delete_on_termination.is_some()
    })
}

impl ComAmazonawsMgnApplicationmigrationserviceState {
    /// The launch configuration defaults of the source server `source_server_id` names
    /// within `account_id`, or `None` when the id names no source server of this account
    /// — the refusal a read of them owes.
    ///
    /// A server nothing has written defaults for answers the service's own
    /// ([`LaunchConfigurationDefaults::default`]): the member's modelled default and no
    /// volume configuration. A READ, so it stores nothing of its own.
    pub fn launch_configuration_defaults_of(
        &self,
        account_id: &str,
        source_server_id: &str,
    ) -> Option<LaunchConfigurationDefaults> {
        let server = self.source_server_of(account_id, source_server_id)?;
        Some(
            server
                .launch_configuration_defaults
                .clone()
                .unwrap_or_default(),
        )
    }

    /// Write the launch configuration defaults of that source server, answering what the
    /// store now holds for it, or `None` when the id names no source server of this
    /// account.
    ///
    /// The lookup and the write happen in this ONE method, so what the write left is
    /// what every later reader of the same store reports.
    pub fn set_launch_configuration_defaults(
        &mut self,
        account_id: &str,
        source_server_id: &str,
        defaults: LaunchConfigurationDefaults,
    ) -> Option<LaunchConfigurationDefaults> {
        let server = self.source_server_of_mut(account_id, source_server_id)?;
        server.launch_configuration_defaults = Some(defaults);
        server.launch_configuration_defaults.clone()
    }
}
