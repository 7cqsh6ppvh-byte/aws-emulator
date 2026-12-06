// SPDX-License-Identifier: CC0-1.0

//! What a `ResourceNotFoundException` of this service puts on the wire, driven
//! end-to-end over its own `restJson1` wire through the parent suite's emulator.
//!
//! ONE rule, asserted over a table that spans the class rather than one recorded
//! shape: a not-found refusal of this service serializes the `message` member alone.
//! The shape models two locator members beside it — `resourceId`, and `resourceType`,
//! which it makes `@required`
//! (`smithy_query(query="shape",shape="ResourceNotFoundException")`) — and this
//! service populates NEITHER for this error, whichever resource the id was looked up
//! as and whichever operation reported it, so the kind and the id reach a client only
//! through the sentence. The table is the sibling refusal-body suite's own rows plus
//! every other not-found path of this service, so the rows differ along everything the
//! rule generalises over: the resource kind, the operation and its method, where the id
//! arrived (a URI label, a query parameter, the request body, or inside a resource
//! ARN), which of the service's three refusal builders worded it, and the form of the
//! id itself.
//!
//! The sibling error class this service DOES report both members on — the 409 a
//! replayed `clientToken` answers with — is asserted here too, so the rule is about
//! this one error class and not about every refusal body.

use serde_json::json;

use super::refusal_bodies::{not_found_routes, NotFoundRoute};
use super::{not_found_by_id, Emulator, ACCOUNT_ID, REGION, SIGNING_NAME};

/// The routes the sibling refusal-body suite already tables (the Global Resolver, DNS
/// View and firewall-domain-list id lookups), plus every OTHER not-found path of this
/// service a single request reaches: the domain membership of a list, the firewall rule
/// read and create, the core network endpoint read, update and delete, the access source
/// read, and the tag family, which carries the id inside a resource ARN rather than as
/// an id of its own.
fn routes() -> Vec<NotFoundRoute> {
    let mut routes = not_found_routes();
    routes.extend(vec![
        NotFoundRoute {
            operation: "ListFirewallDomains",
            method: "GET",
            request: |id| (format!("/firewall-domain-lists/{id}/domains"), None),
            message: |id| not_found_by_id("FirewallDomainList", id),
        },
        NotFoundRoute {
            operation: "UpdateFirewallDomains",
            method: "PATCH",
            request: |id| {
                (
                    format!("/firewall-domain-lists/{id}/domains"),
                    Some(json!({ "operation": "ADD", "domains": ["example.com"] })),
                )
            },
            message: |id| not_found_by_id("FirewallDomainList", id),
        },
        NotFoundRoute {
            // The RULE read path words a missing rule with its own code and its own
            // sentence, which states the id with no colon before it: the third refusal
            // builder of this service, which the rule covers just the same.
            operation: "GetFirewallRule",
            method: "GET",
            request: |id| (format!("/firewall-rules/{id}"), None),
            message: |id| format!("[GR-ERR04500] No FirewallRule found with ID {id}"),
        },
        NotFoundRoute {
            // The id the lookup misses on arrives in the request BODY here.
            operation: "CreateFirewallRule",
            method: "POST",
            request: |id| {
                (
                    "/firewall-rules".to_string(),
                    Some(json!({
                        "dnsViewId": id,
                        "name": "a-rule",
                        "action": "BLOCK",
                        "blockResponse": "NXDOMAIN",
                        "dnsAdvancedProtection": "DGA",
                        "clientToken": format!("token-for-{id}")
                    })),
                )
            },
            message: |id| not_found_by_id("DnsView", id),
        },
        NotFoundRoute {
            operation: "GetCoreNetworkEndpoint",
            method: "GET",
            request: |id| (format!("/core-network-endpoints/{id}"), None),
            message: |id| not_found_by_id("CoreNetworkEndpoint", id),
        },
        NotFoundRoute {
            operation: "UpdateCoreNetworkEndpoint",
            method: "PATCH",
            request: |id| {
                (
                    format!("/core-network-endpoints/{id}"),
                    Some(json!({ "name": "renamed" })),
                )
            },
            message: |id| not_found_by_id("CoreNetworkEndpoint", id),
        },
        NotFoundRoute {
            operation: "DeleteCoreNetworkEndpoint",
            method: "DELETE",
            request: |id| (format!("/core-network-endpoints/{id}"), None),
            message: |id| not_found_by_id("CoreNetworkEndpoint", id),
        },
        NotFoundRoute {
            operation: "GetAccessSource",
            method: "GET",
            request: |id| (format!("/access-sources/{id}"), None),
            message: |id| not_found_by_id("AccessSource", id),
        },
        NotFoundRoute {
            // The tag family names its resource by ARN, so the id reaches the lookup
            // inside another value entirely.
            operation: "ListTagsForResource",
            method: "POST",
            request: |id| {
                (
                    "/get-all-tags".to_string(),
                    Some(json!({ "resourceArn": global_resolver_arn(id) })),
                )
            },
            message: |id| not_found_by_id("GlobalResolver", id),
        },
        NotFoundRoute {
            operation: "TagResource",
            method: "POST",
            request: |id| {
                (
                    "/tag-resource".to_string(),
                    Some(json!({
                        "resourceArn": dns_view_arn(id),
                        "tags": { "a-key": "a-value" }
                    })),
                )
            },
            message: |id| not_found_by_id("DnsView", id),
        },
        NotFoundRoute {
            operation: "UntagResource",
            method: "POST",
            request: |id| {
                (
                    "/untag-resource".to_string(),
                    Some(json!({
                        "resourceArn": dns_view_arn(id),
                        "tagKeys": ["a-key"]
                    })),
                )
            },
            message: |id| not_found_by_id("DnsView", id),
        },
    ]);
    routes
}

