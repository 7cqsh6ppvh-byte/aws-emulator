// SPDX-License-Identifier: CC0-1.0

//! What the Wickr bot COUNT reports, driven over HTTP against one running emulator.
//!
//! Every case goes through the real multi-service router — route resolution, restJson1
//! deserialization, modelled-constraint validation, the handler and response
//! serialization — so what it asserts is the wire behaviour a client sees.
//!
//! The rules under test, and where each comes from:
//!
//! * `GetBotsCount` (`GET /networks/{networkId}/bots/count`) "retrieves the count of bots
//!   in a Wickr network, categorized by their status (pending, active, and total)", and
//!   its three `@required` members are `pending`, "the number of bots with pending status
//!   (invited but not yet activated)", `active`, "the number of bots with active status",
//!   and `total`, "the total number of bots in the network (active and pending)". So each
//!   number is the count of the bots the network HOLDS in that status at the instant of
//!   the call — not a stored tally — and the total is how many it holds in all.
//! * `BotStatus` declares PENDING (1) and ACTIVE (2) and no other value, so the two
//!   counts partition the network's bots and sum to the total.
//! * The count is scoped to the network the `networkId` label names, as every bot
//!   operation of this API is: a bot of another network is counted in that network's
//!   tally and in no other.
//! * `CreateBot` "creates a new bot account" and `DeleteBot` "permanently removes the bot
//!   account and its associated data from the network", so the tally follows every create
//!   and every delete with nothing left behind.
//! * A network, user, bot or security group "that doesn't exist or has been deleted" is
//!   answered `ResourceNotFoundError` (HTTP 404). Bots exist only inside a network, so a
//!   `networkId` behind which there is no network is refused that way rather than counted
//!   as zero — exactly as the listing of the same bots is.
//! * Counting is a read: it reports the records every other bot operation answers from and
//!   changes none of them, so repeating it answers the same numbers and a later listing
//!   still reports every bot.
//! * The admin API has no operation that signs a bot in, so the status a bot reaches that
//!   way is reached here by writing the status member of the very record every read
//!   answers from — the same seam `bot_sign_in_projection.rs` uses.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_wickr_wickradminapi::state::{
    service_state, BOT_STATUS_ACTIVE, BOT_STATUS_PENDING, NETWORK_GONE_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

/// The status the model declares for `ResourceNotFoundError` (`@httpError(404)`).
const NOT_FOUND_STATUS: u16 = 404;

/// The status `CreateNetwork` answers a create it carried out with.
const CREATE_NETWORK_STATUS: u16 = 201;

/// A password meeting the default policy of a network's seeded security group, so no
/// create below is decided by the policy.
const CHALLENGE: &str = "longenoughpassword1";

/// A fresh emulator holding only this service, with the engine its store lives in handed
/// back beside it, so one test's networks are invisible to another's.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature is not the subject here; the tally is.
    router.set_request_authentication(false);
    router.register_service(service_com_amazonaws_wickr_wickradminapi::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// One request/response round trip: the HTTP status and the parsed JSON body.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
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
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&raw).into_owned()))
    };
    (status, parsed)
}

/// Create a network and return its minted id.
async fn create_network(router: &MultiServiceRouter, name: &str) -> String {
    let (status, body) = call(
        router,
        "POST",
        "/networks",
        Some(json!({ "networkName": name, "accessLevel": "STANDARD" })),
    )
    .await;
    assert_eq!(
        status, CREATE_NETWORK_STATUS,
        "CreateNetwork {name:?}: expected {CREATE_NETWORK_STATUS}, got {status} with {body}"
    );
    body["networkId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateNetwork {name:?}: no networkId in {body}"))
        .to_string()
}

