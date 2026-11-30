// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of `ListThingsInBillingGroup` — the reader of the billing-group
//! membership relation — and of `RemoveThingFromBillingGroup`, the writer that takes a thing
//! back out of it.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! `GET /billing-groups/{billingGroupName}/things` — so what is asserted is what an AWS SDK
//! client would see, not an internal function's return value.
//!
//! The rules under test:
//!
//! * the listing reports exactly the things whose membership names the addressed group —
//!   "Lists the things you have added to the given billing group" — so a thing in another
//!   group, or in none, is absent, and a thing moved out of the group stops being reported;
//! * the listing is `@paginated` (`inputToken nextToken`, `items things`,
//!   `pageSize maxResults`, `smithy_query(query="operation",operation="ListThingsInBillingGroup")`),
//!   so `maxResults` bounds a page and the listing's own token resumes exactly where that
//!   page stopped, over a stable order; a token this listing did not issue is refused
//!   `InvalidRequestException` (400);
//! * a group this account does not hold is `ResourceNotFoundException` (404) with the
//!   registry families' account-qualified sentence, never an empty page that would read as a
//!   group holding no things;
//! * the listing is a read: it changes neither the memberships it reports nor the group
//!   record;
//! * a removal is the inverse of the add and names no identity: it takes the thing out of the
//!   group it names — in either form, by name or by ARN — leaves a thing that is in another
//!   group or in none exactly as it is, and refuses an end this account does not hold.
//!
//! The table spans what the rules generalise over: how many things a group holds (none, one,
//! many), the form and length of each thing name within its modelled
//! `length 1..128, pattern ^[a-zA-Z0-9:_-]+$`, how many groups the account holds beside the
//! one addressed, and the page size the caller asks for.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_iot_awsiotservice::state::FIRST_BILLING_GROUP_VERSION;
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The account id this emulator serves, which the registry families qualify a missing name
/// with (`engine::emulator_account_id`).
const ACCOUNT_ID: &str = "000000000000";

/// The region every request in this suite is signed for.
const REGION: &str = "eu-west-1";

/// The wire error shape of a request naming a resource this account does not hold.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The wire error shape of a request the service cannot make sense of.
const INVALID_REQUEST: &str = "InvalidRequestException";

/// What the service states to a REMOVAL that addressed no billing group, and to one that
/// addressed no thing: each names the two members that may address that end.
const UNADDRESSED_GROUP: &str = "either billingGroupName or billingGroupArn must name the \
                                 billing group to remove the thing from";
const UNADDRESSED_THING: &str =
    "either thingName or thingArn must name the thing to remove from the billing group";

/// The longest name a thing admits: `ThingName` is `length 1..128, pattern
/// ^[a-zA-Z0-9:_-]+$` (`smithy_query(query="operation",operation="AddThingToBillingGroup")`).
const MAX_NAME_LEN: usize = 128;

/// A SigV4 `Authorization` header whose credential scope names the `iot` signing name: the
/// scope is how the router picks the claiming service. The signature itself is never checked
/// here — the harness turns request authentication off, exactly as an unauthenticated
/// emulator runs.
fn signed_for_iot() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTIOT/20260101/{REGION}/iot/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=0000"
    )
}

/// One response, reduced to what a client branches on.
#[derive(Debug)]
struct Reply {
    status: u16,
    body: Value,
}

