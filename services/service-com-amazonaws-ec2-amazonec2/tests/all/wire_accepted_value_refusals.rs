// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the refusals EC2 answers for a value the WIRE ACCEPTS and the SERVICE
//! then will not take, driven over the wire the service actually speaks — `ec2Query`, through
//! the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test is that A VALUE THE SERVICE REFUSES IS ANSWERED WITH THE SERVICE'S OWN
//! ERROR CODE AND SENTENCE, NEVER AS A SHAPE-VALIDATION REPORT: a member whose modelled value
//! set is narrower than what AWS admits on the wire is taken past the boundary walk and
//! refused by the operation (`ModifyVpcTenancy`'s tenancy is `UnsupportedTenancy`, a Traffic
//! Mirror rule FIELD outside its catalog is `InvalidParameterValue`), a number outside the
//! range a parameter publishes is `InvalidParameterValue` for the VALUE it is rather than
//! `MissingParameter` for a parameter the request did carry, and a combination the operation
//! cannot serve carries the sentence AWS words for it.
//!
//! Each table row is a distinct input along what the rule generalises over — which value, how
//! far outside the catalog or the range it is, and which of the two calls that write a Traffic
//! Mirror rule's number carries it — so no single call is the specification. A row inside the
//! catalog or the range sits beside them, because a refusal that refused everything would
//! satisfy the refusal rows alone.

use super::ec2_query::{call, element, error_code, error_message};
use super::wire::{param, Param};

