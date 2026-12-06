// SPDX-License-Identifier: CC0-1.0

//! The generic tagging surface of this service, end to end over HTTP.
//!
//! The RULE pinned here: a resource's tags are state. `TagResource` MERGES the pairs it
//! carries into what the resource already has (a repeated key is re-valued, an untouched
//! one kept), `UntagResource` removes exactly the keys it names and nothing else, and
//! `ListTagsForResource` reports back the tags those two and the create left — an empty
//! list for a resource carrying none. A tagging call keyed by a resource of this service
//! that does not exist is refused with the modelled client error carrying the `NotFound`
//! code, and one that would take a resource past the modelled maximum number of tags with
//! the modelled resource-limit error. The tags a CREATE carries are the same state and the
//! same write: they count against that one per-resource maximum, and the refusal of a write
//! past it carries one sentence whichever route asked for it.
//!
//! The tables span what the rule generalises over: how many pairs one call carries (one,
//! several, the modelled maximum, one past it), the form of a key and a value (short,
//! non-ASCII, at the modelled length bounds), which resource is tagged (an `AppInstance`,
//! an `AppInstanceUser`, each tagged at CREATE time and afterwards), how many keys an
//! untag names (one, several, one the resource never carried), and the order the calls
//! arrive in.
//!
//! A `Tags` list that names the same key more than once is admitted input — `TagList` is a
//! plain list with no `@uniqueItems` (`smithy_query(query="shape",shape="TagList")`) — and the
//! write is a MERGE in REQUEST order, so the value such a key resolves to is the one the
//! request carries LAST for it, on every route of this service that writes tags. That is
//! pinned by `a_repeated_tag_key_resolves_to_the_value_the_request_carries_last` over all four
//! of them, and its other half — a create's token stands for the tags its request PERSISTS, so
//! another order of the same pairs replays while an order that persists other tags does not —
//! by `reordering_a_tag_list_replays_only_when_it_persists_the_same_tags`.
//!
//! One more thing the three routes share is pinned here: the verdict that a call may address
//! an ARN and the shared-directory access that verdict admits are ONE critical section over
//! this service's store and the family's shared directory, so a delete cannot land between
//! them — pinned by `a_tagging_call_holds_this_services_store_across_its_shared_directory_access`
//! and `a_tag_write_cannot_outlive_the_delete_of_the_resource_it_names`.
//!
//! And so is the question those three answer first: WHOSE store resolves the `ResourceARN`.
//! That is settled by the resource TYPE the ARN's resource path names and never by the id it
//! carries, so every spelling of one of this service's own types — an empty id and no id
//! segment among them — is resolved here and refused when this store holds no resource under
//! it (`a_tagging_arn_is_resolved_by_its_resource_type_whatever_id_it_carries`).

use std::collections::BTreeMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_common::chime_tags::ChimeTagDirectory;
use service_com_amazonaws_chimesdkidentity_chimeidentityservice::state::service_state;

use crate::app_instance_lifecycle::{uri_encode, Emulator};

/// `POST /tags?operation=tag-resource` with the pairs this call applies.
async fn tag(emulator: &Emulator, arn: &str, pairs: &[(String, String)]) -> (u16, Value) {
    let tags: Vec<Value> = pairs
        .iter()
        .map(|(key, value)| json!({ "Key": key, "Value": value }))
        .collect();
    emulator
        .call(
            "POST",
            "/tags?operation=tag-resource",
            Some(json!({ "ResourceARN": arn, "Tags": tags })),
        )
        .await
}

/// `POST /tags?operation=untag-resource` with the keys this call removes.
async fn untag(emulator: &Emulator, arn: &str, tag_keys: &[String]) -> (u16, Value) {
    emulator
        .call(
            "POST",
            "/tags?operation=untag-resource",
            Some(json!({ "ResourceARN": arn, "TagKeys": tag_keys })),
        )
        .await
}

