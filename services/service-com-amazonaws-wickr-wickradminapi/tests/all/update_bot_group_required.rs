// SPDX-License-Identifier: CC0-1.0

//! The one member a Wickr `UpdateBot` has to state: the security group the bot is
//! assigned to.
//!
//! RULE: `UpdateBot` applies no update that names no security group — `groupId` absent, or
//! carrying nothing but whitespace — and refuses the request over that member instead:
//! the status the model declares for `ValidationError` (`@httpError(422)`), a `reasons`
//! list of exactly one `ErrorDetail` naming `groupId` and stating the service's fixed
//! required-group sentence, no `message` member beside it, and the bot left exactly as it
//! was for every later reader. A `groupId` that DOES name a value is decided by the store
//! as before: a group of the bot's own network is applied, any other value is the
//! gone-group refusal (HTTP 404).
//!
//! Every case goes through the real multi-service router — route resolution, restJson1
//! deserialization, modelled-constraint validation, the handler and response
//! serialization — so what it asserts is the wire behaviour a client sees. The rows differ
//! along what the rule generalises over: the FORM of the value that names no group (the
//! member absent from a body carrying other members, absent from an empty body, the empty
//! string, one space, mixed padding), which other members ride along with it, and — on the
//! accepted side — a group the bot is already in versus another group of the network.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_wickr_wickradminapi::state::{
    GROUP_ID_FIELD, SECURITY_GROUP_GONE_MESSAGE, SECURITY_GROUP_ID_REQUIRED_REASON,
};

/// The status the model declares for `ValidationError` (`@httpError(422)`).
const VALIDATION_STATUS: u16 = 422;

/// The status the model declares for `ResourceNotFoundError` (`@httpError(404)`).
const NOT_FOUND_STATUS: u16 = 404;

/// The status `CreateNetwork` answers a create it carried out with.
const CREATE_NETWORK_STATUS: u16 = 201;

/// A password meeting the default policy of a network's seeded security group, so no case
/// here is decided by the password rule.
const CHALLENGE: &str = "longenoughpassword1";

/// The display name every bot is created with, so an update that wrote something is
/// visible against it.
const BASELINE_DISPLAY_NAME: &str = "Baseline Bot";

/// One answer as a client sees it.
struct Answer {
    status: u16,
    body: Value,
    /// The error shape the restJson1 discriminator header named, when it carried one.
    error_type: Option<String>,
}

/// A fresh emulator holding only this service, over its own engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature is not the subject here; the validation path is.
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
    let error_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let raw = response.into_body();
    let body = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).into_owned()))
    };
    Answer {
        status,
        body,
        error_type,
    }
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

/// The id of the network's seeded security group.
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
        .or_else(|| answer.body["id"].as_str())
        .unwrap_or_else(|| panic!("CreateSecurityGroup {name:?}: no group id in {}", answer.body))
        .to_string()
}

/// Create one bot of `network_id` in `group_id` and return its minted `botId`.
async fn create_bot(
    router: &MultiServiceRouter,
    network_id: &str,
    group_id: &str,
    username: &str,
) -> String {
    let answer = call(
        router,
        "POST",
        &format!("/networks/{network_id}/bots"),
        Some(json!({
            "username": username,
            "displayName": BASELINE_DISPLAY_NAME,
            "groupId": group_id,
            "challenge": CHALLENGE,
        })),
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "CreateBot {username:?}: expected 200, got {} with {}",
        answer.status, answer.body
    );
    answer.body["botId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateBot {username:?}: no botId in {}", answer.body))
        .to_string()
}

/// Apply one update to a bot.
async fn update_bot(
    router: &MultiServiceRouter,
    network_id: &str,
    bot_id: &str,
    patch: Value,
) -> Answer {
    call(
        router,
        "PATCH",
        &format!("/networks/{network_id}/bots/{bot_id}"),
        Some(patch),
    )
    .await
}

/// Read one bot back, as every later caller sees it.
async fn bot_members(router: &MultiServiceRouter, network_id: &str, bot_id: &str) -> Value {
    let answer = call(
        router,
        "GET",
        &format!("/networks/{network_id}/bots/{bot_id}"),
        None,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "GetBot {bot_id}: expected 200, got {} with {}",
        answer.status, answer.body
    );
    answer.body
}

