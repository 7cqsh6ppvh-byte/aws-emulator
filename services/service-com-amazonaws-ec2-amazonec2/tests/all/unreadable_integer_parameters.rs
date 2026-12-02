// SPDX-License-Identifier: CC0-1.0

//! What this service answers for a request whose member carries text the model's INTEGER type
//! for that member cannot read, driven over the wire the service speaks (`ec2Query`, an
//! `application/x-www-form-urlencoded` POST answered with XML).
//!
//! The rule under test: a value under a member the model declares as an integer that is no
//! integer that member can hold is refused HTTP 400 with EC2's `InvalidParameterValue` — the
//! code a client branches on for a parameter it has to fix — and the sentence EC2 words for
//! that class, `Invalid integer value <the value sent>`, whose only variable part is the value
//! the request carried. The framework's own reader answers such a body under a code of its own
//! and reports the PARSER's diagnostic, which is neither the class an EC2 client matches nor a
//! sentence AWS sends, so the value is read at this service's front door first
//! (`crate::service::integer_parameters`).
//!
//! The rows are distinct inputs along what the rule generalises over:
//!
//! * the VALUE — letters, no value at all, a decimal point, a thousands separator, a
//!   hexadecimal literal, a sign on its own, an exponent, and a number above the width the
//!   member declares (in both directions);
//! * the MEMBER and the OPERATION carrying it — a required integer and an optional one on the
//!   same operation, a paged read's `MaxResults`, a create's address count, a launch's instance
//!   count and a modify's hop limit, across five operations, so nothing here is keyed to one
//!   operation or one member;
//! * the control side: the same member carrying a value the type CAN read is not refused this
//!   way at all, and a value INSIDE the integer form that merely falls outside the member's
//!   published `@range` keeps the range refusal — this reading screens the TYPE, not the bound.

use service_com_amazonaws_ec2_amazonec2 as ec2;

use super::ec2_query::{call, emulator, error_code, error_message};

/// The Region every call here is signed for. Nothing in the rule depends on it: a value is read
/// as an integer before anything regional is resolved.
const REGION: &str = "us-east-1";

/// A `(name, value)` form field.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// A well-formed network interface id this store holds no interface for, so an attach that gets
/// PAST the integer reading is refused for the interface rather than for the value.
const INTERFACE_ID: &str = "eni-0123456789abcdef0";

/// A well-formed instance id this store holds no instance for.
const INSTANCE_ID: &str = "i-0123456789abcdef0";

/// A well-formed subnet id this store holds no subnet for.
const SUBNET_ID: &str = "subnet-0123456789abcdef0";

/// A well-formed AMI id, for the launch row's own required members.
const IMAGE_ID: &str = "ami-0123456789abcdef0";

/// The sentence EC2 words for a value the member's integer type cannot read, spelled here
/// independently of the service so the suite pins the WIRE text.
fn invalid_integer_value(value: &str) -> String {
    format!("Invalid integer value {value}")
}

/// One member an integer value is sent under: the operation, the fields that go beside it, and
/// the field the value is written to.
struct Member {
    case: &'static str,
    action: &'static str,
    beside: Vec<(String, String)>,
    field: &'static str,
}

/// The members this rule is driven over: a required integer and an optional one on one
/// operation, a paged read's page size, a create's address count, a launch's instance count and
/// a modify's hop limit.
fn members() -> Vec<Member> {
    vec![
        Member {
            case: "the device index an attach needs",
            action: "AttachNetworkInterface",
            beside: vec![p("NetworkInterfaceId", INTERFACE_ID), p("InstanceId", INSTANCE_ID)],
            field: "DeviceIndex",
        },
        Member {
            case: "the optional network card index of the same attach",
            action: "AttachNetworkInterface",
            beside: vec![
                p("NetworkInterfaceId", INTERFACE_ID),
                p("InstanceId", INSTANCE_ID),
                p("DeviceIndex", "1"),
            ],
            field: "NetworkCardIndex",
        },
        Member {
            case: "the page size of a paged read",
            action: "DescribeInstances",
            beside: Vec::new(),
            field: "MaxResults",
        },
        Member {
            case: "the address count a network interface create asks for",
            action: "CreateNetworkInterface",
            beside: vec![p("SubnetId", SUBNET_ID)],
            field: "Ipv6AddressCount",
        },
        Member {
            case: "the instance count a launch names",
            action: "RunInstances",
            beside: vec![p("ImageId", IMAGE_ID), p("MaxCount", "1")],
            field: "MinCount",
        },
        Member {
            case: "the hop limit a metadata default sets",
            action: "ModifyInstanceMetadataDefaults",
            beside: Vec::new(),
            field: "HttpPutResponseHopLimit",
        },
    ]
}