/// `GET /tags?arn=…`, as the map a client reads the answer as.
async fn list(emulator: &Emulator, arn: &str) -> (u16, BTreeMap<String, String>) {
    let (status, body) = emulator
        .call("GET", &format!("/tags?arn={}", uri_encode(arn)), None)
        .await;
    let tags = body["Tags"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|tag| {
                    Some((
                        tag["Key"].as_str()?.to_string(),
                        tag["Value"].as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    (status, tags)
}

/// Owned pairs, so a row can carry a value it builds (a key at the modelled length
/// bound) beside the literals.
fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

fn keys(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_string()).collect()
}

fn as_map(pairs: &[(String, String)]) -> BTreeMap<String, String> {
    pairs.iter().cloned().collect()
}

/// One row of the round-trip table: the pairs each successive tagging call applies, the
/// keys untagged afterwards, and the tags the resource is left with.
struct TagCase {
    case: &'static str,
    calls: Vec<Vec<(String, String)>>,
    removed: Vec<String>,
    left: Vec<(String, String)>,
}

/// RULE: tagging merges, untagging removes only the keys it names, and the listing
/// reports exactly the tags the writes left.
#[tokio::test]
async fn tags_round_trip_through_the_shared_tagging_routes() {
    let emulator = Emulator::new();

    // The pairs below stay inside the model's own bounds: `TagKey` is len 1..128 and
    // `TagValue` len 1..256 (`smithy_query(query="shape",shape="Tag")`).
    let long_key = "k".repeat(128);
    let long_value = "v".repeat(256);
    let at_bounds = owned(&[
        (long_key.as_str(), long_value.as_str()),
        ("équipe", "ノート"),
    ]);

    let rows: Vec<TagCase> = vec![
        TagCase {
            case: "one pair, kept",
            calls: vec![owned(&[("env", "dev")])],
            removed: Vec::new(),
            left: owned(&[("env", "dev")]),
        },
        TagCase {
            case: "several pairs in one call, one of them removed again",
            calls: vec![owned(&[("env", "dev"), ("team", "core"), ("tier", "gold")])],
            removed: keys(&["team"]),
            left: owned(&[("env", "dev"), ("tier", "gold")]),
        },
        TagCase {
            case: "two calls merging, the repeated key re-valued",
            calls: vec![
                owned(&[("env", "dev"), ("team", "core")]),
                owned(&[("env", "prod"), ("tier", "gold")]),
            ],
            removed: Vec::new(),
            left: owned(&[("env", "prod"), ("team", "core"), ("tier", "gold")]),
        },
        TagCase {
            case: "a key the resource never carried is removed as a no-op",
            calls: vec![owned(&[("env", "dev")])],
            removed: keys(&["absent", "neither"]),
            left: owned(&[("env", "dev")]),
        },
        TagCase {
            case: "every key removed, leaving no tags at all",
            calls: vec![owned(&[("env", "dev"), ("team", "core")])],
            removed: keys(&["env", "team"]),
            left: Vec::new(),
        },
        TagCase {
            case: "keys and values at the modelled length bounds, and non-ASCII text",
            calls: vec![at_bounds.clone()],
            removed: Vec::new(),
            left: at_bounds,
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let TagCase {
            case,
            calls,
            removed,
            left,
        } = row;
        // Both resource kinds this service mints, so the rule is pinned over the resource
        // as well as over the tags.
        let instance = emulator
            .app_instance("tagging", &format!("tok-tag-{index}"))
            .await;
        let user = emulator
            .user(&instance, &format!("u{index}"), &format!("tok-tag-{index}-u"))
            .await;

        for arn in [instance.as_str(), user.as_str()] {
            let (status, tags) = list(&emulator, arn).await;
            assert_eq!(
                (status, tags.len()),
                (200, 0),
                "case {case:?} ({arn}): an untagged resource reports no tags, got {tags:?}"
            );

            for pairs in &calls {
                let (status, body) = tag(&emulator, arn, pairs).await;
                assert_eq!(
                    status, 204,
                    "case {case:?} ({arn}): expected TagResource to answer 204, got \
                     {status} {body:?}"
                );
            }
            if !removed.is_empty() {
                let (status, body) = untag(&emulator, arn, &removed).await;
                assert_eq!(
                    status, 204,
                    "case {case:?} ({arn}): expected UntagResource to answer 204, got \
                     {status} {body:?}"
                );
            }

            let (status, tags) = list(&emulator, arn).await;
            assert_eq!(
                (status, &tags),
                (200, &as_map(&left)),
                "case {case:?} ({arn}): expected exactly the tags the writes left"
            );

            // A read does not change what the next reader sees.
            let (status, again) = list(&emulator, arn).await;
            assert_eq!(
                (status, &again),
                (200, &tags),
                "case {case:?} ({arn}): a second listing differed from the first"
            );
        }
    }
}

/// One row of the create-time table: the tags the create carries, what the later calls do
/// to them, and the tags the resource is left with.
struct CreateTagCase {
    case: &'static str,
    created_with: Vec<(String, String)>,
    then_tagged: Vec<(String, String)>,
    untagged: Vec<String>,
    left: Vec<(String, String)>,
}

/// RULE: tags given at CREATE time are the same state the tagging routes read and write,
/// so a created resource lists them, the tagging routes change them, and deleting the
/// resource takes them with it.
#[tokio::test]
async fn tags_supplied_at_create_time_are_listed_and_can_be_changed() {
    let emulator = Emulator::new();

    // Rows differ in how many tags the create carries and which of them the later calls
    // touch.
    let rows: Vec<CreateTagCase> = vec![
        CreateTagCase {
            case: "one create-time tag, left alone",
            created_with: owned(&[("env", "dev")]),
            then_tagged: Vec::new(),
            untagged: Vec::new(),
            left: owned(&[("env", "dev")]),
        },
        CreateTagCase {
            case: "three create-time tags, one re-valued and one dropped",
            created_with: owned(&[("env", "dev"), ("team", "core"), ("tier", "gold")]),
            then_tagged: owned(&[("env", "prod")]),
            untagged: keys(&["tier"]),
            left: owned(&[("env", "prod"), ("team", "core")]),
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let CreateTagCase {
            case,
            created_with,
            then_tagged,
            untagged,
            left,
        } = row;
        let tags: Vec<Value> = created_with
            .iter()
            .map(|(key, value)| json!({ "Key": key, "Value": value }))
            .collect();
        let (status, body) = emulator
            .call(
                "POST",
                "/app-instances",
                Some(json!({
                    "Name": "create-tagged",
                    "ClientRequestToken": format!("tok-create-tag-{index}"),
                    "Tags": tags,
                })),
            )
            .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected CreateAppInstance to answer 201, got {status} {body:?}"
        );
        let arn = body["AppInstanceArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: CreateAppInstance returned no ARN: {body:?}"))
            .to_string();

        let (status, listed) = list(&emulator, &arn).await;
        assert_eq!(
            (status, &listed),
            (200, &as_map(&created_with)),
            "case {case:?}: expected the create-time tags to be listed"
        );

        if !then_tagged.is_empty() {
            tag(&emulator, &arn, &then_tagged).await;
        }
        if !untagged.is_empty() {
            untag(&emulator, &arn, &untagged).await;
        }

        let (status, listed) = list(&emulator, &arn).await;
        assert_eq!(
            (status, &listed),
            (200, &as_map(&left)),
            "case {case:?}: expected the create-time tags as the later calls left them"
        );

        // The resource's tags go with the resource: once the instance is deleted, the ARN
        // is one this caller may no longer address and the listing refuses it with the
        // modelled permanent refusal.
        let (status, _) = emulator
            .call(
                "DELETE",
                &format!("/app-instances/{}", uri_encode(&arn)),
                None,
            )
            .await;
        assert_eq!(status, 204, "case {case:?}: expected the delete to answer 204");
        let (status, body) = emulator
            .call("GET", &format!("/tags?arn={}", uri_encode(&arn)), None)
            .await;
        assert_eq!(
            (status, body["Code"].as_str()),
            (403, Some("Forbidden")),
            "case {case:?}: expected a deleted resource's tags to be refused, got {body:?}"
        );
    }
}

/// RULE: a tagging call that names a resource of this service that does not exist is
/// refused with the `NotFound` code and writes nothing, and a call past the modelled
/// maximum number of tags per resource is refused with the modelled resource-limit error,
/// leaving the resource's tags as they were.
#[tokio::test]
async fn a_tagging_call_this_service_cannot_serve_is_refused_and_writes_nothing() {
    let emulator = Emulator::new();
    let instance = emulator.app_instance("tag-refusals", "tok-tag-refuse").await;
    let user = emulator.user(&instance, "tagged", "tok-tag-refuse-u").await;

    // Rows: each kind of ARN of THIS service that names nothing — an app instance, a
    // user, and a bot (a resource type this service mints but holds no record of) — plus
    // an ARN outside this family's ARN namespace altogether, which names no resource this
    // service serves tagging for.
    let absent: Vec<(&str, String)> = vec![
        ("an app instance that never existed", format!("{instance}x")),
        ("a user that never existed", format!("{user}x")),
        ("a bot of a live app instance", format!("{instance}/bot/b1")),
        (
            "another vendor's resource ARN",
            "arn:aws:sqs:us-east-1:000000000000:queue/q1".to_string(),
        ),
    ];

    for (case, arn) in absent {
        let refusals = [
            ("TagResource", tag(&emulator, &arn, &owned(&[("k", "v")])).await),
            ("UntagResource", untag(&emulator, &arn, &keys(&["k"])).await),
            (
                "ListTagsForResource",
                emulator
                    .call("GET", &format!("/tags?arn={}", uri_encode(&arn)), None)
                    .await,
            ),
        ];
        for (operation, (status, payload)) in refusals {
            assert_eq!(
                (status, payload["Code"].as_str()),
                (400, Some("NotFound")),
                "case {case:?} ({operation}): expected 400 NotFound for {arn}, got \
                 {status} {payload:?}"
            );
        }
    }

    // The tag count is bounded by the model's own `TagList` maximum (50): a call that
    // would take the resource past it is refused and writes nothing.
    let at_maximum: Vec<(String, String)> = (0..50)
        .map(|index| (format!("k{index:02}"), "v".to_string()))
        .collect();
    let (status, body) = tag(&emulator, &instance, &at_maximum).await;
    assert_eq!(
        status, 204,
        "case the modelled maximum of tags: expected it accepted, got {status} {body:?}"
    );

    let (status, body) = tag(&emulator, &instance, &owned(&[("one-too-many", "v")])).await;
    assert_eq!(
        (status, body["Code"].as_str()),
        (400, Some("ResourceLimitExceeded")),
        "case one tag past the maximum: expected the modelled resource-limit refusal, got \
         {status} {body:?}"
    );
    let (status, listed) = list(&emulator, &instance).await;
    assert_eq!(
        (status, listed.len()),
        (200, at_maximum.len()),
        "case one tag past the maximum: expected the refused call to write nothing"
    );

    // Re-valuing a key the resource already carries adds none, so it is accepted even at
    // the maximum.
    let (status, body) = tag(&emulator, &instance, &owned(&[("k00", "re-valued")])).await;
    assert_eq!(
        status, 204,
        "case re-valuing a key at the maximum: expected it accepted, got {status} {body:?}"
    );
    let (status, listed) = list(&emulator, &instance).await;
    assert_eq!(
        (status, listed.get("k00").map(String::as_str)),
        (200, Some("re-valued")),
        "case re-valuing a key at the maximum: expected the new value, got {listed:?}"
    );
}

/// Which create carries the `Tags` of a row below, and the collection it posts to.
///
/// The three creates of this service that take a `TagList`
/// (`smithy_query(query="digest")`: `CreateAppInstance`, `CreateAppInstanceUser` and
/// `CreateAppInstanceBot` each carry a `Tags` member).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaggedCreate {
    Instance,
    User,
    Bot,
}

/// RULE: the tags a create carries are a write against the same per-resource tag maximum the
/// tagging routes answer to — a create reports created only for pairs the store took, and the
/// refusal of a write past that maximum is one answer, in one wording, whichever route asked
/// for it.
///
/// The rows are the three creates that carry a `TagList`, each sending the largest set the
/// model allows one request (`Tags` is `TagList, len 1..50`), which is also the per-resource
/// maximum: the create leaves the resource exactly at it, so the next write over the same
/// resource is the one the maximum turns away.
#[tokio::test]
async fn create_time_tags_answer_to_the_per_resource_maximum_the_tagging_routes_do() {
    let emulator = Emulator::new();
    let parent = emulator.app_instance("create-bound", "tok-bound").await;

    // `TagList` is len 1..50 (`smithy_query(query="operation",operation="CreateAppInstance")`),
    // so this is one request carrying the per-resource maximum.
    let whole_tag_list: Vec<(String, String)> = (0..50)
        .map(|index| (format!("c{index:02}"), "created".to_string()))
        .collect();

    for (index, kind) in [
        TaggedCreate::Instance,
        TaggedCreate::User,
        TaggedCreate::Bot,
    ]
    .into_iter()
    .enumerate()
    {
        let case = format!("{kind:?} created with the whole TagList");
        let tags: Vec<Value> = whole_tag_list
            .iter()
            .map(|(key, value)| json!({ "Key": key, "Value": value }))
            .collect();
        let token = format!("tok-create-bound-{index}");
        let (path, request, arn_member) = match kind {
            TaggedCreate::Instance => (
                "/app-instances",
                json!({
                    "Name": "bounded",
                    "ClientRequestToken": token,
                    "Tags": tags,
                }),
                "AppInstanceArn",
            ),
            TaggedCreate::User => (
                "/app-instance-users",
                json!({
                    "AppInstanceArn": parent,
                    "AppInstanceUserId": format!("bounded-{index}"),
                    "Name": "bounded",
                    "ClientRequestToken": token,
                    "Tags": tags,
                }),
                "AppInstanceUserArn",
            ),
            // `Configuration` is `@required` on a bot and its `LexBotAliasArn` is
            // pattern-bound (`smithy_query(query="shape",shape="LexConfiguration")`).
            TaggedCreate::Bot => (
                "/app-instance-bots",
                json!({
                    "AppInstanceArn": parent,
                    "Name": "bounded",
                    "ClientRequestToken": token,
                    "Tags": tags,
                    "Configuration": {
                        "Lex": {
                            "LexBotAliasArn":
                                "arn:aws:lex:us-west-2:123456789012:bot-alias/BOTIDAAAAA/ALIASAAAAA",
                            "LocaleId": "en_US",
                            "InvokedBy": {
                                "StandardMessages": "ALL",
                                "TargetedMessages": "ALL",
                            },
                        }
                    },
                }),
                "AppInstanceBotArn",
            ),
        };

        let (status, body) = emulator.call("POST", path, Some(request)).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected the create to answer 201, got {status} {body:?}"
        );
        let arn = body[arn_member]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: no {arn_member} in {body:?}"))
            .to_string();

        // Every pair the create carried is state the tagging routes read.
        let (status, listed) = list(&emulator, &arn).await;
        assert_eq!(
            (status, &listed),
            (200, &as_map(&whole_tag_list)),
            "case {case:?}: expected the create-time tags to be the resource's tags"
        );

        // The resource is at the maximum, so one more KEY is the write the maximum turns
        // away: the modelled resource-limit refusal, wording the count the merge would have
        // reached, and nothing written.
        let refusal = format!(
            "51 tags were requested for {arn}, which is more than the maximum of 50 tags per \
             resource"
        );
        let (status, body) = tag(&emulator, &arn, &owned(&[("one-too-many", "v")])).await;
        assert_eq!(
            (status, body["Code"].as_str(), body["Message"].as_str()),
            (
                400,
                Some("ResourceLimitExceeded"),
                Some(refusal.as_str()),
            ),
            "case {case:?}: expected the modelled resource-limit refusal for one key past the \
             maximum, got {status} {body:?}"
        );
        let (status, listed) = list(&emulator, &arn).await;
        assert_eq!(
            (status, &listed),
            (200, &as_map(&whole_tag_list)),
            "case {case:?}: expected the refused write to leave the create-time tags alone"
        );

        // A key the resource already carries is RE-VALUED rather than added, so the merge
        // stays at the maximum and the write is taken.
        let (status, body) = tag(&emulator, &arn, &owned(&[("c00", "re-valued")])).await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected re-valuing a create-time key at the maximum to be \
             accepted, got {status} {body:?}"
        );
        let (status, listed) = list(&emulator, &arn).await;
        assert_eq!(
            (status, listed.get("c00").map(String::as_str), listed.len()),
            (200, Some("re-valued"), whole_tag_list.len()),
            "case {case:?}: expected the re-valued key and no growth, got {listed:?}"
        );
    }
}

