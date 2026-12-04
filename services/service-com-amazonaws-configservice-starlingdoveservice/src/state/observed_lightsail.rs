// SPDX-License-Identifier: CC0-1.0

//! What a recording pass OBSERVES in Amazon Lightsail: the static IPs, the buckets, the
//! block storage disks and the SSL/TLS certificates this account holds.
//!
//! Read through Lightsail's own API over the in-process callback
//! ([`smithy_server_runtime::OperationContext::callback`]), exactly as the Amazon S3,
//! Amazon SQS, Amazon EC2 and IAM observations beside it are (`super::recording`,
//! `super::observed_ec2`, `super::observed_iam`): this crate names no other service
//! crate, and a member Lightsail does not report is not recorded at all rather than
//! recorded as something else.
//!
//! One reader per resource type Config records, because each puts its question to ONE
//! listing of Lightsail's; a listing a reader could not read in full says nothing about
//! what the account holds — every resource past the last page it read would look gone — so
//! it answers an unread observation (`None`) rather than a complete one.
//!
//! Lightsail reports no id member for any of these resources: the identifier it mints for
//! each one is its ARN (`StaticIp$arn`, `Bucket$arn`, `Disk$arn`,
//! `CertificateSummary$certificateArn`), and a Lightsail NAME is free again once the
//! resource that held it is gone, so the ARN is what identifies the recorded resource and
//! the Lightsail name is what the configuration item carries as its `resourceName`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use super::DiscoveredResourceEntry;

/// The resource type Config records an Amazon Lightsail static IP under, a
/// `com.amazonaws.configservice#ResourceType` value.
pub const LIGHTSAIL_STATIC_IP_RESOURCE_TYPE: &str = "AWS::Lightsail::StaticIp";

/// The resource type Config records an Amazon Lightsail bucket under, a
/// `com.amazonaws.configservice#ResourceType` value.
pub const LIGHTSAIL_BUCKET_RESOURCE_TYPE: &str = "AWS::Lightsail::Bucket";

/// The resource type Config records an Amazon Lightsail block storage disk under, a
/// `com.amazonaws.configservice#ResourceType` value.
pub const LIGHTSAIL_DISK_RESOURCE_TYPE: &str = "AWS::Lightsail::Disk";

/// The resource type Config records an Amazon Lightsail SSL/TLS certificate under, a
/// `com.amazonaws.configservice#ResourceType` value.
pub const LIGHTSAIL_CERTIFICATE_RESOURCE_TYPE: &str = "AWS::Lightsail::Certificate";

/// How many pages of ONE Lightsail listing a pass reads before it stops asking for more.
///
/// A HOST bound, like the one on the pages of queues and of instances a pass reads
/// (`super::recording`, [`super::observed_ec2`]): the inventory a pass writes into is
/// bounded ([`super::DISCOVERED_RESOURCES_KEPT`]), so one pass reads at most the pages
/// that can fill it rather than following a page token without end.
const MAX_LIGHTSAIL_PAGES: usize = 20;