/// The id of the network's seeded security group.
async fn default_group_id(router: &MultiServiceRouter, network_id: &str) -> String {
    let (status, body) = call(
        router,
        "GET",
        &format!("/networks/{network_id}/security-groups"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "ListSecurityGroups: expected 200, got {status} with {body}"
    );
    body["securityGroups"]
        .as_array()
        .and_then(|groups| groups.first())
        .and_then(|group| group["id"].as_str())
        .unwrap_or_else(|| panic!("ListSecurityGroups: no group id in {body}"))
        .to_string()
}

/// Create one bot of `network_id` and return its minted `botId`.
async fn create_bot(
    router: &MultiServiceRouter,
    network_id: &str,
    group_id: &str,
    username: &str,
) -> String {
    let (status, body) = call(
        router,
        "POST",
        &format!("/networks/{network_id}/bots"),
        Some(json!({
            "username": username,
            "groupId": group_id,
            "challenge": CHALLENGE,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "CreateBot {username:?}: expected 200, got {status} with {body}"
    );
    body["botId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateBot {username:?}: no botId in {body}"))
        .to_string()
}

/// Delete one bot, asserting the delete was carried out.
async fn delete_bot(router: &MultiServiceRouter, case: &str, network_id: &str, bot_id: &str) {
    let (status, body) = call(
        router,
        "DELETE",
        &format!("/networks/{network_id}/bots/{bot_id}"),
        None,
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "case {case:?}: DeleteBot {bot_id} expected a success, got {status} with {body}"
    );
}

/// Move one stored bot to the status its software reaches by signing in.
///
/// No operation of this admin API signs a bot in, so the status is written on the one
/// record every read answers from — which is exactly what a sign-in would move.
fn sign_bot_in(engine: &Arc<engine::InMemoryEngine>, network_id: &str, bot_id: &str) {
    let state = service_state(&**engine).expect("the service store is reachable");
    let mut store = state.lock();
    let bot = store
        .bot_of_mut(network_id, bot_id)
        .unwrap_or_else(|| panic!("the network holds no bot {bot_id:?}"));
    bot.status = BOT_STATUS_ACTIVE;
}

/// The three numbers one count reports.
#[derive(Debug, PartialEq, Eq)]
struct Tally {
    pending: i64,
    active: i64,
    total: i64,
}

/// Count the bots of `network_id`, asserting the count was served and carries all three
/// `@required` members.
async fn bots_count(router: &MultiServiceRouter, case: &str, network_id: &str) -> Tally {
    let (status, body) = call(
        router,
        "GET",
        &format!("/networks/{network_id}/bots/count"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetBotsCount expected 200, got {status} with {body}"
    );
    let member = |name: &str| {
        body[name]
            .as_i64()
            .unwrap_or_else(|| panic!("case {case:?}: {name} is required, got {body}"))
    };
    Tally {
        pending: member("pending"),
        active: member("active"),
        total: member("total"),
    }
}

/// How many bots one network's listing reports.
async fn listed_bots(router: &MultiServiceRouter, case: &str, network_id: &str) -> usize {
    let (status, body) = call(
        router,
        "GET",
        &format!("/networks/{network_id}/bots?maxResults=100"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListBots expected 200, got {status} with {body}"
    );
    body["bots"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: bots is required, got {body}"))
        .len()
}

/// One row of the population table: a network given this many bots in each status.
struct Population {
    /// What the row is about.
    name: &'static str,
    /// The network name the row's network is created with.
    network_name: &'static str,
    /// Bots left waiting for their first sign-in.
    pending: usize,
    /// Bots moved to the status a sign-in reaches.
    active: usize,
}

/// The table the first test drives: rows differing along what the rule generalises over —
/// how many bots a network holds, and how they are split between the two statuses
/// `BotStatus` declares, including the ends of that range (none at all, and every bot in
/// one status).
const POPULATIONS: [Population; 6] = [
    Population {
        name: "a network holding no bots",
        network_name: "count-empty",
        pending: 0,
        active: 0,
    },
    Population {
        name: "one bot waiting for its first sign-in",
        network_name: "count-one-pending",
        pending: 1,
        active: 0,
    },
    Population {
        name: "one bot that has signed in",
        network_name: "count-one-active",
        pending: 0,
        active: 1,
    },
    Population {
        name: "bots in both statuses",
        network_name: "count-mixed",
        pending: 3,
        active: 2,
    },
    Population {
        name: "every bot still pending",
        network_name: "count-all-pending",
        pending: 5,
        active: 0,
    },
    Population {
        name: "every bot signed in",
        network_name: "count-all-active",
        pending: 0,
        active: 4,
    },
];

/// Give `network_id` the bots one row asks for.
async fn populate(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    network_id: &str,
    group_id: &str,
    row: &Population,
) {
    for index in 0..row.pending {
        create_bot(
            router,
            network_id,
            group_id,
            &format!("pending{index}bot"),
        )
        .await;
    }
    for index in 0..row.active {
        let bot_id = create_bot(
            router,
            network_id,
            group_id,
            &format!("active{index}bot"),
        )
        .await;
        sign_bot_in(engine, network_id, &bot_id);
    }
}

/// RULE: each number is the count of the bots the named network holds in that status at
/// the instant of the call, the total is how many it holds in all, and the count is scoped
/// to that one network.
#[tokio::test]
async fn the_count_reports_the_bots_of_the_named_network_by_status() {
    let (router, engine) = emulator();

    // Every row's network lives in ONE emulator, so counting each of them afterwards is
    // also what shows the tally is scoped to the network the label names.
    let mut network_ids = Vec::new();
    for row in &POPULATIONS {
        let network_id = create_network(&router, row.network_name).await;
        let group_id = default_group_id(&router, &network_id).await;
        populate(&router, &engine, &network_id, &group_id, row).await;
        network_ids.push(network_id);
    }

    for (row, network_id) in POPULATIONS.iter().zip(&network_ids) {
        let case = row.name;
        let tally = bots_count(&router, case, network_id).await;
        let count = |bots: usize| i64::try_from(bots).expect("a row's bot count fits an i64");
        let expected = Tally {
            pending: count(row.pending),
            active: count(row.active),
            total: count(row.pending + row.active),
        };
        assert_eq!(
            tally, expected,
            "case {case:?}: expected {expected:?}, got {tally:?}"
        );
        // The two statuses partition the network's bots, so they sum to the total.
        assert_eq!(
            tally.pending + tally.active,
            tally.total,
            "case {case:?}: expected pending and active to sum to the total, got {tally:?}"
        );
        // The same bots the listing reports are the ones counted.
        let listed = listed_bots(&router, case, network_id).await;
        assert_eq!(
            tally.total,
            count(listed),
            "case {case:?}: expected the total to be the {listed} listed bots, got {tally:?}"
        );
    }
}

/// One step of the lifecycle script: what it does to the network's bots.
enum Step {
    /// Create a bot under this username, left waiting for its first sign-in.
    Create(&'static str),
    /// Sign in the bot the `Create` step at this index of the script made.
    SignIn(usize),
    /// Delete the bot the `Create` step at this index of the script made.
    Delete(usize),
}

/// RULE: the tally follows every create and every delete, because it is counted from the
/// stored records rather than kept beside them — so it never drifts from what the network
/// holds, whatever order the writes come in.
#[tokio::test]
async fn the_count_tracks_each_create_and_each_delete() {
    let (router, engine) = emulator();
    let network_id = create_network(&router, "count-lifecycle").await;
    let group_id = default_group_id(&router, &network_id).await;

    // Creates, sign-ins and deletes interleaved: a delete of a pending bot, a delete of
    // one that has signed in, a create after a delete, and the network emptied again.
    let script: [Step; 10] = [
        Step::Create("firstbot"),
        Step::Create("secondbot"),
        Step::SignIn(1),
        Step::Create("thirdbot"),
        Step::Delete(0),
        Step::Delete(1),
        Step::Create("fourthbot"),
        Step::SignIn(6),
        Step::Delete(3),
        Step::Delete(6),
    ];

    // What the network holds, one entry per step of the script so a step can name the
    // bot an earlier one made: the bot's id and whether it has signed in, or `None` for a
    // step that made no bot and for a bot that has since been deleted. The expected tally
    // is computed from this model after every step, so no step's numbers are written down
    // twice.
    let mut bots: Vec<Option<(String, bool)>> = Vec::new();
    for (index, step) in script.iter().enumerate() {
        let case = match step {
            Step::Create(username) => {
                let bot_id = create_bot(&router, &network_id, &group_id, username).await;
                bots.push(Some((bot_id, false)));
                format!("step {index}: created {username}")
            }
            Step::SignIn(target) => {
                let (bot_id, signed_in) = bots[*target]
                    .as_mut()
                    .unwrap_or_else(|| panic!("step {index}: step {target} made no live bot"));
                sign_bot_in(&engine, &network_id, bot_id);
                *signed_in = true;
                bots.push(None);
                format!("step {index}: signed in the bot of step {target}")
            }
            Step::Delete(target) => {
                let (bot_id, _) = bots[*target]
                    .clone()
                    .unwrap_or_else(|| panic!("step {index}: step {target} made no live bot"));
                delete_bot(&router, &format!("step {index}"), &network_id, &bot_id).await;
                bots[*target] = None;
                bots.push(None);
                format!("step {index}: deleted the bot of step {target}")
            }
        };
        // A bot is created waiting for its first sign-in, so it lands in `pending`.
        if matches!(step, Step::Create(_)) {
            assert_eq!(
                bots.last().and_then(Option::as_ref).map(|(_, signed)| *signed),
                Some(false),
                "case {case:?}: a created bot must be pending"
            );
        }
        // `bots` now says what the network holds; the count has to agree with it.
        let count_of = |signed_in_wanted: bool| {
            let count = bots
                .iter()
                .flatten()
                .filter(|(_, signed_in)| *signed_in == signed_in_wanted)
                .count();
            i64::try_from(count).expect("a step count fits an i64")
        };
        let pending = count_of(false);
        let active = count_of(true);
        let expected = Tally {
            pending,
            active,
            total: pending + active,
        };
        let tally = bots_count(&router, &case, &network_id).await;
        assert_eq!(
            tally, expected,
            "case {case:?}: expected {expected:?}, got {tally:?}"
        );
    }

    // The script ends with every bot deleted, so the network is back to three zeros.
    let tally = bots_count(&router, "the emptied network", &network_id).await;
    assert_eq!(
        tally,
        Tally {
            pending: 0,
            active: 0,
            total: 0
        },
        "the emptied network: expected three zeros, got {tally:?}"
    );
}

/// Delete one network and wait out the deletion the way a client does: by asking for the
/// network until the read is refused.
///
/// The deadline bounds the loop and is not what the test measures; the assertion after it
/// is the check.
async fn delete_network(router: &MultiServiceRouter, network_id: &str) {
    let (status, body) = call(router, "DELETE", &format!("/networks/{network_id}"), None).await;
    assert!(
        (200..300).contains(&status),
        "DeleteNetwork: expected a success, got {status} with {body}"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut read = call(router, "GET", &format!("/networks/{network_id}"), None).await;
    while read.0 < 400 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
        read = call(router, "GET", &format!("/networks/{network_id}"), None).await;
    }
    assert!(
        read.0 >= 400,
        "DeleteNetwork: expected the network read to end up refused, got {} with {}",
        read.0,
        read.1
    );
}

/// RULE: bots exist only inside a network, so a `networkId` behind which there is no
/// network — one this store never minted, or one whose network has been deleted — is
/// refused as the resource that doesn't exist rather than counted as zero.
#[tokio::test]
async fn a_count_of_a_network_that_is_not_there_is_refused() {
    let (router, engine) = emulator();

    // A network that IS there, with bots, so the refusals below are not an emulator that
    // refuses every count.
    let kept = create_network(&router, "count-kept").await;
    let group_id = default_group_id(&router, &kept).await;
    let bot_id = create_bot(&router, &kept, &group_id, "keptbot").await;
    sign_bot_in(&engine, &kept, &bot_id);

    // A network created, given a bot and then deleted: its bots went with it.
    let deleted = create_network(&router, "count-deleted").await;
    let deleted_group = default_group_id(&router, &deleted).await;
    create_bot(&router, &deleted, &deleted_group, "doomedbot").await;
    delete_network(&router, &deleted).await;

    // (case, the label the count names) — an id inside `NetworkId` that no network of
    // this store ever carried, the lowest and highest such ids, and the deleted one.
    let cases: [(&str, &str); 4] = [
        ("an id this store never minted", "87654321"),
        ("the lowest id the pattern expresses", "00000000"),
        ("the highest id the pattern expresses", "99999999"),
        ("a network this store minted and deleted", deleted.as_str()),
    ];

    for (case, label) in cases {
        let (status, body) = call(
            &router,
            "GET",
            &format!("/networks/{label}/bots/count"),
            None,
        )
        .await;
        assert_eq!(
            status, NOT_FOUND_STATUS,
            "case {case:?}: expected status {NOT_FOUND_STATUS}, got {status} with {body}"
        );
        let message = body["message"].as_str().unwrap_or_default();
        assert_eq!(
            message, NETWORK_GONE_MESSAGE,
            "case {case:?}: expected the fixed gone-network sentence \
             {NETWORK_GONE_MESSAGE:?}, got {message:?}"
        );
        for member in ["pending", "active", "total"] {
            assert_eq!(
                body[member],
                Value::Null,
                "case {case:?}: a refusal must carry no {member}, got {body}"
            );
        }
    }

    // The network that is there still counts its one signed-in bot.
    let tally = bots_count(&router, "the network that is there", &kept).await;
    assert_eq!(
        tally,
        Tally {
            pending: 0,
            active: 1,
            total: 1
        },
        "the network that is there: expected its one signed-in bot, got {tally:?}"
    );
}

/// RULE: counting is a read — it reports the stored records and changes none of them, so
/// repeating it answers the same numbers and every bot is still there to be read.
#[tokio::test]
async fn counting_bots_changes_nothing_a_later_caller_sees() {
    let (router, engine) = emulator();
    let network_id = create_network(&router, "count-read-only").await;
    let group_id = default_group_id(&router, &network_id).await;
    let pending = create_bot(&router, &network_id, &group_id, "quietbot").await;
    let active = create_bot(&router, &network_id, &group_id, "loudbot").await;
    sign_bot_in(&engine, &network_id, &active);

    let before = bots_count(&router, "the first count", &network_id).await;
    for round in 1..=3 {
        let case = format!("count {round} of the same network");
        let again = bots_count(&router, &case, &network_id).await;
        assert_eq!(
            again, before,
            "case {case:?}: expected the count to be unchanged by reading it, \
             expected {before:?}, got {again:?}"
        );
    }

    // Every bot counted is still readable, in the status it was counted in.
    for (case, bot_id, expected_status) in [
        ("the pending bot", &pending, BOT_STATUS_PENDING),
        ("the signed-in bot", &active, BOT_STATUS_ACTIVE),
    ] {
        let (status, body) = call(
            &router,
            "GET",
            &format!("/networks/{network_id}/bots/{bot_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetBot expected 200 after the counts, got {status} with {body}"
        );
        assert_eq!(
            body["status"],
            json!(expected_status),
            "case {case:?}: expected status {expected_status} after the counts, got {body}"
        );
    }
    assert_eq!(
        listed_bots(&router, "after the counts", &network_id).await,
        2,
        "expected both bots still listed after the counts"
    );
}