/// How long the observer below keeps looking at this service's own store while the family's
/// shared tag directory is held.
///
/// A bound on LOOKING, not a measurement: nothing here asserts on elapsed time, and an
/// observer that cannot even take the store — because the tagging call under test holds it
/// across the directory access it is waiting for — is the rule holding rather than a slow
/// host. The looking starts only once the call under test has reported itself in flight, so
/// what the window has to cover is one dispatch of one buffered request and nothing else.
const OBSERVER_WINDOW: Duration = Duration::from_secs(2);

/// How long that observer waits between two looks, so a store that stays free is seen
/// without spinning on the lock.
const OBSERVER_POLL: Duration = Duration::from_millis(5);

/// How long this suite waits for the observer's report: generously longer than
/// [`OBSERVER_WINDOW`], which is when an observer that CAN take the store reports at the
/// latest, so only an observer blocked on a store the tagging call holds reaches this
/// deadline.
const REPORT_DEADLINE: Duration = Duration::from_secs(6);

/// How long this suite waits for the call under test to report itself in flight. Generous:
/// it covers nothing but a task of this runtime starting to run.
const IN_FLIGHT_DEADLINE: Duration = Duration::from_secs(30);

/// Take and release this service's own store, from a thread of its own, until a look cannot
/// start at all or [`OBSERVER_WINDOW`] passes — reporting only in the second case.
///
/// Taking that store is what every delete of one of this service's resources starts with, so
/// an observer that keeps getting it is a window a delete fits through. A thread and a
/// channel rather than a plain call, because the look may never be able to start: that it
/// cannot is itself the rule holding, and it must leave this suite free to carry on instead
/// of blocking behind the call it is observing.
fn watch_for_a_free_store(engine: &Arc<engine::InMemoryEngine>) -> mpsc::Receiver<()> {
    let store = service_state(&**engine).expect("this service's store resolves on this engine");
    let (report, reports) = mpsc::channel();
    thread::spawn(move || {
        let until = Instant::now() + OBSERVER_WINDOW;
        loop {
            drop(store.lock());
            if Instant::now() >= until {
                let _ = report.send(());
                return;
            }
            thread::sleep(OBSERVER_POLL);
        }
    });
    reports
}