use ec2::state::{
    MAX_TRAFFIC_MIRROR_FILTER_RULE_NUMBER, MIN_TRAFFIC_MIRROR_FILTER_RULE_NUMBER,
    UNSUPPORTED_TENANCY,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// EC2's code for a parameter whose VALUE the service cannot use.
const INVALID_PARAMETER_VALUE: &str = "InvalidParameterValue";

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn op(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = op(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// One element of a response body, or a panic naming the case.
fn member(case: &str, body: &str, name: &str) -> String {
    element(body, name).unwrap_or_else(|| panic!("case {case:?}: no <{name}> in {body}"))
}

/// A VPC of the account, as its id.
async fn vpc(case: &str, router: &MultiServiceRouter, cidr_block: &str) -> String {
    let created = ok(case, router, "CreateVpc", &[param("CidrBlock", cidr_block)]).await;
    member(case, &created, "vpcId")
}

/// "You can change the instance tenancy attribute of a VPC to `default` only. You cannot
/// change the instance tenancy attribute to `dedicated`": every other tenancy is taken on the
/// wire and refused by the SERVICE, which is a different answer from a value the shape
/// rejected — and the one tenancy the operation may set is served.
#[tokio::test]
async fn a_tenancy_this_operation_cannot_set_is_refused_by_the_service() {
    let (router, _engine) = super::ec2_query::emulator();
    let vpc_id = vpc("the fixtures", &router, "10.180.0.0/16").await;

    // (case, the tenancy the request names)
    let refused: Vec<(&str, &str)> = vec![
        ("the dedicated tenancy", "dedicated"),
        ("the host tenancy", "host"),
        ("a tenancy no catalog of this model holds", "sim2real-bogus"),
        ("the default tenancy in another case", "DEFAULT"),
    ];
    for (case, tenancy) in refused {
        let (status, body) = op(
            &router,
            "ModifyVpcTenancy",
            &[param("VpcId", &vpc_id), param("InstanceTenancy", tenancy)],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body).as_str(),
            UNSUPPORTED_TENANCY,
            "case {case:?}: expected the service's own code for a tenancy it cannot set, got \
             {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("The tenancy value {tenancy} is not supported."),
            "case {case:?}: expected the sentence EC2 words for this, got {body}"
        );
    }

    // The one tenancy the operation may set is served, and it reaches the VPC: a refusal that
    // refused everything would satisfy the rows above on its own.
    let modified = ok(
        "the default tenancy",
        &router,
        "ModifyVpcTenancy",
        &[param("VpcId", &vpc_id), param("InstanceTenancy", "default")],
    )
    .await;
    assert_eq!(
        element(&modified, "return").as_deref(),
        Some("true"),
        "the modification the operation may make must succeed, got {modified}"
    );
    let described = ok(
        "the tenancy that reached the VPC",
        &router,
        "DescribeVpcs",
        &[param("VpcId.1", &vpc_id)],
    )
    .await;
    assert_eq!(
        element(&described, "instanceTenancy").as_deref(),
        Some("default"),
        "the stored tenancy is what the modification set, got {described}"
    );

    // A VPC the account does not hold is still resolved AFTER the value is judged, so the
    // tenancy refusal does not depend on the resource existing.
    let (status, body) = op(
        &router,
        "ModifyVpcTenancy",
        &[
            param("VpcId", "vpc-0123456789abcdef0"),
            param("InstanceTenancy", "dedicated"),
        ],
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str()),
        (400, UNSUPPORTED_TENANCY),
        "the value is judged before the resource is resolved, got {status} with body {body}"
    );
}

/// A Traffic Mirror rule NUMBER is a value: one outside the range the parameter publishes is
/// refused for the value it is — the zero a request can send for it included — and a number
/// inside that range is served, by both calls that write one.
#[tokio::test]
async fn a_rule_number_outside_its_published_range_is_refused_as_a_value() {
    let (router, _engine) = super::ec2_query::emulator();
    let filter = ok("the fixtures", &router, "CreateTrafficMirrorFilter", &[]).await;
    let filter_id = member("the fixtures", &filter, "trafficMirrorFilterId");

    // The sentence EC2 words for a number outside a numbered rule set's range names the
    // member and the range it publishes, and its one echoed part is the number the REQUEST
    // sent — the same sentence a network ACL's numbered entries are refused with
    // (`state::rule_number_out_of_range_message`).
    let expected_message = |rule_number: &str| {
        format!(
            "Value ({rule_number}) for parameter ruleNumber is invalid. Rulenumber must be in \
             range {MIN_TRAFFIC_MIRROR_FILTER_RULE_NUMBER}..\
             {MAX_TRAFFIC_MIRROR_FILTER_RULE_NUMBER}"
        )
    };

    // (case, the number the request sends)
    let refused: Vec<(&str, String)> = vec![
        ("zero", "0".to_string()),
        ("one below the floor", "-1".to_string()),
        ("a long way below it", "-32767".to_string()),
        (
            "one above the ceiling",
            (MAX_TRAFFIC_MIRROR_FILTER_RULE_NUMBER + 1).to_string(),
        ),
        ("a long way above it", "1000000".to_string()),
    ];
    for (case, rule_number) in &refused {
        let (status, body) = op(
            &router,
            "CreateTrafficMirrorFilterRule",
            &rule_params(&filter_id, rule_number),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body).as_str(),
            INVALID_PARAMETER_VALUE,
            "case {case:?}: a number outside the range is a value the parameter cannot take, \
             not a parameter the request left out, got {body}"
        );
        assert_eq!(
            error_message(&body),
            expected_message(rule_number),
            "case {case:?}: expected the sentence EC2 words for this, got {body}"
        );
    }

    // Each published bound and a number between them are served, so the rows above are about
    // the range rather than about the member.
    let mut created: Vec<String> = Vec::new();
    for (case, rule_number) in [
        ("the floor the range publishes", MIN_TRAFFIC_MIRROR_FILTER_RULE_NUMBER),
        ("a number between the bounds", 500),
        ("the ceiling the range publishes", MAX_TRAFFIC_MIRROR_FILTER_RULE_NUMBER),
    ] {
        let body = ok(
            case,
            &router,
            "CreateTrafficMirrorFilterRule",
            &rule_params(&filter_id, &rule_number.to_string()),
        )
        .await;
        assert_eq!(
            element(&body, "ruleNumber").as_deref(),
            Some(rule_number.to_string().as_str()),
            "case {case:?}: the rule must carry the number the request asked for, got {body}"
        );
        created.push(member(case, &body, "trafficMirrorFilterRuleId"));
    }

    // The MODIFY of a rule holds the same number to the same range and refuses it in the same
    // words: one rule, two calls, one answer.
    let rule_id = created
        .first()
        .cloned()
        .expect("the rows above created a rule");
    for (case, rule_number) in &refused {
        let (status, body) = op(
            &router,
            "ModifyTrafficMirrorFilterRule",
            &[
                param("TrafficMirrorFilterRuleId", &rule_id),
                param("RuleNumber", rule_number),
            ],
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, INVALID_PARAMETER_VALUE),
            "case {case:?}: expected the modify to refuse the same number, got {status} with \
             body {body}"
        );
        assert_eq!(
            error_message(&body),
            expected_message(rule_number),
            "case {case:?}: expected the same sentence from the modify, got {body}"
        );
    }
    let modified = ok(
        "a number the modify may set",
        &router,
        "ModifyTrafficMirrorFilterRule",
        &[
            param("TrafficMirrorFilterRuleId", &rule_id),
            param("RuleNumber", "4000"),
        ],
    )
    .await;
    assert_eq!(
        element(&modified, "ruleNumber").as_deref(),
        Some("4000"),
        "the modification the operation may make must reach the rule, got {modified}"
    );
}

/// The members a `CreateTrafficMirrorFilterRule` carries beside the number under test: the
/// rule is created in one direction, with one action and both CIDR blocks, which is the
/// smallest request the operation serves.
fn rule_params(filter_id: &str, rule_number: &str) -> Vec<Param> {
    vec![
        param("TrafficMirrorFilterId", filter_id),
        param("TrafficDirection", "ingress"),
        param("RuleAction", "accept"),
        param("RuleNumber", rule_number),
        param("DestinationCidrBlock", "10.0.0.0/24"),
        param("SourceCidrBlock", "10.0.1.0/24"),
    ]
}