/// The ARN of a Global Resolver of this service holding `id`, as its own ARN builder
/// writes one.
fn global_resolver_arn(id: &str) -> String {
    format!("arn:aws:{SIGNING_NAME}:{REGION}:{ACCOUNT_ID}:global-resolver/{id}")
}

/// The ARN of a DNS View of this service holding `id`.
fn dns_view_arn(id: &str) -> String {
    format!("arn:aws:{SIGNING_NAME}:{REGION}:{ACCOUNT_ID}:dns-view/{id}")
}

#[tokio::test]
async fn a_not_found_body_serializes_the_message_alone() {
    let emulator = Emulator::new();

    // Rows: ids of several forms — one shaped like an id this service mints, one shaped
    // like another kind's, one of no kind at all, a single character, and one of
    // `ResourceId`'s published maximum length. Every one satisfies that member's own
    // constraints (`smithy_query(query="shape",shape="ResourceId")`: length 1..64,
    // pattern `^[-.a-zA-Z0-9]+$`), so each request reaches a handler, and none of them
    // is in the store.
    let missing = [
        "gr-ffffffffffff",
        "dnsv-0000000000ff",
        "Does.Not-Exist9",
        "x",
        &"a".repeat(64),
    ];

    for id in missing {
        for route in routes() {
            let case = format!("{} against {id:?}", route.operation);
            let (path, body) = (route.request)(id);
            let answer = emulator.call(route.method, &path, body).await;
            assert_eq!(
                answer.status, 404,
                "case {case:?}: expected 404, got {} with {}",
                answer.status, answer.body
            );
            assert!(
                answer.error_type.contains("ResourceNotFoundException"),
                "case {case:?}: expected a ResourceNotFoundException, got {:?} with {}",
                answer.error_type,
                answer.body
            );
            assert_eq!(
                answer.text("message"),
                (route.message)(id),
                "case {case:?}: expected this service's own not-found wording, got {:?}",
                answer.text("message")
            );
            assert_eq!(
                answer.modelled_members(),
                vec!["message".to_string()],
                "case {case:?}: expected the sentence to be the whole body, got {}",
                answer.body
            );
            assert!(
                answer.member("resourceId").is_null(),
                "case {case:?}: expected no resourceId member, got {:?}",
                answer.member("resourceId")
            );
            assert!(
                answer.member("resourceType").is_null(),
                "case {case:?}: expected no resourceType member, got {:?}",
                answer.member("resourceType")
            );
        }
    }
}

#[tokio::test]
async fn the_sibling_refusal_classes_still_state_the_resource_they_name() {
    let emulator = Emulator::new();

    // A 409: one `clientToken` minted a resolver, and the same token asking for a
    // different one is the modelled conflict. `ConflictException` models the same two
    // locator members, and this service DOES report them there
    // (`smithy_query(query="shape",shape="ConflictException")`), so the change that
    // dropped them from the 404 is about that one error class.
    let token = "a-token-spent-once";
    let minted = emulator
        .create_resolver(json!({
            "name": "the-only-resolver",
            "regions": [REGION],
            "clientToken": token
        }))
        .await;
    assert_eq!(
        minted.status, 200,
        "case {:?}: setup must mint a resolver, got {} with {}",
        "a stored resolver", minted.status, minted.body
    );
    let conflict = emulator
        .create_resolver(json!({
            "name": "a-different-resolver",
            "regions": [REGION],
            "clientToken": token
        }))
        .await;
    assert_eq!(
        conflict.status, 409,
        "case {:?}: expected the modelled 409, got {} with {}",
        "a replayed token", conflict.status, conflict.body
    );
    assert_eq!(
        conflict.text("resourceId"),
        minted.text("id"),
        "case {:?}: expected the conflict to name the resolver the token minted, got {:?}",
        "a replayed token",
        conflict.member("resourceId")
    );
    assert!(
        !conflict.text("resourceType").is_empty(),
        "case {:?}: expected the conflict to state the kind, got {:?}",
        "a replayed token",
        conflict.member("resourceType")
    );

    // And the resolver the store DOES hold still reads back, so the rule above is about
    // the refusal body and not about refusing everything.
    let served = emulator.get_resolver(&minted.text("id")).await;
    assert_eq!(
        served.status, 200,
        "case {:?}: an id the store does hold reads back, got {} with {}",
        "the stored id", served.status, served.body
    );
}