impl Reply {
    /// A string member of the body, or `None` when it is absent or not a string.
    fn text(&self, name: &str) -> Option<String> {
        self.body
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// The error shape an SDK branches on, as this service names it in the body.
    fn error_code(&self) -> Option<String> {
        self.text("__type")
    }

    /// The `message` an SDK surfaces for a refusal.
    fn message(&self) -> Option<String> {
        self.text("message")
    }

    /// The `things` this page reports, in the order the response carries them.
    fn things(&self) -> Vec<String> {
        self.body
            .get("things")
            .and_then(Value::as_array)
            .map(|things| {
                things
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The token that resumes this listing after the page, when it is truncated.
    fn next_token(&self) -> Option<String> {
        self.text("nextToken")
    }

    /// The `version` a read of a billing group reports.
    fn version(&self) -> Option<i64> {
        self.body.get("version").and_then(Value::as_i64)
    }

    /// The `billingGroupName` a read of a thing reports, or `None` when the thing is in no
    /// billing group.
    fn billing_group(&self) -> Option<String> {
        self.text("billingGroupName")
    }
}

/// The emulator under test: ONE shared engine with the IoT service mounted on it, reached
/// the way the production router reaches it.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let payload = body.map_or_else(Vec::new, |value| {
            serde_json::to_vec(value).expect("a request body serializes")
        });
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://iot.{REGION}.amazonaws.com{path}"))
            .header("authorization", signed_for_iot())
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let bytes = response.into_body();
        let body = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        Reply { status, body }
    }

    /// `CreateBillingGroup`, bound to `POST /billing-groups/{billingGroupName}`.
    async fn create_group(&self, name: &str) -> Reply {
        self.call("POST", &format!("/billing-groups/{name}"), Some(&json!({})))
            .await
    }

    /// `CreateThing`, bound to `POST /things/{thingName}`.
    async fn create_thing(&self, name: &str) -> Reply {
        self.call("POST", &format!("/things/{name}"), Some(&json!({})))
            .await
    }

    /// `AddThingToBillingGroup`, bound to `PUT /billing-groups/addThingToBillingGroup`.
    async fn add(&self, group: &str, thing: &str) -> Reply {
        self.call(
            "PUT",
            "/billing-groups/addThingToBillingGroup",
            Some(&json!({ "billingGroupName": group, "thingName": thing })),
        )
        .await
    }

    /// `RemoveThingFromBillingGroup`, bound to
    /// `PUT /billing-groups/removeThingFromBillingGroup`.
    async fn remove(&self, body: &Value) -> Reply {
        self.call(
            "PUT",
            "/billing-groups/removeThingFromBillingGroup",
            Some(body),
        )
        .await
    }

    /// `ListThingsInBillingGroup`, bound to
    /// `GET /billing-groups/{billingGroupName}/things`.
    async fn list_things(&self, group: &str) -> Reply {
        self.call("GET", &format!("/billing-groups/{group}/things"), None)
            .await
    }

    /// The same listing with a query string — `maxResults` and `nextToken` are both
    /// `@httpQuery` members.
    async fn list_things_page(&self, group: &str, query: &str) -> Reply {
        self.call(
            "GET",
            &format!("/billing-groups/{group}/things?{query}"),
            None,
        )
        .await
    }

    /// `DescribeThing`, bound to `GET /things/{thingName}` — the reader that reports which
    /// billing group a thing belongs to.
    async fn describe_thing(&self, name: &str) -> Reply {
        self.call("GET", &format!("/things/{name}"), None).await
    }

    /// `DescribeBillingGroup`, bound to `GET /billing-groups/{billingGroupName}`.
    async fn describe_group(&self, name: &str) -> Reply {
        self.call("GET", &format!("/billing-groups/{name}"), None)
            .await
    }

    /// `DeleteBillingGroup`, bound to `DELETE /billing-groups/{billingGroupName}`.
    async fn delete_group(&self, name: &str) -> Reply {
        self.call("DELETE", &format!("/billing-groups/{name}"), None)
            .await
    }
}

/// The sentence the registry families state a missing billing group with.
fn missing_group_message(name: &str) -> String {
    format!("BillingGroup {ACCOUNT_ID}:{name} not found.")
}

/// The sentence the registry families state a missing thing with.
fn missing_thing_message(name: &str) -> String {
    format!("Thing {ACCOUNT_ID}:{name} not found.")
}

/// `arn:aws:iot:<region>:<account>:billinggroup/<name>` — the ARN a removal may name the
/// group end by, in the form `CreateBillingGroup` answers with.
fn billing_group_arn(name: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:billinggroup/{name}")
}

/// `arn:aws:iot:<region>:<account>:thing/<name>` — the ARN a removal may name the thing end
/// by, in the form `CreateThing` answers with.
fn thing_arn(name: &str) -> String {
    format!("arn:aws:iot:{REGION}:{ACCOUNT_ID}:thing/{name}")
}

