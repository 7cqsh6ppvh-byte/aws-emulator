// SPDX-License-Identifier: CC0-1.0

//! The instance profiles the account holds: the record `CreateInstanceProfile` persists and
//! `DescribeInstanceProfiles` reports, and the readings every operation that names one
//! shares.
//!
//! An instance profile is the network placement DMS runs a schema-conversion workload in —
//! "Provides information that defines an instance profile" — and it provisions nothing of
//! its own: the shape declares no status member, so a profile is complete from the call
//! that created it and no reading of one is owed a transition.
//!
//! A later operation names a profile by its `InstanceProfileIdentifier`, which is "the
//! instance profile name or ARN" (`DescribeInstanceProfiles$Filters`), so both handles are
//! resolved in ONE place ([`InstanceProfileRecord::named_by`]) and a name can name at most
//! one profile of the account.

use std::time::SystemTime;

use crate::ops::types::{InstanceProfile, Tag};

use super::tstamp;

/// The resource-type field a DMS instance profile's ARN carries, which is the one the IAM
/// resource type for it publishes: `arn:aws:dms:<region>:<account>:instance-profile:<id>`.
pub const INSTANCE_PROFILE_RESOURCE_TYPE: &str = "instance-profile";

/// How many instance profiles this emulator holds at once.
///
/// The emulator keeps every profile in memory for the life of the process and
/// `CreateInstanceProfile` is the only operation that adds one, so the store keeps a
/// ceiling on itself and reports reaching it as the quota the operation models
/// (`ResourceQuotaExceededFault`). DMS publishes no number for this resource, so the
/// ceiling is this emulator's own.
pub const MAX_INSTANCE_PROFILES: usize = 100;

/// One instance profile.
#[derive(Debug, Clone)]
pub struct InstanceProfileRecord {
    /// The profile's ARN,
    /// `arn:aws:dms:<region>:<account>:instance-profile:<resource id>` — "the Amazon
    /// Resource Name (ARN) string that uniquely identifies the instance profile".
    pub arn: String,
    /// The user-friendly name the caller gave the profile, if any. A later operation can
    /// name the profile by it, so at most one profile of the account carries a given name.
    pub name: Option<String>,
    /// The description the caller gave the profile, if any.
    pub description: Option<String>,
    /// The Availability Zone the profile runs in.
    pub availability_zone: String,
    /// The KMS key the profile's connection parameters are encrypted with: the caller's,
    /// or the account's DMS-owned key for the Region.
    pub kms_key_arn: String,
    /// Whether the profile has a public IP address.
    pub publicly_accessible: bool,
    /// The IP addressing the caller asked the profile for, if any.
    pub network_type: Option<String>,
    /// The identifier of the replication subnet group the profile is placed in, if any.
    pub subnet_group_identifier: Option<String>,
    /// The VPC security groups the caller named for the profile.
    pub vpc_security_groups: Vec<String>,
    /// When `CreateInstanceProfile` minted it, which is what
    /// `InstanceProfileCreationTime` reports.
    pub create_time: SystemTime,
    /// The profile's tags, as the create supplied them.
    pub tags: Vec<Tag>,
    /// Bumped once per created resource, so a describe can scan in creation order.
    pub sequence: u64,
}

impl InstanceProfileRecord {
    /// Whether `identifier` names THIS profile: "the instance profile name or ARN"
    /// (`DescribeInstanceProfiles$Filters`), which is the handle every operation that
    /// takes an `InstanceProfileIdentifier` resolves.
    pub fn named_by(&self, identifier: &str) -> bool {
        self.arn == identifier || self.name.as_deref() == Some(identifier)
    }

