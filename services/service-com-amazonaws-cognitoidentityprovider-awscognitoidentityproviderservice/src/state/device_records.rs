// SPDX-License-Identifier: CC0-1.0

//! The record a device read of this service answers with: the device's own
//! registered attributes beside the device-tracking metadata the service
//! maintains for it.
//!
//! `DeviceType.DeviceAttributes` is "Metadata about a user's device, like name
//! and last-access source IP" (this service's model), so the list reports more
//! than what the registering request named: the device's status and the address
//! it was last accessed from, and — for the DEVELOPER-facing read, the
//! administrative one — the `dev:`-namespaced set beside them: the owner the
//! device belongs to, that owner's device ARN, whether the device is remembered,
//! and the SDK it was registered with. A read authorized by the user's own access
//! token reports the device's own metadata alone, without that namespace.
//!
//! All of it is rendered from the STORED device, its user and its pool, so a read
//! changes nothing and two reads of one device agree.
//!
//! ONE projection ([`device_record`]), parameterised by which surface asked
//! ([`DeviceReader`]), because the admin listing and the admin read answer one
//! record and the self-service listing and read answer the other.

use super::*;

/// `device_status`: whether the device is one the pool holds as usable for device
/// authentication. A device the pool holds is valid ([`DEVICE_STATUS_VALID`]).
pub const DEVICE_STATUS_ATTRIBUTE: &str = "device_status";

/// The `device_status` of a device the pool holds — fixed text.
pub const DEVICE_STATUS_VALID: &str = "valid";

/// `last_ip_used`: the "last-access source IP"
/// (`DeviceType.DeviceAttributes` in this service's model) — the address the
/// request that last signed in from the device, or that registered it, came from.
pub const LAST_IP_USED_ATTRIBUTE: &str = "last_ip_used";

// The device-tracking attributes Amazon Cognito maintains for the DEVELOPER of the
// pool rather than for its user all carry the `dev:` prefix: the owner, the device
// ARN, the remembered status and the SDK. They are reported to the administrative
// reader alone (`DeviceReader`).

/// `dev:device_owner`: the user a device belongs to, in this pool
/// ([`device_owner`]).
pub const DEVICE_OWNER_ATTRIBUTE: &str = "dev:device_owner";

/// `dev:device_arn`: the ARN of this device, under the owner that holds it
/// ([`device_arn`]).
pub const DEVICE_ARN_ATTRIBUTE: &str = "dev:device_arn";

/// `dev:device_remembered_status`: whether the device is remembered, i.e.
/// eligible for device authentication. It carries one of the two
/// `DeviceRememberedStatusType` values
/// (`crate::ops::types::DEVICE_REMEMBERED_STATUS_TYPE_VALUES`), which is what
/// makes the effect of an update of the device's status observable.
pub const DEVICE_REMEMBERED_STATUS_ATTRIBUTE: &str = "dev:device_remembered_status";

/// `DeviceRememberedStatusType`'s value for a device that is NOT remembered; its
/// only other value is [`DEVICE_REMEMBERED_STATUS`].
pub const DEVICE_NOT_REMEMBERED_STATUS: &str = "not_remembered";

/// `dev:device_sdk`: the SDK the device was registered with
/// ([`registering_sdk`]).
pub const DEVICE_SDK_ATTRIBUTE: &str = "dev:device_sdk";

/// The resource type a device's ARN names: a device of one owner is
/// `arn:<partition>:cognito-idp:<region>:<account>:owner/<owner>/device/<deviceKey>`
/// ([`device_arn`]).
pub const DEVICE_OWNER_RESOURCE_TYPE: &str = "owner";

/// The owner a device belongs to, as the device-tracking attributes name one: the
/// user's immutable id (its `sub`) and the pool holding it, `<sub>.<userPoolId>`.
///
/// The `sub` identifies the user however a request named it, so one device has
/// one owner whichever alias the caller signed in or looked it up with.
#[must_use]
pub fn device_owner(user_pool_id: &str, sub: &str) -> String {
    format!("{sub}.{user_pool_id}")
}

/// The ARN of the device `device_key` of `owner` ([`device_owner`]) in `region`:
/// the device is a resource UNDER its owner, which is what makes it addressable
/// in a policy or an audit record.
#[must_use]
pub fn device_arn(region: &str, owner: &str, device_key: &str) -> String {
    ::engine::emulator_arn(
        SIGNING_NAME,
        region,
        &format!("{DEVICE_OWNER_RESOURCE_TYPE}/{owner}/device/{device_key}"),
    )
}

/// One `DeviceAttributes` entry.
fn attribute(name: &str, value: &str) -> AttributeType {
    AttributeType {
        name: name.to_string(),
        value: Some(value.to_string()),
    }
}