/// One row: the group addressed and the things added to it, beside the things the account
/// holds that belong somewhere else or nowhere.
struct Case {
    label: &'static str,
    group: String,
    members: Vec<String>,
}

/// The table the accepted listings below are built from. The rows differ along what the rule
/// generalises over: how many things the group holds (none, one, several), and the form and
/// length of each name within the modelled `length 1..128, pattern ^[a-zA-Z0-9:_-]+$`.
fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "a group nothing was added to",
            group: "empty-fleet".to_string(),
            members: Vec::new(),
        },
        Case {
            label: "a group holding one thing",
            group: "metered-fleet".to_string(),
            members: vec!["laser-1".to_string()],
        },
        Case {
            label: "a group holding several things, added out of order",
            group: "EU:billing_group-9".to_string(),
            members: vec![
                "sensor_42".to_string(),
                "Line-haul:Truck_7".to_string(),
                "aardvark".to_string(),
                "t".to_string(),
            ],
        },
        Case {
            label: "names at the modelled length ceiling",
            group: "b".to_string(),
            members: vec!["h".repeat(MAX_NAME_LEN), "z".repeat(MAX_NAME_LEN)],
        },
    ]
}

/// RULE: the listing reports exactly the things whose membership names the addressed group,
/// over a stable order, and reports nothing about the things that belong to another group or
/// to none.
#[tokio::test]
async fn the_listing_reports_the_things_added_to_the_group() {
    for case in cases() {
        let Case {
            label,
            group,
            members,
        } = case;
        // A fresh emulator per row, so what one row stored cannot decide another.
        let emulator = Emulator::new();
        assert_eq!(
            emulator.create_group(&group).await.status,
            200,
            "case {label:?}: the group the listing addresses must exist"
        );
        // A second group and two things that are not in the addressed group: a listing that
        // reported every thing, or every membership, would be a different reading.
        assert_eq!(
            emulator.create_group("other-group").await.status,
            200,
            "case {label:?}: the group the non-members belong to must exist"
        );
        for outsider in ["outsider-in-other-group", "outsider-in-no-group"] {
            assert_eq!(
                emulator.create_thing(outsider).await.status,
                200,
                "case {label:?}: the non-member {outsider} must exist"
            );
        }
        assert_eq!(
            emulator.add("other-group", "outsider-in-other-group").await.status,
            200,
            "case {label:?}: the other group's membership must be writable"
        );

        for member in &members {
            assert_eq!(
                emulator.create_thing(member).await.status,
                200,
                "case {label:?}: the member {member} must exist"
            );
            let added = emulator.add(&group, member).await;
            assert_eq!(
                added.status, 200,
                "case {label:?}: the membership for {member} must be writable, got {added:?}"
            );
        }

        let listed = emulator.list_things(&group).await;
        assert_eq!(
            listed.status, 200,
            "case {label:?}: the listing must succeed, got {listed:?}"
        );
        let mut expected = members.clone();
        expected.sort();
        assert_eq!(
            listed.things(),
            expected,
            "case {label:?}: expected {expected:?}, got {:?}",
            listed.things()
        );
        assert_eq!(
            listed.next_token(),
            None,
            "case {label:?}: an unpaged listing of the whole membership is not truncated, got \
             {listed:?}"
        );

        // The listing is a read: a second one reports the same page, the memberships it
        // reported are untouched, and the group record is still at the version its create
        // left.
        let again = emulator.list_things(&group).await;
        assert_eq!(
            again.body, listed.body,
            "case {label:?}: expected a second listing to report the same page, got {again:?}"
        );
        for member in &members {
            let read = emulator.describe_thing(member).await;
            assert_eq!(
                read.billing_group(),
                Some(group.clone()),
                "case {label:?}: expected {member} still in {group:?}, got {read:?}"
            );
        }
        let group_read = emulator.describe_group(&group).await;
        assert_eq!(
            group_read.version(),
            Some(FIRST_BILLING_GROUP_VERSION),
            "case {label:?}: expected the listing to leave the group record untouched, got \
             {group_read:?}"
        );
        // The things that belong elsewhere are reported by the group they do belong to, and
        // by no other.
        let other = emulator.list_things("other-group").await;
        assert_eq!(
            other.things(),
            vec!["outsider-in-other-group".to_string()],
            "case {label:?}: expected the other group to report its own one member, got \
             {other:?}"
        );
    }
}