/// The configuration items the recorder observes for this account's Lightsail static IPs,
/// or `None` when Lightsail could not be read in full — which is not the same as an
/// account with no static IP.
///
/// Every member of the recorded configuration document comes from the Lightsail read
/// named on it; nothing else is recorded, because nothing else is observed. A static IP
/// carries NO tags — `StaticIp` has no tags member — so the item records none rather than
/// ones read off another resource.
/// `only` NARROWS the observation to the recorded ids it carries, as it does for every
/// other type a recorder observes (`super::recording`): a request about one static IP
/// speaks about that static IP and no other.
pub async fn observed_lightsail_static_ips(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    now: SystemTime,
    only: Option<&BTreeSet<String>>,
) -> Option<Vec<DiscoveredResourceEntry>> {
    let client = lightsail_client(callback, region);
    // "Returns information about all static IPs in the user's account" (`GetStaticIps`),
    // paged by `nextPageToken`.
    let static_ips = read_in_full("static IPs", |page_token| {
        let client = client.clone();
        async move {
            client
                .get_static_ips()
                .set_page_token(page_token)
                .send()
                .await
                .map(|page| (page.static_ips.unwrap_or_default(), page.next_page_token))
                .map_err(read_failure)
        }
    })
    .await?;

    let mut observed = Vec::new();
    for static_ip in &static_ips {
        let Some(arn) = recorded_id(static_ip.arn.as_deref(), only) else {
            continue;
        };
        observed.push(DiscoveredResourceEntry {
            resource_type: LIGHTSAIL_STATIC_IP_RESOURCE_TYPE.to_string(),
            resource_id: arn.clone(),
            // "The name of the static IP" (`StaticIp$name`), which is the custom name
            // Config identifies it by in its inventory.
            resource_name: named(static_ip.name.as_deref()),
            // The ARN Lightsail minted for the static IP: an ARN the service that mints
            // it stated is the one its resource has.
            arn: Some(arn),
            deleted_at: None,
            // The schema version of a configuration item Config itself recorded is not
            // one a caller supplied, and this emulator has no catalogue of them, so none
            // is reported rather than an invented one.
            schema_version_id: None,
            configuration: Some(
                ::serde_json::json!({
                    "name": static_ip.name,
                    "arn": static_ip.arn,
                    // "The support code" (`StaticIp$supportCode`).
                    "supportCode": static_ip.support_code,
                    // "The timestamp when the static IP was created"
                    // (`StaticIp$createdAt`).
                    "createdAt": instant(static_ip.created_at.as_ref()),
                    // "The region and Availability Zone where the static IP was created"
                    // (`StaticIp$location`).
                    "location": location(static_ip.location.as_ref()),
                    // "The resource type (usually `StaticIp`)"
                    // (`StaticIp$resourceType`).
                    "resourceType": static_ip.resource_type.as_ref().map(|held| held.as_str()),
                    // "The static IP address" (`StaticIp$ipAddress`).
                    "ipAddress": static_ip.ip_address,
                    // "The instance where the static IP is attached" and "a Boolean value
                    // indicating whether the static IP is attached"
                    // (`StaticIp$attachedTo`, `$isAttached`).
                    "attachedTo": static_ip.attached_to,
                    "isAttached": static_ip.is_attached,
                })
                .to_string(),
            ),
            // Lightsail reports a static IP's whole configuration through the one listing
            // above, so there is no further block to supplement it with.
            supplementary_configuration: BTreeMap::new(),
            // `StaticIp` has no tags member, so Lightsail reports no tag for a static IP.
            tags: BTreeMap::new(),
            first_recorded_at: Some(now),
            last_recorded_at: Some(now),
            // The instance a static IP is attached to is a Lightsail instance, which is
            // not a `com.amazonaws.configservice#ResourceType` value at all, so there is
            // no recorded resource for the item to relate to; the attachment itself is
            // recorded in the configuration above.
            relationships: Vec::new(),
            // The states this static IP has already left are kept by the store's own
            // write path, which carries them over from the item this one replaces.
            history: Vec::new(),
        });
    }
    Some(observed)
}

