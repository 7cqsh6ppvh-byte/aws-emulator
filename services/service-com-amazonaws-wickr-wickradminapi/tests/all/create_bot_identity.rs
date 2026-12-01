// SPDX-License-Identifier: CC0-1.0

//! What `CreateBot` assigns a new bot and what it answers from, driven over HTTP against
//! one running emulator.
//!
//! Every case goes through the real multi-service router — route resolution, restJson1
//! deserialization, modelled-constraint validation, the handler and response
//! serialization — so what it asserts is the wire behaviour a client sees.
//!
//! The rules under test, and where each comes from:
//!
//! * `CreateBotResponse$botId` is "the unique identifier assigned to the newly created
//!   bot" and the modelled `BotId` is len 1..10, `^[0-9]+$`
//!   (`smithy_query(query="operation",operation="CreateBot")`), so every served create
//!   assigns an identifier of that form that no bot of this store holds or has ever held
//!   — the uniqueness is the store's, not one network's, and a bot that has been deleted
//!   does not give its identifier back.
//! * A create ANSWERS FROM THE RECORD IT STORED: `CreateBot` "creates a new bot in a
//!   specified Wickr network", so the `botId`, `username`, `displayName` and `groupId`
//!   its response states are what a later `GetBot` of that bot and `ListBots` of that
//!   network report, and the bot is an account of the network the request named alone —
//!   no other network's listing reports it.
//! * A bot is created waiting for its first sign-in, not suspended, and with the
//!   password it was created with recorded as the bot HAVING one: `BotStatus.PENDING` is
//!   "the bot has been created but is not yet active, pending initial setup or
//!   activation", `Bot$suspended` "indicates whether the bot is currently suspended" and
//!   `Bot$hasChallenge` "indicates whether the bot has a password set"
//!   (`smithy_query(query="shape",shape="Bot")`).
//! * `CreateBotRequest$displayName` is the only optional member of the request, so it is
//!   the one the rows vary freely: a create that carries none stores none, and a read
//!   reports exactly what was carried.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_wickr_wickradminapi::state::{BOT_STATUS_PENDING, BOT_USERNAME_SUFFIX};

/// The status `CreateNetwork` answers a create it carried out with.
const CREATE_NETWORK_STATUS: u16 = 201;

/// The status the model declares for `ResourceNotFoundError` (`@httpError(404)`).
const NOT_FOUND_STATUS: u16 = 404;

/// A password meeting the default policy of a network's seeded security group (a minimum
/// length and no required character mix), so every create below is decided by what the
/// case is about rather than by the password policy.
const CHALLENGE: &str = "longenoughpassword1";

/// One answer as a client sees it.
struct Answer {
    status: u16,
    body: Value,
}

/// A fresh emulator holding only this service, over its own engine, so one test's
/// networks are invisible to another's.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature is not the subject here; the create path is.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_wickr_wickradminapi::EmulatedService::new(
        engine,
    ));
    router
}

/// One request/response round trip.
async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("serialize the request body"))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "admin.wickr.us-east-1.amazonaws.com")
        // The SigV4 credential scope is how the router picks the service.
        .header(
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260102/us-east-1/wickr/aws4_request, \
             SignedHeaders=host, Signature=00",
        )
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("build the request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let body = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).into_owned()))
    };
    Answer { status, body }
}

/// Create a network and return its minted id.
async fn create_network(router: &MultiServiceRouter, name: &str) -> String {
    let answer = call(
        router,
        "POST",
        "/networks",
        Some(json!({ "networkName": name, "accessLevel": "STANDARD" })),
    )
    .await;
    assert_eq!(
        answer.status, CREATE_NETWORK_STATUS,
        "CreateNetwork {name:?}: expected {CREATE_NETWORK_STATUS}, got {} with {}",
        answer.status, answer.body
    );
    answer.body["networkId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateNetwork {name:?}: no networkId in {}", answer.body))
        .to_string()
}