/// The values no integer member can read: each a distinct way text falls outside the form, and
/// the last three outside the WIDTH a 32-bit member declares rather than outside the form.
const UNREADABLE: [(&str, &str); 10] = [
    ("letters", "abc"),
    ("no value at all", ""),
    ("a decimal point", "1.5"),
    ("a thousands separator", "1,000"),
    ("a hexadecimal literal", "0x10"),
    ("a sign on its own", "-"),
    ("digits with a letter after them", "2x"),
    ("an exponent", "1e3"),
    ("a number above every integer width", "99999999999999999999"),
    ("a number above the width a 32-bit member declares", "2147483648"),
];

/// RULE: a value the member's integer type cannot read is refused `InvalidParameterValue` with
/// EC2's sentence for that class, naming the value the request sent.
#[tokio::test]
async fn a_value_no_integer_member_can_read_is_refused_in_ec2s_own_words() {
    let (router, _engine) = emulator();

    for member in members() {
        for (shape, value) in UNREADABLE {
            let case = format!("{} given {shape}", member.case);
            let mut params = member.beside.clone();
            params.push(p(member.field, value));
            let (status, body) = call(&router, REGION, member.action, &params).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400 from {}, got {status} with body {body}",
                member.action
            );
            let code = error_code(&body);
            assert_eq!(
                code,
                ec2::state::INVALID_PARAMETER_VALUE,
                "case {case:?}: expected {}, got {code:?} in {body}",
                ec2::state::INVALID_PARAMETER_VALUE
            );
            let message = error_message(&body);
            let expected = invalid_integer_value(value);
            assert_eq!(
                message, expected,
                "case {case:?}: expected {expected:?}, got {message:?}"
            );
        }
    }
}

/// One control row: what the case is called, the operation, the fields it sends, and the value
/// that must not be reported as unreadable.
type Readable = (&'static str, &'static str, Vec<(String, String)>, &'static str);

/// The control side of the same rule: a value the member's type CAN read is never refused this
/// way — the call goes on to whatever else the request gets wrong — and a value INSIDE the
/// integer form that falls outside the member's published `@range` keeps the range refusal,
/// because this reading screens the member's TYPE and not its bound.
#[tokio::test]
async fn a_readable_integer_is_never_refused_as_an_unreadable_one() {
    let (router, _engine) = emulator();

    let readable: Vec<Readable> = vec![
        (
            "a device index inside the type's range",
            "AttachNetworkInterface",
            vec![
                p("NetworkInterfaceId", INTERFACE_ID),
                p("InstanceId", INSTANCE_ID),
                p("DeviceIndex", "1"),
            ],
            "1",
        ),
        (
            // Below the smallest page this operation publishes: a value that IS an integer, so
            // the refusal is the page size's own rather than the integer reading's.
            "a page size below the published minimum",
            "DescribeInstances",
            vec![p("MaxResults", "4")],
            "4",
        ),
        (
            "a negative device index, which is an integer the type reads",
            "AttachNetworkInterface",
            vec![
                p("NetworkInterfaceId", INTERFACE_ID),
                p("InstanceId", INSTANCE_ID),
                p("DeviceIndex", "-1"),
            ],
            "-1",
        ),
        (
            "an integer with surrounding space, which the reader trims",
            "AttachNetworkInterface",
            vec![
                p("NetworkInterfaceId", INTERFACE_ID),
                p("InstanceId", INSTANCE_ID),
                p("DeviceIndex", " 1 "),
            ],
            " 1 ",
        ),
    ];

    for (case, action, params, value) in readable {
        let (_status, body) = call(&router, REGION, action, &params).await;
        let message = error_message(&body);
        assert_ne!(
            message,
            invalid_integer_value(value),
            "case {case:?}: a value the member's type reads must not be refused as unreadable, \
             got {body}"
        );
    }
}
