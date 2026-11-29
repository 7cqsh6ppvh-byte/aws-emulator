// SPDX-License-Identifier: CC0-1.0

//! What this service answers a success that carries NO BODY with.
//!
//! RULE under test: **a route whose modelled output structure has no members answers the
//! no-content success — HTTP 204, with no member in the response — while a route whose
//! output structure HAS members answers a body-bearing success carrying them; and a
//! no-content answer is still a real write, so what the call changed is readable through
//! this service's own reads.**
//!
//! Which routes those are comes from the model, not from this file: every response shape
//! below is `"members": {}`
//! (`smithy_query(query="shape",shape="TagResourceResponse,UntagResourceResponse,\
//! PutResourcePolicyResponse,DeleteResourcePolicyResponse,DeleteAuthPolicyResponse,\
//! DeleteListenerResponse,DeleteRuleResponse,DeleteAccessLogSubscriptionResponse,\
//! DeleteServiceNetworkResponse")`), and the model itself declares `@http` code 204 on the
//! empty-output deletes among them, while `ListTagsForResourceResponse`,
//! `GetResourcePolicyResponse`, `PutAuthPolicyResponse` and `DeleteServiceResponse` all
//! declare members and answer a body.
//!
//! The rows differ along what the rule generalises over: the OPERATION (three writes that
//! attach something to a resource, five deletes, and the body-bearing reads and deletes
//! that are the contrast), the METHOD the route is bound to (`POST`, `PUT`, `DELETE`), the
//! KIND of resource the route addresses — including the kind whose ARN NESTS under another
//! resource's — and, in the tagging table, the tags the write sends.
//!
//! Every case drives the service the way a client does: one request through the router that
//! mounts it, with the effect read back out of a LATER request, so no row can pass on the
//! status alone.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::listeners::{a_service, create_listener};
use crate::resource_policy::{list_tags, listed_tags, tag_resource, untag_resource};
use crate::rules::{create_rule, fixed_response_rule};
use crate::targets::{a_target_group, vpc_config};
use crate::vpclattice_service_slice::{as_label, Answer, Lattice};

/// The status a success with nothing in it answers: HTTP 204 No Content.
const NO_CONTENT: u16 = 204;

/// A policy document of the form `PolicyString` accepts, for the resource-based policy and
/// for the auth policy (whose actions live in the data plane's own namespace).
const RESOURCE_DOCUMENT: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":"*","Action":"vpc-lattice:GetServiceNetwork","Resource":"*"}]}"#;
const AUTH_DOCUMENT: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":"*","Action":"vpc-lattice-svcs:Invoke","Resource":"*"}]}"#;

/// A no-content answer reports NO member: there is nothing in the output shape for a client
/// to read, so neither an object with members nor a value of its own may travel.
fn assert_no_body(case: &str, answer: &Answer) {
    assert!(
        answer
            .body
            .as_object()
            .is_none_or(serde_json::Map::is_empty),
        "case {case:?}: a no-content success must report no member, got {}",
        answer.body
    );
}

/// A body-bearing answer reports the members its output shape declares.
fn assert_has_body(case: &str, answer: &Answer) {
    assert!(
        answer
            .body
            .as_object()
            .is_some_and(|members| !members.is_empty()),
        "case {case:?}: a body-bearing success must report its members, got {}",
        answer.body
    );
}

/// A listener of `service_identifier` on `port`, answering the record the create minted.
async fn a_listener_record(lattice: &Lattice, service_identifier: &str, port: i64) -> Answer {
    let created = create_listener(
        lattice,
        service_identifier,
        json!({
            "name": format!("no-content-listener-{port}"),
            "protocol": "HTTP",
            "port": port,
            "defaultAction": { "fixedResponse": { "statusCode": 404 } },
        }),
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case fixture listener on port {port}: expected 201, got {} / {}",
        created.status, created.body
    );
    created
}