/// Which surface is reading a device record.
///
/// The two differ in the `dev:`-namespaced device-tracking attributes: they are the
/// POOL's view of the device — the owner it belongs to, that owner's device ARN, its
/// remembered status and the SDK it was registered with — and are reported to the
/// administrative reader, the one a developer's own credentials authorize. A read a
/// signed-in user's access token authorizes reports the device's own metadata: its
/// registered attributes, its status and the address it was last accessed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceReader {
    /// The administrative surface: `AdminGetDevice` and `AdminListDevices`.
    Administrative,
    /// The self-service surface: `GetDevice` and `ListDevices`, authorized by the
    /// signed-in user's own access token.
    SelfService,
}

/// The modelled record of `device`, a device of `user` in `pool`, as the device
/// read of `reader`'s surface answers it.
///
/// `DeviceAttributes` carries the device's own registered attributes first — the
/// name the registering request gave it — and then the device-tracking set in a
/// fixed order, so one device reads back the same way through every operation of
/// that surface.
#[must_use]
pub fn device_record(
    pool: &UserPool,
    user: &User,
    device: &Device,
    reader: DeviceReader,
) -> DeviceType {
    let mut device_attributes = device.attribute_list();
    device_attributes.push(attribute(DEVICE_STATUS_ATTRIBUTE, DEVICE_STATUS_VALID));
    device_attributes.push(attribute(LAST_IP_USED_ATTRIBUTE, &device.last_ip_used));
    if reader == DeviceReader::Administrative {
        let owner = device_owner(&pool.id, &user.sub);
        device_attributes.push(attribute(DEVICE_OWNER_ATTRIBUTE, &owner));
        device_attributes.push(attribute(
            DEVICE_ARN_ATTRIBUTE,
            &device_arn(&pool.region, &owner, &device.device_key),
        ));
        device_attributes.push(attribute(
            DEVICE_REMEMBERED_STATUS_ATTRIBUTE,
            if device.remembered {
                DEVICE_REMEMBERED_STATUS
            } else {
                DEVICE_NOT_REMEMBERED_STATUS
            },
        ));
        device_attributes.push(attribute(DEVICE_SDK_ATTRIBUTE, &device.sdk));
    }
    DeviceType {
        device_key: Some(device.device_key.clone()),
        device_attributes: Some(device_attributes),
        device_create_date: Some(to_date_time(device.create_date)),
        device_last_modified_date: Some(to_date_time(device.last_modified_date)),
        device_last_authenticated_date: device.last_authenticated_date.map(to_date_time),
    }
}

/// Where the request that registered a device, or that last signed in from it,
/// came from: the address it was made from and the SDK it was made with, which is
/// what the device's [`LAST_IP_USED_ATTRIBUTE`] and [`DEVICE_SDK_ATTRIBUTE`]
/// report.
///
/// Read off the request itself rather than off any member it carries: both are
/// facts of the connection the call arrived on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceOrigin {
    /// The address the request was made from ([`request_source_address`]).
    pub address: String,
    /// The SDK the request was made with ([`registering_sdk`]).
    pub sdk: String,
}

impl DeviceOrigin {
    /// Where the request `parts` belong to came from.
    #[must_use]
    pub fn of(parts: &::http::request::Parts) -> Self {
        Self {
            address: request_source_address(parts),
            sdk: registering_sdk(parts),
        }
    }
}

/// The header a request states the address it was made FROM in, whose first entry
/// is the client's own — the same reading every other service of this tree takes
/// of a request's source address.
const FORWARDED_FOR_HEADER: &str = "x-forwarded-for";

/// The address a request carries when nothing stated the hop it was forwarded
/// for: this emulator serves its API over the loopback interface, so a connection
/// that reached it came from the local host.
const LOOPBACK_SOURCE_ADDRESS: &str = "127.0.0.1";

