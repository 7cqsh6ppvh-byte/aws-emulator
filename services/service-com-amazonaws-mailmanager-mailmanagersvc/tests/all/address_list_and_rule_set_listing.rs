// SPDX-License-Identifier: CC0-1.0

//! The four account-wide listings (`ListAddressLists`, `ListRuleSets`, `ListRelays`,
//! `ListTrafficPolicies`), end to end over the wire.
//!
//! Every assertion here goes through the real request path — `MultiServiceRouter::dispatch`
//! with `awsJson1_0` bodies, `POST /` and `X-Amz-Target: MailManagerSvc.<Operation>` — so what
//! it pins is the emulator's HTTP behaviour, not an internal helper.
//!
//! RULE: a paginated listing reports EVERY resource the account holds, each exactly once, in
//! one stable order, in pages of at most the `PageSize` the caller asked for, and it hands out
//! a `NextToken` exactly while a further page exists; a token the listing did not issue names
//! no position and is refused with the modelled `ValidationException`.
//!
//! The tables span what the rule generalises over: how many resources the account holds (none,
//! one, several, more than one page of them), the page size (both ends of `PageSize`'s modelled
//! 1..50 range and a size between them), and which of the four listings is driven.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_mailmanager_mailmanagersvc::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region the test signs for; the ARNs the service returns must carry it.
const REGION: &str = "eu-west-1";

/// The account id every emulated ARN carries (`engine::EMULATOR_ACCOUNT_ID`).
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// One emulator holding one MailManager service on one shared engine.
struct Harness {
    router: MultiServiceRouter,
}

impl Harness {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The signature itself is not under test here, and the fixed test credential below is
        // not this process's signing key.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    /// Call one operation and return `(http status, parsed body)`.
    async fn call(&self, operation: &str, body: Value) -> (u16, Value) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("MailManagerSvc.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20261021/{REGION}/ses/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a valid HTTP request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            json!({})
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }
}

/// The wire error code of a failure body: the `__type` member, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .split('#')
        .next_back()
        .unwrap_or_default()
        .to_string()
}

/// Which listing a row drives: the operation, the member it answers its page in, the member of
/// an entry carrying the resource's id, and the resource-type segment of its ARN.
struct Listing {
    case: &'static str,
    create: &'static str,
    list: &'static str,
    page_member: &'static str,
    id_member: &'static str,
}

/// The four listings this suite drives, each with the create that fills it.
fn listings() -> Vec<Listing> {
    vec![
        Listing {
            case: "address lists",
            create: "CreateAddressList",
            list: "ListAddressLists",
            page_member: "AddressLists",
            id_member: "AddressListId",
        },
        Listing {
            case: "rule sets",
            create: "CreateRuleSet",
            list: "ListRuleSets",
            page_member: "RuleSets",
            id_member: "RuleSetId",
        },
        Listing {
            case: "relays",
            create: "CreateRelay",
            list: "ListRelays",
            page_member: "Relays",
            id_member: "RelayId",
        },
        Listing {
            case: "traffic policies",
            create: "CreateTrafficPolicy",
            list: "ListTrafficPolicies",
            page_member: "TrafficPolicies",
            id_member: "TrafficPolicyId",
        },
    ]
}

/// The create request that puts the `index`-th resource of one kind in the store.
fn create_request(listing: &Listing, index: usize) -> Value {
    match listing.create {
        "CreateAddressList" => json!({ "AddressListName": format!("listed.list.{index:03}") }),
        "CreateRelay" => json!({
            "RelayName": format!("listed-relay-{index:03}"),
            "ServerName": "smtp.example.com",
            "ServerPort": 587,
            "Authentication": { "NoAuthentication": {} },
        }),
        "CreateTrafficPolicy" => json!({
            "TrafficPolicyName": format!("listed-policy-{index:03}"),
            "DefaultAction": "DENY",
            "PolicyStatements": [],
        }),
        _ => json!({
            "RuleSetName": format!("listed.rule.set.{index:03}"),
            "Rules": [{ "Name": "drop", "Actions": [{ "Drop": {} }] }],
        }),
    }
}