/// Which of the three generic tagging routes a row below drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaggingRoute {
    Tag,
    Untag,
    List,
}

/// RULE: the verdict that a tagging call may address the ARN it named and the shared-directory
/// access that verdict admits are ONE critical section — this service's own store and the
/// family's shared tag directory are taken in that order and BOTH held across the pair — so a
/// delete of the resource cannot land between the two.
///
/// The rows are the three routes that take that verdict: each is driven while the shared
/// directory is held by another party, and each must then be holding this service's store,
/// which is the store a concurrent delete needs before it can remove anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tagging_call_holds_this_services_store_across_its_shared_directory_access() {
    for (index, route) in [TaggingRoute::Tag, TaggingRoute::Untag, TaggingRoute::List]
        .into_iter()
        .enumerate()
    {
        let case = format!("{route:?} on an AppInstanceUser");
        let emulator = Arc::new(Emulator::new());
        let instance = emulator
            .app_instance("atomic-tagging", &format!("tok-atomic-{index}"))
            .await;
        let arn = emulator
            .user(&instance, "alice", &format!("tok-atomic-u-{index}"))
            .await;
        // So every route has a tag to read or to remove, not only one to write.
        let (status, body) = tag(&emulator, &arn, &owned(&[("env", "dev")])).await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected the first tag write to answer 204, got {status} {body:?}"
        );

        let directory = emulator.engine().state::<ChimeTagDirectory>();
        let serving = {
            // The shared directory, held the way the member serving another of the family's
            // tagging calls holds it. The guard lives in a block of its own, which holds no
            // `await`: the call under test runs on a task and the observation is a blocking
            // receive, so nothing here needs the runtime while a lock of the emulator's
            // state is held.
            let _shared = directory.lock();

            let (in_flight, reported) = mpsc::channel();
            let serving = tokio::spawn({
                let worker = Arc::clone(&emulator);
                let arn = arn.clone();
                async move {
                    // In flight: from here the call is inside the router, so a store that is
                    // still free says something about the rule rather than about task
                    // start-up.
                    let _ = in_flight.send(());
                    match route {
                        TaggingRoute::Tag => tag(&worker, &arn, &owned(&[("team", "core")])).await,
                        TaggingRoute::Untag => untag(&worker, &arn, &keys(&["env"])).await,
                        TaggingRoute::List => list_raw(&worker, &arn).await,
                    }
                }
            });
            reported
                .recv_timeout(IN_FLIGHT_DEADLINE)
                .unwrap_or_else(|error| {
                    panic!("case {case:?}: the tagging call never started: {error:?}")
                });

            match watch_for_a_free_store(emulator.engine()).recv_timeout(REPORT_DEADLINE) {
                // The call holds this service's store while it waits for the shared
                // directory, so the look could not even start: the verdict and the access it
                // admits are one critical section and no delete fits between them.
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    panic!("case {case:?}: the observer ended without reporting")
                }
                Ok(()) => panic!(
                    "case {case:?}: this service's store stayed free for the whole window \
                     while a tagging call that had already decided {arn} names a live \
                     resource was waiting for the shared tag directory, so a delete could \
                     run between that verdict and the directory access it authorises"
                ),
            }
            serving
        };

        let (status, body) = serving.await.expect("the tagging call answered");
        let expected = if route == TaggingRoute::List { 200 } else { 204 };
        assert_eq!(
            status, expected,
            "case {case:?}: expected the tagging call to answer {expected} once the shared \
             directory was free, got {status} {body:?}"
        );
    }
}