/// `TagResource` and `UntagResource` both model an EMPTY response, over every kind of
/// resource a tagging ARN can name, and the map each write changed is what a later
/// `ListTagsForResource` reports.
#[tokio::test]
async fn a_tag_write_answers_no_content_and_the_tags_it_wrote_are_readable() {
    let lattice = Lattice::new();

    let network = lattice
        .create_service_network(json!({ "name": "no-content-net" }))
        .await;
    assert_eq!(
        network.status, 201,
        "case fixture service network: expected 201, got {} / {}",
        network.status, network.body
    );
    let network_arn = network.str_field("arn");
    let (service_id, service_arn) = a_service(&lattice, "no-content-svc").await;
    let listener_arn = a_listener_record(&lattice, &service_id, 8080)
        .await
        .str_field("arn");
    let (_, group_arn) = a_target_group(
        &lattice,
        "no-content-tg",
        "IP",
        Some(vpc_config("HTTP", Some(80))),
    )
    .await;

    // One resource of four kinds a tagging ARN resolves to, including the kind whose ARN
    // nests under another resource's (a listener's nests under its service's).
    let targets = [
        ("a service network", network_arn),
        ("a service", service_arn),
        ("a listener, whose ARN nests under its service's", listener_arn),
        ("a target group", group_arn),
    ];

    // (row, the pairs the write sends): the pair count, a key the resource already holds
    // (replaced, not added), an empty value and non-ASCII text in both halves.
    let writes: Vec<(&str, Vec<(String, String)>)> = vec![
        ("one pair", vec![("owner".into(), "platform".into())]),
        (
            "two pairs at once",
            vec![
                ("team".into(), "identity".into()),
                ("tier".into(), "gold".into()),
            ],
        ),
        (
            "a key the resource already holds",
            vec![("owner".into(), "payments".into())],
        ),
        ("an empty value", vec![("retired".into(), String::new())]),
        (
            "non-ASCII text",
            vec![("propriétaire".into(), "sécurité".into())],
        ),
    ];

    // (row, the keys the removal names): keys the resource holds, several at once, and one
    // it never held — which removes nothing and is still the same success.
    let removals: [(&str, &[&str]); 3] = [
        ("a key the resource holds", &["team"]),
        ("two keys at once", &["tier", "retired"]),
        ("a key it does not hold", &["never-written"]),
    ];

    for (label, arn) in &targets {
        let mut held: BTreeMap<String, String> =
            listed_tags(label, &list_tags(&lattice, arn).await);

        for (row, pairs) in &writes {
            let case = format!("{label} / tag {row}");
            let written = tag_resource(&lattice, arn, pairs).await;
            assert_eq!(
                written.status, NO_CONTENT,
                "case {case:?}: TagResource models no output member, so it expected \
                 {NO_CONTENT}, got {} / {}",
                written.status, written.body
            );
            assert_no_body(&case, &written);
            held.extend(pairs.iter().cloned());
            let listed = listed_tags(&case, &list_tags(&lattice, arn).await);
            assert_eq!(
                listed, held,
                "case {case:?}: expected the merged map {held:?}, got {listed:?}"
            );
        }

        for (row, removed) in removals {
            let case = format!("{label} / untag {row}");
            let answer = untag_resource(&lattice, arn, removed).await;
            assert_eq!(
                answer.status, NO_CONTENT,
                "case {case:?}: UntagResource models no output member, so it expected \
                 {NO_CONTENT}, got {} / {}",
                answer.status, answer.body
            );
            assert_no_body(&case, &answer);
            for key in removed {
                held.remove(*key);
            }
            let listed = listed_tags(&case, &list_tags(&lattice, arn).await);
            assert_eq!(
                listed, held,
                "case {case:?}: expected what the removal left, {held:?}, got {listed:?}"
            );
        }
    }
}

/// `PutResourcePolicy` models an EMPTY response too, and the document it stored is what the
/// read of that resource's policy reports — over both kinds a policy attaches to and over
/// documents of different form.
#[tokio::test]
async fn a_no_content_policy_write_stores_the_document_the_read_reports() {
    let lattice = Lattice::new();

    let network = lattice
        .create_service_network(json!({ "name": "policy-no-content-net" }))
        .await;
    assert_eq!(
        network.status, 201,
        "case fixture service network: expected 201, got {} / {}",
        network.status, network.body
    );
    let (_, service_arn) = a_service(&lattice, "policy-no-content-svc").await;
    let targets = [
        ("a service network", network.str_field("arn")),
        ("a service", service_arn),
    ];

    // (row, the document the put submits): one statement, two statements, and a document
    // carrying non-ASCII text in a statement id.
    let documents = [
        ("one statement", RESOURCE_DOCUMENT.to_string()),
        (
            "two statements",
            r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":"*","Action":"vpc-lattice:GetService","Resource":"*"},{"Effect":"Deny","Principal":"*","Action":"vpc-lattice:DeleteService","Resource":"*"}]}"#
                .to_string(),
        ),
        (
            "a statement id with non-ASCII text",
            r#"{"Version":"2012-10-17","Statement":[{"Sid":"café","Effect":"Allow","Principal":"*","Action":"vpc-lattice:GetServiceNetwork","Resource":"*"}]}"#
                .to_string(),
        ),
    ];

    for (label, arn) in &targets {
        let path = format!("/resourcepolicy/{}", as_label(arn));
        for (row, document) in &documents {
            let case = format!("{label} / {row}");
            let written = lattice
                .call("PUT", &path, Some(json!({ "policy": document })))
                .await;
            assert_eq!(
                written.status, NO_CONTENT,
                "case {case:?}: PutResourcePolicy models no output member, so it expected \
                 {NO_CONTENT}, got {} / {}",
                written.status, written.body
            );
            assert_no_body(&case, &written);

            let read = lattice.call("GET", &path, None).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: GetResourcePolicy carries a member, so it expected 200, \
                 got {} / {}",
                read.status, read.body
            );
            assert_eq!(
                read.body["policy"].as_str(),
                Some(document.as_str()),
                "case {case:?}: the read must report the stored document, got {}",
                read.body
            );
        }

        // The delete models no member either, and clears what the puts stored.
        let case = format!("{label} / the policy cleared");
        let cleared = lattice.call("DELETE", &path, None).await;
        assert_eq!(
            cleared.status, NO_CONTENT,
            "case {case:?}: DeleteResourcePolicy expected {NO_CONTENT}, got {} / {}",
            cleared.status, cleared.body
        );
        assert_no_body(&case, &cleared);
        let read = lattice.call("GET", &path, None).await;
        assert!(
            read.body["policy"].is_null(),
            "case {case:?}: the cleared policy must be gone, got {}",
            read.body
        );
    }
}

