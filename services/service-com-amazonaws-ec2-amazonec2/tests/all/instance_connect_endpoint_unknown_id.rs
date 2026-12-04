// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS an unresolvable resource id, over the EC2 Instance Connect Endpoint —
//! driven over the wire the service actually speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=…`, answered with XML
//! (README.md / OPERATIONS.md "Wire protocol").
//!
//! RULE: a request naming a well-formed resource id this account holds no resource for is
//! refused with that resource's own `Invalid<Kind>.NotFound` code and the sentence the
//! OPERATION that was asked words that resource's absence with. For an EC2 Instance Connect
//! Endpoint there are two such sentences, and which one an operation answers is a fact of that
//! operation rather than of the id:
//!
//! * the delete, the describe and the tag plane name the resource by the display name AWS
//!   publishes it under, state the id UNQUOTED and follow the verdict with the remedy: `The
//!   Instance Connect Endpoint <id> does not exist. Add an existing Instance Connect Endpoint
//!   ID and retry your request.`;
//! * `ModifyInstanceConnectEndpoint` answers the generic resource sentence instead: `The
//!   instance-connect-endpoint ID '<id>' does not exist`, naming the modelled resource label
//!   and quoting the id.
//!
//! In both the only variable part is the id the REQUEST named; everything else is fixed text,
//! and the CODE is one for every operation.
//!
//! The rows differ along what the rule generalises over: WHICH operation names the id (the
//! modify, the delete, the describe and the tag plane, which refuses an id of this kind through
//! the same seam), WHICH id form it names (the short and the long id form EC2 issues), and what
//! else the request carries. The per-resource half of the rule is covered beside this by every
//! other suite that asserts one of these refusals; this suite is about the WORDINGS.

use ec2::state::{
    INSTANCE_CONNECT_ENDPOINT_ID_PREFIX, INVALID_INSTANCE_CONNECT_ENDPOINT_ID_NOT_FOUND,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;

use super::ec2_query::{call, error_code, error_message, filters, tagging};
use super::wire::{param, Param};

/// The Region every call here is signed for; it only selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// Two ids no endpoint of the account has, in the two id forms EC2 issues: 8 and 17 hexadecimal
/// digits after the resource's prefix ([`INSTANCE_CONNECT_ENDPOINT_ID_PREFIX`]).
fn unissued_ids() -> Vec<String> {
    vec![
        format!("{INSTANCE_CONNECT_ENDPOINT_ID_PREFIX}0a1b2c3d"),
        format!("{INSTANCE_CONNECT_ENDPOINT_ID_PREFIX}0123456789abcdef0"),
    ]
}

/// The sentence the delete, the describe and the tag plane answer: the resource's display name,
/// the id unquoted, and the remedy. Written out here rather than read off the code under test,
/// because the wording is what this suite pins.
fn display_name_sentence(id: &str) -> String {
    format!(
        "The Instance Connect Endpoint {id} does not exist. Add an existing Instance \
         Connect Endpoint ID and retry your request."
    )
}

/// The sentence `ModifyInstanceConnectEndpoint` answers: the modelled resource label and the id
/// in single quotes, with no remedy — the generic sentence this service words an id that names
/// nothing with, likewise written out here.
fn modelled_label_sentence(id: &str) -> String {
    format!("The instance-connect-endpoint ID '{id}' does not exist")
}

/// The sentence one operation words an id that names nothing in, as a template of that id.
type Sentence = fn(&str) -> String;

/// One row of the table: the action, the fields that name the id in that operation's own
/// request, and the sentence that operation words the refusal in.
type Asked = (&'static str, Vec<Param>, Sentence);

/// The operations that can be asked about one such id, each as the action, the fields that
/// name the id in that operation's own request, and the sentence that operation words the
/// refusal in.
fn naming(id: &str) -> Vec<Asked> {
    vec![
        (
            "ModifyInstanceConnectEndpoint",
            vec![
                param("InstanceConnectEndpointId", id),
                param("SecurityGroupId.1", "sg-0123456789abcdef0"),
            ],
            modelled_label_sentence as Sentence,
        ),
        (
            "DeleteInstanceConnectEndpoint",
            vec![param("InstanceConnectEndpointId", id)],
            display_name_sentence as Sentence,
        ),
        (
            "DescribeInstanceConnectEndpoints",
            vec![param("InstanceConnectEndpointId.1", id)],
            display_name_sentence as Sentence,
        ),
        (
            "CreateTags",
            tagging(id, &[("Name", "a tag for an endpoint that does not exist")]),
            display_name_sentence as Sentence,
        ),
        (
            "DeleteTags",
            tagging(id, &[("Name", "a tag for an endpoint that does not exist")]),
            display_name_sentence as Sentence,
        ),
    ]
}

/// The rule: every operation that cannot resolve an EC2 Instance Connect Endpoint id refuses it
/// with the resource's `NotFound` code and the sentence THAT operation words an id that names
/// nothing with.
#[tokio::test]
async fn an_unresolvable_endpoint_id_is_refused_in_the_wording_of_the_operation_asked() {
    let (router, _engine) = super::ec2_query::emulator();
    for id in unissued_ids() {
        for (action, params, sentence) in naming(&id) {
            let case = format!("{action} naming {id}");
            let (status, body) = call(&router, REGION, action, &params).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with body {body}"
            );
            let code = error_code(&body);
            assert_eq!(
                code, INVALID_INSTANCE_CONNECT_ENDPOINT_ID_NOT_FOUND,
                "case {case:?}: expected the code \
                 {INVALID_INSTANCE_CONNECT_ENDPOINT_ID_NOT_FOUND}, got {code} with body {body}"
            );
            let expected = sentence(&id);
            let actual = error_message(&body);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the message {expected:?}, got {actual:?}"
            );
        }
    }
}

/// The rule, the other way round: a FILTER naming such an id resolves nothing rather than being
/// refused — "the ID of the EC2 Instance Connect Endpoint" as a filter value narrows the report,
/// so a value no endpoint holds reports no endpoint at all.
#[tokio::test]
async fn a_filter_naming_an_unresolvable_endpoint_id_reports_nothing() {
    let (router, _engine) = super::ec2_query::emulator();
    for id in unissued_ids() {
        let case = format!("a describe filtered on {id}");
        let (status, body) = call(
            &router,
            REGION,
            "DescribeInstanceConnectEndpoints",
            &filters(&[("instance-connect-endpoint-id", &[id.as_str()])]),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a filter is not an id to resolve, got {status} with body {body}"
        );
        assert!(
            !body.contains(INSTANCE_CONNECT_ENDPOINT_ID_PREFIX),
            "case {case:?}: expected no endpoint reported, got {body}"
        );
    }
}