/// `GET /tags?arn=…` with the raw body, for a row that asserts on the status rather than on
/// the tags.
async fn list_raw(emulator: &Emulator, arn: &str) -> (u16, Value) {
    emulator
        .call("GET", &format!("/tags?arn={}", uri_encode(arn)), None)
        .await
}

/// One row of the ARN-form table: the ARN a tagging call names, and whether THIS service's
/// store is the one that resolves it.
struct ArnFormCase {
    case: &'static str,
    arn: String,
    /// `true` when the resource path names a type this service mints, so the store holding
    /// no resource under that ARN is what the call is refused for; `false` when the path
    /// names another member's type, which this service cannot check and so takes at its
    /// word, or names a resource this store does hold.
    resolved_here: bool,
}

/// RULE: WHOSE store resolves a tagging call's `ResourceARN` is settled by the resource TYPE
/// its resource path names, never by the id that path carries — so every spelling of one of
/// this service's own types is resolved HERE, and one this store holds no resource under is
/// refused with the `NotFound` code and writes nothing, while an ARN of a resource type this
/// service does not mint stays another member's and is served.
///
/// The table spans what the rule generalises over: the id (one nothing was minted under, an
/// empty one, none at all), the id SEPARATOR the ARN form allows (`/` and `:`), the DEPTH of
/// the path (the app instance, each of its two identity children), whether the app instance
/// in the path is live, and whose type the path names (this service's three, a sibling
/// member's child type, another family member's type). Every row is a value the model's own
/// `ChimeArn` admits: its pattern (`smithy_query(query="shape",shape="ChimeArn")`,
/// `^arn:[a-z0-9-\.]{1,63}:…:[^/].{0,1023}$`) only forbids a resource field that STARTS with
/// `/`, so an id-less resource path reaches the handler rather than failing validation.
#[tokio::test]
async fn a_tagging_arn_is_resolved_by_its_resource_type_whatever_id_it_carries() {
    let emulator = Emulator::new();
    let instance = emulator.app_instance("arn-id-forms", "tok-arn-forms").await;
    let user = emulator.user(&instance, "alice", "tok-arn-forms-u").await;
    let held_bot = crate::app_instance_bots::bot(&emulator, &instance, "tok-arn-forms-b", "greeter")
        .await;

    // The app-instance ARN space this emulator mints in, which every hand-written row below
    // is spelled in: the live instance's own ARN without its id segment.
    let (space, _minted_id) = instance
        .rsplit_once('/')
        .expect("an app instance ARN carries its id under the app-instance type");
    // And the family's ARN prefix up to the resource field, so a row can name ANOTHER family
    // member's resource type in the same account and Region.
    let family = space
        .strip_suffix("app-instance")
        .expect("the app-instance resource type ends the space prefix");

    let rows = vec![
        // The app instance itself, in every spelling of its own type.
        ArnFormCase {
            case: "the app-instance type with an empty id",
            arn: format!("{space}/"),
            resolved_here: true,
        },
        ArnFormCase {
            case: "the app-instance type with no id segment at all",
            arn: space.to_string(),
            resolved_here: true,
        },
        ArnFormCase {
            case: "the app-instance type with an empty colon-separated id",
            arn: format!("{space}:"),
            resolved_here: true,
        },
        ArnFormCase {
            case: "the app-instance type with a colon-separated id nothing was minted under",
            arn: format!("{space}:no-such-instance"),
            resolved_here: true,
        },
        ArnFormCase {
            case: "an app instance nothing was minted under",
            arn: format!("{instance}x"),
            resolved_here: true,
        },
        // Its two identity children, with an empty id and with no id segment.
        ArnFormCase {
            case: "a user of a live app instance with an empty id",
            arn: format!("{instance}/user/"),
            resolved_here: true,
        },
        ArnFormCase {
            case: "a bot of a live app instance with an empty id",
            arn: format!("{instance}/bot/"),
            resolved_here: true,
        },
        ArnFormCase {
            case: "the user segment of a live app instance with no id segment",
            arn: format!("{instance}/user"),
            resolved_here: true,
        },
        ArnFormCase {
            case: "the bot segment of a live app instance with no id segment",
            arn: format!("{instance}/bot"),
            resolved_here: true,
        },
        ArnFormCase {
            case: "a user of a live app instance nothing was minted under",
            arn: format!("{instance}/user/absent"),
            resolved_here: true,
        },
        ArnFormCase {
            case: "a user with an empty id under an app instance that never existed",
            arn: format!("{instance}x/user/"),
            resolved_here: true,
        },
        // The live resource of each of the three kinds, which the same store resolves the
        // other way.
        ArnFormCase {
            case: "a live app instance",
            arn: instance.clone(),
            resolved_here: false,
        },
        ArnFormCase {
            case: "a live AppInstanceUser",
            arn: user.clone(),
            resolved_here: false,
        },
        ArnFormCase {
            case: "a live AppInstanceBot",
            arn: held_bot.clone(),
            resolved_here: false,
        },
        // A resource type this service does not mint stays another member's, whatever id it
        // carries: this service cannot read a sibling's store, so it takes the ARN at its
        // word and the owning member refuses it at its own endpoint.
        ArnFormCase {
            case: "a sibling member's channel under a live app instance",
            arn: format!("{instance}/channel/c1"),
            resolved_here: false,
        },
        ArnFormCase {
            case: "a sibling member's channel with an empty id",
            arn: format!("{instance}/channel/"),
            resolved_here: false,
        },
        ArnFormCase {
            case: "another family member's resource type",
            arn: format!("{family}meeting/m1"),
            resolved_here: false,
        },
    ];

    let directory = emulator.engine().state::<ChimeTagDirectory>();

    for ArnFormCase {
        case,
        arn,
        resolved_here,
    } in &rows
    {
        let answers = [
            ("TagResource", tag(&emulator, arn, &owned(&[("env", "dev")])).await),
            ("UntagResource", untag(&emulator, arn, &keys(&["env"])).await),
            ("ListTagsForResource", list_raw(&emulator, arn).await),
        ];

        if *resolved_here {
            for (operation, (status, payload)) in &answers {
                assert_eq!(
                    (
                        *status,
                        payload["Code"].as_str(),
                        payload["Message"].as_str()
                    ),
                    (
                        400,
                        Some("NotFound"),
                        Some(format!("resource {arn} does not exist").as_str())
                    ),
                    "case {case:?} ({operation}): expected the absent-resource refusal for \
                     {arn}, got {status} {payload:?}"
                );
            }
            let held = directory.lock().tags_of(arn);
            assert!(
                held.is_empty(),
                "case {case:?}: expected the refused write to store nothing under {arn}, got \
                 {held:?}"
            );
        } else {
            let (tag_status, tag_body) = &answers[0].1;
            assert_eq!(
                *tag_status, 204,
                "case {case:?}: expected the tag write to be served for {arn}, got \
                 {tag_status} {tag_body:?}"
            );
            // The untag names the one key that write applied, so the resource is left
            // carrying none and the listing reports that empty set rather than a refusal.
            let (untag_status, untag_body) = &answers[1].1;
            assert_eq!(
                *untag_status, 204,
                "case {case:?}: expected the untag to be served for {arn}, got \
                 {untag_status} {untag_body:?}"
            );
            let (status, listed) = list(&emulator, arn).await;
            assert_eq!(
                (status, &listed),
                (200, &BTreeMap::new()),
                "case {case:?}: expected the listing to report the untagged resource for \
                 {arn}, got {status} {listed:?}"
            );
        }
    }

    // And nothing any refused row asked for reached the family's shared directory: only the
    // rows this service served were ever written there, and each of those was untagged
    // again, which drops its entry.
    let tagged = directory.lock().tagged_resources();
    assert_eq!(
        tagged, 0,
        "expected no resource left carrying tags once every served row was untagged, got \
         {tagged}"
    );
}

