// SPDX-License-Identifier: CC0-1.0

//! The SAMPLE flow inventory a new Amazon Connect instance is born with, driven over HTTP
//! through the same `MultiServiceRouter` the emulator serves with.
//!
//! RULE under test: a created instance ships with the whole documented sample flow set, one
//! stored flow per distinct sample name, so paginating `ListContactFlows` on a fresh
//! instance and looking a sample up by name resolves to exactly ONE id — and that id is a
//! published flow of the instance a contact can be started on.
//!
//! `instance_default_resources` asserts what every default flow reports; the suites here
//! assert the SET: that it holds more than the inbound sample, that every sample name
//! resolves once however the list is paged, and that the resolved id is usable as a
//! `ContactFlowId`.
//!
//! The catalog itself — the names and the `ContactFlowType` each sample carries — is
//! `crate::state::DEFAULT_CONTACT_FLOWS`, whose own documentation names its source (Amazon
//! Connect Administrator Guide, "Sample flows" / "Default flows"); the rows below are read
//! off that catalog rather than kept as a second copy of it, and
//! [`DOCUMENTED_SAMPLE_NAMES`] pins samples the issue never cited beside the one it did.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use service_com_amazonaws_connect_amazonconnectservice::state::DEFAULT_CONTACT_FLOWS;

use super::harness::{connect_managed, looks_like_a_uuid, query, Answer, Connect, FLOW_CONTENT};

/// `ContactFlowType$CONTACT_FLOW` — the type of a routable inbound flow, which is what a
/// caller discovering a flow to start a contact on filters for
/// (`smithy_query(query="shape",shape="ContactFlowType")`).
const CONTACT_FLOW: &str = "CONTACT_FLOW";

/// Sample flows the Administrator Guide publishes for a new instance: the one the issue
/// cited, plus others it did not. They are named here so the suite pins the documented
/// inventory itself rather than only whatever the catalog happens to hold.
const DOCUMENTED_SAMPLE_NAMES: [&str; 4] = [
    "Sample queue configurations flow",
    "Sample recording behavior",
    "Sample AB test",
    "Sample note for screenpop",
];

/// The sample names of `flow_type` the catalog ships, in catalog order.
fn sample_names(flow_type: &str) -> Vec<&'static str> {
    DEFAULT_CONTACT_FLOWS
        .iter()
        .filter(|default| default.flow_type == flow_type)
        .map(|default| default.name)
        .collect()
}

/// `ListContactFlows`, optionally filtered on `contactFlowTypes` and paged.
async fn list_flows(
    connect: &Connect,
    instance_id: &str,
    max_results: Option<i32>,
    token: Option<&str>,
    flow_types: &[&str],
) -> Answer {
    let uri = format!(
        "/contact-flows-summary/{instance_id}{}",
        query(max_results, token, "contactFlowTypes", flow_types)
    );
    connect.send_answer("GET", &uri, None).await
}

