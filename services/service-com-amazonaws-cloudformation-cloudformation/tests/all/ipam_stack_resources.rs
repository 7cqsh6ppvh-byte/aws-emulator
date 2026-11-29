// SPDX-License-Identifier: CC0-1.0

//! The Amazon VPC IPAM a stack declares is CREATED IN AMAZON EC2 — the IPAM, a scope of it and
//! a pool in a scope.
//!
//! RULE: **a declared resource of a type whose owning service this emulator serves is created
//! in that service**, so the id the stack publishes for it is the identifier that service
//! minted and the resource is readable through that service's own API. An IPAM a stack only
//! RECORDED would publish an `ipam-…` id `DescribeIpams` reports nothing for, its scope would
//! hold no pool, and a VPC declared with `Ipv4IpamPoolId` pointing at the stack's own pool
//! could take no CIDR out of it — the deployed network would report success and manage no
//! address space at all.
//!
//! The rows differ along what the rule generalises over: which scope a pool is declared in
//! (one the stack creates, and the IPAM's own default scope read through `Fn::GetAtt`), and
//! whether the pool's declaration asks for provisioned CIDRs — which are no member of
//! `CreateIpamPool` and so reach that service as provisions of their own.

use crate::stack_lifecycle::{
    call, create_stack, ec2, member, router, settled_stack, xml_text, xml_texts,
};

/// A stack declaring the three IPAM resources: the IPAM, a scope the stack creates in it, and
/// a pool in that scope carrying one provisioned CIDR.
const WITH_ITS_OWN_SCOPE: &str = r#"{"Resources":{
    "Ipam":{"Type":"AWS::EC2::IPAM","Properties":{"Description":"the stack's IPAM",
      "Tier":"free","OperatingRegions":[{"RegionName":"us-east-1"}],
      "Tags":[{"Key":"Suite","Value":"ipam-stack"}]}},
    "Scope":{"Type":"AWS::EC2::IPAMScope","Properties":{"IpamId":{"Ref":"Ipam"},
      "Description":"the stack's scope"}},
    "Pool":{"Type":"AWS::EC2::IPAMPool","Properties":{"IpamScopeId":{"Ref":"Scope"},
      "AddressFamily":"ipv4","Locale":"us-east-1","Description":"the stack's pool",
      "AllocationDefaultNetmaskLength":24,
      "ProvisionedCidrs":[{"Cidr":"10.40.0.0/16"}]}}},
  "Outputs":{
    "IpamId":{"Value":{"Ref":"Ipam"}},
    "ScopeId":{"Value":{"Ref":"Scope"}},
    "PoolId":{"Value":{"Ref":"Pool"}}}}"#;

/// A stack whose pool is declared straight in the IPAM's own PRIVATE DEFAULT scope, read off
/// the IPAM through `Fn::GetAtt` — the attribute only Amazon EC2 knows the value of, so this
/// is also what pins that the stand-in is re-pointed at the scope that service minted.
const IN_THE_DEFAULT_SCOPE: &str = r#"{"Resources":{
    "Ipam":{"Type":"AWS::EC2::IPAM","Properties":{
      "OperatingRegions":[{"RegionName":"us-east-1"}]}},
    "Pool":{"Type":"AWS::EC2::IPAMPool","Properties":{
      "IpamScopeId":{"Fn::GetAtt":["Ipam","PrivateDefaultScopeId"]},
      "AddressFamily":"ipv4"}}},
  "Outputs":{
    "IpamId":{"Value":{"Ref":"Ipam"}},
    "ScopeId":{"Value":{"Fn::GetAtt":["Ipam","PrivateDefaultScopeId"]}},
    "PoolId":{"Value":{"Ref":"Pool"}}}}"#;

/// The state Amazon EC2 reports each of these resources in once its creation has finished.
const CREATE_COMPLETE: &str = "create-complete";

/// The output value of `key`, as the settled stack reported it.
fn published(case: &str, body: &str, key: &str) -> String {
    let keys = xml_texts(body, "OutputKey");
    let values = xml_texts(body, "OutputValue");
    keys.iter()
        .zip(values.iter())
        .find(|(name, _)| name.as_str() == key)
        .map(|(_, value)| value.clone())
        .unwrap_or_else(|| panic!("case {case:?}: the stack published no {key} in {body}"))
}

/// Deploy `template` as `stack`, wait for it to settle and answer the body that reported it.
async fn deployed(case: &str, router: &smithy_server_runtime::MultiServiceRouter, stack: &str, template: &str) -> String {
    let (status, body) = create_stack(router, stack, template, &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateStack answered {status} with {body}"
    );
    let settled = settled_stack(router, case, stack).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the deploy to complete, got {settled}"
    );
    settled
}