/// The configuration items the recorder observes for this Region's Lightsail buckets, or
/// `None` when Lightsail could not be read in full — see
/// [`observed_lightsail_static_ips`].
pub async fn observed_lightsail_buckets(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    now: SystemTime,
    only: Option<&BTreeSet<String>>,
) -> Option<Vec<DiscoveredResourceEntry>> {
    let client = lightsail_client(callback, region);
    // "Returns information about one or more Amazon Lightsail buckets" — "all of your
    // buckets in the Amazon Web Services Region where the request is made" (`GetBuckets`),
    // which is the Region whose resources this recorder records.
    let buckets = read_in_full("buckets", |page_token| {
        let client = client.clone();
        async move {
            client
                .get_buckets()
                .set_page_token(page_token)
                .send()
                .await
                .map(|page| (page.buckets.unwrap_or_default(), page.next_page_token))
                .map_err(read_failure)
        }
    })
    .await?;

    let mut observed = Vec::new();
    for bucket in &buckets {
        let Some(arn) = recorded_id(bucket.arn.as_deref(), only) else {
            continue;
        };
        observed.push(DiscoveredResourceEntry {
            resource_type: LIGHTSAIL_BUCKET_RESOURCE_TYPE.to_string(),
            resource_id: arn.clone(),
            // "The name of the bucket" (`Bucket$name`).
            resource_name: named(bucket.name.as_deref()),
            arn: Some(arn),
            deleted_at: None,
            schema_version_id: None,
            configuration: Some(
                ::serde_json::json!({
                    "name": bucket.name,
                    "arn": bucket.arn,
                    // "The support code for a bucket" (`Bucket$supportCode`).
                    "supportCode": bucket.support_code,
                    // "The ID of the bundle currently applied to the bucket", which
                    // "specifies the monthly cost, storage space, and data transfer quota"
                    // (`Bucket$bundleId`), and whether it can be changed
                    // (`$ableToUpdateBundle`).
                    "bundleId": bucket.bundle_id,
                    "ableToUpdateBundle": bucket.able_to_update_bundle,
                    // "The timestamp when the distribution was created"
                    // (`Bucket$createdAt`).
                    "createdAt": instant(bucket.created_at.as_ref()),
                    // "The URL of the bucket" (`Bucket$url`).
                    "url": bucket.url,
                    // "An object that describes the location of the bucket"
                    // (`Bucket$location`).
                    "location": location(bucket.location.as_ref()),
                    // "The Lightsail resource type of the bucket"
                    // (`Bucket$resourceType`).
                    "resourceType": bucket.resource_type,
                    // "Indicates whether object versioning is enabled for the bucket"
                    // (`Bucket$objectVersioning`).
                    "objectVersioning": bucket.object_versioning,
                    // "An object that describes the access rules of the bucket"
                    // (`Bucket$accessRules`), as its own two members report it
                    // (`AccessRules$getObject`, `$allowPublicOverrides`).
                    "accessRules": bucket.access_rules.as_ref().map(|rules| ::serde_json::json!({
                        "getObject": rules.get_object.as_ref().map(|held| held.as_str()),
                        "allowPublicOverrides": rules.allow_public_overrides,
                    })),
                    // "An object that describes the access log configuration for the
                    // bucket" (`Bucket$accessLogConfig`).
                    "accessLogConfig": bucket
                        .access_log_config
                        .as_ref()
                        .map(|config| ::serde_json::json!({
                            "enabled": config.enabled,
                            "destination": config.destination,
                            "prefix": config.prefix,
                        })),
                    // "An object that describes the state of the bucket"
                    // (`Bucket$state`), as `BucketState`'s own members report it.
                    "state": bucket.state.as_ref().map(|state| ::serde_json::json!({
                        "code": state.code,
                        "message": state.message,
                    })),
                    // "An array of strings that specify the Amazon Web Services account
                    // IDs that have read-only access to the bucket"
                    // (`Bucket$readonlyAccessAccounts`), in the account ids' own order so
                    // two observations of an unchanged bucket render the same document.
                    "readonlyAccessAccounts": sorted(bucket.readonly_access_accounts()),
                    // "An array of objects that describe Lightsail instances that have
                    // access to the bucket" (`Bucket$resourcesReceivingAccess`), ordered
                    // by the name each one carries, for the same reason.
                    "resourcesReceivingAccess": ordered_by_key(
                        bucket
                            .resources_receiving_access()
                            .iter()
                            .map(|receiver| (
                                receiver.name.clone().unwrap_or_default(),
                                ::serde_json::json!({
                                    "name": receiver.name,
                                    "resourceType": receiver.resource_type,
                                }),
                            ))
                            .collect(),
                    ),
                })
                .to_string(),
            ),
            supplementary_configuration: BTreeMap::new(),
            // "The tag keys and optional values for the bucket" (`Bucket$tags`): the tags
            // a rule's scope can narrow by.
            tags: recorded_tags(bucket.tags()),
            first_recorded_at: Some(now),
            last_recorded_at: Some(now),
            relationships: Vec::new(),
            history: Vec::new(),
        });
    }
    Some(observed)
}