/// One row of the interleaving table: the pairs the in-flight `TagResource` carries, and
/// whether the delete racing it removes the user itself or the `AppInstance` it hangs off.
struct InterleavedCase {
    case: &'static str,
    pairs: Vec<(String, String)>,
    cascade: bool,
}

/// RULE: a tag write and the delete of the resource it names cannot both take effect — once
/// both have answered, the family's shared directory holds no tags under an ARN this service
/// holds no resource for, whichever of the two ran first.
///
/// A user ARN is fully determined by the id the caller chose, so a stale entry would be
/// reported as the tags of the NEXT user created under that id: the rows that delete the user
/// itself re-create it and read the tagging route back, and the row whose delete cascades from
/// the parent `AppInstance` reads the refusal the cascade earns.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tag_write_cannot_outlive_the_delete_of_the_resource_it_names() {
    let rows = vec![
        InterleavedCase {
            case: "one pair, the user deleted underneath it",
            pairs: owned(&[("k", "v")]),
            cascade: false,
        },
        InterleavedCase {
            case: "three pairs, the user deleted underneath it",
            pairs: owned(&[("env", "dev"), ("team", "core"), ("tier", "gold")]),
            cascade: false,
        },
        InterleavedCase {
            case: "one pair, the parent AppInstance deleted underneath it",
            pairs: owned(&[("env", "prod")]),
            cascade: true,
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let InterleavedCase {
            case,
            pairs,
            cascade,
        } = row;
        let emulator = Arc::new(Emulator::new());
        let instance = emulator
            .app_instance("raced-tagging", &format!("tok-raced-{index}"))
            .await;
        let user = emulator
            .user(&instance, "alice", &format!("tok-raced-u-{index}"))
            .await;
        let delete_path = if cascade {
            format!("/app-instances/{}", uri_encode(&instance))
        } else {
            format!("/app-instance-users/{}", uri_encode(&user))
        };

        let directory = emulator.engine().state::<ChimeTagDirectory>();
        let (tagging, deleting) = {
            // Both calls are started while the shared directory is held, so each of them is
            // in flight before either can touch it: the pair is interleaved as far as the
            // locks allow, which is what the two critical sections have to serialise. No
            // `await` runs while the guard is held.
            let _shared = directory.lock();
            let tagging = tokio::spawn({
                let worker = Arc::clone(&emulator);
                let arn = user.clone();
                let pairs = pairs.clone();
                async move { tag(&worker, &arn, &pairs).await }
            });
            let deleting = tokio::spawn({
                let worker = Arc::clone(&emulator);
                async move { worker.call("DELETE", &delete_path, None).await }
            });
            (tagging, deleting)
        };

        let (tag_status, tag_body) = tagging.await.expect("the tag write answered");
        let (delete_status, delete_body) = deleting.await.expect("the delete answered");
        assert_eq!(
            delete_status, 204,
            "case {case:?}: expected the delete to answer 204, got {delete_status} \
             {delete_body:?}"
        );
        // Either the write landed on the live resource (204) or it was refused for an ARN
        // that names none: the modelled 400 `NotFound` for a user that is gone, or the
        // modelled 403 for one whose `AppInstance` is.
        assert!(
            [204, 400, 403].contains(&tag_status),
            "case {case:?}: expected the tag write to be served or refused as a tagging call \
             on an absent resource, got {tag_status} {tag_body:?}"
        );

        let left = directory.lock().tags_of(&user);
        assert!(
            left.is_empty(),
            "case {case:?}: expected no tags left under {user}, whose resource the delete \
             removed, got {left:?}"
        );

        if cascade {
            // The parent is gone, so every ARN under it is one this caller may no longer
            // address — tags or no tags.
            let (status, body) = list_raw(&emulator, &user).await;
            assert_eq!(
                (status, body["Code"].as_str()),
                (403, Some("Forbidden")),
                "case {case:?}: expected the cascaded-away user's ARN to be refused, got \
                 {status} {body:?}"
            );
        } else {
            // The same id re-mints the same ARN: the re-created user must carry no tag the
            // raced write left behind.
            let recreated = emulator
                .user(&instance, "alice", &format!("tok-raced-again-{index}"))
                .await;
            assert_eq!(
                recreated, user,
                "case {case:?}: expected the same AppInstanceUserId to re-mint {user}"
            );
            let (status, listed) = list(&emulator, &recreated).await;
            assert_eq!(
                (status, &listed),
                (200, &BTreeMap::new()),
                "case {case:?}: expected the re-created user to carry no tags, got {listed:?}"
            );
        }
    }
}

/// The `Message` AWS words a token already associated with a resource with.
const TOKEN_ALREADY_ASSOCIATED_MESSAGE: &str =
    "The provided ClientRequestToken is already associated with an existing resource.";

/// The `Tags` member of a request, in the order the row carries it — repeats included.
fn tag_list(pairs: &[(String, String)]) -> Value {
    Value::Array(
        pairs
            .iter()
            .map(|(key, value)| json!({ "Key": key, "Value": value }))
            .collect(),
    )
}

/// A well-formed Amazon Lex V2 bot-alias ARN, which `Configuration.Lex.LexBotAliasArn` is
/// constrained to (`smithy_query(query="shape",shape="LexConfiguration")`).
fn lex_configuration() -> Value {
    json!({
        "Lex": {
            "LexBotAliasArn": "arn:aws:lex:us-west-2:123456789012:bot-alias/BOTIDAAAAA/ALIASAAAAA",
            "LocaleId": "en_US",
            "RespondsTo": "STANDARD_MESSAGES",
        }
    })
}

