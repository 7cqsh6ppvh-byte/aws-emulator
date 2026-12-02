// SPDX-License-Identifier: CC0-1.0

//! What a cross-scope `AssociateWebACL` refusal SAYS, end to end over the wire.
//!
//! The rule: a web ACL whose scope does not serve the kind of resource the request
//! names is refused with `WAFInvalidParameterException` (HTTP 400), and which sentence
//! that refusal carries follows from the NAMESPACE the named web ACL lives in. A web
//! ACL of a Region's own namespace belongs to one Region, so an edge-served resource is
//! one that Region does not serve and the refusal is WAF's regional sentence, with no
//! structured members. A web ACL of the global namespace belongs to no Region, so there
//! is nothing to report a Region against and WAF reports the REFERENCE instead: the
//! invalid-ARN refusal, whose `Reason` is WAF's ARN sentence, whose `Field` is
//! `RESOURCE_ARN` and whose `Parameter` is the `WebACLArn` the request sent — composed
//! into `Error reason: <Reason>, field: <Field>, parameter: <Parameter>`, the same
//! envelope every refusal of an ARN WAF will not accept carries.
//!
//! The tables span the class rather than the one recorded pair: every documented
//! protected-resource form crossed with the scope its kind does NOT take, and then one
//! row per `WebACLArn` the parameter slot can carry, so the only thing that moves
//! between rows is the ARN the request sent. The harness is the one in
//! [`crate::web_acl_lifecycle`], so every call goes through the router's front door.

use serde_json::{json, Value};

use crate::web_acl_associations::{web_acl_for_resource, web_acl_scope, PROTECTED_RESOURCES};
use crate::web_acl_lifecycle::{create_web_acl, Waf};

/// The `ErrorReason` WAF carries for an ARN it will not accept, as recorded — fixed
/// text, the whole of it, for every refusal of that class.
const ARN_NOT_VALID_REASON: &str = "The ARN isn't valid. A valid ARN begins with arn: \
     and includes other information separated by colons or slashes.";

/// The `ParameterExceptionField` value WAF names for a rejected ARN
/// (`smithy_query(query="shape",shape="ParameterExceptionField")` lists the enum's
/// values; `RESOURCE_ARN` is the one recorded here, whichever of the two ARN members
/// carried the value).
const FIELD_RESOURCE_ARN: &str = "RESOURCE_ARN";

/// The whole message WAF answers when the resource kind the request names is not one
/// the web ACL's Region serves, as recorded: this sentence, with nothing of the
/// request in it and none of the structured members set.
const RESOURCE_NOT_SUPPORTED: &str = "The resource is not supported in current region";

/// The two scopes a web ACL can be created in
/// (`smithy_query(query="shape",shape="Scope")`).
const SCOPES: &[&str] = &["REGIONAL", "CLOUDFRONT"];

/// The message a cross-scope refusal carries for a web ACL of `web_acl_scope` named by
/// `web_acl_arn`: the invalid-ARN envelope for a web ACL of the global namespace, which
/// belongs to no Region, and WAF's regional sentence for one of a Region's own
/// namespace.
///
/// Shared with [`crate::web_acl_scope_for_resource_kind`], which crosses the same
/// catalogue the other way (which pairs BIND).
pub(crate) fn scope_refusal_message(web_acl_scope: &str, web_acl_arn: &str) -> String {
    if web_acl_scope == "CLOUDFRONT" {
        invalid_arn_message(web_acl_arn)
    } else {
        RESOURCE_NOT_SUPPORTED.to_string()
    }
}

/// The message WAF composes for an ARN it will not accept: its three structured
/// members, in the order the recorded responses show.
fn invalid_arn_message(arn: &str) -> String {
    format!(
        "Error reason: {ARN_NOT_VALID_REASON}, field: {FIELD_RESOURCE_ARN}, parameter: {arn}"
    )
}

/// The structured members of a refusal, as `(Field, Parameter, Reason)` — each `None`
/// when the refusal leaves that member out.
fn structured(refusal: &Value) -> (Option<&str>, Option<&str>, Option<&str>) {
    (
        refusal["Field"].as_str(),
        refusal["Parameter"].as_str(),
        refusal["Reason"].as_str(),
    )
}