/// The configuration items the recorder observes for this Region's Lightsail block
/// storage disks, or `None` when Lightsail could not be read in full — see
/// [`observed_lightsail_static_ips`].
pub async fn observed_lightsail_disks(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    now: SystemTime,
    only: Option<&BTreeSet<String>>,
) -> Option<Vec<DiscoveredResourceEntry>> {
    let client = lightsail_client(callback, region);
    // "Returns information about all block storage disks in your AWS account and region"
    // (`GetDisks`), paged by `nextPageToken`.
    let disks = read_in_full("disks", |page_token| {
        let client = client.clone();
        async move {
            client
                .get_disks()
                .set_page_token(page_token)
                .send()
                .await
                .map(|page| (page.disks.unwrap_or_default(), page.next_page_token))
                .map_err(read_failure)
        }
    })
    .await?;

    let mut observed = Vec::new();
    for disk in &disks {
        let Some(arn) = recorded_id(disk.arn.as_deref(), only) else {
            continue;
        };
        observed.push(DiscoveredResourceEntry {
            resource_type: LIGHTSAIL_DISK_RESOURCE_TYPE.to_string(),
            resource_id: arn.clone(),
            // "The unique name of the disk" (`Disk$name`).
            resource_name: named(disk.name.as_deref()),
            arn: Some(arn),
            deleted_at: None,
            schema_version_id: None,
            configuration: Some(
                ::serde_json::json!({
                    "name": disk.name,
                    "arn": disk.arn,
                    // "The support code" (`Disk$supportCode`).
                    "supportCode": disk.support_code,
                    // "The date when the disk was created" (`Disk$createdAt`).
                    "createdAt": instant(disk.created_at.as_ref()),
                    // "The AWS Region and Availability Zone where the disk is located"
                    // (`Disk$location`).
                    "location": location(disk.location.as_ref()),
                    // "The Lightsail resource type (`Disk`)" (`Disk$resourceType`).
                    "resourceType": disk.resource_type.as_ref().map(|held| held.as_str()),
                    // "The size of the disk in GB", "the input/output operations per
                    // second (IOPS) of the disk" and "the disk path" (`Disk$sizeInGb`,
                    // `$iops`, `$path`).
                    "sizeInGb": disk.size_in_gb,
                    "iops": disk.iops,
                    "path": disk.path,
                    // "A Boolean value indicating whether this disk is a system disk"
                    // (`Disk$isSystemDisk`).
                    "isSystemDisk": disk.is_system_disk,
                    // "Describes the status of the disk" (`Disk$state`).
                    "state": disk.state.as_ref().map(|state| state.as_str()),
                    // "The resources to which the disk is attached" and "a Boolean value
                    // indicating whether the disk is attached" (`Disk$attachedTo`,
                    // `$isAttached`).
                    "attachedTo": disk.attached_to,
                    "isAttached": disk.is_attached,
                    // "The status of automatically mounting a storage disk to a virtual
                    // computer" (`Disk$autoMountStatus`).
                    "autoMountStatus": disk.auto_mount_status.as_ref().map(|held| held.as_str()),
                    // "An array of objects representing the add-ons enabled on the disk"
                    // (`Disk$addOns`), ordered by each add-on's name so two observations
                    // of an unchanged disk render the same document.
                    "addOns": ordered_by_key(
                        disk.add_ons()
                            .iter()
                            .map(|add_on| (
                                add_on.name.clone().unwrap_or_default(),
                                ::serde_json::json!({
                                    "name": add_on.name,
                                    "status": add_on.status,
                                    "snapshotTimeOfDay": add_on.snapshot_time_of_day,
                                    "nextSnapshotTimeOfDay": add_on.next_snapshot_time_of_day,
                                }),
                            ))
                            .collect(),
                    ),
                })
                .to_string(),
            ),
            supplementary_configuration: BTreeMap::new(),
            // "The tag keys and optional values for the resource" (`Disk$tags`).
            tags: recorded_tags(disk.tags()),
            first_recorded_at: Some(now),
            last_recorded_at: Some(now),
            relationships: Vec::new(),
            history: Vec::new(),
        });
    }
    Some(observed)
}