/// Walk one listing to exhaustion with `page_size`, answering every id it reported in the
/// order it reported them.
async fn walk(harness: &Harness, listing: &Listing, case: &str, page_size: Option<i64>) -> Vec<String> {
    let mut reported: Vec<String> = Vec::new();
    let mut next_token: Option<String> = None;
    loop {
        let mut request = json!({});
        if let Some(size) = page_size {
            request["PageSize"] = json!(size);
        }
        if let Some(token) = &next_token {
            request["NextToken"] = json!(token);
        }
        let (status, out) = harness.call(listing.list, request.clone()).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {} to answer 200 for {request}, got {status} {out:?}",
            listing.list
        );
        let page = out[listing.page_member]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: {} must answer a {} list, got {out:?}",
                    listing.list, listing.page_member
                )
            })
            .clone();
        if let Some(size) = page_size {
            assert!(
                i64::try_from(page.len()).unwrap_or(i64::MAX) <= size,
                "case {case:?}: a page must carry at most the PageSize asked for ({size}), got \
                 {} entries",
                page.len()
            );
        }
        for entry in &page {
            reported.push(
                entry[listing.id_member]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!(
                            "case {case:?}: every entry must carry its {}, got {entry:?}",
                            listing.id_member
                        )
                    })
                    .to_string(),
            );
        }
        match out["NextToken"].as_str() {
            // A listing hands out a token exactly while a further page exists, so a page that
            // carried nothing cannot carry one: that would loop a paging caller forever.
            Some(token) => {
                assert!(
                    !page.is_empty(),
                    "case {case:?}: an empty page must not carry a NextToken, got {out:?}"
                );
                next_token = Some(token.to_string());
            }
            None => return reported,
        }
    }
}

/// Each listing reports every resource the account holds, each exactly once, however many pages
/// the walk takes.
///
/// The rows differ along how many resources the account holds — none at all, one, several, and
/// more than the largest page the model admits — and along the page size, which spans both ends
/// of `PageSize`'s modelled 1..50 range and a size between them.
#[tokio::test]
async fn each_listing_reports_every_resource_exactly_once() {
    // 51 is one past the top of `PageSize`'s range, so the walk of the largest page still
    // takes two pages.
    let counts: [usize; 4] = [0, 1, 7, 51];
    let page_sizes: [Option<i64>; 4] = [None, Some(1), Some(3), Some(50)];

    for listing in listings() {
        for count in counts {
            let harness = Harness::new();
            let mut created: BTreeSet<String> = BTreeSet::new();
            for index in 0..count {
                let (status, out) = harness
                    .call(listing.create, create_request(&listing, index))
                    .await;
                assert_eq!(
                    status, 200,
                    "case {:?}: expected {} to answer 200, got {status} {out:?}",
                    listing.case, listing.create
                );
                created.insert(
                    out[listing.id_member]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                );
            }
            assert_eq!(
                created.len(),
                count,
                "case {:?}: each create must mint a fresh id, got {created:?}",
                listing.case
            );

            for page_size in page_sizes {
                let case = format!(
                    "{} — {count} held, pages of {page_size:?}",
                    listing.case
                );
                let reported = walk(&harness, &listing, &case, page_size).await;
                let unique: BTreeSet<String> = reported.iter().cloned().collect();
                assert_eq!(
                    unique.len(),
                    reported.len(),
                    "case {case:?}: no resource may be reported twice, got {reported:?}"
                );
                assert_eq!(
                    unique, created,
                    "case {case:?}: the walk must report exactly what the account holds"
                );
                // The order is the one the store keys the resources in, which is total: the
                // same walk reports the same sequence however it is paged.
                let mut sorted = reported.clone();
                sorted.sort();
                assert_eq!(
                    reported, sorted,
                    "case {case:?}: the walk must report one stable order, got {reported:?}"
                );
            }
        }
    }
}

/// An address-list entry carries the ARN and the name its own create made the list under, which
/// is what a client reads the listing for.
#[tokio::test]
async fn an_address_list_entry_carries_the_arn_and_the_name_of_the_list() {
    let harness = Harness::new();

    for name in ["entry.one", "entry-two", "Entry_3", "0"] {
        let (status, out) = harness
            .call("CreateAddressList", json!({ "AddressListName": name }))
            .await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected CreateAddressList to answer 200, got {status} {out:?}"
        );
        let address_list_id = out["AddressListId"].as_str().unwrap_or_default().to_string();

        let (status, listed) = harness.call("ListAddressLists", json!({})).await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected ListAddressLists to answer 200, got {status} {listed:?}"
        );
        let entry = listed["AddressLists"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .find(|entry| entry["AddressListId"].as_str() == Some(address_list_id.as_str()))
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {name:?}: the listing must carry the created list: {listed:?}")
            });
        assert_eq!(
            entry["AddressListName"].as_str(),
            Some(name),
            "case {name:?}: the entry must carry the stored name, got {entry:?}"
        );
        assert_eq!(
            entry["AddressListArn"].as_str(),
            Some(
                format!(
                    "arn:aws:ses:{REGION}:{ACCOUNT}:mailmanager-address-list/{address_list_id}"
                )
                .as_str()
            ),
            "case {name:?}: the entry must carry the list's own ARN, got {entry:?}"
        );
        assert!(
            entry["CreatedTimestamp"].as_f64().is_some_and(|at| at > 0.0),
            "case {name:?}: the entry must carry CreatedTimestamp, got {entry:?}"
        );
        assert!(
            entry["LastUpdatedTimestamp"]
                .as_f64()
                .is_some_and(|at| at > 0.0),
            "case {name:?}: the entry must carry LastUpdatedTimestamp, got {entry:?}"
        );
    }
}