/// RULE: the relation is single-valued on the thing's side, so a thing moved into another
/// billing group stops being reported by the one it left, and a group that stops existing is
/// no longer a group this account holds.
#[tokio::test]
async fn the_listing_follows_the_membership_it_reads() {
    let emulator = Emulator::new();
    for group in ["first-group", "second:group"] {
        assert_eq!(
            emulator.create_group(group).await.status,
            200,
            "group {group}: the group a thing is moved between must exist"
        );
    }
    for thing in ["mover", "stayer"] {
        assert_eq!(
            emulator.create_thing(thing).await.status,
            200,
            "thing {thing}: the thing the memberships are written for must exist"
        );
        assert_eq!(
            emulator.add("first-group", thing).await.status,
            200,
            "thing {thing}: the membership must be writable"
        );
    }
    assert_eq!(
        emulator.list_things("first-group").await.things(),
        vec!["mover".to_string(), "stayer".to_string()],
        "expected both things reported by the group they were added to"
    );

    assert_eq!(
        emulator.add("second:group", "mover").await.status,
        200,
        "the move must be writable"
    );
    assert_eq!(
        emulator.list_things("first-group").await.things(),
        vec!["stayer".to_string()],
        "expected the moved thing gone from the group it left"
    );
    assert_eq!(
        emulator.list_things("second:group").await.things(),
        vec!["mover".to_string()],
        "expected the moved thing reported by the group it joined"
    );

    // A deleted group holds no things because it is no longer a group this account holds:
    // the listing refuses rather than reporting an empty page.
    assert_eq!(
        emulator.delete_group("first-group").await.status,
        200,
        "the group must be deletable"
    );
    let after_delete = emulator.list_things("first-group").await;
    assert_eq!(
        after_delete.status, 404,
        "expected a 404 for a deleted group, got {after_delete:?}"
    );
    // The delete clears the membership off the thing that carried it, so the thing itself
    // survives in no group.
    let stayer = emulator.describe_thing("stayer").await;
    assert_eq!(
        stayer.billing_group(),
        None,
        "expected the released thing in no billing group, got {stayer:?}"
    );
}