/// Every route of this service whose output structure has no members, beside the ones whose
/// output HAS members, in one table: the status each answers follows the output shape, not
/// the method and not whether the call changed anything.
#[tokio::test]
async fn an_empty_output_route_answers_no_content_and_a_body_bearing_one_answers_200() {
    let lattice = Lattice::new();

    let network = lattice
        .create_service_network(json!({ "name": "status-net", "authType": "AWS_IAM" }))
        .await;
    assert_eq!(
        network.status, 201,
        "case fixture service network: expected 201, got {} / {}",
        network.status, network.body
    );
    let network_id = network.str_field("id");
    let network_arn = network.str_field("arn");
    let (service_id, _) = a_service(&lattice, "status-svc").await;
    let listener_id = a_listener_record(&lattice, &service_id, 8081)
        .await
        .str_field("id");
    let rule = create_rule(
        &lattice,
        &service_id,
        &listener_id,
        fixed_response_rule("status-rule", 10),
    )
    .await;
    assert_eq!(
        rule.status, 201,
        "case fixture rule: expected 201, got {} / {}",
        rule.status, rule.body
    );
    let rule_id = rule.str_field("id");
    let subscription = lattice
        .call(
            "POST",
            "/accesslogsubscriptions",
            Some(json!({
                "resourceIdentifier": network_id,
                "destinationArn": "arn:aws:s3:::status-access-logs",
            })),
        )
        .await;
    assert_eq!(
        subscription.status, 201,
        "case fixture access log subscription: expected 201, got {} / {}",
        subscription.status, subscription.body
    );
    let subscription_id = subscription.str_field("id");

    let tags_path = format!("/tags/{}", as_label(&network_arn));
    let policy_path = format!("/resourcepolicy/{}", as_label(&network_arn));

    // (case, method, path, body, the status the route's own output shape asks for). The
    // rows run in this order, so each delete addresses a resource that is still there.
    let rows: Vec<(&str, &str, String, Option<Value>, u16)> = vec![
        (
            "TagResource, whose response models no member",
            "POST",
            tags_path.clone(),
            Some(json!({ "tags": { "estate": "status" } })),
            NO_CONTENT,
        ),
        (
            "ListTagsForResource, whose response models the tags map",
            "GET",
            tags_path.clone(),
            None,
            200,
        ),
        (
            "UntagResource, whose response models no member",
            "DELETE",
            format!("{tags_path}?tagKeys=estate"),
            None,
            NO_CONTENT,
        ),
        (
            "PutResourcePolicy, whose response models no member",
            "PUT",
            policy_path.clone(),
            Some(json!({ "policy": RESOURCE_DOCUMENT })),
            NO_CONTENT,
        ),
        (
            "GetResourcePolicy, whose response models the document",
            "GET",
            policy_path.clone(),
            None,
            200,
        ),
        (
            "DeleteResourcePolicy, whose response models no member",
            "DELETE",
            policy_path.clone(),
            None,
            NO_CONTENT,
        ),
        (
            "PutAuthPolicy, whose response models the document and its state",
            "PUT",
            format!("/authpolicy/{network_id}"),
            Some(json!({ "policy": AUTH_DOCUMENT })),
            200,
        ),
        (
            "DeleteAuthPolicy, whose response models no member",
            "DELETE",
            format!("/authpolicy/{network_id}"),
            None,
            NO_CONTENT,
        ),
        (
            "DeleteRule, whose response models no member",
            "DELETE",
            format!("/services/{service_id}/listeners/{listener_id}/rules/{rule_id}"),
            None,
            NO_CONTENT,
        ),
        (
            "DeleteListener, whose response models no member",
            "DELETE",
            format!("/services/{service_id}/listeners/{listener_id}"),
            None,
            NO_CONTENT,
        ),
        (
            "DeleteAccessLogSubscription, whose response models no member",
            "DELETE",
            format!("/accesslogsubscriptions/{subscription_id}"),
            None,
            NO_CONTENT,
        ),
        (
            "DeleteService, whose response models the service it is deleting",
            "DELETE",
            format!("/services/{service_id}"),
            None,
            200,
        ),
        (
            "DeleteServiceNetwork, whose response models no member",
            "DELETE",
            format!("/servicenetworks/{network_id}"),
            None,
            NO_CONTENT,
        ),
    ];

    for (case, method, path, body, expected) in rows {
        let answer = lattice.call(method, &path, body).await;
        assert_eq!(
            answer.status, expected,
            "case {case:?}: expected {expected}, got {} / {}",
            answer.status, answer.body
        );
        if expected == NO_CONTENT {
            assert_no_body(case, &answer);
        } else {
            assert_has_body(case, &answer);
        }
    }
}
