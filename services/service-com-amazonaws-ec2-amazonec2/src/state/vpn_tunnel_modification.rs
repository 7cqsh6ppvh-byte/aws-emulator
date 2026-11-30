// SPDX-License-Identifier: CC0-1.0

//! What MODIFYING the options of ONE tunnel of a Site-to-Site VPN connection consists of: the
//! tunnel options the request's members leave the tunnel with, the bytes one tunnel holds, and
//! the one write path that stores the result and rebuilds the configuration document the
//! connection hands its network administrator.
//!
//! Split out of the [`crate::state`] module root so each file holds one concern, and
//! re-exported from it, so a handler reaches these as `crate::state::<item>` like every other
//! primitive there. MAKING a connection and its tunnels lives in `vpn_connection_creation`,
//! whose published bounds and refusal wordings this module reuses rather than restating; the
//! connection record itself and its states live in `nat_gateways_and_vpn_connections`.
//!
//! A modify is a MERGE, not a create: "you can modify multiple options for a tunnel in a
//! single request" (`ModifyVpnTunnelOptions`), so each member the request names replaces the
//! one the tunnel holds and every member it leaves out keeps the value the tunnel is already
//! running with. What the resulting tunnel must then satisfy is every constraint its own
//! members publish, including the ones that relate two members
//! (`ModifyVpnTunnelOptionsSpecification$Phase2LifetimeSeconds` "must be less than the value
//! for `Phase1LifetimeSeconds`"), because those hold of the tunnel as it will run rather than
//! of the request in isolation.

use super::*;
use crate::ops::types::{
    CloudWatchLogOptions, IKEVersionsListValue, ModifyVpnTunnelOptionsSpecification,
    Phase1DHGroupNumbersListValue, Phase1EncryptionAlgorithmsListValue,
    Phase1IntegrityAlgorithmsListValue, Phase2DHGroupNumbersListValue,
    Phase2EncryptionAlgorithmsListValue, Phase2IntegrityAlgorithmsListValue, TunnelOption,
    VpnTunnelLogOptions,
};

/// The caller-chosen bytes ONE stored tunnel holds: its inside blocks, its pre-shared key and
/// the log group ARNs it logs to — the per-tunnel part of
/// [`vpn_connection_payload_bytes`], which is what a create charges for the same tunnel.
///
/// Read by the modify path on both sides of the replacement, so the store's byte budget sees
/// the NET change a modify makes rather than a second full charge.
pub fn vpn_tunnel_payload_bytes(tunnel: &TunnelOption) -> usize {
    let text = |value: &Option<String>| value.as_deref().map_or(0, str::len);
    let mut bytes = text(&tunnel.tunnel_inside_cidr)
        .saturating_add(text(&tunnel.tunnel_inside_ipv6_cidr))
        .saturating_add(text(&tunnel.pre_shared_key));
    if let Some(log_options) = tunnel
        .log_options
        .as_ref()
        .and_then(|options| options.cloud_watch_log_options.as_ref())
    {
        bytes = bytes
            .saturating_add(text(&log_options.log_group_arn))
            .saturating_add(text(&log_options.bgp_log_group_arn));
    }
    bytes
}