/// RULE: the listing is paginated, so `maxResults` bounds a page and the token it answers
/// with resumes exactly where that page stopped, over the listing's stable order.
#[tokio::test]
async fn the_listing_pages_over_the_membership() {
    let emulator = Emulator::new();
    assert_eq!(
        emulator.create_group("metered-fleet").await.status,
        200,
        "the group the pages are read from must exist"
    );
    // Five members: enough that a page size of one, two and more than the membership are
    // three different readings.
    let members = [
        "laser-1",
        "laser-2",
        "sensor_42",
        "truck:7",
        "Zebra-0", // an uppercase initial, so the order under test is the registry's, not ours
    ];
    for member in members {
        assert_eq!(
            emulator.create_thing(member).await.status,
            200,
            "member {member}: the thing must exist"
        );
        assert_eq!(
            emulator.add("metered-fleet", member).await.status,
            200,
            "member {member}: the membership must be writable"
        );
    }
    let mut whole: Vec<String> = members.iter().map(|name| (*name).to_string()).collect();
    whole.sort();

    // The rows span the page sizes the rule generalises over: one at a time, two, exactly
    // the membership, one more than it, and the modelled `maxResults` ceiling (range 1..250,
    // `smithy_query(query="operation",operation="ListThingsInBillingGroup")`).
    for page_size in [1usize, 2, 5, 6, 250] {
        let mut seen: Vec<String> = Vec::new();
        let mut query = format!("maxResults={page_size}");
        // Every page carries at least one row, so the walk cannot outrun the membership.
        for _ in 0..=members.len() {
            let page = emulator.list_things_page("metered-fleet", &query).await;
            assert_eq!(
                page.status, 200,
                "case maxResults={page_size}: expected 200, got {page:?}"
            );
            let things = page.things();
            assert!(
                things.len() <= page_size,
                "case maxResults={page_size}: a page holds at most {page_size}, got {things:?}"
            );
            seen.extend(things);
            match page.next_token() {
                Some(token) => query = format!("maxResults={page_size}&nextToken={token}"),
                None => break,
            }
        }
        assert_eq!(
            seen, whole,
            "case maxResults={page_size}: expected every member once, in the listing's order, \
             got {seen:?}"
        );
    }

    // A token this listing did not issue is refused rather than silently restarting it — a
    // token of ANOTHER group's listing names a position in a listing the caller is not
    // reading.
    assert_eq!(
        emulator.create_group("other-fleet").await.status,
        200,
        "the group whose token is borrowed must exist"
    );
    for member in members {
        assert_eq!(
            emulator.add("other-fleet", member).await.status,
            200,
            "member {member}: the other group's membership must be writable"
        );
    }
    let other_token = emulator
        .list_things_page("other-fleet", "maxResults=1")
        .await
        .next_token()
        .expect("a truncated listing answers a token");
    let foreign: Vec<(&str, String)> = vec![
        ("a token that is not a token at all", "nextToken=not-a-token".to_string()),
        (
            "another group's token",
            format!("nextToken={other_token}"),
        ),
    ];
    for (label, query) in foreign {
        let refused = emulator.list_things_page("metered-fleet", &query).await;
        assert_eq!(
            refused.status, 400,
            "case {label:?}: expected a 400 refusal, got {refused:?}"
        );
        assert_eq!(
            refused.error_code().as_deref(),
            Some(INVALID_REQUEST),
            "case {label:?}: expected {INVALID_REQUEST}, got {refused:?}"
        );
    }
}

/// RULE: a group this account does not hold is refused `ResourceNotFoundException` (404) with
/// the registry families' account-qualified sentence, never an empty page.
#[tokio::test]
async fn a_group_the_account_does_not_hold_is_refused() {
    let emulator = Emulator::new();
    assert_eq!(
        emulator.create_group("metered-fleet").await.status,
        200,
        "the group the misses are measured against must exist"
    );

    // The rows span the ways a name can miss: a name nothing created, a prefix of a stored
    // name, a stored name in another case, a stored name with a suffix, and a name at the
    // modelled ceiling.
    let misses = [
        "absent-group".to_string(),
        "metered".to_string(),
        "Metered-Fleet".to_string(),
        "metered-fleet-2".to_string(),
        "g".repeat(MAX_NAME_LEN),
    ];
    for name in misses {
        let refused = emulator.list_things(&name).await;
        assert_eq!(
            refused.status, 404,
            "case {name:?}: expected a 404 refusal, got {refused:?}"
        );
        assert_eq!(
            refused.error_code().as_deref(),
            Some(NOT_FOUND),
            "case {name:?}: expected {NOT_FOUND}, got {refused:?}"
        );
        assert_eq!(
            refused.message(),
            Some(missing_group_message(&name)),
            "case {name:?}: expected {:?}, got {refused:?}",
            missing_group_message(&name)
        );
    }
}

