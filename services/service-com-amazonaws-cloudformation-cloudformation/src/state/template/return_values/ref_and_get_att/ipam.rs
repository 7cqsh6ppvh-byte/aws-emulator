// SPDX-License-Identifier: CC0-1.0

//! What `Ref` returns for one of the three Amazon VPC IPAM types and what `Fn::GetAtt` reads
//! off it — one concern of [`super`], carried here so that family's rows live together and
//! that file stays inside the line bound this project holds a file to.
//!
//! The identity of all three is assigned by Amazon EC2 the same way: "Ref returns the IPAM ID"
//! / "the IPAM scope ID" / "the IPAM pool ID", and each type's identifier attribute IS that
//! id. Every OTHER attribute they publish — the ARNs, the two default scopes an IPAM comes up
//! with, its default resource discovery, the scope's type and default flag, the pool's depth
//! and state, and the counts — is a value only that service knows, so each carries the
//! service-assigned stand-in until the create answers and the deployment re-points it
//! ([`crate::state::provisioning::ec2_ipam`]), exactly as a webhook's `Url` does.

use super::*;

/// Every `Fn::GetAtt` attribute an `AWS::EC2::IPAM` publishes BESIDE its own identifier, from
/// that type's "Return values" section: the ARN, the two default scopes it comes up with, its
/// default resource discovery and the two counts.
const IPAM_ATTRIBUTES: &[&str] = &[
    "Arn",
    "DefaultResourceDiscoveryAssociationId",
    "DefaultResourceDiscoveryId",
    "PrivateDefaultScopeId",
    "PublicDefaultScopeId",
    "ResourceDiscoveryAssociationCount",
    "ScopeCount",
];

/// The same for an `AWS::EC2::IPAMScope`: its ARN, its IPAM's ARN, the scope's type, whether it
/// is one of the IPAM's default scopes, and how many pools it holds.
const IPAM_SCOPE_ATTRIBUTES: &[&str] =
    &["Arn", "IpamArn", "IpamScopeType", "IsDefault", "PoolCount"];

/// And for an `AWS::EC2::IPAMPool`: its ARN, the ARNs of the IPAM and the scope it is in, that
/// scope's type, the pool's depth and the state it is in.
const IPAM_POOL_ATTRIBUTES: &[&str] = &[
    "Arn",
    "IpamArn",
    "IpamScopeArn",
    "IpamScopeType",
    "PoolDepth",
    "State",
];

/// What `Ref` returns for a resource of one of these types, and what `Fn::GetAtt` reads off it.
///
/// `attributes` is the map the caller is building for the resource, so a row here adds to the
/// one map every row of the table adds to.
pub(super) fn ipam_return_values(
    resource_type: &str,
    name: &str,
    mut attributes: BTreeMap<String, String>,
) -> (String, BTreeMap<String, String>) {
    let (prefix, identifier_attribute, published): (&str, &str, &[&str]) = match resource_type {
        EC2_IPAM => ("ipam", "IpamId", IPAM_ATTRIBUTES),
        EC2_IPAM_SCOPE => ("ipam-scope", "IpamScopeId", IPAM_SCOPE_ATTRIBUTES),
        _ => ("ipam-pool", "IpamPoolId", IPAM_POOL_ATTRIBUTES),
    };
    let id = ec2_network_identity(prefix, identifier_attribute, name, &mut attributes);
    for &attribute in published {
        attributes.insert(
            attribute.to_string(),
            service_assigned_document(name, attribute),
        );
    }
    (id, attributes)
}