/// Every summary `ListContactFlows` reports for `flow_types`, walked to exhaustion
/// `page_size` at a time: the ids reported for each `Name`, which is what a name lookup over
/// the pages resolves.
async fn ids_by_name(
    connect: &Connect,
    case: &str,
    instance_id: &str,
    page_size: Option<i32>,
    flow_types: &[&str],
) -> BTreeMap<String, Vec<String>> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut token: Option<String> = None;
    // One page per flow at worst, so a token that never cleared cannot loop forever.
    for _ in 0..=DEFAULT_CONTACT_FLOWS.len() {
        let answer = list_flows(connect, instance_id, page_size, token.as_deref(), flow_types).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} {} {}",
            answer.status, answer.error_code, answer.body
        );
        let page = answer.body["ContactFlowSummaryList"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: a summary list, got {}", answer.body))
            .clone();
        for summary in &page {
            let name = summary["Name"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a summary Name, got {summary}"))
                .to_string();
            let id = summary["Id"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a summary Id, got {summary}"))
                .to_string();
            found.entry(name).or_default().push(id);
        }
        match answer.body["NextToken"].as_str() {
            Some(next) => token = Some(next.to_string()),
            None => return found,
        }
    }
    panic!("case {case:?}: the pages never ended")
}

/// RULE: the sample inventory a new instance ships with holds SEVERAL routable inbound
/// flows, and a lookup by sample name over the paged list resolves to exactly one id —
/// whatever page size the caller walks it with.
#[tokio::test]
async fn every_sample_name_resolves_to_one_flow_of_a_fresh_instance() {
    let inbound = sample_names(CONTACT_FLOW);
    assert!(
        inbound.len() > 1,
        "case \"the catalog\": a new instance ships with a SET of inbound samples, got \
         {inbound:?}"
    );
    for name in DOCUMENTED_SAMPLE_NAMES {
        assert!(
            inbound.contains(&name),
            "case {name:?}: the documented sample must be in the inbound set, got {inbound:?}"
        );
    }

    let connect = Connect::new();
    let (instance_id, _) = connect.create_instance(connect_managed("samples")).await;

    // Page sizes below, around and above the population, plus the unpaginated call: the
    // name lookup is over the PAGES, so it must resolve the same single id in each.
    for page_size in [Some(1), Some(2), Some(7), Some(100), None] {
        let case = format!("maxResults={page_size:?}");
        let found = ids_by_name(&connect, &case, &instance_id, page_size, &[CONTACT_FLOW]).await;
        assert_eq!(
            found.keys().cloned().collect::<BTreeSet<_>>(),
            inbound.iter().map(|name| (*name).to_string()).collect(),
            "case {case:?}: expected exactly the inbound samples, got {:?}",
            found.keys().collect::<Vec<_>>()
        );
        for name in &inbound {
            let ids = found
                .get(*name)
                .unwrap_or_else(|| panic!("case {case:?}: {name:?} is missing from {found:?}"));
            assert_eq!(
                ids.len(),
                1,
                "case {case:?}/{name:?}: expected one summary of this sample name, got {ids:?}"
            );
            assert!(
                looks_like_a_uuid(&ids[0]),
                "case {case:?}/{name:?}: expected a minted flow id, got {:?}",
                ids[0]
            );
        }
    }
}

/// RULE: the id a sample name resolves to is a published flow of that instance — a describe
/// answers for it with the sample's own name and type, and a contact start accepts it as its
/// `ContactFlowId`.
#[tokio::test]
async fn a_sample_name_resolves_to_a_flow_a_contact_can_be_started_on() {
    let connect = Connect::new();
    let (instance_id, instance_arn) = connect.create_instance(connect_managed("usable")).await;
    let found =
        ids_by_name(&connect, "the inbound samples", &instance_id, None, &[CONTACT_FLOW]).await;

    for name in sample_names(CONTACT_FLOW) {
        let id = found
            .get(name)
            .and_then(|ids| ids.first())
            .unwrap_or_else(|| panic!("case {name:?}: the sample is missing from {found:?}"))
            .clone();

        let described = connect
            .send_answer("GET", &format!("/contact-flows/{instance_id}/{id}"), None)
            .await;
        assert_eq!(
            described.status, 200,
            "case {name:?}: DescribeContactFlow got {} {} {}",
            described.status, described.error_code, described.body
        );
        let flow = &described.body["ContactFlow"];
        for (member, expected) in [
            ("Name", json!(name)),
            ("Type", json!(CONTACT_FLOW)),
            ("Id", json!(id.clone())),
            ("Arn", json!(format!("{instance_arn}/contact-flow/{id}"))),
        ] {
            assert_eq!(
                flow[member], expected,
                "case {name:?}: expected {member} {expected}, got {}",
                flow[member]
            );
        }

        // A published flow is one a contact can be routed to: the start is served and the
        // contact it reports reads back as a contact of this instance.
        let started = connect
            .send_answer(
                "PUT",
                "/contact/chat",
                Some(json!({
                    "InstanceId": instance_id,
                    "ContactFlowId": id,
                    "ParticipantDetails": { "DisplayName": "Customer Pat" },
                })),
            )
            .await;
        assert_eq!(
            started.status, 200,
            "case {name:?}: StartChatContact on the sample flow got {} {} {}",
            started.status, started.error_code, started.body
        );
        let contact_id = started.body["ContactId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {name:?}: expected a ContactId, got {}", started.body))
            .to_string();
        let read = connect
            .send_answer("GET", &format!("/contacts/{instance_id}/{contact_id}"), None)
            .await;
        assert_eq!(
            read.status, 200,
            "case {name:?}: DescribeContact of the started contact got {} {} {}",
            read.status, read.error_code, read.body
        );
        assert_eq!(
            read.body["Contact"]["Id"],
            json!(contact_id),
            "case {name:?}: expected the started contact, got {}",
            read.body
        );
    }
}

/// RULE: the inventory is per-instance stored state — every instance ships with the whole
/// sample set of its own, sharing no id with another instance's, and a sample name is
/// occupied there like any created flow's name.
#[tokio::test]
async fn each_instance_ships_with_its_own_copy_of_the_sample_set() {
    let connect = Connect::new();
    let (first, _) = connect.create_instance(connect_managed("firstorg")).await;
    let (second, _) = connect.create_instance(connect_managed("secondorg")).await;

    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (case, instance_id) in [("the first instance", &first), ("the second", &second)] {
        let found = ids_by_name(&connect, case, instance_id, None, &[]).await;
        for default in DEFAULT_CONTACT_FLOWS {
            let ids = found.get(default.name).unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the sample {:?} is missing from {found:?}",
                    default.name
                )
            });
            assert_eq!(
                ids.len(),
                1,
                "case {case:?}/{:?}: expected one flow of this sample name, got {ids:?}",
                default.name
            );
            assert!(
                seen.insert(ids[0].clone()),
                "case {case:?}/{:?}: two instances must not share a sample's id, got {:?}",
                default.name,
                ids[0]
            );
        }
    }

    // The sample names occupy their instance's name space: creating a flow of a sample's
    // name there is the duplicate refusal, which a list synthesising samples per request
    // could not satisfy.
    for name in sample_names(CONTACT_FLOW) {
        let refused = connect
            .send_answer(
                "PUT",
                &format!("/contact-flows/{first}"),
                Some(json!({
                    "Name": name,
                    "Type": CONTACT_FLOW,
                    "Content": FLOW_CONTENT,
                })),
            )
            .await;
        assert_eq!(
            refused.status, 409,
            "case {name:?}: the instance already owns a flow of this sample's name, got {} {} {}",
            refused.status, refused.error_code, refused.body
        );
    }
}