/// A property a modify may REMOVE from a Traffic Mirror rule is named out of a catalog the
/// model declares: a name outside it is refused with the service's own parameter sentence
/// rather than as a shape-validation report, and every name inside it is served.
#[tokio::test]
async fn a_rule_field_outside_its_catalog_is_refused_by_the_service() {
    let (router, _engine) = super::ec2_query::emulator();
    let filter = ok("the fixtures", &router, "CreateTrafficMirrorFilter", &[]).await;
    let filter_id = member("the fixtures", &filter, "trafficMirrorFilterId");
    let mut params = rule_params(&filter_id, "100");
    params.push(param("Description", "the rule the rows modify"));
    params.push(param("Protocol", "6"));
    let created = ok(
        "the fixtures",
        &router,
        "CreateTrafficMirrorFilterRule",
        &params,
    )
    .await;
    let rule_id = member("the fixtures", &created, "trafficMirrorFilterRuleId");

    // (case, the value sent as a field to remove)
    let refused: Vec<(&str, &str)> = vec![
        ("a member name of the rule that is no field", "rule-number"),
        ("a field spelled in another case", "Description"),
        ("a name no catalog of this model holds", "sim2real-bogus"),
        ("an empty name", ""),
    ];
    for (case, field) in refused {
        let (status, body) = op(
            &router,
            "ModifyTrafficMirrorFilterRule",
            &[
                param("TrafficMirrorFilterRuleId", &rule_id),
                param("RemoveField.1", field),
            ],
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body).as_str(),
            INVALID_PARAMETER_VALUE,
            "case {case:?}: a value outside the catalog is the service's own parameter \
             refusal, got {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("No Field exists with name: {field}"),
            "case {case:?}: expected the sentence EC2 words for this, got {body}"
        );
    }

    // Every name the catalog DOES hold is served, so the rows above are about the catalog
    // rather than about the member. The catalog is read off the model's own value set.
    for field in ec2::ops::types::TRAFFIC_MIRROR_FILTER_RULE_FIELD_VALUES {
        let body = ok(
            field,
            &router,
            "ModifyTrafficMirrorFilterRule",
            &[
                param("TrafficMirrorFilterRuleId", &rule_id),
                param("RemoveField.1", field),
            ],
        )
        .await;
        assert_eq!(
            element(&body, "trafficMirrorFilterRuleId").as_deref(),
            Some(rule_id.as_str()),
            "case {field:?}: the modify must answer for the rule it changed, got {body}"
        );
    }
}

/// "Either imageLocation or rootDeviceName must be set.": a register that describes no root
/// file system at all is refused with AWS's own sentence for that combination, and one that
/// describes either is served.
#[tokio::test]
async fn a_register_that_names_no_source_is_refused_with_aws_own_sentence() {
    let (router, _engine) = super::ec2_query::emulator();

    let (status, body) = op(
        &router,
        "RegisterImage",
        &[param("Name", "an-image-with-no-source")],
    )
    .await;
    assert_eq!(
        status, 400,
        "a register that describes no root file system is refused, got {status} with body \
         {body}"
    );
    assert_eq!(
        error_code(&body).as_str(),
        "InvalidParameterCombination",
        "expected the combination code, got {body}"
    );
    assert_eq!(
        error_message(&body),
        "Either imageLocation or rootDeviceName must be set.",
        "expected AWS's own sentence for the missing-source combination, got {body}"
    );

    // Either source takes the register PAST this combination, so the refusal above is about
    // the combination rather than about the operation: a root device name mints the AMI, and
    // a manifest in Amazon S3 is answered about THAT bucket rather than about a missing
    // source (the object it names is a resource of another service, which this account holds
    // none of here).
    let registered = ok(
        "a root device name",
        &router,
        "RegisterImage",
        &[
            param("Name", "an-image-from-a-root-device"),
            param("RootDeviceName", "/dev/sda1"),
        ],
    )
    .await;
    assert!(
        element(&registered, "imageId").is_some(),
        "a register that names a root device mints an AMI, got {registered}"
    );
    let (status, body) = op(
        &router,
        "RegisterImage",
        &[
            param("Name", "an-image-from-a-manifest"),
            param(
                "ImageLocation",
                "amzn-s3-demo-bucket/image.manifest.xml",
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "the manifest this account cannot read is still a refusal, got {status} with body \
         {body}"
    );
    assert_ne!(
        error_code(&body).as_str(),
        "InvalidParameterCombination",
        "a register that names a manifest HAS named a source, so it is never refused for the \
         missing-source combination, got {body}"
    );
}