/// RULE: an update naming no security group is refused `ValidationError` over `groupId`,
/// in the service's fixed required-group sentence and with no envelope message beside it,
/// and writes nothing.
#[tokio::test]
async fn an_update_naming_no_security_group_is_refused_over_that_member() {
    let router = emulator();
    let network_id = create_network(&router, "bot-group-required").await;
    let home = default_group_id(&router, &network_id).await;

    // (case, the PATCH body — none of them names a security group)
    let rows: Vec<(&str, Value)> = vec![
        ("no member at all", json!({})),
        ("a rename alone", json!({ "displayName": "Renamed Bot" })),
        ("a suspension alone", json!({ "suspend": true })),
        ("an unsuspension alone", json!({ "suspend": false })),
        ("a password rotation alone", json!({ "challenge": CHALLENGE })),
        (
            "every other member at once",
            json!({ "displayName": "Everything Bot", "suspend": true, "challenge": CHALLENGE }),
        ),
        ("the empty group id", json!({ "groupId": "" })),
        ("a group id of one space", json!({ "groupId": " " })),
        (
            "a group id of mixed padding",
            json!({ "groupId": " \t\r\n " }),
        ),
        (
            "padding beside members that would have been applied",
            json!({ "groupId": "  ", "displayName": "Half Applied", "suspend": true }),
        ),
    ];

    for (index, (case, patch)) in rows.into_iter().enumerate() {
        let username = format!("groupless-{index}-bot");
        let bot_id = create_bot(&router, &network_id, &home, &username).await;
        let before = bot_members(&router, &network_id, &bot_id).await;

        let answer = update_bot(&router, &network_id, &bot_id, patch).await;
        assert_eq!(
            answer.status, VALIDATION_STATUS,
            "case {case:?}: expected status {VALIDATION_STATUS}, got {} with {}",
            answer.status, answer.body
        );
        let reasons = answer.body["reasons"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a reasons list, got {}", answer.body));
        assert_eq!(
            reasons.len(),
            1,
            "case {case:?}: expected exactly one refused member, got {}",
            answer.body
        );
        assert_eq!(
            reasons[0]["field"],
            json!(GROUP_ID_FIELD),
            "case {case:?}: expected the refusal to name {GROUP_ID_FIELD:?}, got {}",
            answer.body
        );
        assert_eq!(
            reasons[0]["reason"],
            json!(SECURITY_GROUP_ID_REQUIRED_REASON),
            "case {case:?}: expected the reason {SECURITY_GROUP_ID_REQUIRED_REASON:?}, got {}",
            answer.body
        );
        assert!(
            answer.body.get("message").is_none(),
            "case {case:?}: the refusal states the per-field detail alone, got {}",
            answer.body
        );
        assert!(
            answer.error_type.is_some(),
            "case {case:?}: the refusal must name its error shape in x-amzn-errortype, got none"
        );

        let after = bot_members(&router, &network_id, &bot_id).await;
        assert_eq!(
            after, before,
            "case {case:?}: a refused update must write nothing, expected {before}, got {after}"
        );
    }
}

/// RULE: a `groupId` that DOES name a value is still decided by the store — a group of the
/// bot's own network is applied, any other value is the gone-group refusal — so the
/// presence check turns down nothing that was being accepted before.
#[tokio::test]
async fn a_group_id_that_names_a_value_is_still_decided_by_the_store() {
    let router = emulator();
    let network_id = create_network(&router, "bot-group-named").await;
    let home = default_group_id(&router, &network_id).await;
    let elsewhere = create_group(&router, &network_id, "Elsewhere").await;
    assert_ne!(
        home, elsewhere,
        "the second group must be a different group, got {home} twice"
    );
    let other_network = create_network(&router, "bot-group-other-net").await;
    // Group ids are minted per network, so the other network's FIRST extra group carries
    // the id this network's extra group does; its second carries one this network has no
    // group for, which is what makes the case about the network and not about the id.
    create_group(&router, &other_network, "Foreign").await;
    let foreign_group = create_group(&router, &other_network, "Foreign Two").await;
    assert!(
        foreign_group != home && foreign_group != elsewhere,
        "the foreign group id must be one this network holds no group for, got {foreign_group}"
    );

    // (case, the group id the update names, the group a read must then report, or None
    // when the update is refused as naming no group of this network)
    let rows: Vec<(&str, String, Option<String>)> = vec![
        (
            "the group the bot is already in",
            home.clone(),
            Some(home.clone()),
        ),
        (
            "another group of the same network",
            elsewhere.clone(),
            Some(elsewhere.clone()),
        ),
        (
            "back to the group the bot started in",
            home.clone(),
            Some(home.clone()),
        ),
        (
            "a group id this network never minted",
            "4242".to_string(),
            None,
        ),
        (
            "a group id that is only padding around a real one",
            format!(" {home} "),
            None,
        ),
        (
            "a group of another network of the account",
            // That group is a group of ANOTHER network, so it names no group of this one
            // whatever its id reads.
            foreign_group.clone(),
            None,
        ),
    ];

    let bot_id = create_bot(&router, &network_id, &home, "named-group-bot").await;
    for (case, named, expected) in rows {
        let before = bot_members(&router, &network_id, &bot_id).await;
        let answer = update_bot(&router, &network_id, &bot_id, json!({ "groupId": named })).await;
        match expected {
            Some(group_id) => {
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: expected 200, got {} with {}",
                    answer.status, answer.body
                );
                let after = bot_members(&router, &network_id, &bot_id).await;
                assert_eq!(
                    after["groupId"],
                    json!(group_id),
                    "case {case:?}: expected groupId {group_id:?}, got {}",
                    after["groupId"]
                );
            }
            None => {
                assert_eq!(
                    answer.status, NOT_FOUND_STATUS,
                    "case {case:?}: expected status {NOT_FOUND_STATUS}, got {} with {}",
                    answer.status, answer.body
                );
                assert_eq!(
                    answer.body["message"],
                    json!(SECURITY_GROUP_GONE_MESSAGE),
                    "case {case:?}: expected the fixed gone-group sentence \
                     {SECURITY_GROUP_GONE_MESSAGE:?}, got {}",
                    answer.body
                );
                let after = bot_members(&router, &network_id, &bot_id).await;
                assert_eq!(
                    after, before,
                    "case {case:?}: a refused update must write nothing, expected {before}, \
                     got {after}"
                );
            }
        }
    }
}