/// RULE: every IPAM resource the stack declared exists in Amazon EC2, under the id the stack
/// published, with the members the declaration asked for — and the stack's teardown takes each
/// of them away there.
#[tokio::test]
async fn an_ipam_stack_creates_every_resource_in_ec2() {
    // (the case, the stack name, the template, whether the pool declares a provisioned CIDR)
    let rows: &[(&str, &str, &str, bool)] = &[
        (
            "a pool in a scope the stack creates",
            "ipam-stack-own-scope",
            WITH_ITS_OWN_SCOPE,
            true,
        ),
        (
            "a pool in the IPAM's default private scope",
            "ipam-stack-default-scope",
            IN_THE_DEFAULT_SCOPE,
            false,
        ),
    ];
    for (case, stack, template, provisions) in rows {
        let router = router();
        let settled = deployed(case, &router, stack, template).await;

        let ipam_id = published(case, &settled, "IpamId");
        let scope_id = published(case, &settled, "ScopeId");
        let pool_id = published(case, &settled, "PoolId");
        for (what, id, prefix) in [
            ("the IPAM", &ipam_id, "ipam-"),
            ("the scope", &scope_id, "ipam-scope-"),
            ("the pool", &pool_id, "ipam-pool-"),
        ] {
            assert!(
                id.starts_with(prefix),
                "case {case:?}: expected {what} to publish an {prefix}… id, got {id:?}"
            );
        }

        // Each resource is readable through Amazon EC2's own API, under the id the stack
        // published, in the state that service reports a created one in.
        for (action, parameter, id, what) in [
            ("DescribeIpams", "IpamId.1", &ipam_id, "the IPAM"),
            (
                "DescribeIpamScopes",
                "IpamScopeId.1",
                &scope_id,
                "the scope",
            ),
            ("DescribeIpamPools", "IpamPoolId.1", &pool_id, "the pool"),
        ] {
            let (status, body) = ec2(&router, action, &[(parameter, id)]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: {action} for {what} answered {status} with {body}"
            );
            assert!(
                body.contains(id.as_str()),
                "case {case:?}: expected {action} to report {what} {id}, got {body}"
            );
            assert_eq!(
                xml_text(&body, "state").as_deref(),
                Some(CREATE_COMPLETE),
                "case {case:?}: expected {what} to be {CREATE_COMPLETE}, got {body}"
            );
        }

        // The pool really sits in the scope the declaration named, which is what makes the
        // `Ref`/`Fn::GetAtt` the template resolved the identifier that service minted.
        let (_, pool) = ec2(&router, "DescribeIpamPools", &[("IpamPoolId.1", &pool_id)]).await;
        assert!(
            pool.contains(&format!("ipam-scope/{scope_id}")),
            "case {case:?}: expected the pool's scope ARN to name {scope_id}, got {pool}"
        );

        // "The CIDRs provisioned to the IPAM pool" are no member of the create, so what says
        // they reached that service is its own read of the pool's CIDRs.
        let (status, cidrs) = ec2(
            &router,
            "GetIpamPoolCidrs",
            &[("IpamPoolId", &pool_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetIpamPoolCidrs answered {status} with {cidrs}"
        );
        let reported = xml_texts(&cidrs, "cidr");
        let expected: Vec<String> = if *provisions {
            vec!["10.40.0.0/16".to_string()]
        } else {
            Vec::new()
        };
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the declared CIDRs {expected:?}, got {reported:?}"
        );

        // The teardown asks Amazon EC2 for each of them, in an order it accepts: a pool that
        // service still held would have refused the scope's own deletion, and a scope holding
        // a pool would have refused the IPAM's.
        let (status, body) = call(&router, "DeleteStack", &[member("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteStack answered {status} with {body}"
        );
        let after = settled_stack(&router, case, stack).await;
        assert!(
            after.is_empty()
                || xml_text(&after, "StackStatus").as_deref() == Some("DELETE_COMPLETE"),
            "case {case:?}: expected the teardown to reach DELETE_COMPLETE, got {after}"
        );
        for (action, parameter, id, what) in [
            ("DescribeIpamPools", "IpamPoolId.1", &pool_id, "the pool"),
            ("DescribeIpams", "IpamId.1", &ipam_id, "the IPAM"),
        ] {
            let (status, refused) = ec2(&router, action, &[(parameter, id)]).await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected {action} on the deleted {what} {id} to be refused, \
                 got {status} with {refused}"
            );
            assert_eq!(
                xml_text(&refused, "Code").as_deref().map(|code| code
                    .ends_with(".NotFound")),
                Some(true),
                "case {case:?}: expected a not-found refusal for {what} {id}, got {refused}"
            );
        }
    }
}