/// The tunnel `held` will be running with once the options `requested` names have been applied
/// to it — or the one refusal a value outside what its member publishes earns.
///
/// Every member the request names replaces the held one; every member it leaves out is the
/// tunnel's own. The result is then held to each constraint its members publish, so a request
/// that moves one member out from under another's bound is refused rather than stored: the
/// bounds relate the values the tunnel RUNS with, not the ones one request happened to carry.
/// `ipv6_tunnels` is the connection's `TunnelInsideIpVersion`, which decides which of the two
/// inside blocks a tunnel of it carries.
pub fn modified_tunnel_option<E>(
    held: &TunnelOption,
    requested: &ModifyVpnTunnelOptionsSpecification,
    ipv6_tunnels: bool,
) -> Result<TunnelOption, Scaffolded<E>> {
    // The inside block of the family the connection's tunnels carry. A block of the OTHER
    // family describes no address this tunnel has, so it is refused rather than stored
    // alongside — the same reading of the two members the create path makes, since the
    // connection has one `TunnelInsideIpVersion` and a modify does not change it.
    if !ipv6_tunnels && requested.tunnel_inside_ipv6_cidr.is_some() {
        return Err(invalid_parameter_combination(
            "tunnelInsideIpv6Cidr names the inside addresses of a tunnel that processes IPv6 \
             traffic, so it cannot be given for a connection whose tunnelInsideIpVersion is \
             ipv4",
        ));
    }
    if ipv6_tunnels && requested.tunnel_inside_cidr.is_some() {
        return Err(invalid_parameter_combination(
            "tunnelInsideCidr names the inside addresses of a tunnel that processes IPv4 \
             traffic, so it cannot be given for a connection whose tunnelInsideIpVersion is \
             ipv6",
        ));
    }
    let tunnel_inside_cidr = match requested.tunnel_inside_cidr.as_deref() {
        Some(requested) => Some(requested_tunnel_inside_cidr(requested)?),
        None => held.tunnel_inside_cidr.clone(),
    };
    let tunnel_inside_ipv6_cidr = match requested.tunnel_inside_ipv6_cidr.as_deref() {
        Some(requested) => Some(requested_tunnel_inside_ipv6_cidr(requested)?),
        None => held.tunnel_inside_ipv6_cidr.clone(),
    };

    // "The pre-shared key (PSK) to establish initial authentication between the virtual
    // private gateway and the customer gateway" (`PreSharedKey`), held to the charset and
    // length its own member publishes — never echoed back, since it is the secret the two
    // ends authenticate with.
    let pre_shared_key = requested
        .pre_shared_key
        .clone()
        .or_else(|| held.pre_shared_key.clone());
    if let Some(pre_shared_key) = pre_shared_key.as_deref() {
        if !pre_shared_key_is_well_formed(pre_shared_key) {
            return Err(invalid_vpn_option_form(
                "preSharedKey",
                &pre_shared_key_expectation(),
            ));
        }
    }

    let phase1_lifetime_seconds = requested
        .phase1_lifetime_seconds
        .or(held.phase1_lifetime_seconds)
        .unwrap_or(DEFAULT_PHASE1_LIFETIME_SECONDS);
    if !PHASE1_LIFETIME_SECONDS.contains(&phase1_lifetime_seconds) {
        return Err(bounded_value(
            "phase1LifetimeSeconds",
            phase1_lifetime_seconds,
            *PHASE1_LIFETIME_SECONDS.start(),
            *PHASE1_LIFETIME_SECONDS.end(),
        ));
    }
    let phase2_lifetime_seconds = requested
        .phase2_lifetime_seconds
        .or(held.phase2_lifetime_seconds)
        .unwrap_or(DEFAULT_PHASE2_LIFETIME_SECONDS);
    if !PHASE2_LIFETIME_SECONDS.contains(&phase2_lifetime_seconds) {
        return Err(bounded_value(
            "phase2LifetimeSeconds",
            phase2_lifetime_seconds,
            *PHASE2_LIFETIME_SECONDS.start(),
            *PHASE2_LIFETIME_SECONDS.end(),
        ));
    }
    // "The value must be less than the value for `Phase1LifetimeSeconds`"
    // (`Phase2LifetimeSeconds`): phase 2 is renegotiated inside the phase 1 session, so the
    // two values the tunnel ends up with have to stand in that relation however the request
    // reached them — by naming one of them, both, or neither.
    if phase2_lifetime_seconds >= phase1_lifetime_seconds {
        return Err(invalid_vpn_option_value(
            "phase2LifetimeSeconds",
            &phase2_lifetime_seconds,
            &format!("a value below phase1LifetimeSeconds ({phase1_lifetime_seconds})"),
        ));
    }
    let rekey_margin_time_seconds = requested
        .rekey_margin_time_seconds
        .or(held.rekey_margin_time_seconds)
        .unwrap_or(DEFAULT_REKEY_MARGIN_TIME_SECONDS);
    // "A value between 60 and half of `Phase2LifetimeSeconds`" (`RekeyMarginTimeSeconds`):
    // the upper bound is the phase 2 lifetime the tunnel ends up with, not a constant.
    let max_rekey_margin_time_seconds = phase2_lifetime_seconds / 2;
    if rekey_margin_time_seconds < MIN_REKEY_MARGIN_TIME_SECONDS
        || rekey_margin_time_seconds > max_rekey_margin_time_seconds
    {
        return Err(bounded_value(
            "rekeyMarginTimeSeconds",
            rekey_margin_time_seconds,
            MIN_REKEY_MARGIN_TIME_SECONDS,
            max_rekey_margin_time_seconds,
        ));
    }
    let rekey_fuzz_percentage = requested
        .rekey_fuzz_percentage
        .or(held.rekey_fuzz_percentage)
        .unwrap_or(DEFAULT_REKEY_FUZZ_PERCENTAGE);
    if !REKEY_FUZZ_PERCENTAGE.contains(&rekey_fuzz_percentage) {
        return Err(bounded_value(
            "rekeyFuzzPercentage",
            rekey_fuzz_percentage,
            *REKEY_FUZZ_PERCENTAGE.start(),
            *REKEY_FUZZ_PERCENTAGE.end(),
        ));
    }
    let replay_window_size = requested
        .replay_window_size
        .or(held.replay_window_size)
        .unwrap_or(DEFAULT_REPLAY_WINDOW_SIZE);
    if !REPLAY_WINDOW_SIZE.contains(&replay_window_size) {
        return Err(bounded_value(
            "replayWindowSize",
            replay_window_size,
            *REPLAY_WINDOW_SIZE.start(),
            *REPLAY_WINDOW_SIZE.end(),
        ));
    }
    let dpd_timeout_seconds = requested
        .dpd_timeout_seconds
        .or(held.dpd_timeout_seconds)
        .unwrap_or(DEFAULT_DPD_TIMEOUT_SECONDS);
    if dpd_timeout_seconds < MIN_DPD_TIMEOUT_SECONDS {
        return Err(invalid_vpn_option_value(
            "dpdTimeoutSeconds",
            &dpd_timeout_seconds,
            &format!("a value of at least {MIN_DPD_TIMEOUT_SECONDS}"),
        ));
    }
    let dpd_timeout_action = requested
        .dpd_timeout_action
        .clone()
        .or_else(|| held.dpd_timeout_action.clone())
        .unwrap_or_else(|| DEFAULT_DPD_TIMEOUT_ACTION.to_string());
    if !DPD_TIMEOUT_ACTIONS.contains(&dpd_timeout_action.as_str()) {
        return Err(one_of_value(
            "dpdTimeoutAction",
            &dpd_timeout_action,
            &DPD_TIMEOUT_ACTIONS,
        ));
    }
    let startup_action = requested
        .startup_action
        .clone()
        .or_else(|| held.startup_action.clone())
        .unwrap_or_else(|| DEFAULT_STARTUP_ACTION.to_string());
    if !STARTUP_ACTIONS.contains(&startup_action.as_str()) {
        return Err(one_of_value(
            "startupAction",
            &startup_action,
            &STARTUP_ACTIONS,
        ));
    }
    // The IKE versions the tunnel is left permitting, settled before the additional key
    // exchange rounds below: whether a `required` round may be asked for is read off them.
    let ike_versions = permitted_text(
        "ikeVersion",
        text_values(requested.ike_versions.as_deref(), |value| value.value.clone())
            .or_else(|| text_values(held.ike_versions.as_deref(), |value| value.value.clone())),
        &IKE_VERSIONS,
    )?;

    Ok(TunnelOption {
        // The outside address names the tunnel this call is about, so a modify cannot move
        // it: it is the service's own, assigned when the tunnel was brought up.
        outside_ip_address: held.outside_ip_address.clone(),
        tunnel_inside_cidr,
        tunnel_inside_ipv6_cidr,
        pre_shared_key,
        phase1_lifetime_seconds: Some(phase1_lifetime_seconds),
        phase2_lifetime_seconds: Some(phase2_lifetime_seconds),
        rekey_margin_time_seconds: Some(rekey_margin_time_seconds),
        rekey_fuzz_percentage: Some(rekey_fuzz_percentage),
        replay_window_size: Some(replay_window_size),
        dpd_timeout_seconds: Some(dpd_timeout_seconds),
        dpd_timeout_action: Some(dpd_timeout_action),
        phase1_encryption_algorithms: Some(
            permitted_text(
                "phase1EncryptionAlgorithm",
                text_values(requested.phase1_encryption_algorithms.as_deref(), |value| {
                    value.value.clone()
                })
                .or_else(|| {
                    text_values(held.phase1_encryption_algorithms.as_deref(), |value| {
                        value.value.clone()
                    })
                }),
                &VPN_ENCRYPTION_ALGORITHMS,
            )?
            .into_iter()
            .map(|value| Phase1EncryptionAlgorithmsListValue { value: Some(value) })
            .collect(),
        ),
        phase2_encryption_algorithms: Some(
            permitted_text(
                "phase2EncryptionAlgorithm",
                text_values(requested.phase2_encryption_algorithms.as_deref(), |value| {
                    value.value.clone()
                })
                .or_else(|| {
                    text_values(held.phase2_encryption_algorithms.as_deref(), |value| {
                        value.value.clone()
                    })
                }),
                &VPN_ENCRYPTION_ALGORITHMS,
            )?
            .into_iter()
            .map(|value| Phase2EncryptionAlgorithmsListValue { value: Some(value) })
            .collect(),
        ),
        phase1_integrity_algorithms: Some(
            permitted_text(
                "phase1IntegrityAlgorithm",
                text_values(requested.phase1_integrity_algorithms.as_deref(), |value| {
                    value.value.clone()
                })
                .or_else(|| {
                    text_values(held.phase1_integrity_algorithms.as_deref(), |value| {
                        value.value.clone()
                    })
                }),
                &VPN_INTEGRITY_ALGORITHMS,
            )?
            .into_iter()
            .map(|value| Phase1IntegrityAlgorithmsListValue { value: Some(value) })
            .collect(),
        ),
        phase2_integrity_algorithms: Some(
            permitted_text(
                "phase2IntegrityAlgorithm",
                text_values(requested.phase2_integrity_algorithms.as_deref(), |value| {
                    value.value.clone()
                })
                .or_else(|| {
                    text_values(held.phase2_integrity_algorithms.as_deref(), |value| {
                        value.value.clone()
                    })
                }),
                &VPN_INTEGRITY_ALGORITHMS,
            )?
            .into_iter()
            .map(|value| Phase2IntegrityAlgorithmsListValue { value: Some(value) })
            .collect(),
        ),
        phase1_dh_group_numbers: Some(
            permitted_numbers(
                "phase1DHGroupNumber",
                number_values(requested.phase1_dh_group_numbers.as_deref(), |value| {
                    value.value
                })
                .or_else(|| {
                    number_values(held.phase1_dh_group_numbers.as_deref(), |value| value.value)
                }),
                &PHASE1_DH_GROUP_NUMBERS,
            )?
            .into_iter()
            .map(|value| Phase1DHGroupNumbersListValue { value: Some(value) })
            .collect(),
        ),
        phase2_dh_group_numbers: Some(
            permitted_numbers(
                "phase2DHGroupNumber",
                number_values(requested.phase2_dh_group_numbers.as_deref(), |value| {
                    value.value
                })
                .or_else(|| {
                    number_values(held.phase2_dh_group_numbers.as_deref(), |value| value.value)
                }),
                &PHASE2_DH_GROUP_NUMBERS,
            )?
            .into_iter()
            .map(|value| Phase2DHGroupNumbersListValue { value: Some(value) })
            .collect(),
        ),
        ike_versions: Some(
            ike_versions
                .iter()
                .cloned()
                .map(|value| IKEVersionsListValue { value: Some(value) })
                .collect(),
        ),
        startup_action: Some(startup_action),
        log_options: Some(VpnTunnelLogOptions {
            cloud_watch_log_options: Some(modified_log_options(held, requested)),
        }),
        enable_tunnel_lifecycle_control: requested
            .enable_tunnel_lifecycle_control
            .or(held.enable_tunnel_lifecycle_control),
        // "The permitted additional key exchange rounds for the VPN tunnel"
        // (`TunnelOption$Phase1AdditionalKeyExchanges` / `$Phase2AdditionalKeyExchanges`):
        // the rounds the request names, read through the one reader of that member, and the
        // tunnel's own for a phase the request names none for — the rule every other list of
        // a modified tunnel follows.
        phase1_additional_key_exchanges: match permitted_additional_key_exchanges(
            "phase1AdditionalKeyExchange",
            requested.phase1_additional_key_exchanges.as_deref(),
            &ike_versions,
        )? {
            None => held.phase1_additional_key_exchanges.clone(),
            given => given,
        },
        phase2_additional_key_exchanges: match permitted_additional_key_exchanges(
            "phase2AdditionalKeyExchange",
            requested.phase2_additional_key_exchanges.as_deref(),
            &ike_versions,
        )? {
            None => held.phase2_additional_key_exchanges.clone(),
            given => given,
        },
    })
}