/// The configuration items the recorder observes for this account's Lightsail SSL/TLS
/// certificates, or `None` when Lightsail could not be read in full — see
/// [`observed_lightsail_static_ips`].
///
/// The listing is read with the certificate DETAILS asked for: "the response will include
/// only the certificate Amazon Resource Name (ARN), certificate name, domain name, and
/// tags" without them (`Certificate`), and a configuration item records how the
/// certificate is configured rather than its name alone.
pub async fn observed_lightsail_certificates(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    now: SystemTime,
    only: Option<&BTreeSet<String>>,
) -> Option<Vec<DiscoveredResourceEntry>> {
    let client = lightsail_client(callback, region);
    // "Returns information about one or more Amazon Lightsail SSL/TLS certificates"
    // (`GetCertificates`); naming no status asks for every certificate "regardless of
    // their current status", which is what the account holds.
    let certificates = read_in_full("certificates", |page_token| {
        let client = client.clone();
        async move {
            client
                .get_certificates()
                .include_certificate_details(true)
                .set_page_token(page_token)
                .send()
                .await
                .map(|page| (page.certificates.unwrap_or_default(), page.next_page_token))
                .map_err(read_failure)
        }
    })
    .await?;

    let mut observed = Vec::new();
    for certificate in &certificates {
        let Some(arn) = recorded_id(certificate.certificate_arn.as_deref(), only) else {
            continue;
        };
        let detail = certificate.certificate_detail.as_ref();
        observed.push(DiscoveredResourceEntry {
            resource_type: LIGHTSAIL_CERTIFICATE_RESOURCE_TYPE.to_string(),
            resource_id: arn.clone(),
            // "The name of the certificate" (`CertificateSummary$certificateName`).
            resource_name: named(certificate.certificate_name.as_deref()),
            arn: Some(arn),
            deleted_at: None,
            schema_version_id: None,
            configuration: Some(
                ::serde_json::json!({
                    "name": certificate.certificate_name,
                    "arn": certificate.certificate_arn,
                    // "The domain name of the certificate"
                    // (`CertificateSummary$domainName`).
                    "domainName": certificate.domain_name,
                    // "The validation status of the certificate" (`Certificate$status`).
                    "status": detail
                        .and_then(|detail| detail.status.as_ref())
                        .map(|status| status.as_str()),
                    // "The serial number of the certificate" and "the certificate
                    // authority that issued the certificate" (`Certificate$serialNumber`,
                    // `$issuerCA`).
                    "serialNumber": detail.and_then(|detail| detail.serial_number.clone()),
                    "issuerCA": detail.and_then(|detail| detail.issuer_ca.clone()),
                    // "The algorithm used to generate the key pair (the public and private
                    // key) of the certificate" (`Certificate$keyAlgorithm`).
                    "keyAlgorithm": detail.and_then(|detail| detail.key_algorithm.clone()),
                    // "An array of strings that specify the alternate domains ... and
                    // subdomains ... of the certificate"
                    // (`Certificate$subjectAlternativeNames`), in the names' own order so
                    // two observations of an unchanged certificate render the same
                    // document.
                    "subjectAlternativeNames": detail
                        .map(|detail| sorted(detail.subject_alternative_names())),
                    // The instants the certificate's own life is reported by
                    // (`Certificate$createdAt`, `$issuedAt`, `$notBefore`, `$notAfter`,
                    // `$revokedAt`).
                    "createdAt": detail.and_then(|detail| instant(detail.created_at.as_ref())),
                    "issuedAt": detail.and_then(|detail| instant(detail.issued_at.as_ref())),
                    "notBefore": detail.and_then(|detail| instant(detail.not_before.as_ref())),
                    "notAfter": detail.and_then(|detail| instant(detail.not_after.as_ref())),
                    "revokedAt": detail.and_then(|detail| instant(detail.revoked_at.as_ref())),
                    // "The reason the certificate was revoked" and "the validation failure
                    // reason, if any, of the certificate"
                    // (`Certificate$revocationReason`, `$requestFailureReason`).
                    "revocationReason": detail
                        .and_then(|detail| detail.revocation_reason.clone()),
                    "requestFailureReason": detail
                        .and_then(|detail| detail.request_failure_reason.clone()),
                    // "The number of Lightsail resources that the certificate is attached
                    // to" and "the renewal eligibility of the certificate"
                    // (`Certificate$inUseResourceCount`, `$eligibleToRenew`).
                    "inUseResourceCount": detail.map(|detail| detail.in_use_resource_count),
                    "eligibleToRenew": detail.and_then(|detail| detail.eligible_to_renew.clone()),
                    // "The support code" (`Certificate$supportCode`).
                    "supportCode": detail.and_then(|detail| detail.support_code.clone()),
                })
                .to_string(),
            ),
            supplementary_configuration: BTreeMap::new(),
            // "The tag keys and optional values for the resource"
            // (`CertificateSummary$tags`).
            tags: recorded_tags(certificate.tags()),
            first_recorded_at: Some(now),
            last_recorded_at: Some(now),
            relationships: Vec::new(),
            history: Vec::new(),
        });
    }
    Some(observed)
}