/// RULE: a removal is the inverse of the add — it takes the thing out of the group it names,
/// in either form, so the group's listing stops reporting it and the thing's own reader
/// reports no billing group; it names no identity, so repeating it changes nothing.
#[tokio::test]
async fn a_removal_takes_the_thing_out_of_the_group_the_listing_reports() {
    let emulator = Emulator::new();
    for group in ["metered-fleet", "other-fleet"] {
        assert_eq!(
            emulator.create_group(group).await.status,
            200,
            "group {group}: the group the removals address must exist"
        );
    }
    let members = ["by-arn-ends", "by-name-ends", "mixed-ends", "untouched"];
    for member in members {
        assert_eq!(
            emulator.create_thing(member).await.status,
            200,
            "member {member}: the thing must exist"
        );
        assert_eq!(
            emulator.add("metered-fleet", member).await.status,
            200,
            "member {member}: the membership must be writable"
        );
    }
    // A thing parked in the OTHER group: a removal addressed to this group must leave it be.
    assert_eq!(
        emulator.create_thing("elsewhere").await.status,
        200,
        "the thing in the other group must exist"
    );
    assert_eq!(
        emulator.add("other-fleet", "elsewhere").await.status,
        200,
        "the other group's membership must be writable"
    );

    // The rows span the forms a removal may name each end in: by name, by ARN, and one of
    // each — the name inside the ARN is the resource's identity, so all four are one request.
    let removals: Vec<(&str, Value)> = vec![
        (
            "both ends by name",
            json!({ "billingGroupName": "metered-fleet", "thingName": "by-name-ends" }),
        ),
        (
            "both ends by ARN",
            json!({
                "billingGroupArn": billing_group_arn("metered-fleet"),
                "thingArn": thing_arn("by-arn-ends"),
            }),
        ),
        (
            "the group by ARN, the thing by name",
            json!({
                "billingGroupArn": billing_group_arn("metered-fleet"),
                "thingName": "mixed-ends",
            }),
        ),
    ];
    let mut still_in: Vec<String> = members.iter().map(|name| (*name).to_string()).collect();
    still_in.sort();
    for (label, body) in removals {
        let removed = emulator.remove(&body).await;
        assert_eq!(
            removed.status, 200,
            "case {label:?}: the removal must succeed, got {removed:?}"
        );
        assert_eq!(
            removed.body,
            json!({}),
            "case {label:?}: expected the modelled empty response, got {removed:?}"
        );
        let gone = body["thingName"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| {
                body["thingArn"]
                    .as_str()
                    .expect("a removal names the thing end")
                    .rsplit('/')
                    .next()
                    .expect("an ARN carries a resource id")
                    .to_string()
            });
        still_in.retain(|name| *name != gone);
        assert_eq!(
            emulator.list_things("metered-fleet").await.things(),
            still_in,
            "case {label:?}: expected {still_in:?} left in the group"
        );
        let read = emulator.describe_thing(&gone).await;
        assert_eq!(
            read.billing_group(),
            None,
            "case {label:?}: expected {gone} in no billing group, got {read:?}"
        );

        // The removal names no identity: repeating it leaves the same relation.
        let repeated = emulator.remove(&body).await;
        assert_eq!(
            repeated.status, 200,
            "case {label:?}: a repeat removal must succeed, got {repeated:?}"
        );
        assert_eq!(
            emulator.list_things("metered-fleet").await.things(),
            still_in,
            "case {label:?}: expected the repeat removal to change nothing"
        );
    }

    // A removal addressed to a group the thing is NOT in takes nothing away from the group
    // the thing does belong to.
    let other_group = emulator
        .remove(&json!({ "billingGroupName": "metered-fleet", "thingName": "elsewhere" }))
        .await;
    assert_eq!(
        other_group.status, 200,
        "case a thing in another group: the removal must succeed, got {other_group:?}"
    );
    assert_eq!(
        emulator.list_things("other-fleet").await.things(),
        vec!["elsewhere".to_string()],
        "case a thing in another group: expected its own group's membership untouched"
    );
    assert_eq!(
        emulator.list_things("metered-fleet").await.things(),
        still_in,
        "case a thing in another group: expected the addressed group untouched"
    );
}