    /// This record as the modelled `InstanceProfile` shape: every member that shape
    /// declares, and nothing else.
    ///
    /// A member the create resolved — the ARN, the zone, the key, the accessibility and the
    /// creation time — is always reported; one the request left out and DMS publishes no
    /// default for is reported only when the profile carries it, so a reading says "the
    /// profile has none" rather than reporting a value nobody asked for.
    pub fn to_shape(&self) -> InstanceProfile {
        InstanceProfile {
            instance_profile_arn: Some(self.arn.clone()),
            availability_zone: Some(self.availability_zone.clone()),
            kms_key_arn: Some(self.kms_key_arn.clone()),
            publicly_accessible: Some(self.publicly_accessible),
            network_type: self.network_type.clone(),
            instance_profile_name: self.name.clone(),
            description: self.description.clone(),
            instance_profile_creation_time: Some(tstamp(self.create_time)),
            subnet_group_identifier: self.subnet_group_identifier.clone(),
            vpc_security_groups: (!self.vpc_security_groups.is_empty())
                .then(|| self.vpc_security_groups.clone()),
        }
    }
}

/// What DMS answers an `InstanceProfileName` another instance profile of the account
/// already holds.
///
/// A name is one of the two handles an `InstanceProfileIdentifier` resolves, so it names
/// ONE profile of the account, and DMS refuses the second create as a PARAMETER VALUE it
/// will not accept rather than as a resource conflict: the recorded answer is HTTP 400
/// `InvalidParameterValueException` carrying this sentence. Fixed text, with no variable
/// part: neither the name the request carried nor anything about the profile that already
/// holds it — its ARN least of all — appears in it. The same verdict about a data provider
/// is worded differently again ([`super::data_provider_identifier_in_use_message`], which
/// does quote the identifier), so this sentence belongs beside the resource it is about
/// rather than being derived from another's.
pub const INSTANCE_PROFILE_NAME_IN_USE_MESSAGE: &str =
    "An instance profile with the provided name already exists. Enter a different name.";

/// What DMS answers a `DeleteInstanceProfile` whose `InstanceProfileIdentifier` names no
/// instance profile the account holds.
///
/// Recorded behaviour for the wording: all fixed text, with no variable part — the refusal
/// names the resource KIND and not the identifier the request carried, the way the same
/// verdict about a data provider is worded on one of its two operations
/// ([`super::DATA_PROVIDER_NOT_FOUND_MESSAGE`]). The sentence a DESCRIPTOR member naming an
/// absent profile is answered with ([`super::instance_profile_absent_message`]) is the
/// operation that answers it, which is how this service words a verdict per OPERATION rather
/// than once for the whole model.
pub const INSTANCE_PROFILE_NOT_FOUND_MESSAGE: &str =
    "DMS can't find the instance profile. Check that it exists in your AWS Region or choose \
     another instance profile.";

/// What DMS answers a `DescribeInstanceProfiles` whose `Filters` select no instance profile
/// of the account.
///
/// Fixed text, with no variable part: the filters the request carried are not quoted back,
/// and neither is the identifier one of them named. The same verdict about the other
/// resources this service reports is worded per resource — a data provider's is
/// [`super::NO_DATA_PROVIDER_MATCHES_MESSAGE`] — so this one belongs beside the resource it
/// is about.
pub const NO_INSTANCE_PROFILE_MATCHES_MESSAGE: &str =
    "DMS can't find Instance Profiles that match the provided filters. Change the filter \
     values, and try again.";

/// Why a `NetworkType` was refused, as the sentence DMS answers a member whose value it will
/// not accept, or `None` when the value is one of the three the member doc publishes.
///
/// The catalog is the one the member doc publishes: "A value of IPV4 represents an instance
/// profile with IPv4 network type and only supports IPv4 addressing. A value of IPV6
/// represents an instance profile with IPv6 network type and only supports IPv6 addressing.
/// A value of DUAL represents an instance profile with dual network type that supports IPv4
/// and IPv6 addressing." The model targets the member at a plain `String`, so the request
/// boundary admits any text and reading the value against that catalog is the service's job.
///
/// The sentence is the one this service already answers a member value it cannot use with —
/// the fixed text "Invalid value " and " for " around the value the request carried and the
/// member that carried it ([`super::invalid_arn_value_message`]) — so the two refusals of
/// one kind read alike. The catalog is documented above rather than enumerated in the text,
/// which is DMS's shape for this verdict: a statement about the REQUEST and nothing else.
pub fn network_type_refusal(value: &str) -> Option<String> {
    if super::NETWORK_TYPES.contains(&value) {
        return None;
    }
    Some(super::invalid_arn_value_message("NetworkType", value))
}