/// A rule-set entry carries the id, the name and the instant of the last write — the SUMMARY
/// shape of a rule set, which does not carry the rules themselves.
#[tokio::test]
async fn a_rule_set_entry_carries_the_summary_of_the_rule_set() {
    let harness = Harness::new();

    for name in ["summary.one", "summary-two", "Summary_3"] {
        let (status, out) = harness
            .call(
                "CreateRuleSet",
                json!({
                    "RuleSetName": name,
                    "Rules": [{ "Name": "drop", "Actions": [{ "Drop": {} }] }],
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected CreateRuleSet to answer 200, got {status} {out:?}"
        );
        let rule_set_id = out["RuleSetId"].as_str().unwrap_or_default().to_string();

        let (status, listed) = harness.call("ListRuleSets", json!({})).await;
        assert_eq!(
            status, 200,
            "case {name:?}: expected ListRuleSets to answer 200, got {status} {listed:?}"
        );
        let entry = listed["RuleSets"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .find(|entry| entry["RuleSetId"].as_str() == Some(rule_set_id.as_str()))
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {name:?}: the listing must carry the created rule set: {listed:?}")
            });
        assert_eq!(
            entry["RuleSetName"].as_str(),
            Some(name),
            "case {name:?}: the entry must carry the stored name, got {entry:?}"
        );
        assert!(
            entry["LastModificationDate"]
                .as_f64()
                .is_some_and(|at| at > 0.0),
            "case {name:?}: the entry must carry LastModificationDate, got {entry:?}"
        );
        assert!(
            entry.get("Rules").is_none(),
            "case {name:?}: a summary carries no rules, got {entry:?}"
        );
    }
}

/// A relay entry and a traffic-policy entry each carry the SUMMARY shape their own listing
/// reports: a relay's id, name and last-write instant, and a policy's id, name and default
/// action — neither carrying the configuration its own `Get…` reports.
#[tokio::test]
async fn a_relay_and_a_traffic_policy_entry_carry_their_summaries() {
    let harness = Harness::new();

    for (relay_name, policy_name, default_action) in [
        ("summary-relay-1", "summary-policy-1", "ALLOW"),
        ("summary_relay_2", "summary_policy_2", "DENY"),
    ] {
        let (status, out) = harness
            .call(
                "CreateRelay",
                json!({
                    "RelayName": relay_name,
                    "ServerName": "smtp.example.com",
                    "ServerPort": 587,
                    "Authentication": { "NoAuthentication": {} },
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {relay_name:?}: expected CreateRelay to answer 200, got {status} {out:?}"
        );
        let relay_id = out["RelayId"].as_str().unwrap_or_default().to_string();

        let (status, listed) = harness.call("ListRelays", json!({})).await;
        assert_eq!(
            status, 200,
            "case {relay_name:?}: expected ListRelays to answer 200, got {status} {listed:?}"
        );
        let entry = listed["Relays"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .find(|entry| entry["RelayId"].as_str() == Some(relay_id.as_str()))
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {relay_name:?}: the listing must carry the relay: {listed:?}")
            });
        assert_eq!(
            entry["RelayName"].as_str(),
            Some(relay_name),
            "case {relay_name:?}: the entry must carry the stored name, got {entry:?}"
        );
        assert!(
            entry["LastModifiedTimestamp"]
                .as_f64()
                .is_some_and(|at| at > 0.0),
            "case {relay_name:?}: the entry must carry LastModifiedTimestamp, got {entry:?}"
        );
        assert!(
            entry.get("ServerName").is_none() && entry.get("Authentication").is_none(),
            "case {relay_name:?}: a summary carries no destination, got {entry:?}"
        );

        let (status, out) = harness
            .call(
                "CreateTrafficPolicy",
                json!({
                    "TrafficPolicyName": policy_name,
                    "DefaultAction": default_action,
                    "PolicyStatements": [],
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {policy_name:?}: expected CreateTrafficPolicy to answer 200, got {status} \
             {out:?}"
        );
        let traffic_policy_id = out["TrafficPolicyId"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        let (status, listed) = harness.call("ListTrafficPolicies", json!({})).await;
        assert_eq!(
            status, 200,
            "case {policy_name:?}: expected ListTrafficPolicies to answer 200, got {status} \
             {listed:?}"
        );
        let entry = listed["TrafficPolicies"]
            .as_array()
            .unwrap_or(&Vec::new())
            .iter()
            .find(|entry| entry["TrafficPolicyId"].as_str() == Some(traffic_policy_id.as_str()))
            .cloned()
            .unwrap_or_else(|| {
                panic!("case {policy_name:?}: the listing must carry the policy: {listed:?}")
            });
        assert_eq!(
            entry["TrafficPolicyName"].as_str(),
            Some(policy_name),
            "case {policy_name:?}: the entry must carry the stored name, got {entry:?}"
        );
        assert_eq!(
            entry["DefaultAction"].as_str(),
            Some(default_action),
            "case {policy_name:?}: the entry must carry the stored default action, got {entry:?}"
        );
        assert!(
            entry.get("PolicyStatements").is_none(),
            "case {policy_name:?}: a summary carries no policy statements, got {entry:?}"
        );
    }
}

/// A resource a delete removed is gone from its listing, and a `NextToken` the listing did not
/// issue names no position at all.
#[tokio::test]
async fn a_listing_refuses_a_token_it_did_not_issue_and_drops_a_deleted_resource() {
    let harness = Harness::new();

    let (_, created) = harness
        .call("CreateAddressList", json!({ "AddressListName": "to.go" }))
        .await;
    let address_list_id = created["AddressListId"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let (_, created) = harness
        .call(
            "CreateRuleSet",
            json!({
                "RuleSetName": "to.go",
                "Rules": [{ "Name": "drop", "Actions": [{ "Drop": {} }] }],
            }),
        )
        .await;
    let rule_set_id = created["RuleSetId"].as_str().unwrap_or_default().to_string();

    // A token this listing never issued: a value the caller invented, one of the shape this
    // service's own identifiers carry but which it never minted, and the id of a resource that
    // has since been deleted (the row after the deletes below).
    let invented: [(&str, &str, String); 3] = [
        (
            "ListAddressLists",
            "a value the caller invented",
            "not-a-token".to_string(),
        ),
        (
            "ListRuleSets",
            "a value the caller invented",
            "not-a-token".to_string(),
        ),
        (
            "ListAddressLists",
            "an identifier of the right shape that was never minted",
            "0".repeat(32),
        ),
    ];
    for (operation, case, token) in invented {
        let (status, out) = harness
            .call(operation, json!({ "NextToken": token.clone() }))
            .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected {operation} to refuse {token:?}, got {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ValidationException",
            "case {case:?}: unexpected error code from {operation}, got {out:?}"
        );
    }

    harness
        .call(
            "DeleteAddressList",
            json!({ "AddressListId": address_list_id.clone() }),
        )
        .await;
    harness
        .call("DeleteRuleSet", json!({ "RuleSetId": rule_set_id.clone() }))
        .await;

    let (_, listed) = harness.call("ListAddressLists", json!({})).await;
    assert_eq!(
        listed["AddressLists"].as_array().map(Vec::len),
        Some(0),
        "a deleted address list must be gone from the listing, got {listed:?}"
    );
    let (_, listed) = harness.call("ListRuleSets", json!({})).await;
    assert_eq!(
        listed["RuleSets"].as_array().map(Vec::len),
        Some(0),
        "a deleted rule set must be gone from the listing, got {listed:?}"
    );

    // And the id of a resource that was deleted names no position either, the listing's token
    // being the id to resume AT.
    for (operation, member, token) in [
        ("ListAddressLists", "NextToken", address_list_id),
        ("ListRuleSets", "NextToken", rule_set_id),
    ] {
        let (status, out) = harness
            .call(operation, json!({ member: token.clone() }))
            .await;
        assert_eq!(
            status, 400,
            "expected {operation} to refuse the id of a deleted resource ({token:?}), got \
             {status} {out:?}"
        );
        assert_eq!(
            error_code(&out),
            "ValidationException",
            "unexpected error code from {operation}, got {out:?}"
        );
    }
}
