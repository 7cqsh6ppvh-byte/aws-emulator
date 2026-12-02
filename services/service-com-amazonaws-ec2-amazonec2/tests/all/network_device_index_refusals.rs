// SPDX-License-Identifier: CC0-1.0

//! The sentence EC2 refuses a NETWORK DEVICE INDEX that is no device index at all with, driven
//! over the wire the service speaks (`ec2Query`, an `application/x-www-form-urlencoded` POST
//! answered with XML).
//!
//! The rule under test: a `DeviceIndex` below zero names no position an interface could occupy
//! — a device index is the POSITION of an interface in an instance's attachment order
//! (`InstanceNetworkInterfaceAttachment$DeviceIndex`), and the model puts no `@range` on any
//! member that carries one, so the service enforces it — and EC2 refuses it HTTP 400
//! `InvalidParameterValue` with `Invalid network device index '<the index sent>'.`: fixed text
//! around the one variable part, the index the request carried, with no clause about the
//! parameter in front of it.
//!
//! The rows span the two ways a request states a device index — the ATTACH that places one
//! interface, and the LAUNCH that places the set an instance starts with — and several values
//! below zero, including the smallest integer the member's type can hold, so the sentence is
//! pinned as a template rather than for one value. The control rows are an index of zero and a
//! positive one, which are positions and so are not refused this way at all.

use service_com_amazonaws_ec2_amazonec2 as ec2;

use super::ec2_query::{call, emulator, error_code, error_message};

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// A `(name, value)` form field.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// A well-formed network interface id this store holds no interface for: the index is read
/// before any resource is resolved, so no row needs a real one.
const INTERFACE_ID: &str = "eni-0123456789abcdef0";

/// A well-formed instance id this store holds no instance for.
const INSTANCE_ID: &str = "i-0123456789abcdef0";

/// A well-formed subnet id this store holds no subnet for, for the launch's own members.
const SUBNET_ID: &str = "subnet-0123456789abcdef0";

/// A well-formed AMI id, for the launch's own members.
const IMAGE_ID: &str = "ami-0123456789abcdef0";

/// The sentence EC2 words for an index that is no network device index, spelled here
/// independently of the service so the suite pins the WIRE text.
fn invalid_network_device_index(index: &str) -> String {
    format!("Invalid network device index '{index}'.")
}

/// The ATTACH's form fields for `device_index`.
fn attach(device_index: &str) -> Vec<(String, String)> {
    vec![
        p("NetworkInterfaceId", INTERFACE_ID),
        p("InstanceId", INSTANCE_ID),
        p("DeviceIndex", device_index),
    ]
}

/// The LAUNCH's form fields for one network interface at `device_index`.
fn launch(device_index: &str) -> Vec<(String, String)> {
    vec![
        p("ImageId", IMAGE_ID),
        p("MinCount", "1"),
        p("MaxCount", "1"),
        p("NetworkInterface.1.DeviceIndex", device_index),
        p("NetworkInterface.1.SubnetId", SUBNET_ID),
    ]
}

/// The indexes that name no position: one below zero, two below it, and the smallest value the
/// member's declared 32-bit type can hold.
const BELOW_ZERO: [&str; 3] = ["-1", "-2", "-2147483648"];

/// RULE: an index below zero is refused `InvalidParameterValue` naming the index, whichever
/// member of this model states it.
#[tokio::test]
async fn an_index_that_is_no_device_index_is_refused_naming_the_index() {
    let (router, _engine) = emulator();

    for (case, action, fields) in [
        (
            "the attach that places one interface",
            "AttachNetworkInterface",
            attach as fn(&str) -> Vec<(String, String)>,
        ),
        (
            "the launch that places the set an instance starts with",
            "RunInstances",
            launch as fn(&str) -> Vec<(String, String)>,
        ),
    ] {
        for index in BELOW_ZERO {
            let case = format!("{case} given {index}");
            let (status, body) = call(&router, REGION, action, &fields(index)).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 from {action}, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code,
                ec2::state::INVALID_PARAMETER_VALUE,
                "case {case:?}: expected {}, got {code:?} in {body}",
                ec2::state::INVALID_PARAMETER_VALUE
            );
            let message = error_message(&body);
            let expected = invalid_network_device_index(index);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}

/// The control side: an index that IS a position is never refused that way — the call goes on
/// to resolve the resources it names, and is refused for one of those instead.
#[tokio::test]
async fn an_index_that_is_a_position_is_not_refused_as_one_that_is_not() {
    let (router, _engine) = emulator();

    for index in ["0", "1"] {
        for (case, action, fields) in [
            ("the attach", "AttachNetworkInterface", attach(index)),
            ("the launch", "RunInstances", launch(index)),
        ] {
            let case = format!("{case} given {index}");
            let (_status, body) = call(&router, REGION, action, &fields).await;
            let message = error_message(&body);
            assert_ne!(
                message,
                invalid_network_device_index(index),
                "case {case:?}: an index that is a position must not be refused as no index at \
                 all, got {body}"
            );
        }
    }
}
