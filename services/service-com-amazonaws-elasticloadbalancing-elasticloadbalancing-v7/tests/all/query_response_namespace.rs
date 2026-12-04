// SPDX-License-Identifier: CC0-1.0

//! WHERE an answer of this front door declares this service's XML namespace.
//!
//! The rule under test: a Query answer is one document in the one namespace this service's
//! model declares (`smithy_query(query="service_info")` reports `xmlNamespace.uri`), and that
//! namespace is declared ONCE — as the default namespace of the response element — so no
//! element inside the envelope carries an `xmlns` attribute of its own.
//!
//! The framework builds such an answer in two halves: the response element and the `…Result`
//! wrapper as the envelope, carrying the declaration, and the output's members through an XML
//! writer that declares the namespace on the first element IT opens. Where that element is a
//! STRUCTURE — the first element of a list of structures, the first attribute block of an
//! attribute response — the declaration was written a second time, on that one element and on
//! no other, which AWS never sends: a client reading an answer as a tree of elements and
//! their attributes saw an attribute on it, and the first element of a list was described
//! differently from every other element of the same list.
//!
//! The rows below span the shapes an answer of this API takes, because the element the writer
//! opens first differs by shape: a list of structures each holding a list of their own, a
//! description carrying nested lists beside scalars, a response whose first member is a
//! scalar, one whose first member is a structure, an empty list, and a refusal envelope.
//! Each is read for the declaration and for the content around it, so the rule cannot be met
//! by an answer that lost anything.
//!
//! Every request goes through the awsQuery protocol on the multi-service router (see
//! `super::wire`), so what is asserted is the emulator's HTTP behaviour.

use super::wire::{call, emulator, kid_text, member_texts, members, param, parse, Wire};
use service_com_amazonaws_elasticloadbalancing_elasticloadbalancing_v7::service::response_namespace::XML_NAMESPACE;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for.
const REGION: &str = "us-east-1";

/// The load balancer the rows that need a stored record read.
const NAME: &str = "namespace-elb";

/// The attribute that declares a default XML namespace, as a writer spells it.
const DECLARATION: &str = "xmlns=";

/// How many times `body` declares a default XML namespace.
fn declarations(body: &str) -> usize {
    body.matches(DECLARATION).count()
}

/// The response element's own tag — everything up to the first `>` — and the rest of the
/// document after it.
fn root_tag_and_rest(body: &str) -> (&str, &str) {
    let end = body
        .find('>')
        .unwrap_or_else(|| panic!("no element at all in {body}"));
    (&body[..=end], &body[end + 1..])
}

/// Assert the whole rule on one answer: the namespace declared once, on the response
/// element, and nowhere inside the envelope.
fn assert_declared_once(case: &str, answer: &Wire) {
    let (root, rest) = root_tag_and_rest(&answer.body);
    assert!(
        root.contains(&format!("{DECLARATION}\"{XML_NAMESPACE}\"")),
        "case {case:?}: the response element must declare the service namespace, got {root:?}"
    );
    assert!(
        !rest.contains(DECLARATION),
        "case {case:?}: no element inside the envelope may declare a namespace, got {:?}",
        rest.split_once(DECLARATION).map(|(before, _)| {
            let from = before.len().saturating_sub(120);
            before[from..].to_string()
        })
    );
    assert_eq!(
        declarations(&answer.body),
        1,
        "case {case:?}: the namespace is declared once, got {}",
        answer.body
    );
}

/// One row of the table below: an action, the form fields it carries and the status it is
/// answered with — the shapes an answer of this API takes.
struct Row {
    case: &'static str,
    action: &'static str,
    params: &'static [(&'static str, &'static str)],
    status: u16,
}

/// Create the load balancer the rows below read, with two listeners and two zones so its
/// description carries nested lists beside its scalars.
async fn create(router: &MultiServiceRouter) {
    let created = call(
        router,
        REGION,
        "CreateLoadBalancer",
        &[
            param("LoadBalancerName", NAME),
            param("Listeners.member.1.Protocol", "HTTP"),
            param("Listeners.member.1.LoadBalancerPort", "80"),
            param("Listeners.member.1.InstanceProtocol", "HTTP"),
            param("Listeners.member.1.InstancePort", "8080"),
            param("Listeners.member.2.Protocol", "TCP"),
            param("Listeners.member.2.LoadBalancerPort", "9000"),
            param("Listeners.member.2.InstancePort", "9000"),
            param("AvailabilityZones.member.1", "us-east-1a"),
            param("AvailabilityZones.member.2", "us-east-1b"),
            param("Tags.member.1.Key", "team"),
            param("Tags.member.1.Value", "platform"),
        ],
    )
    .await;
    assert_eq!(
        created.status, 200,
        "CreateLoadBalancer must succeed, got {}",
        created.body
    );
    assert_declared_once("a create — the first member is a scalar", &created);
}