/// The id of the network's seeded security group, as `ListSecurityGroups` reports it.
async fn default_group_id(router: &MultiServiceRouter, network_id: &str) -> String {
    let answer = call(
        router,
        "GET",
        &format!("/networks/{network_id}/security-groups"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "ListSecurityGroups: expected 200, got {} with {}",
        answer.status, answer.body
    );
    answer.body["securityGroups"]
        .as_array()
        .and_then(|groups| groups.first())
        .and_then(|group| group["id"].as_str())
        .unwrap_or_else(|| panic!("ListSecurityGroups: no group id in {}", answer.body))
        .to_string()
}

/// Create one more security group of `network_id` and return its minted id.
async fn create_group(router: &MultiServiceRouter, network_id: &str, name: &str) -> String {
    let answer = call(
        router,
        "POST",
        &format!("/networks/{network_id}/security-groups"),
        Some(json!({ "name": name, "securityGroupSettings": {} })),
    )
    .await;
    assert!(
        (200..300).contains(&answer.status),
        "CreateSecurityGroup {name:?}: expected a success, got {} with {}",
        answer.status,
        answer.body
    );
    answer.body["securityGroup"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateSecurityGroup {name:?}: no group id in {}", answer.body))
        .to_string()
}

/// One `CreateBot` call: `display_name` is carried only when the case states one.
async fn create_bot(
    router: &MultiServiceRouter,
    network_id: &str,
    group_id: &str,
    username: &str,
    display_name: Option<&str>,
) -> Answer {
    let mut request = json!({
        "username": username,
        "groupId": group_id,
        "challenge": CHALLENGE,
    });
    if let Some(name) = display_name {
        request["displayName"] = json!(name);
    }
    call(
        router,
        "POST",
        &format!("/networks/{network_id}/bots"),
        Some(request),
    )
    .await
}

/// Read one bot back.
async fn get_bot(router: &MultiServiceRouter, network_id: &str, bot_id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/networks/{network_id}/bots/{bot_id}"),
        None,
    )
    .await
}

/// Delete one bot, failing the test if the delete was refused.
async fn delete_bot(router: &MultiServiceRouter, network_id: &str, bot_id: &str) {
    let answer = call(
        router,
        "DELETE",
        &format!("/networks/{network_id}/bots/{bot_id}"),
        None,
    )
    .await;
    assert!(
        (200..300).contains(&answer.status),
        "DeleteBot {bot_id}: expected a success, got {} with {}",
        answer.status,
        answer.body
    );
}

/// Every record one network's listing reports.
async fn list_bots(router: &MultiServiceRouter, case: &str, network_id: &str) -> Vec<Value> {
    let answer = call(router, "GET", &format!("/networks/{network_id}/bots"), None).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: ListBots expected 200, got {} with {}",
        answer.status, answer.body
    );
    answer.body["bots"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: ListBots reports no bots list, got {}", answer.body))
        .clone()
}

/// The record a network's listing reports for `bot_id`, if it reports one.
fn listed(listing: &[Value], bot_id: &str) -> Option<Value> {
    listing
        .iter()
        .find(|bot| bot["botId"] == json!(bot_id))
        .cloned()
}

/// Assert `bot_id` is an identifier of the form the model allows and one no create has
/// handed out before, recording it in `minted`.
fn assert_fresh_identifier(case: &str, bot_id: &str, minted: &mut BTreeSet<String>) {
    // `BotId` is len 1..10 and `^[0-9]+$`.
    assert!(
        (1..=10).contains(&bot_id.len()) && bot_id.chars().all(|c| c.is_ascii_digit()),
        "case {case:?}: expected an identifier of 1 to 10 digits, got {bot_id:?}"
    );
    assert!(
        minted.insert(bot_id.to_string()),
        "case {case:?}: expected an identifier no bot of this store ever held, got {bot_id:?} \
         which was already minted (so far: {minted:?})"
    );
}

/// RULE: every served create assigns a fresh identifier of the modelled form and answers
/// from the record it stored, which the network's own read and listing report and no
/// other network's does.
///
/// The rows differ along what the rule generalises over: which network of the store the
/// bot is created in, whether its security group is the one the network was seeded with
/// or one this API created, the form of the optional `displayName` (absent, a name, a
/// name at no length at all, a name from another script) and the form of the username.
#[tokio::test]
async fn every_create_mints_a_fresh_identifier_and_answers_from_the_record() {
    let router = emulator();
    let first = create_network(&router, "mint-first-net").await;
    let second = create_network(&router, "mint-second-net").await;
    let first_seeded = default_group_id(&router, &first).await;
    let first_other = create_group(&router, &first, "another group").await;
    let second_seeded = default_group_id(&router, &second).await;
    let long_name = format!("{}{BOT_USERNAME_SUFFIX}", "n".repeat(61));

    // (case, the network, the group, the username, the displayName the request carries)
    let rows: &[(&str, &str, &str, &str, Option<&str>)] = &[
        (
            "the seeded group, no display name",
            first.as_str(),
            first_seeded.as_str(),
            "deploybot",
            None,
        ),
        (
            "a group this API created, with a display name",
            first.as_str(),
            first_other.as_str(),
            "integration-bot",
            Some("Integration Bot"),
        ),
        (
            "a display name at no length at all",
            first.as_str(),
            first_seeded.as_str(),
            "nameless-bot",
            Some(""),
        ),
        (
            "a display name built from another script",
            second.as_str(),
            second_seeded.as_str(),
            "ロボットbot",
            Some("ロボット 🤖"),
        ),
        (
            "another network, the name a bot of the first already holds",
            second.as_str(),
            second_seeded.as_str(),
            "deploybot",
            Some("Second Deploy Bot"),
        ),
        (
            "a username of 64 characters",
            second.as_str(),
            second_seeded.as_str(),
            long_name.as_str(),
            Some("Long Name Bot"),
        ),
    ];

    let mut minted = BTreeSet::new();

    for (case, network_id, group_id, username, display_name) in rows {
        let answer = create_bot(&router, network_id, group_id, username, *display_name).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} with {}",
            answer.status, answer.body
        );

        let bot_id = answer.body["botId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: botId is required, got {}", answer.body))
            .to_string();
        assert_fresh_identifier(case, &bot_id, &mut minted);

        // The create states the network it created the bot in, and the members it was
        // asked for.
        assert_eq!(
            answer.body["networkId"],
            json!(network_id),
            "case {case:?}: expected the network {network_id:?} stated back, got {}",
            answer.body
        );
        assert_eq!(
            answer.body["username"],
            json!(username),
            "case {case:?}: expected the submitted username, got {}",
            answer.body
        );
        assert_eq!(
            answer.body["groupId"],
            json!(group_id),
            "case {case:?}: expected the submitted group, got {}",
            answer.body
        );
        assert_eq!(
            answer.body["displayName"],
            display_name.map_or(Value::Null, |name| json!(name)),
            "case {case:?}: expected the display name the request carried, got {}",
            answer.body
        );

        // Round trip: the read of that bot reports the very record the create answered
        // from, plus the state a new bot is created in.
        let read = get_bot(&router, network_id, &bot_id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: GetBot expected 200, got {} with {}",
            read.status, read.body
        );
        for member in ["botId", "username", "groupId", "displayName"] {
            assert_eq!(
                read.body[member], answer.body[member],
                "case {case:?}: GetBot must report the created {member}, got {} against {}",
                read.body[member], answer.body[member]
            );
        }
        assert_eq!(
            read.body["status"],
            json!(BOT_STATUS_PENDING),
            "case {case:?}: a created bot waits for its first sign-in, got {}",
            read.body
        );
        assert_eq!(
            read.body["suspended"],
            json!(false),
            "case {case:?}: a created bot is not suspended, got {}",
            read.body
        );
        assert_eq!(
            read.body["hasChallenge"],
            json!(true),
            "case {case:?}: the password it was created with is recorded as having one, got {}",
            read.body
        );

        // The bot is an account of the network it was created in and of no other: that
        // network's listing reports the same record, and the other network reports
        // neither the record nor a bot under that identifier at all.
        let listing = list_bots(&router, case, network_id).await;
        let record = listed(&listing, &bot_id).unwrap_or_else(|| {
            panic!("case {case:?}: the created bot must be listed, got {listing:?}")
        });
        for member in ["botId", "username", "groupId", "displayName", "status"] {
            assert_eq!(
                record[member], read.body[member],
                "case {case:?}: the listing and the read must agree about {member}, got {} \
                 against {}",
                record[member], read.body[member]
            );
        }

        let elsewhere = if *network_id == first { &second } else { &first };
        let other_listing = list_bots(&router, case, elsewhere).await;
        assert!(
            listed(&other_listing, &bot_id).is_none(),
            "case {case:?}: no other network may report the bot, got {other_listing:?}"
        );
        let read_elsewhere = get_bot(&router, elsewhere, &bot_id).await;
        assert_eq!(
            read_elsewhere.status, NOT_FOUND_STATUS,
            "case {case:?}: the other network holds no such bot, got {} with {}",
            read_elsewhere.status, read_elsewhere.body
        );
    }

    // Every create of the run assigned its own identifier, so the store handed out as
    // many as it served creates.
    assert_eq!(
        minted.len(),
        rows.len(),
        "expected one identifier per served create, got {minted:?}"
    );
}

