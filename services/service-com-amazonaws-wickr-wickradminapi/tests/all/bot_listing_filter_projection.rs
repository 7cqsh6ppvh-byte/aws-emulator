// SPDX-License-Identifier: CC0-1.0

//! What every NARROWED and PAGED Wickr bot listing reports for the values a bot
//! only holds once its software has signed in, driven over HTTP against one
//! running emulator.
//!
//! Each case goes through the real multi-service router — route resolution,
//! restJson1 deserialization of the query-bound filters, modelled-constraint
//! validation, the handler and response serialization — so what it asserts is the
//! wire behaviour a client sees.
//!
//! The rule under test, and where it comes from:
//!
//! * `ListBots` (`GET /networks/{networkId}/bots`) reports `bots` of shape `Bot`,
//!   which carries `uname` ("the unique username hash identifier for the bot"),
//!   `pubkey` ("the public key of the bot used for encryption") and `lastLogin`
//!   ("the timestamp of the bot's last login") beside `status`, the `BotStatus`
//!   `intEnum` whose PENDING (1) is "the bot has been created but is not yet
//!   active, pending initial setup or activation" and whose ACTIVE (2) is "the bot
//!   is active and operational". None of the three is `@required`, and a bot comes
//!   to hold them only through that activation, so a listed record reports each of
//!   them only for a bot that has signed in.
//! * That is a property of the RECORD, not of the listing: `ListBots` narrows the
//!   set it reports by its `groupId`, `status`, `username` and `displayName`
//!   filters and cuts it into pages by `maxResults`/`nextToken`
//!   (`smithy_query(query="operation",operation="ListBots")` shows all five bound
//!   to the query string), and none of that changes which members a record of the
//!   set carries. So every narrowing, ordering and page of a listing reports a
//!   given bot exactly as the unnarrowed listing and a `GetBot` read of it do.
//! * The admin API has no operation that signs a bot in, so the status a bot
//!   reaches that way is reached here by writing the status member of the one
//!   record every read answers from — the same seam the other bot suites use for a
//!   state no implemented operation reaches yet.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_wickr_wickradminapi::state::{
    derive_uname, service_state, BOT_STATUS_ACTIVE, BOT_STATUS_PENDING,
};
use smithy_server_runtime::MultiServiceRouter;

/// The status `CreateNetwork` answers a create it carried out with.
const CREATE_NETWORK_STATUS: u16 = 201;

/// A password meeting the default policy of a network's seeded security group, so
/// no create below is decided by the policy.
const CHALLENGE: &str = "longenoughpassword1";

/// The three members a bot holds only once it has signed in, as the model names
/// them on `Bot`.
const SIGN_IN_MEMBERS: [&str; 3] = ["uname", "pubkey", "lastLogin"];

/// A fresh emulator holding only this service, with the engine its store lives in
/// handed back beside it, so one test's networks are invisible to another's.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The signature is not the subject here; the bot projection is.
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

/// Create one more security group of `network_id` and return its minted id.
async fn create_group(router: &MultiServiceRouter, network_id: &str, name: &str) -> String {
    let (status, body) = call(
        router,
        "POST",
        &format!("/networks/{network_id}/security-groups"),
        Some(json!({ "name": name, "securityGroupSettings": {} })),
    )
    .await;
    assert!(
        (200..300).contains(&status),
        "CreateSecurityGroup {name:?}: expected a success, got {status} with {body}"
    );
    body["securityGroup"]["id"]
        .as_str()
        .or_else(|| body["id"].as_str())
        .unwrap_or_else(|| panic!("CreateSecurityGroup {name:?}: no group id in {body}"))
        .to_string()
}