/// Every documented resource form, named together with a web ACL of the scope its kind
/// does NOT take, is refused with the sentence that web ACL's namespace calls for — and
/// with the structured members that sentence is composed from.
#[tokio::test]
async fn a_cross_scope_refusal_carries_the_sentence_the_web_acls_namespace_calls_for() {
    let waf = Waf::new();

    // One web ACL per scope, so every row names a web ACL this account really holds:
    // what is under test is the SCOPE of a stored web ACL, not an ARN naming nothing.
    let mut web_acls: Vec<(&str, String)> = Vec::new();
    for scope in SCOPES {
        let name = format!("refusal-reason-{}-acl", scope.to_lowercase());
        let (_id, arn, _token) = create_web_acl(&waf, scope, &name, json!([])).await;
        web_acls.push((scope, arn));
    }

    for (resource_case, resource_arn, resource_type) in PROTECTED_RESOURCES {
        let serving_scope = web_acl_scope(resource_type);
        for (scope, web_acl_arn) in &web_acls {
            if *scope == serving_scope {
                continue;
            }
            let case = format!("{resource_case} with a {scope} web ACL");
            let refusal = waf
                .refused(
                    "AssociateWebACL",
                    json!({ "ResourceArn": resource_arn, "WebACLArn": web_acl_arn }),
                    "WAFInvalidParameterException",
                    &case,
                )
                .await;
            let expected_message = scope_refusal_message(scope, web_acl_arn);
            assert_eq!(
                refusal["message"].as_str(),
                Some(expected_message.as_str()),
                "case {case:?}: expected the message {expected_message:?}, got {refusal}"
            );
            let expected_members = if *scope == "CLOUDFRONT" {
                (
                    Some(FIELD_RESOURCE_ARN),
                    Some(web_acl_arn.as_str()),
                    Some(ARN_NOT_VALID_REASON),
                )
            } else {
                (None, None, None)
            };
            assert_eq!(
                structured(&refusal),
                expected_members,
                "case {case:?}: expected (Field, Parameter, Reason) {expected_members:?}, \
                 got {refusal}"
            );
            // The refusal is judged before anything is written, so the resource still
            // carries nothing: a sentence is not a fix if the binding happened anyway.
            let bound = web_acl_for_resource(&waf, resource_arn).await;
            assert!(
                bound.is_none(),
                "case {case:?}: a refused association must bind nothing, got {bound:?}"
            );
        }
    }
}

/// The `Parameter` slot of the invalid-ARN refusal is the `WebACLArn` the request sent,
/// whatever that string is — so the message's fixed text is one template and the ARN is
/// the only part that moves.
#[tokio::test]
async fn the_refusals_parameter_is_the_web_acl_arn_the_request_sent() {
    let waf = Waf::new();

    // The protected resource is the same for every row — a resource kind served in one
    // Region, so a global-namespace web ACL ARN is refused for it — and each row sends
    // a DIFFERENT `WebACLArn`: three web ACLs of the global namespace this account
    // holds, each carrying its own minted name and id, then two strings that are no
    // wafv2 ARN at all, which the same template refuses (both at least the 20
    // characters `ResourceArn` requires, so the length constraint is not what answers).
    let (_case, resource_arn, resource_type) = PROTECTED_RESOURCES
        .iter()
        .find(|(_, _, resource_type)| web_acl_scope(resource_type) == "REGIONAL")
        .expect("a documented resource form served in one Region");
    assert_eq!(
        web_acl_scope(resource_type),
        "REGIONAL",
        "the row under test must be a resource kind served in one Region, got \
         {resource_type}"
    );

    let mut sent: Vec<String> = Vec::new();
    for suffix in ["first", "second", "third"] {
        let (_id, arn, _token) =
            create_web_acl(&waf, "CLOUDFRONT", &format!("parameter-slot-{suffix}"), json!([])).await;
        sent.push(arn);
    }
    sent.push("not-a-wafv2-arn-but-long-enough".to_string());
    sent.push("arn:aws:iam::123456789012:role/not-a-web-acl".to_string());

    for web_acl_arn in &sent {
        let case = format!("AssociateWebACL carrying the WebACLArn {web_acl_arn}");
        let refusal = waf
            .refused(
                "AssociateWebACL",
                json!({ "ResourceArn": resource_arn, "WebACLArn": web_acl_arn }),
                "WAFInvalidParameterException",
                &case,
            )
            .await;
        let expected_message = invalid_arn_message(web_acl_arn);
        assert_eq!(
            refusal["message"].as_str(),
            Some(expected_message.as_str()),
            "case {case:?}: expected the message {expected_message:?}, got {refusal}"
        );
        assert_eq!(
            structured(&refusal),
            (
                Some(FIELD_RESOURCE_ARN),
                Some(web_acl_arn.as_str()),
                Some(ARN_NOT_VALID_REASON)
            ),
            "case {case:?}: the refusal must carry the ARN the request sent, got {refusal}"
        );
    }

    // Distinct ARNs really did reach the parameter slot: a message that carried a
    // literal would repeat itself.
    let parameters: std::collections::BTreeSet<&String> = sent.iter().collect();
    assert_eq!(
        parameters.len(),
        sent.len(),
        "the rows must send distinct WebACLArn values, got {sent:?}"
    );
}