#[tokio::test]
async fn every_answer_declares_the_service_namespace_on_the_response_element_alone() {
    let router = emulator();
    create(&router).await;

    // One row per shape of answer: what the XML writer opens first differs by shape, and the
    // declaration was repeated exactly where that first element is a structure.
    let rows: &[Row] = &[
        Row {
            case: "the sample-policy catalogue — a list of structures each holding a list",
            action: "DescribeLoadBalancerPolicies",
            params: &[],
            status: 200,
        },
        Row {
            case: "a description — nested lists beside scalars",
            action: "DescribeLoadBalancers",
            params: &[("LoadBalancerNames.member.1", NAME)],
            status: 200,
        },
        Row {
            case: "every description, named by nothing",
            action: "DescribeLoadBalancers",
            params: &[],
            status: 200,
        },
        Row {
            case: "the attributes — the first member is a structure",
            action: "DescribeLoadBalancerAttributes",
            params: &[("LoadBalancerName", NAME)],
            status: 200,
        },
        Row {
            case: "the health of an unregistered load balancer — an empty list",
            action: "DescribeInstanceHealth",
            params: &[("LoadBalancerName", NAME)],
            status: 200,
        },
        Row {
            case: "a load balancer's own policies — an empty list",
            action: "DescribeLoadBalancerPolicies",
            params: &[("LoadBalancerName", NAME)],
            status: 200,
        },
        Row {
            case: "the tags of a load balancer",
            action: "DescribeTags",
            params: &[("LoadBalancerNames.member.1", NAME)],
            status: 200,
        },
        Row {
            case: "a refusal — the error envelope",
            action: "DescribeLoadBalancerPolicies",
            params: &[("PolicyNames.member.1", "ELBSample-NotAPolicy")],
            status: 400,
        },
        Row {
            case: "a refusal naming no load balancer the store holds",
            action: "DescribeLoadBalancerAttributes",
            params: &[("LoadBalancerName", "no-such-elb")],
            status: 400,
        },
    ];

    for Row {
        case,
        action,
        params,
        status,
    } in rows
    {
        let params: Vec<(String, String)> = params
            .iter()
            .map(|(key, value)| param(key, value))
            .collect();
        let answer = call(&router, REGION, action, &params).await;
        assert_eq!(
            answer.status, *status,
            "case {case:?}: expected HTTP {status}, got {}",
            answer.body
        );
        assert_declared_once(case, &answer);
        // The document still parses as the XML it is — the declaration is the only thing the
        // rule touches.
        let _ = parse(&answer.body);
    }
}

#[tokio::test]
async fn the_answer_around_the_declaration_is_unchanged() {
    let router = emulator();
    create(&router).await;

    // A list of structures is the shape the repeated declaration was written into, so this is
    // where losing content would show: every member of the catalogue, with its name, its
    // policy type and its whole attribute list, is read back from the answer the rule above
    // holds for.
    let catalogue = call(&router, REGION, "DescribeLoadBalancerPolicies", &[]).await;
    assert_eq!(
        catalogue.status, 200,
        "the sample describe must succeed, got {}",
        catalogue.body
    );
    let doc = parse(&catalogue.body);
    let described = members(catalogue.result(&doc), "PolicyDescriptions");
    assert!(
        !described.is_empty(),
        "the catalogue must carry one member per predefined sample policy, got {}",
        catalogue.body
    );
    for policy in &described {
        let name = kid_text(policy, "PolicyName")
            .unwrap_or_else(|| panic!("a described policy carries a name, got {}", catalogue.body));
        assert_eq!(
            kid_text(policy, "PolicyTypeName").as_deref(),
            Some("SSLNegotiationPolicyType"),
            "case {name:?}: every sample policy configures SSL negotiation, got {}",
            catalogue.body
        );
        let attributes = members(policy, "PolicyAttributeDescriptions");
        assert!(
            !attributes.is_empty(),
            "case {name:?}: a description carries the attribute set of its policy type, got {}",
            catalogue.body
        );
        for attribute in &attributes {
            assert!(
                kid_text(attribute, "AttributeName").is_some(),
                "case {name:?}: every attribute is named, got {}",
                catalogue.body
            );
        }
    }

    // And a nested list of SCALARS, read off a description: the elements the writer opens
    // under a list member are the same elements whatever the list holds.
    let described = call(
        &router,
        REGION,
        "DescribeLoadBalancers",
        &[param("LoadBalancerNames.member.1", NAME)],
    )
    .await;
    let doc = parse(&described.body);
    let record = members(described.result(&doc), "LoadBalancerDescriptions")
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("the store holds {NAME}, got {}", described.body));
    assert_eq!(
        member_texts(record, "AvailabilityZones"),
        vec!["us-east-1a".to_string(), "us-east-1b".to_string()],
        "the zones a create placed the record in are reported, got {}",
        described.body
    );
    assert_eq!(
        members(record, "ListenerDescriptions").len(),
        2,
        "both listeners a create carried are reported, got {}",
        described.body
    );
}