/// The address the request `parts` belong to was made from, which is what a device
/// it registers records as its [`LAST_IP_USED_ATTRIBUTE`].
///
/// The FIRST entry of a stated chain is the client's own, and it is taken only
/// when it IS an address: a header carrying anything else states no address the
/// request could have been made from, so the connection's own host is read.
#[must_use]
pub fn request_source_address(parts: &::http::request::Parts) -> String {
    parts
        .headers
        .get(FORWARDED_FOR_HEADER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .and_then(|address| address.parse::<::std::net::IpAddr>().ok())
        .map_or_else(
            || LOOPBACK_SOURCE_ADDRESS.to_string(),
            |address| address.to_string(),
        )
}

/// The platform and version named for an SDK a request was not made with one of.
const UNKNOWN_SDK: &str = "unknown-unknown";

/// The prefix an AWS SDK states itself under in a request's agent, and the one
/// the attribute reports the SDK under.
const SDK_PRODUCT_PREFIX: &str = "aws-sdk-";

/// The longest an attribute VALUE may be: `AttributeValueType` is modelled with a
/// maximum length of 2048 (`smithy_query(query="shape",shape="AttributeValueType")`),
/// which bounds what an agent a caller writes can put in the attribute.
const MAX_ATTRIBUTE_VALUE_LENGTH: usize = 2048;

/// The SDK a request registering a device was made with, as its
/// [`DEVICE_SDK_ATTRIBUTE`] names it: `aws-sdk-<platform>-<version>`, read off the
/// request's `User-Agent`.
///
/// An AWS SDK states itself as a `aws-sdk-<platform>/<version>` product in its
/// agent, so that is what the platform and the version come from; a request whose
/// agent names no such product, one whose product would not fit the modelled
/// attribute value ([`MAX_ATTRIBUTE_VALUE_LENGTH`]), and one that sends no agent at
/// all all name an SDK of an unknown platform and version ([`UNKNOWN_SDK`]) rather
/// than none.
#[must_use]
pub fn registering_sdk(parts: &::http::request::Parts) -> String {
    let agent = ::service_common::management_events::recorded_user_agent(parts);
    let product = agent
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(|product| product.split_once('/'))
        .find_map(|(name, version)| {
            let platform = name.strip_prefix(SDK_PRODUCT_PREFIX)?;
            let product = format!("{platform}-{version}");
            let fits = SDK_PRODUCT_PREFIX.len() + product.len() <= MAX_ATTRIBUTE_VALUE_LENGTH;
            (!platform.is_empty() && !version.is_empty() && fits).then_some(product)
        })
        .unwrap_or_else(|| UNKNOWN_SDK.to_string());
    format!("{SDK_PRODUCT_PREFIX}{product}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the SDK a device records is the `aws-sdk-<platform>/<version>`
    /// product of the registering request's agent, and the unknown platform and
    /// version for a request that names no such product.
    #[test]
    fn the_recorded_sdk_is_the_one_the_request_states() {
        // An agent naming a product too long for the modelled attribute value,
        // which the record reports no SDK for.
        let oversized = format!(
            "{SDK_PRODUCT_PREFIX}java/{}",
            "9".repeat(MAX_ATTRIBUTE_VALUE_LENGTH)
        );
        // The rows differ along what the agent states: nothing, one AWS SDK
        // product, such a product behind the metadata an SDK sends ahead of it,
        // an agent naming only another product, malformed products, and one too
        // long to report.
        let rows: [(&str, Option<&str>, &str); 7] = [
            ("a request sending no agent", None, "aws-sdk-unknown-unknown"),
            (
                "one SDK product",
                Some("aws-sdk-android/2.73.0"),
                "aws-sdk-android-2.73.0",
            ),
            (
                "an SDK product behind other products",
                Some("Boto3/1.34.0 md/Botocore#1.34.0 aws-sdk-python/3.11.4"),
                "aws-sdk-python-3.11.4",
            ),
            (
                "an agent naming no SDK product",
                Some("Boto3/1.34.0 md/Botocore#1.34.0 lang/python#3.11.4"),
                "aws-sdk-unknown-unknown",
            ),
            (
                "a product with no version",
                Some("aws-sdk-ios/"),
                "aws-sdk-unknown-unknown",
            ),
            (
                "a product with no platform",
                Some("aws-sdk-/2.0.0"),
                "aws-sdk-unknown-unknown",
            ),
            (
                "a product longer than the modelled attribute value",
                Some(oversized.as_str()),
                "aws-sdk-unknown-unknown",
            ),
        ];
        for (case, agent, expected) in rows {
            let mut request = ::http::Request::builder();
            if let Some(agent) = agent {
                request = request.header(::http::header::USER_AGENT, agent);
            }
            let (parts, ()) = request.body(()).expect("the request is well formed").into_parts();
            let recorded = registering_sdk(&parts);
            assert_eq!(
                recorded, expected,
                "case {case:?}: expected the device to record {expected:?}, got {recorded:?}"
            );
        }
    }

    /// RULE: the address a device records is the one the registering request was
    /// made from — the first entry of the chain it states, and the connection's
    /// own host when it states no address.
    #[test]
    fn the_recorded_address_is_the_one_the_request_was_made_from() {
        // The rows differ along what the request states: nothing, one address, a
        // chain whose first entry is the client's own, a chain written with
        // spaces, an IPv6 address, and a value naming no address at all.
        let rows: [(&str, Option<&str>, &str); 6] = [
            ("a request stating no hop", None, "127.0.0.1"),
            ("one stated address", Some("15.177.2.1"), "15.177.2.1"),
            (
                "a chain, whose first entry is the client's own",
                Some("192.0.2.10,203.0.113.9"),
                "192.0.2.10",
            ),
            (
                "a chain written with spaces",
                Some(" 198.51.100.7 , 203.0.113.9 "),
                "198.51.100.7",
            ),
            ("an IPv6 address", Some("2001:db8::1"), "2001:db8::1"),
            ("a value naming no address", Some("not-an-address"), "127.0.0.1"),
        ];
        for (case, forwarded_for, expected) in rows {
            let mut request = ::http::Request::builder();
            if let Some(forwarded_for) = forwarded_for {
                request = request.header(FORWARDED_FOR_HEADER, forwarded_for);
            }
            let (parts, ()) = request.body(()).expect("the request is well formed").into_parts();
            let recorded = request_source_address(&parts);
            assert_eq!(
                recorded, expected,
                "case {case:?}: expected the device to record {expected:?}, got {recorded:?}"
            );
        }
    }
}