/// The entries of one of a tunnel's option lists as the text each carries, or `None` when the
/// list itself was not given — which is how "the request named no list for this parameter" is
/// told apart from "it narrowed the list".
fn text_values<T>(
    values: Option<&[T]>,
    value: fn(&T) -> Option<String>,
) -> Option<Vec<Option<String>>> {
    values.map(|values| values.iter().map(value).collect())
}

/// [`text_values`] for the two lists whose values are Diffie-Hellman group NUMBERS.
fn number_values<T>(values: Option<&[T]>, value: fn(&T) -> Option<i32>) -> Option<Vec<Option<i32>>> {
    values.map(|values| values.iter().map(value).collect())
}

/// The CloudWatch logging the tunnel is left with: each member the request names, and the
/// tunnel's own for the ones it does not.
///
/// "Options for logging VPN tunnel activity" (`LogOptions`) is a nested structure, and a
/// modify names the members inside it the same way it names the members beside it, so naming
/// the log group a tunnel sends to does not turn its BGP logging off.
fn modified_log_options(
    held: &TunnelOption,
    requested: &ModifyVpnTunnelOptionsSpecification,
) -> CloudWatchLogOptions {
    let held = held
        .log_options
        .as_ref()
        .and_then(|options| options.cloud_watch_log_options.clone())
        .unwrap_or_default();
    let requested = requested
        .log_options
        .as_ref()
        .and_then(|options| options.cloud_watch_log_options.clone())
        .unwrap_or_default();
    CloudWatchLogOptions {
        log_enabled: requested.log_enabled.or(held.log_enabled),
        log_group_arn: requested.log_group_arn.or(held.log_group_arn),
        log_output_format: requested.log_output_format.or(held.log_output_format),
        bgp_log_enabled: requested.bgp_log_enabled.or(held.bgp_log_enabled),
        bgp_log_group_arn: requested.bgp_log_group_arn.or(held.bgp_log_group_arn),
        bgp_log_output_format: requested
            .bgp_log_output_format
            .or(held.bgp_log_output_format),
    }
}