/// RULE: a removal is a write to a relation between records that EXIST, so an end this
/// account does not hold is `ResourceNotFoundException` (404) with the registry families'
/// account-qualified sentence, and a request that names no end at all is
/// `InvalidRequestException` (400) — neither records anything.
#[tokio::test]
async fn a_removal_naming_an_end_the_account_does_not_hold_is_refused() {
    let emulator = Emulator::new();
    assert_eq!(
        emulator.create_group("metered-fleet").await.status,
        200,
        "the group the misses are measured against must exist"
    );
    assert_eq!(
        emulator.create_thing("laser-1").await.status,
        200,
        "the thing the misses are measured against must exist"
    );
    assert_eq!(
        emulator.add("metered-fleet", "laser-1").await.status,
        200,
        "the membership the refusals must leave alone must be written"
    );

    // The rows span which end misses and in which form it was named. The GROUP end is
    // resolved first, so the row naming neither existing record is told about the group.
    let misses: Vec<(&str, Value, String)> = vec![
        (
            "a group name nothing created",
            json!({ "billingGroupName": "absent-group", "thingName": "laser-1" }),
            missing_group_message("absent-group"),
        ),
        (
            "a group ARN naming nothing",
            json!({
                "billingGroupArn": billing_group_arn("absent-group"),
                "thingName": "laser-1",
            }),
            missing_group_message("absent-group"),
        ),
        (
            "a group name at the modelled ceiling",
            json!({
                "billingGroupName": "g".repeat(MAX_NAME_LEN),
                "thingName": "laser-1",
            }),
            missing_group_message(&"g".repeat(MAX_NAME_LEN)),
        ),
        (
            "a thing name nothing created",
            json!({ "billingGroupName": "metered-fleet", "thingName": "absent-thing" }),
            missing_thing_message("absent-thing"),
        ),
        (
            "a thing ARN naming nothing",
            json!({
                "billingGroupName": "metered-fleet",
                "thingArn": thing_arn("absent-thing"),
            }),
            missing_thing_message("absent-thing"),
        ),
        (
            "both ends naming nothing",
            json!({ "billingGroupName": "absent-group", "thingName": "absent-thing" }),
            missing_group_message("absent-group"),
        ),
    ];
    for (label, body, message) in misses {
        let refused = emulator.remove(&body).await;
        assert_eq!(
            refused.status, 404,
            "case {label:?}: expected a 404 refusal, got {refused:?}"
        );
        assert_eq!(
            refused.error_code().as_deref(),
            Some(NOT_FOUND),
            "case {label:?}: expected {NOT_FOUND}, got {refused:?}"
        );
        assert_eq!(
            refused.message(),
            Some(message.clone()),
            "case {label:?}: expected {message:?}, got {refused:?}"
        );
    }

    // The rows span the ways a removal can name no end: neither member, only one of the two,
    // an ARN of another resource type, and a string that is not an ARN at all.
    let unaddressed: Vec<(&str, Value, &str)> = vec![
        ("naming neither end", json!({}), UNADDRESSED_GROUP),
        (
            "naming only the thing",
            json!({ "thingName": "laser-1" }),
            UNADDRESSED_GROUP,
        ),
        (
            "naming only the group",
            json!({ "billingGroupName": "metered-fleet" }),
            UNADDRESSED_THING,
        ),
        (
            "a group ARN of another resource type",
            json!({
                "billingGroupArn": format!(
                    "arn:aws:iot:{REGION}:{ACCOUNT_ID}:thinggroup/metered-fleet",
                ),
                "thingName": "laser-1",
            }),
            UNADDRESSED_GROUP,
        ),
        (
            "a thing ARN that is not an ARN at all",
            json!({ "billingGroupName": "metered-fleet", "thingArn": "laser-1" }),
            UNADDRESSED_THING,
        ),
    ];
    for (label, body, message) in unaddressed {
        let refused = emulator.remove(&body).await;
        assert_eq!(
            refused.status, 400,
            "case {label:?}: expected a 400 refusal, got {refused:?}"
        );
        assert_eq!(
            refused.error_code().as_deref(),
            Some(INVALID_REQUEST),
            "case {label:?}: expected {INVALID_REQUEST}, got {refused:?}"
        );
        assert_eq!(
            refused.message().as_deref(),
            Some(message),
            "case {label:?}: expected {message:?}, got {refused:?}"
        );
    }

    // Nothing above was recorded: the membership that existed is still the group's.
    assert_eq!(
        emulator.list_things("metered-fleet").await.things(),
        vec!["laser-1".to_string()],
        "expected the refused removals to have changed no membership"
    );
}