/// RULE: the identifier of a bot that has been deleted is not handed out again — the
/// uniqueness is the store's, so a later create in ANY network assigns a new one, even
/// when it is the same username in the same group.
///
/// The rows differ along which network the create lands in and whether the username is
/// one a deleted bot held or one new to the store.
#[tokio::test]
async fn a_deleted_bot_does_not_give_its_identifier_back() {
    let router = emulator();
    let first = create_network(&router, "reuse-first-net").await;
    let second = create_network(&router, "reuse-second-net").await;
    let first_group = default_group_id(&router, &first).await;
    let second_group = default_group_id(&router, &second).await;

    // (case, the network, the group, the username)
    let rows: &[(&str, &str, &str, &str)] = &[
        ("the first network", first.as_str(), first_group.as_str(), "firstbot"),
        ("the second network", second.as_str(), second_group.as_str(), "secondbot"),
        ("the first network again", first.as_str(), first_group.as_str(), "thirdbot"),
    ];

    let mut minted = BTreeSet::new();
    let mut created = Vec::new();

    for (case, network_id, group_id, username) in rows {
        let answer = create_bot(&router, network_id, group_id, username, Some("Bot")).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} with {}",
            answer.status, answer.body
        );
        let bot_id = answer.body["botId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: botId is required, got {}", answer.body))
            .to_string();
        assert_fresh_identifier(case, &bot_id, &mut minted);
        created.push((*network_id, bot_id));
    }

    // Every bot of the store goes, so no identifier is held by anything any more.
    for (network_id, bot_id) in &created {
        delete_bot(&router, network_id, bot_id).await;
    }

    // The same usernames in the same groups, plus one username new to the store: each
    // create assigns an identifier no bot has ever carried, and reads back under it.
    let again: &[(&str, &str, &str, &str)] = &[
        ("the same name in the first network", first.as_str(), first_group.as_str(), "firstbot"),
        ("the same name in the second network", second.as_str(), second_group.as_str(), "secondbot"),
        ("a name new to the store", first.as_str(), first_group.as_str(), "fourthbot"),
    ];

    for (case, network_id, group_id, username) in again {
        let answer = create_bot(&router, network_id, group_id, username, Some("Bot")).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected 200, got {} with {}",
            answer.status, answer.body
        );
        let bot_id = answer.body["botId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: botId is required, got {}", answer.body))
            .to_string();
        assert_fresh_identifier(case, &bot_id, &mut minted);

        let read = get_bot(&router, network_id, &bot_id).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: GetBot expected 200, got {} with {}",
            read.status, read.body
        );
        assert_eq!(
            read.body["username"],
            json!(username),
            "case {case:?}: GetBot must report the recreated name, got {}",
            read.body
        );
    }

    assert_eq!(
        minted.len(),
        rows.len() + again.len(),
        "expected one identifier per served create across the whole run, got {minted:?}"
    );
}