/// Read ONE Lightsail listing to its end, or answer `None` for a listing this pass could
/// not read in full.
///
/// `page` reads one page, taking the token the previous page answered and answering the
/// resources that page carried with the token the next one resumes at; an error it reports
/// is what a read that FAILED says — nothing about what the account holds — so the
/// observation it feeds is an unread one rather than one recording every resource of the
/// type as gone. `what` names the resources being read, for the log line a failure leaves.
///
/// The ONE page walk every reader here shares, so no reader follows a token further than
/// another ([`MAX_LIGHTSAIL_PAGES`]).
async fn read_in_full<Resource, Page, Reading>(
    what: &'static str,
    mut page: Page,
) -> Option<Vec<Resource>>
where
    Page: FnMut(Option<String>) -> Reading,
    Reading: ::std::future::Future<Output = Result<(Vec<Resource>, Option<String>), String>>,
{
    let mut read: Vec<Resource> = Vec::new();
    let mut page_token: Option<String> = None;
    for _ in 0..MAX_LIGHTSAIL_PAGES {
        let (resources, next_page_token) = match page(page_token.take()).await {
            Ok(answered) => answered,
            Err(error) => {
                ::tracing::warn!(
                    error = %error,
                    resources = what,
                    "the configuration recorder could not read this account's Amazon \
                     Lightsail resources"
                );
                return None;
            }
        };
        read.extend(resources);
        // "A next page token is not returned if there are no more results to display"
        // (`GetStaticIpsResult$nextPageToken`), so a listing with no token left is one
        // read to its end.
        match next_page_token.filter(|token| !token.is_empty()) {
            None => return Some(read),
            Some(next_page_token) => page_token = Some(next_page_token),
        }
    }
    ::tracing::warn!(
        pages = MAX_LIGHTSAIL_PAGES,
        resources = what,
        "the configuration recorder stopped short of this account's whole Amazon Lightsail \
         listing"
    );
    None
}