/// The one write path for a MODIFIED tunnel.
impl ComAmazonawsEc2Amazonec2State {
    /// Put `tunnel` in place of the tunnel of `vpn_connection_id` addressed the same way, and
    /// answer the connection as it now stands — or `None` when this account holds no such
    /// connection, or it has no tunnel at that address, in which case nothing was written.
    ///
    /// The ONE write path for a modified tunnel, so everything that follows from a tunnel's
    /// options happens here rather than at a handler: the bytes the store accounts for move by
    /// the difference between the tunnel stored and the one replaced, and the customer gateway
    /// configuration document is rebuilt from the connection as it now stands, so what the
    /// caller hands its network administrator describes the options the tunnel is really
    /// running with. The connection's own state is left exactly as it was: modifying a
    /// tunnel's options replaces that tunnel's endpoint, which neither creates nor deletes the
    /// connection.
    pub fn put_modified_vpn_tunnel(
        &mut self,
        vpn_connection_id: &str,
        tunnel: TunnelOption,
    ) -> Option<&VpnConnectionRecord> {
        let outside_ip_address = tunnel.outside_ip_address.clone()?;
        let held = self
            .vpn_connections
            .get_mut(vpn_connection_id)?
            .view
            .options
            .as_mut()?
            .tunnel_options
            .as_mut()?
            .iter_mut()
            .find(|held| held.outside_ip_address.as_deref() == Some(&outside_ip_address))?;
        let refund = vpn_tunnel_payload_bytes(held);
        let charge = vpn_tunnel_payload_bytes(&tunnel);
        *held = tunnel;
        self.release_stored_bytes(refund);
        self.add_stored_bytes(charge);
        let view = self.vpn_connections.get(vpn_connection_id)?.view.clone();
        let configuration = self.customer_gateway_configuration(&view);
        let record = self.vpn_connections.get_mut(vpn_connection_id)?;
        record.view.customer_gateway_configuration = Some(configuration);
        Some(record)
    }
}