/// The ARN a 201 create answered with, under `member`.
fn minted(body: &Value, member: &str, case: &str) -> String {
    body[member]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the create returned no {member}: {body:?}"))
        .to_string()
}

/// `POST /app-instances` carrying `pairs`, and the ARN it minted.
async fn instance_with_tags(
    emulator: &Emulator,
    case: &str,
    token: &str,
    pairs: &[(String, String)],
) -> String {
    let (status, body) = emulator
        .call(
            "POST",
            "/app-instances",
            Some(json!({
                "Name": "repeated-tag-keys",
                "ClientRequestToken": token,
                "Tags": tag_list(pairs),
            })),
        )
        .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected CreateAppInstance to answer 201, got {status} {body:?}"
    );
    minted(&body, "AppInstanceArn", case)
}

/// `POST /app-instance-users` under `parent` carrying `pairs`, and the ARN it minted.
async fn user_with_tags(
    emulator: &Emulator,
    case: &str,
    parent: &str,
    user_id: &str,
    token: &str,
    pairs: &[(String, String)],
) -> String {
    let (status, body) = emulator
        .call(
            "POST",
            "/app-instance-users",
            Some(json!({
                "AppInstanceArn": parent,
                "AppInstanceUserId": user_id,
                "Name": user_id,
                "ClientRequestToken": token,
                "Tags": tag_list(pairs),
            })),
        )
        .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected CreateAppInstanceUser to answer 201, got {status} {body:?}"
    );
    minted(&body, "AppInstanceUserArn", case)
}

/// `POST /app-instance-bots` under `parent` carrying `pairs`, and the ARN it minted.
async fn bot_with_tags(
    emulator: &Emulator,
    case: &str,
    parent: &str,
    token: &str,
    pairs: &[(String, String)],
) -> String {
    let (status, body) = emulator
        .call(
            "POST",
            "/app-instance-bots",
            Some(json!({
                "AppInstanceArn": parent,
                "ClientRequestToken": token,
                "Name": "repeated-tag-keys-bot",
                "Configuration": lex_configuration(),
                "Tags": tag_list(pairs),
            })),
        )
        .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected CreateAppInstanceBot to answer 201, got {status} {body:?}"
    );
    minted(&body, "AppInstanceBotArn", case)
}

/// One row of the repeated-key table: the list every write path carries, and the tags the
/// resource is left with afterwards.
struct RepeatedKeyCase {
    case: &'static str,
    requested: Vec<(String, String)>,
    persisted: Vec<(String, String)>,
}

/// RULE: a `Tags` list is applied as a merge in REQUEST order, so a key the list repeats
/// resolves to the value the request carries LAST for it — identically on all four of this
/// service's tag write paths.
#[tokio::test]
async fn a_repeated_tag_key_resolves_to_the_value_the_request_carries_last() {
    let emulator = Emulator::new();

    // The pairs below stay inside the model's own bounds: `TagKey` is len 1..128 and
    // `TagValue` len 1..256 (`smithy_query(query="shape",shape="Tag")`).
    let long_key = "k".repeat(128);
    let long_value = "v".repeat(256);

    let rows: Vec<RepeatedKeyCase> = vec![
        RepeatedKeyCase {
            case: "a key repeated twice, the last value lexicographically smaller",
            requested: owned(&[("env", "prod"), ("env", "dev")]),
            persisted: owned(&[("env", "dev")]),
        },
        RepeatedKeyCase {
            case: "the same two pairs in the other order, so the other value persists",
            requested: owned(&[("env", "dev"), ("env", "prod")]),
            persisted: owned(&[("env", "prod")]),
        },
        RepeatedKeyCase {
            case: "a key repeated three times, the last value the largest",
            requested: owned(&[("stage", "alpha"), ("stage", "beta"), ("stage", "gamma")]),
            persisted: owned(&[("stage", "gamma")]),
        },
        RepeatedKeyCase {
            case: "a key repeated three times, the last value the smallest",
            requested: owned(&[("stage", "gamma"), ("stage", "beta"), ("stage", "alpha")]),
            persisted: owned(&[("stage", "alpha")]),
        },
        RepeatedKeyCase {
            case: "two repeated keys interleaved with a distinct one",
            requested: owned(&[
                ("env", "dev"),
                ("team", "core"),
                ("env", "prod"),
                ("team", "platform"),
                ("tier", "gold"),
            ]),
            persisted: owned(&[("env", "prod"), ("team", "platform"), ("tier", "gold")]),
        },
        RepeatedKeyCase {
            case: "repeated values differing only in case",
            requested: owned(&[("env", "PROD"), ("env", "prod")]),
            persisted: owned(&[("env", "prod")]),
        },
        RepeatedKeyCase {
            case: "a repeated key at the modelled length bounds, with non-ASCII text",
            requested: vec![
                (long_key.clone(), "ノート".to_string()),
                (long_key.clone(), long_value.clone()),
                ("équipe".to_string(), "ノート".to_string()),
            ],
            persisted: vec![
                (long_key.clone(), long_value.clone()),
                ("équipe".to_string(), "ノート".to_string()),
            ],
        },
        RepeatedKeyCase {
            case: "no repeats at all, the keys given out of key order",
            requested: owned(&[("tier", "gold"), ("env", "dev"), ("team", "core")]),
            persisted: owned(&[("env", "dev"), ("team", "core"), ("tier", "gold")]),
        },
    ];

    for (index, row) in rows.into_iter().enumerate() {
        let RepeatedKeyCase {
            case,
            requested,
            persisted,
        } = row;
        let expected = as_map(&persisted);
        // A parent for the resources that hang off one, carrying tags of its own that no
        // list below names.
        let parent_tags = owned(&[("parent", "untouched")]);
        let parent = instance_with_tags(
            &emulator,
            case,
            &format!("tok-repeat-parent-{index}"),
            &parent_tags,
        )
        .await;

        // Every route of this service that writes tags, over the one list.
        let instance = instance_with_tags(
            &emulator,
            case,
            &format!("tok-repeat-instance-{index}"),
            &requested,
        )
        .await;
        let user = user_with_tags(
            &emulator,
            case,
            &parent,
            &format!("repeat{index}"),
            &format!("tok-repeat-user-{index}"),
            &requested,
        )
        .await;
        let bot = bot_with_tags(
            &emulator,
            case,
            &parent,
            &format!("tok-repeat-bot-{index}"),
            &requested,
        )
        .await;
        // The tagging call writes the same list onto a resource created with a pair of its
        // own, which the list does not name and so does not touch.
        let tagged = instance_with_tags(
            &emulator,
            case,
            &format!("tok-repeat-tagged-{index}"),
            &owned(&[("placeholder", "kept")]),
        )
        .await;
        let (status, body) = tag(&emulator, &tagged, &requested).await;
        assert_eq!(
            status, 204,
            "case {case:?}: expected TagResource to answer 204, got {status} {body:?}"
        );

        for (route, arn) in [
            ("CreateAppInstance", instance.as_str()),
            ("CreateAppInstanceUser", user.as_str()),
            ("CreateAppInstanceBot", bot.as_str()),
            ("TagResource", tagged.as_str()),
        ] {
            let (status, mut listed) = list(&emulator, arn).await;
            if route == "TagResource" {
                let placeholder = listed.remove("placeholder");
                assert_eq!(
                    placeholder.as_deref(),
                    Some("kept"),
                    "case {case:?} ({route}): expected the create-time pair the list does \
                     not name to be kept, got {placeholder:?}"
                );
            }
            assert_eq!(
                (status, &listed),
                (200, &expected),
                "case {case:?} ({route}): expected each key to carry the value the request \
                 names last for it, got {listed:?}"
            );
        }

        // Nothing those writes did reached the resource whose tags no list named.
        let (status, untouched) = list(&emulator, &parent).await;
        assert_eq!(
            (status, &untouched),
            (200, &as_map(&parent_tags)),
            "case {case:?}: expected the parent instance's own tags unchanged, got \
             {untouched:?}"
        );
    }
}