/// What a failed Lightsail read says, as the log line a failure leaves carries it.
fn read_failure<Error: ::std::error::Error + 'static>(error: ::aws_smithy_runtime_api::client::result::SdkError<Error, ::aws_smithy_runtime_api::client::orchestrator::HttpResponse>) -> String {
    ::aws_smithy_types::error::display::DisplayErrorContext(&error).to_string()
}

/// The id a configuration item records a Lightsail resource under — the ARN Lightsail
/// minted for it — or `None` for a resource this observation does not speak about: one
/// Lightsail reported without an ARN, which no configuration item could be recorded under,
/// and one an observation narrowed to named resources was not narrowed to.
fn recorded_id(arn: Option<&str>, only: Option<&BTreeSet<String>>) -> Option<String> {
    let arn = arn.filter(|arn| !arn.is_empty())?;
    if only.is_some_and(|wanted| !wanted.contains(arn)) {
        return None;
    }
    Some(arn.to_string())
}

/// The custom name a configuration item records for a Lightsail resource, or `None` where
/// Lightsail reported none.
fn named(name: Option<&str>) -> Option<String> {
    name.filter(|name| !name.is_empty()).map(str::to_string)
}

/// One instant as the recorded configuration document carries it, or `None` where
/// Lightsail reported none.
fn instant(at: Option<&::aws_smithy_types::DateTime>) -> Option<String> {
    at.and_then(|at| at.fmt(::aws_smithy_types::date_time::Format::DateTime).ok())
}

/// A Lightsail resource's location as the recorded configuration document carries it, from
/// the two members `ResourceLocation` reports (`$availabilityZone`, `$regionName`).
fn location(at: Option<&::aws_sdk_lightsail::types::ResourceLocation>) -> ::serde_json::Value {
    match at {
        None => ::serde_json::Value::Null,
        Some(at) => ::serde_json::json!({
            "availabilityZone": at.availability_zone,
            "regionName": at.region_name.as_ref().map(|region| region.as_str()),
        }),
    }
}

/// The tags Lightsail reports for a resource, keyed by tag key: the tags a rule's scope
/// can narrow by. A tag Lightsail reported with no key narrows nothing.
fn recorded_tags(tags: &[::aws_sdk_lightsail::types::Tag]) -> BTreeMap<String, String> {
    tags.iter()
        .filter_map(|tag| {
            Some((
                tag.key.clone().filter(|key| !key.is_empty())?,
                tag.value.clone().unwrap_or_default(),
            ))
        })
        .collect()
}

/// A list of strings in their own order, so two observations of an unchanged resource
/// render the same document whatever order the listing happened to report them in.
fn sorted(values: &[String]) -> Vec<String> {
    let mut sorted = values.to_vec();
    sorted.sort();
    sorted
}

/// A list of recorded objects ordered by the key each one is paired with, for the same
/// reason [`sorted`] exists.
fn ordered_by_key(mut entries: Vec<(String, ::serde_json::Value)>) -> Vec<::serde_json::Value> {
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    entries.into_iter().map(|(_, entry)| entry).collect()
}

/// A Lightsail client over the in-process callback, built the way this crate's other
/// observation clients are ([`super::observed_ec2`]): the callback's own HTTP client, so
/// the endpoint below is only the address that transport routes on IN PROCESS — no socket
/// is opened and nothing leaves this process — and the callback's credentials, which sign
/// this in-process hop.
fn lightsail_client(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    region: &str,
) -> ::aws_sdk_lightsail::Client {
    let config = ::aws_sdk_lightsail::Config::builder()
        .behavior_version(::aws_sdk_lightsail::config::BehaviorVersion::latest())
        .region(::aws_sdk_lightsail::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://lightsail.{region}.amazonaws.com"))
        .credentials_provider(callback.aws_credentials_provider())
        .http_client(callback.http_client())
        // The transport is in-process: nothing to retry, time out or watch for a stalled
        // stream, and each would need a sleep implementation this client is not given.
        .retry_config(::aws_sdk_lightsail::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_lightsail::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_lightsail::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_lightsail::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_lightsail::Client::from_conf(config)
}