/// Create one bot and return its minted `botId`.
async fn create_bot(
    router: &MultiServiceRouter,
    network_id: &str,
    group_id: &str,
    username: &str,
    display_name: Option<&str>,
) -> String {
    let mut request = json!({
        "username": username,
        "groupId": group_id,
        "challenge": CHALLENGE,
    });
    if let Some(name) = display_name {
        request["displayName"] = json!(name);
    }
    let (status, body) = call(
        router,
        "POST",
        &format!("/networks/{network_id}/bots"),
        Some(request),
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

/// Move one stored bot to the status its software reaches by signing in.
///
/// No operation of this admin API signs a bot in, so the status is written on the
/// one record every read answers from — which is exactly what a sign-in would
/// move.
fn sign_bot_in(engine: &Arc<engine::InMemoryEngine>, network_id: &str, bot_id: &str) {
    let state = service_state(&**engine).expect("the service store is reachable");
    let mut store = state.lock();
    let bot = store
        .bot_of_mut(network_id, bot_id)
        .unwrap_or_else(|| panic!("the network holds no bot {bot_id:?}"));
    bot.status = BOT_STATUS_ACTIVE;
}

/// One bot the fixture network holds.
struct Bot {
    username: &'static str,
    display_name: Option<&'static str>,
    /// Whether the bot joins the network's seeded group or the one created beside
    /// it.
    in_default_group: bool,
    /// Whether the bot's software has signed in.
    signed_in: bool,
}

/// The bots every listing below reports some subset of: both groups, both
/// statuses, a bot with no display name, and two bots sharing one display name, so
/// no single filter picks out exactly one status.
const BOTS: [Bot; 6] = [
    Bot {
        username: "alphabot",
        display_name: Some("Shared Name"),
        in_default_group: true,
        signed_in: false,
    },
    Bot {
        username: "betabot",
        display_name: Some("Beta"),
        in_default_group: true,
        signed_in: true,
    },
    Bot {
        username: "gammabot",
        display_name: None,
        in_default_group: false,
        signed_in: false,
    },
    Bot {
        username: "deltabot",
        display_name: Some("Delta"),
        in_default_group: false,
        signed_in: true,
    },
    Bot {
        username: "epsilonbot",
        display_name: Some("Shared Name"),
        in_default_group: false,
        signed_in: true,
    },
    Bot {
        username: "zetabot",
        display_name: Some("Zeta"),
        in_default_group: true,
        signed_in: false,
    },
];

/// One created network: its id, its two group ids, and the minted `botId` of each
/// row of [`BOTS`], in the table's order.
struct Fixture {
    network_id: String,
    seeded_group: String,
    other_group: String,
    bot_ids: Vec<String>,
}

impl Fixture {
    /// The index into [`BOTS`] of the bot a listed record reports, by its `botId`.
    fn index_of(&self, record: &Value) -> usize {
        let bot_id = record["botId"]
            .as_str()
            .unwrap_or_else(|| panic!("a listed record carries no botId: {record}"));
        self.bot_ids
            .iter()
            .position(|minted| minted == bot_id)
            .unwrap_or_else(|| panic!("the listing reports an unknown bot {bot_id}: {record}"))
    }

    /// The group id of the bot at `index`.
    fn group_of(&self, index: usize) -> &str {
        if BOTS[index].in_default_group {
            &self.seeded_group
        } else {
            &self.other_group
        }
    }
}

/// Create the network, its second group and every row of [`BOTS`] in it.
async fn fixture(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    network_name: &str,
) -> Fixture {
    let network_id = create_network(router, network_name).await;
    let seeded_group = default_group_id(router, &network_id).await;
    let other_group = create_group(router, &network_id, "Beside").await;
    assert_ne!(
        seeded_group, other_group,
        "the second group must be a different group, got {seeded_group} twice"
    );

    let mut bot_ids = Vec::new();
    for bot in &BOTS {
        let group_id = if bot.in_default_group {
            &seeded_group
        } else {
            &other_group
        };
        let bot_id = create_bot(router, &network_id, group_id, bot.username, bot.display_name).await;
        if bot.signed_in {
            sign_bot_in(engine, &network_id, &bot_id);
        }
        bot_ids.push(bot_id);
    }

    Fixture {
        network_id,
        seeded_group,
        other_group,
        bot_ids,
    }
}

/// One listing, asserting it was served: the records it reports and its
/// continuation token.
async fn list_bots(
    router: &MultiServiceRouter,
    case: &str,
    network_id: &str,
    query: &str,
) -> (Vec<Value>, Option<String>) {
    let uri = if query.is_empty() {
        format!("/networks/{network_id}/bots")
    } else {
        format!("/networks/{network_id}/bots?{query}")
    };
    let (status, body) = call(router, "GET", &uri, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListBots {uri} expected 200, got {status} with {body}"
    );
    let records = body["bots"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: bots is required, got {body}"));
    let next = body["nextToken"].as_str().map(str::to_string);
    (records, next)
}

/// One bot read back, asserting the read was served.
async fn get_bot(router: &MultiServiceRouter, case: &str, network_id: &str, bot_id: &str) -> Value {
    let (status, body) = call(
        router,
        "GET",
        &format!("/networks/{network_id}/bots/{bot_id}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetBot expected 200, got {status} with {body}"
    );
    body
}

/// Whether `value` has the form a username hash takes: the lower-case hex
/// encoding of a SHA-256 digest, asserted beside the derived value so the
/// assertion does not rest on the derivation alone.
fn is_username_hash_form(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// Assert the sign-in members of one listed record against the rule: reported only
/// for a bot that has signed in, and then holding the hash derived from the
/// network and the bot's username.
fn assert_projection(case: &str, fixture: &Fixture, record: &Value) {
    let index = fixture.index_of(record);
    let bot = &BOTS[index];
    let username = bot.username;
    let expected_status = if bot.signed_in {
        BOT_STATUS_ACTIVE
    } else {
        BOT_STATUS_PENDING
    };
    assert_eq!(
        record["status"],
        json!(expected_status),
        "case {case:?}: bot {username:?}: expected status {expected_status}, got {}",
        record["status"]
    );

    if bot.signed_in {
        assert_eq!(
            record["uname"],
            json!(derive_uname(&fixture.network_id, username)),
            "case {case:?}: bot {username:?}: expected the stored username hash, got {}",
            record["uname"]
        );
        let uname = record["uname"].as_str().unwrap_or_default();
        assert!(
            is_username_hash_form(uname),
            "case {case:?}: bot {username:?}: expected a hex-encoded username hash, got {uname:?}"
        );
    } else {
        for member in SIGN_IN_MEMBERS {
            assert_eq!(
                record[member],
                Value::Null,
                "case {case:?}: bot {username:?}: expected no {member} for a bot that \
                 has not signed in, got {}",
                record[member]
            );
        }
    }

    // Narrowing the listing takes nothing else off a record either.
    assert_eq!(
        record["username"],
        json!(username),
        "case {case:?}: bot {username:?}: expected the stored username, got {}",
        record["username"]
    );
    assert_eq!(
        record["groupId"],
        json!(fixture.group_of(index)),
        "case {case:?}: bot {username:?}: expected the bot's own group, got {}",
        record["groupId"]
    );
}

/// RULE: a narrowed listing reports each bot it still reports exactly as the
/// unnarrowed listing does — the filters decide WHICH records come back, never
/// which members a record carries, so a pending bot carries no username hash
/// whichever filter selected it.
#[tokio::test]
async fn a_filtered_listing_reports_a_uname_only_for_a_bot_that_has_signed_in() {
    let (router, engine) = emulator();
    let fixture = fixture(&router, &engine, "bot-filter-net").await;

    // (case, the query string, the indices into `BOTS` the listing must report)
    let cases: Vec<(&str, String, Vec<usize>)> = vec![
        ("no filter at all", String::new(), vec![0, 1, 2, 3, 4, 5]),
        (
            "narrowed to the seeded group, which mixes both statuses",
            format!("groupId={}", fixture.seeded_group),
            vec![0, 1, 5],
        ),
        (
            "narrowed to the group created beside it",
            format!("groupId={}", fixture.other_group),
            vec![2, 3, 4],
        ),
        (
            "narrowed to the pending bots",
            format!("status={BOT_STATUS_PENDING}"),
            vec![0, 2, 5],
        ),
        (
            "narrowed to the bots that have signed in",
            format!("status={BOT_STATUS_ACTIVE}"),
            vec![1, 3, 4],
        ),
        (
            "narrowed to one group AND the pending bots in it",
            format!(
                "groupId={}&status={BOT_STATUS_PENDING}",
                fixture.other_group
            ),
            vec![2],
        ),
        (
            "narrowed to one pending bot by its username",
            "username=alphabot".to_string(),
            vec![0],
        ),
        (
            "narrowed to one signed-in bot by its username",
            "username=betabot".to_string(),
            vec![1],
        ),
        (
            "narrowed by a display name two bots of different statuses share",
            "displayName=Shared%20Name".to_string(),
            vec![0, 4],
        ),
        (
            "narrowed by a filter no bot satisfies",
            "username=nosuchbot".to_string(),
            Vec::new(),
        ),
    ];

    for (case, query, expected) in cases {
        let (records, _) = list_bots(&router, case, &fixture.network_id, &query).await;
        let reported: BTreeSet<usize> = records
            .iter()
            .map(|record| fixture.index_of(record))
            .collect();
        let wanted: BTreeSet<usize> = expected.iter().copied().collect();
        assert_eq!(
            reported, wanted,
            "case {case:?}: expected the bots at {wanted:?}, got {reported:?} from {records:?}"
        );
        for record in &records {
            assert_projection(case, &fixture, record);

            // And the narrowed listing agrees with a direct read of the same bot,
            // member for member, about everything a sign-in mints.
            let bot_id = record["botId"].as_str().unwrap_or_default();
            let read = get_bot(&router, case, &fixture.network_id, bot_id).await;
            for member in SIGN_IN_MEMBERS {
                assert_eq!(
                    record[member], read[member],
                    "case {case:?}: bot {bot_id}: the listing and the read must agree \
                     about {member}, expected {}, got {}",
                    read[member], record[member]
                );
            }
        }
    }
}

/// RULE: paging and ordering do not change a record either — every page of a
/// listing, in either direction, reports each bot it carries the same way, and
/// following the tokens walks every bot of the narrowed set exactly once.
#[tokio::test]
async fn every_page_of_a_listing_reports_each_bot_the_same_way() {
    let (router, engine) = emulator();
    let fixture = fixture(&router, &engine, "bot-paging-net").await;

    // (case, the base query string, the indices into `BOTS` the walk must cover)
    let cases: Vec<(&str, String, Vec<usize>)> = vec![
        ("one bot per page, the whole network", "maxResults=1".to_string(), vec![0, 1, 2, 3, 4, 5]),
        (
            "two bots per page, ascending",
            "maxResults=2&sortDirection=ASC".to_string(),
            vec![0, 1, 2, 3, 4, 5],
        ),
        (
            "one bot per page, descending, ordered by status",
            "maxResults=1&sortDirection=DESC&sortFields=status".to_string(),
            vec![0, 1, 2, 3, 4, 5],
        ),
        (
            "one bot per page of one group's listing",
            format!("maxResults=1&groupId={}", fixture.seeded_group),
            vec![0, 1, 5],
        ),
        (
            "one bot per page of the signed-in bots",
            format!("maxResults=1&status={BOT_STATUS_ACTIVE}"),
            vec![1, 3, 4],
        ),
    ];

    for (case, base, expected) in cases {
        let mut walked: Vec<usize> = Vec::new();
        let mut token: Option<String> = None;
        // One more page than the store can hold is a walk that cannot loop.
        for _ in 0..=BOTS.len() {
            let query = match &token {
                Some(next) => format!("{base}&nextToken={next}"),
                None => base.clone(),
            };
            let (records, next) = list_bots(&router, case, &fixture.network_id, &query).await;
            for record in &records {
                assert_projection(case, &fixture, record);
                walked.push(fixture.index_of(record));
            }
            token = next;
            if token.is_none() {
                break;
            }
        }
        assert!(
            token.is_none(),
            "case {case:?}: the walk did not reach the end of the listing, \
             having seen {walked:?}"
        );

        let mut sorted = walked.clone();
        sorted.sort_unstable();
        assert_eq!(
            sorted, expected,
            "case {case:?}: expected the walk to report each of {expected:?} exactly once, \
             got {walked:?}"
        );
    }
}