/// One create path of the fingerprint table: the route, the member its ARN comes back in,
/// and the body it takes for a token and a tag list.
struct CreatePath {
    route: &'static str,
    path: &'static str,
    arn_member: &'static str,
    body: CreateBody,
}

/// How a row builds a create's request body from a `ClientRequestToken` and a tag list.
type CreateBody = Box<dyn Fn(&str, &[(String, String)]) -> Value>;

/// RULE: a create's `@idempotencyToken` stands for the request it first made, and a tag set is
/// unordered — so the same pairs in another order REPLAY the first call, while an order that
/// persists different tags is a different request and earns the modelled conflict.
#[tokio::test]
async fn reordering_a_tag_list_replays_only_when_it_persists_the_same_tags() {
    let emulator = Emulator::new();
    let parent = emulator
        .app_instance("fingerprint", "tok-fingerprint-parent")
        .await;
    let user_parent = parent.clone();
    let bot_parent = parent.clone();

    let paths: Vec<CreatePath> = vec![
        CreatePath {
            route: "CreateAppInstance",
            path: "/app-instances",
            arn_member: "AppInstanceArn",
            body: Box::new(|token, pairs| {
                json!({
                    "Name": "fingerprint",
                    "ClientRequestToken": token,
                    "Tags": tag_list(pairs),
                })
            }),
        },
        CreatePath {
            route: "CreateAppInstanceUser",
            path: "/app-instance-users",
            arn_member: "AppInstanceUserArn",
            body: Box::new(move |token, pairs| {
                json!({
                    "AppInstanceArn": user_parent,
                    "AppInstanceUserId": token,
                    "Name": "fingerprint",
                    "ClientRequestToken": token,
                    "Tags": tag_list(pairs),
                })
            }),
        },
        CreatePath {
            route: "CreateAppInstanceBot",
            path: "/app-instance-bots",
            arn_member: "AppInstanceBotArn",
            body: Box::new(move |token, pairs| {
                json!({
                    "AppInstanceArn": bot_parent,
                    "ClientRequestToken": token,
                    "Name": "fingerprint",
                    "Configuration": lex_configuration(),
                    "Tags": tag_list(pairs),
                })
            }),
        },
    ];

    for (index, create) in paths.into_iter().enumerate() {
        let CreatePath {
            route,
            path,
            arn_member,
            body,
        } = create;

        // A list with no repeats: another order of the same pairs persists the same tags,
        // so it is the SAME request and replays.
        let unordered = owned(&[("env", "dev"), ("team", "core")]);
        let reordered = owned(&[("team", "core"), ("env", "dev")]);
        let unordered_token = format!("tokunordered{index}");
        let (status, first) = emulator
            .call("POST", path, Some(body(&unordered_token, &unordered)))
            .await;
        assert_eq!(
            status, 201,
            "case {route:?} (a first create): expected 201, got {status} {first:?}"
        );
        let arn = minted(&first, arn_member, route);
        let (status, replayed) = emulator
            .call("POST", path, Some(body(&unordered_token, &reordered)))
            .await;
        assert_eq!(
            (status, replayed[arn_member].as_str()),
            (201, Some(arn.as_str())),
            "case {route:?} (the same pairs in another order): expected a replay of the \
             first ARN, got {status} {replayed:?}"
        );

        // A list that REPEATS a key: the other order persists another value for it, so it
        // is a different request and the token is refused.
        let repeated = owned(&[("env", "prod"), ("env", "dev")]);
        let repeated_other_way = owned(&[("env", "dev"), ("env", "prod")]);
        let repeated_token = format!("tokrepeated{index}");
        let (status, first) = emulator
            .call("POST", path, Some(body(&repeated_token, &repeated)))
            .await;
        assert_eq!(
            status, 201,
            "case {route:?} (a repeated key): expected 201, got {status} {first:?}"
        );
        let repeated_arn = minted(&first, arn_member, route);
        let (status, refused) = emulator
            .call(
                "POST",
                path,
                Some(body(&repeated_token, &repeated_other_way)),
            )
            .await;
        assert_eq!(
            (
                status,
                refused["Code"].as_str(),
                refused["Message"].as_str()
            ),
            (409, Some("Conflict"), Some(TOKEN_ALREADY_ASSOCIATED_MESSAGE)),
            "case {route:?} (a repeated key in the other order): expected the modelled \
             conflict, got {status} {refused:?}"
        );

        // Neither the replay nor the refusal changed the tags the first call persisted.
        let (status, listed) = list(&emulator, &arn).await;
        assert_eq!(
            (status, &listed),
            (200, &as_map(&unordered)),
            "case {route:?}: expected the replayed create to leave its tags alone, got \
             {listed:?}"
        );
        let (status, listed) = list(&emulator, &repeated_arn).await;
        assert_eq!(
            (status, &listed),
            (200, &as_map(&owned(&[("env", "dev")]))),
            "case {route:?}: expected the refused retry to leave the last value the first \
             request carried, got {listed:?}"
        );
    }
}
