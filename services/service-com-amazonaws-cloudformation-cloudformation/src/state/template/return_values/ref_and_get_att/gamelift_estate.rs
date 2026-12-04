// SPDX-License-Identifier: CC0-1.0

//! What `Ref` returns for one of the six Amazon GameLift Servers game-hosting ESTATE types and
//! what `Fn::GetAtt` reads off it — one concern of [`super`], carried here so that family's
//! rows live together and that file stays inside the line bound this project holds a file to.
//!
//! Two of the six take the identity that service MINTS: "Ref returns the alias ID" and "Ref
//! returns the fleet ID", neither `CreateAlias` nor `CreateFleet` taking an identifier for the
//! resource, so the id here is a STAND-IN of the form that model publishes (`^alias-\S+$`,
//! `^[a-z]*fleet-[a-zA-Z0-9\-]+$`) with the ARN built around it, which the deployment re-points
//! at what the create really answered
//! ([`crate::state::provisioner::gamelift_estate`]).
//!
//! The other four are identified by the name their own declaration states — a custom location's
//! `LocationName`, and a queue's, a rule set's and a matchmaking configuration's `Name` — which
//! is what their `Ref` returns and what every call of that service on one takes. Each publishes
//! exactly one read-only value: the ARN that service names the resource by, which is that name
//! under the account and Region, so it is computed here rather than waited for.

use super::*;

/// What `Ref` returns for a resource of one of these types, and what `Fn::GetAtt` reads off
/// it.
///
/// `name` is the physical name the naming rules computed for the resource, and `attributes` is
/// the map the caller is building for it, so a row here adds to the one map every row of the
/// table adds to.
pub(super) fn gamelift_estate_return_values(
    resource_type: &str,
    name: &str,
    region: &str,
    mut attributes: BTreeMap<String, String>,
) -> (String, BTreeMap<String, String>) {
    // The two whose identity Amazon GameLift Servers MINTS: the stand-in carries the prefix
    // that model's own pattern publishes for the id, and the ARN is built around it.
    if let Some((prefix, path, id_attribute, arn_attribute)) = match resource_type {
        GAMELIFT_ALIAS => Some((
            GAMELIFT_ALIAS_ID_PREFIX,
            GAMELIFT_ALIAS_PATH,
            GAMELIFT_ALIAS_ID_ATTRIBUTE,
            GAMELIFT_ALIAS_ARN_ATTRIBUTE,
        )),
        GAMELIFT_FLEET => Some((
            GAMELIFT_FLEET_ID_PREFIX,
            GAMELIFT_FLEET_PATH,
            GAMELIFT_FLEET_ID_ATTRIBUTE,
            GAMELIFT_FLEET_ARN_ATTRIBUTE,
        )),
        _ => None,
    } {
        let id = format!("{prefix}{}", generated_uuid(resource_type, name));
        attributes.insert(
            arn_attribute.to_string(),
            ::emulator_server::emulator_arn(
                GAMELIFT_ARN_NAMESPACE,
                region,
                &format!("{path}/{id}"),
            ),
        );
        attributes.insert(id_attribute.to_string(), id.clone());
        return (id, attributes);
    }
    // The four the declaration NAMES: the name is the identity, and the one ARN each
    // publishes is that name under this account and Region.
    let path = match resource_type {
        GAMELIFT_LOCATION => GAMELIFT_LOCATION_PATH,
        GAMELIFT_GAME_SESSION_QUEUE => GAMELIFT_GAME_SESSION_QUEUE_PATH,
        GAMELIFT_MATCHMAKING_RULE_SET => GAMELIFT_MATCHMAKING_RULE_SET_PATH,
        _ => GAMELIFT_MATCHMAKING_CONFIGURATION_PATH,
    };
    let arn_attribute = if resource_type == GAMELIFT_LOCATION {
        GAMELIFT_LOCATION_ARN_ATTRIBUTE
    } else {
        GAMELIFT_ARN_ATTRIBUTE
    };
    let arn =
        ::emulator_server::emulator_arn(GAMELIFT_ARN_NAMESPACE, region, &format!("{path}/{name}"));
    attributes.insert(arn_attribute.to_string(), arn);
    (name.to_string(), attributes)
}
