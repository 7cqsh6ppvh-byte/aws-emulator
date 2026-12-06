// SPDX-License-Identifier: CC0-1.0

//! The tag-key character bound, over every operation of this service that takes tag keys
//! from a request.
//!
//! RULE: a tag key carries at most `state::MAX_TAG_KEY_CHARS` CHARACTERS — AWS's published
//! tag-key limit, which this service's model expresses on no tag member — and a request
//! naming a longer key is refused with that operation's modelled `ValidationException`
//! (HTTP 400) and changes nothing, while a key at or under the bound is an ordinary caller
//! key. How long a key is is a property of the request alone and does not depend on what
//! the request asks to be done with the key, so the path that REMOVES keys judges the bound
//! exactly as the paths that write them do, and every path states one sentence for it.
//!
//! The rows span the class rather than one recorded key:
//!
//! * the LENGTH table ([`LENGTH_CASES`]) varies how long the key is and how it is encoded —
//!   a short key, one character under the bound, exactly the bound, one character past it,
//!   far past it, and a multi-byte key at and one past the bound, which is where counting
//!   BYTES instead of characters would disagree — each built from the bound the handlers
//!   judge against, so no row can pass because the table disagrees with the rule;
//! * the SITE table ([`Site::ALL`]) varies where the key arrives: the two tagging doors
//!   that take the same key through an ARN (`TagResource` writing it, `UntagResource`
//!   removing it) and all four tag-on-create paths.
//!
//! Every refused row also asserts that nothing moved: the resource still carries exactly
//! the tags it had, and a refused create leaves no resource behind.
//!
//! The suite also pins WHICH refusal a map breaking SEVERAL of the tag bounds earns — the
//! key bound beside the value bound and the per-resource entry ceiling — because that
//! choice has to be a function of the REQUEST and of nothing else; see
//! [`violation_cases`] and the two tests below it.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use service_com_amazonaws_mediapackagev2_mediapackagev2::state::{
    MAX_TAGS_PER_RESOURCE, MAX_TAG_KEY_CHARS, MAX_TAG_VALUE_CHARS,
};

// The crate's shared test harness: the client with the error-envelope reader and the
// smallest acceptable `CreateOriginEndpoint` body (`channel_lifecycle`), the tagging calls
// and tag-map builder (`resource_tags`), and the one `CreateHarvestJob` body with its
// schedule clock (`rejection_rule_and_negative_paths`). This suite adds only what is
// specific to the key bound.
use crate::channel_lifecycle::{error_type, minimal_endpoint, Emulator};
use crate::rejection_rule_and_negative_paths::{epoch_seconds_from_now, harvest_body};
use crate::resource_tags::{map_of, tag_map};

/// The Region the shared client signs every request for, and so the Region in the ARNs
/// this service mints. The hierarchy builder below checks the group's reported ARN against
/// [`group_arn`], so neither this nor the account id can drift from what the service builds.
const REGION: &str = "us-west-2";

/// The tag a resource under test is created with, so every row can prove that a refused
/// request left the tags that were already there alone.
const SEEDED: (&str, &str) = ("seeded", "1");

/// An ordinary caller key sent BESIDE the key under test, so a refusal is shown to move
/// neither half of the request rather than just the offending key.
const ORDINARY: (&str, &str) = ("ordinary", "1");

/// The manifest [`minimal_endpoint`] publishes, and so the one a harvest job may harvest.
const PUBLISHED_MANIFEST: &str = "index";

/// One row of the length table: a tag key and whether it is past the bound.
struct LengthCase {
    label: &'static str,
    /// The character the key repeats, so a row states its own encoding.
    unit: &'static str,
    /// How many of those characters the key carries.
    characters: usize,
    refused: bool,
}

impl LengthCase {
    fn key(&self) -> String {
        self.unit.repeat(self.characters)
    }
}

/// The lengths the rule has to separate, every one of them built from
/// `state::MAX_TAG_KEY_CHARS`: the accepted rows walk up to the bound itself, the refused
/// rows start one character past it, and the two multi-byte rows sit either side of the
/// bound in CHARACTERS while being two bytes per character — a byte-counting bound would
/// refuse the accepted one.
const LENGTH_CASES: &[LengthCase] = &[
    LengthCase {
        label: "a one-character key",
        unit: "k",
        characters: 1,
        refused: false,
    },
    LengthCase {
        label: "a key one character short of the bound",
        unit: "k",
        characters: MAX_TAG_KEY_CHARS - 1,
        refused: false,
    },
    LengthCase {
        label: "a key of exactly the bound",
        unit: "k",
        characters: MAX_TAG_KEY_CHARS,
        refused: false,
    },
    LengthCase {
        label: "a multi-byte key of exactly the bound in characters",
        unit: "é",
        characters: MAX_TAG_KEY_CHARS,
        refused: false,
    },
    LengthCase {
        label: "a key one character past the bound",
        unit: "k",
        characters: MAX_TAG_KEY_CHARS + 1,
        refused: true,
    },
    LengthCase {
        label: "a key far past the bound",
        unit: "k",
        characters: MAX_TAG_KEY_CHARS * 3,
        refused: true,
    },
    LengthCase {
        label: "a multi-byte key one character past the bound",
        unit: "é",
        characters: MAX_TAG_KEY_CHARS + 1,
        refused: true,
    },
];

/// The `Message` member of an error envelope.
fn message(body: &Value) -> &str {
    body.get("Message").and_then(Value::as_str).unwrap_or("")
}

/// The ARN of a channel group, in the form this service mints.
fn group_arn(group: &str) -> String {
    format!(
        "arn:aws:mediapackagev2:{REGION}:{}:channelGroup/{group}",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// The part of a refusal message that follows the member path: the requirement itself,
/// which is what every path that judges this bound has to state identically. Asserts the
/// envelope and the member path on the way, so a message in another form fails here rather
/// than silently comparing as equal.
fn requirement(case: &str, member: &str, body: &Value) -> String {
    let prefix = format!("Validation error encountered at request.{member}: ");
    message(body)
        .strip_prefix(&prefix)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the refusal must name the member the key arrived in \
                 ({member:?}), got {:?}",
                message(body)
            )
        })
        .to_string()
}

/// Assert `body` is this service's over-long-key refusal: the modelled client error, with a
/// sentence stating the bound and how many characters the key the request sent carries.
fn assert_key_bound_refusal(
    case: &str,
    member: &str,
    characters: usize,
    status: u16,
    body: &Value,
) -> String {
    assert_eq!(
        status, 400,
        "case {case:?}: a tag key past the bound must be refused with HTTP 400, got \
         {status} {body}"
    );
    assert_eq!(
        error_type(body),
        "ValidationException",
        "case {case:?}: expected the modelled ValidationException, got {body}"
    );
    let stated = requirement(case, member, body);
    assert!(
        stated.contains(&MAX_TAG_KEY_CHARS.to_string()),
        "case {case:?}: the refusal must state the bound ({MAX_TAG_KEY_CHARS}), got \
         {stated:?}"
    );
    assert!(
        stated.contains(&characters.to_string()),
        "case {case:?}: the refusal must state what the request sent ({characters} \
         characters), got {stated:?}"
    );
    stated
}

/// A channel group carrying [`SEEDED`] and nothing else, plus its ARN.
async fn seeded_group(emulator: &Emulator, name: &str) -> String {
    let (status, body) = emulator
        .create_group(name, json!({ "tags": map_of(&[SEEDED]) }))
        .await;
    assert_eq!(
        status, 200,
        "CreateChannelGroup {name} expected 200, got {status} {body}"
    );
    assert_eq!(
        body.get("Arn").and_then(Value::as_str),
        Some(group_arn(name).as_str()),
        "the ARN builder must match the ARN the service mints, got {body}"
    );
    group_arn(name)
}

/// The tag map `ListTagsForResource` reports for `arn`, after checking the read itself
/// succeeded: an error body carries no tag member, so reading one without checking the
/// status would report a refusal as "this resource has no tags".
async fn listed_tags(emulator: &Emulator, arn: &str, case: &str) -> BTreeMap<String, String> {
    let (status, body) = emulator.list_tags(arn).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListTagsForResource expected 200, got {status} {body}"
    );
    tag_map(&body, "tags")
}

/// RULE, on the two tagging doors: the same key is judged the same way whether the request
/// WRITES it or REMOVES it — refused past the bound, accepted at or under it, with the
/// write and the removal both visible through the resource's own tag read.
#[tokio::test]
async fn both_tagging_doors_judge_a_tag_key_by_its_character_count() {
    let emulator = Emulator::new();

    for (index, case) in LENGTH_CASES.iter().enumerate() {
        let label = case.label;
        let key = case.key();
        // A fresh resource per row, so every row starts from the same tag map.
        let arn = seeded_group(&emulator, &format!("kb-door-{index}")).await;

        // `TagResource`, which would CREATE the key, beside an ordinary one.
        let mut submitted = map_of(&[ORDINARY]);
        submitted.insert(key.clone(), "v".to_string());
        let (status, body) = emulator.tag(&arn, &submitted).await;
        let after_write = if case.refused {
            assert_key_bound_refusal(label, "tags", case.characters, status, &body);
            map_of(&[SEEDED])
        } else {
            assert_eq!(
                status, 204,
                "case {label:?}: a key at or under the bound must be accepted, got \
                 {status} {body}"
            );
            let mut expected = map_of(&[SEEDED, ORDINARY]);
            expected.insert(key.clone(), "v".to_string());
            expected
        };
        let reported = listed_tags(&emulator, &arn, label).await;
        assert_eq!(
            reported, after_write,
            "case {label:?}: after TagResource expected {after_write:?}, got {reported:?}"
        );

        // `UntagResource`, which would REMOVE it, named beside a key the resource
        // definitely holds: a refusal must remove neither.
        let (status, body) = emulator.untag(&arn, &[SEEDED.0, key.as_str()]).await;
        let after_removal = if case.refused {
            let removal_requirement =
                assert_key_bound_refusal(label, "tagKeys", case.characters, status, &body);
            // The two doors share the rule, so they cannot word it two ways.
            let (_, written) = emulator.tag(&arn, &submitted).await;
            assert_eq!(
                removal_requirement,
                requirement(label, "tags", &written),
                "case {label:?}: UntagResource stated {removal_requirement:?} and \
                 TagResource {:?} for the same over-long key",
                requirement(label, "tags", &written)
            );
            after_write
        } else {
            assert_eq!(
                status, 204,
                "case {label:?}: removing a key at or under the bound must be accepted, \
                 got {status} {body}"
            );
            // Both named keys are gone; the one sent alongside stays.
            map_of(&[ORDINARY])
        };
        let reported = listed_tags(&emulator, &arn, label).await;
        assert_eq!(
            reported, after_removal,
            "case {label:?}: after UntagResource expected {after_removal:?}, got \
             {reported:?}"
        );
    }
}

/// Where a key can arrive, beyond the two tagging doors.
#[derive(Debug, Clone, Copy)]
enum Site {
    ChannelGroup,
    Channel,
    OriginEndpoint,
    HarvestJob,
    TagResource,
    UntagResource,
}

impl Site {
    const ALL: [Site; 6] = [
        Site::ChannelGroup,
        Site::Channel,
        Site::OriginEndpoint,
        Site::HarvestJob,
        Site::TagResource,
        Site::UntagResource,
    ];

    /// The wire name of the member the keys arrive in: `@jsonName("tags")` on
    /// `CreateChannelGroupRequest$Tags`, `CreateChannelRequest$Tags` and
    /// `TagResourceRequest$Tags`, the member's own name on
    /// `CreateOriginEndpointRequest$Tags` and `CreateHarvestJobRequest$Tags`, and
    /// `@httpQuery("tagKeys")` on `UntagResourceRequest$TagKeys` (source:
    /// `smithy_query(query="operation", operation="CreateChannelGroup,CreateChannel,
    /// CreateOriginEndpoint,CreateHarvestJob,TagResource,UntagResource")`).
    fn member(self) -> &'static str {
        match self {
            Self::ChannelGroup | Self::Channel | Self::TagResource => "tags",
            Self::OriginEndpoint | Self::HarvestJob => "Tags",
            Self::UntagResource => "tagKeys",
        }
    }

    /// A short label keeping the resource names of the rows apart.
    fn slug(self) -> &'static str {
        match self {
            Self::ChannelGroup => "grp",
            Self::Channel => "chn",
            Self::OriginEndpoint => "oep",
            Self::HarvestJob => "hjb",
            Self::TagResource => "tag",
            Self::UntagResource => "untag",
        }
    }

    /// Whether this site mints a resource, and so whether a refused row has a read-back to
    /// prove it stored nothing.
    fn mints_a_resource(self) -> bool {
        !matches!(self, Self::TagResource | Self::UntagResource)
    }
}

/// RULE, everywhere a tag key arrives: one over-long key earns the same refusal at every
/// path that takes tag keys — the same status, the same error class and the same
/// requirement sentence, differing only in the member the keys were sent in.
#[tokio::test]
async fn every_path_that_takes_a_tag_key_judges_the_same_bound() {
    let emulator = Emulator::new();

    // One live hierarchy the child creates are addressed under, carrying tags of its own
    // so a refused request can be shown not to disturb them.
    let host = "kb-host";
    let host_arn = seeded_group(&emulator, host).await;
    let host_channel = "kb-host-channel";
    let host_endpoint = "kb-host-endpoint";
    let (status, body) = emulator.create_channel(host, host_channel, json!({})).await;
    assert_eq!(
        status, 200,
        "CreateChannel {host_channel} expected 200, got {status} {body}"
    );
    let (status, body) = emulator
        .create_endpoint(host, host_channel, host_endpoint, minimal_endpoint("TS"))
        .await;
    assert_eq!(
        status, 200,
        "CreateOriginEndpoint {host_endpoint} expected 200, got {status} {body}"
    );
    let endpoint_path =
        format!("/channelGroup/{host}/channel/{host_channel}/originEndpoint/{host_endpoint}");

    // One key, one character past the bound, sent beside an ordinary one at every site.
    let characters = MAX_TAG_KEY_CHARS + 1;
    let key = "k".repeat(characters);
    let mut tags = map_of(&[ORDINARY]);
    tags.insert(key.clone(), "v".to_string());

    let mut stated: Vec<(String, String)> = Vec::new();
    for site in Site::ALL {
        let label = format!("an over-long key at {site:?}");
        let child = format!("kb-{}", site.slug());
        let (status, body) = match site {
            Site::ChannelGroup => {
                emulator
                    .create_group(&child, json!({ "tags": tags }))
                    .await
            }
            Site::Channel => {
                emulator
                    .create_channel(host, &child, json!({ "tags": tags }))
                    .await
            }
            Site::OriginEndpoint => {
                let mut create = minimal_endpoint("TS");
                create["Tags"] = json!(tags);
                emulator
                    .create_endpoint(host, host_channel, &child, create)
                    .await
            }
            Site::HarvestJob => {
                let start = epoch_seconds_from_now(60.0);
                let mut create = harvest_body(start, start + 600.0, &[PUBLISHED_MANIFEST]);
                create["HarvestJobName"] = json!(child);
                create["Tags"] = json!(tags);
                emulator
                    .call("POST", &format!("{endpoint_path}/harvestJob"), Some(create))
                    .await
            }
            Site::TagResource => emulator.tag(&host_arn, &tags).await,
            Site::UntagResource => {
                let keys: Vec<&str> = vec![ORDINARY.0, key.as_str()];
                emulator.untag(&host_arn, &keys).await
            }
        };

        stated.push((
            label.clone(),
            assert_key_bound_refusal(&label, site.member(), characters, status, &body),
        ));

        if site.mints_a_resource() {
            let (read_status, read) = match site {
                Site::ChannelGroup => emulator.get_group(&child).await,
                Site::Channel => emulator.get_channel(host, &child).await,
                Site::OriginEndpoint => emulator.get_endpoint(host, host_channel, &child).await,
                Site::HarvestJob => {
                    emulator
                        .call(
                            "GET",
                            &format!("{endpoint_path}/harvestJob/{child}"),
                            None,
                        )
                        .await
                }
                _ => unreachable!("only a create mints a resource"),
            };
            assert_eq!(
                read_status, 404,
                "case {label:?}: a refused create must leave no resource to read, got \
                 {read_status} {read}"
            );
        }
    }

    // One requirement sentence across the whole surface: the member path differs, the rule
    // does not.
    let (first_label, first) = stated
        .first()
        .cloned()
        .expect("the site table is not empty");
    for (label, requirement) in &stated {
        assert_eq!(
            requirement, &first,
            "case {label:?}: stated {requirement:?}, while {first_label:?} stated {first:?}"
        );
    }

    // Nothing the refused requests addressed moved: the host group still carries exactly
    // the tag it was created with, neither written to nor removed from.
    let reported = listed_tags(&emulator, &host_arn, "the host group after the refusals").await;
    assert_eq!(
        reported,
        map_of(&[SEEDED]),
        "a refused request must leave the addressed resource's tags alone, got {reported:?}"
    );
}

// =============================================================================
// Which refusal a map breaking SEVERAL of the tag bounds earns
// =============================================================================

/// How many times one byte-identical request is replayed at each path.
///
/// Every replay is parsed into a tag map of its own, and an unordered map yields its
/// entries in an order of its own, so a refusal picked out of that order rather than out
/// of the request diverges within a handful of replays.
const REPLAYS: usize = 12;

/// A tag key of exactly `characters` characters, opening with `prefix` so a row can place
/// its entries in a known order: keys order by their leading characters.
fn key_of(prefix: &str, characters: usize) -> String {
    let mut key = prefix.to_string();
    key.push_str(&"k".repeat(characters - prefix.chars().count()));
    key
}

/// A tag value of exactly `characters` characters.
fn value_of(characters: usize) -> String {
    "v".repeat(characters)
}

/// The clause a key-bound refusal opens its requirement with, built from the bound the
/// handlers judge against.
fn key_clause() -> String {
    format!("A tag key carries at most {MAX_TAG_KEY_CHARS} characters")
}

/// The clause a value-bound refusal opens with.
fn value_clause() -> String {
    format!("A tag value carries at most {MAX_TAG_VALUE_CHARS} characters")
}

/// The clause an entry-ceiling refusal opens with. The two readings of the ceiling word
/// what FOLLOWS it differently — what the request carries on the merging writer, what the
/// resource would be left holding on a create — so a row matches on this clause and on the
/// number, which both readings state alike.
fn ceiling_clause() -> String {
    format!("A resource carries at most {MAX_TAGS_PER_RESOURCE} tags")
}

/// One row: a tag map breaking more than one bound, and the refusal the rule says it earns.
struct ViolationCase {
    label: String,
    tags: BTreeMap<String, String>,
    /// The clause the requirement must open with.
    clause: String,
    /// The number that clause must state: the count of the entry (or of the map) the rule
    /// names.
    stated: usize,
    /// The counts of the request's OTHER violations. Stating one of them would mean the
    /// message was built from an entry the rule does not name — which is what walking an
    /// unordered map yields.
    not_stated: Vec<usize>,
}

/// A tag map of the given entries, as the wire carries it.
fn tags_of(entries: &[(String, String)]) -> BTreeMap<String, String> {
    entries.iter().cloned().collect()
}

/// RULE: a refusal is a function of the REQUEST. A tag map carrying more than one violation
/// earns exactly ONE `ValidationException`, and which clause it states — and which count it
/// states in that clause — is decided by what the request carried: the bounds are judged in
/// a fixed clause order (the per-resource entry ceiling on the whole map, then the key
/// bound, then the value bound), each per-entry clause over the entries in one canonical
/// order. So the same request earns the same sentence on this call and on the next, in this
/// process and in the next, however the map that carried it happened to be laid out.
///
/// The rows span the class rather than one pair of violations: two over-long keys with the
/// longer one first and with the shorter one first (so a row cannot pass by the choice
/// tracking the LENGTH), a key and a value violation with each of the two entries ordering
/// first (so the clause order is shown to decide, not where the violating entry sits), two
/// over-long values, one entry breaking both character bounds at once, and a map past the
/// entry ceiling that also breaks both character bounds. Every bound comes from the constant
/// the handlers judge against.
fn violation_cases() -> Vec<ViolationCase> {
    // Two lengths past the key bound and two past the value bound, so a row can say which
    // of them the sentence must state.
    let short_key = MAX_TAG_KEY_CHARS + 1;
    let long_key = MAX_TAG_KEY_CHARS * 2;
    let short_value = MAX_TAG_VALUE_CHARS + 1;
    let long_value = MAX_TAG_VALUE_CHARS * 2;

    let mut cases = vec![
        ViolationCase {
            label: "two over-long keys, the LONGER one ordering first".to_string(),
            tags: tags_of(&[
                (key_of("a-", long_key), "x".to_string()),
                (key_of("z-", short_key), "x".to_string()),
            ]),
            clause: key_clause(),
            stated: long_key,
            not_stated: vec![short_key],
        },
        ViolationCase {
            label: "two over-long keys, the SHORTER one ordering first".to_string(),
            tags: tags_of(&[
                (key_of("a-", short_key), "x".to_string()),
                (key_of("z-", long_key), "x".to_string()),
            ]),
            clause: key_clause(),
            stated: short_key,
            not_stated: vec![long_key],
        },
        ViolationCase {
            label: "an over-long key and an over-long value, the KEY's entry ordering first"
                .to_string(),
            tags: tags_of(&[
                (key_of("a-", short_key), "x".to_string()),
                ("z-value".to_string(), value_of(long_value)),
            ]),
            clause: key_clause(),
            stated: short_key,
            not_stated: vec![long_value],
        },
        ViolationCase {
            label: "an over-long key and an over-long value, the VALUE's entry ordering first"
                .to_string(),
            tags: tags_of(&[
                ("a-value".to_string(), value_of(long_value)),
                (key_of("z-", short_key), "x".to_string()),
            ]),
            clause: key_clause(),
            stated: short_key,
            not_stated: vec![long_value],
        },
        ViolationCase {
            label: "two over-long values of different lengths".to_string(),
            tags: tags_of(&[
                ("a-value".to_string(), value_of(short_value)),
                ("z-value".to_string(), value_of(long_value)),
            ]),
            clause: value_clause(),
            stated: short_value,
            not_stated: vec![long_value],
        },
        ViolationCase {
            label: "one entry whose key AND value are both over-long, beside an ordinary tag"
                .to_string(),
            tags: {
                let mut tags = map_of(&[ORDINARY]);
                tags.insert(key_of("a-", short_key), value_of(long_value));
                tags
            },
            clause: key_clause(),
            stated: short_key,
            not_stated: vec![long_value],
        },
    ];

    // A map past the entry ceiling that ALSO breaks both character bounds: the ceiling is
    // judged on the whole map before any entry is, so it is the clause the request earns.
    let mut past_ceiling = tags_of(&[
        (key_of("a-", short_key), "x".to_string()),
        ("z-value".to_string(), value_of(long_value)),
    ]);
    for index in 0..MAX_TAGS_PER_RESOURCE - 1 {
        past_ceiling.insert(format!("bulk-{index}"), "x".to_string());
    }
    let entries = past_ceiling.len();
    assert_eq!(
        entries,
        MAX_TAGS_PER_RESOURCE + 1,
        "the ceiling row must sit one entry past the ceiling, got {entries}"
    );
    cases.push(ViolationCase {
        label: "a map past the entry ceiling that also breaks both character bounds".to_string(),
        tags: past_ceiling,
        clause: ceiling_clause(),
        stated: entries,
        not_stated: vec![short_key, long_value],
    });

    cases
}

/// Assert `body` is the refusal the row expects, and return the requirement sentence it
/// states — the part after the member path, which is the rule itself.
fn assert_bounds_refusal(case: &ViolationCase, member: &str, status: u16, body: &Value) -> String {
    let label = &case.label;
    assert_eq!(
        status, 400,
        "case {label:?}: a tag map past the bounds must be refused with HTTP 400, got \
         {status} {body}"
    );
    assert_eq!(
        error_type(body),
        "ValidationException",
        "case {label:?}: expected the modelled ValidationException, got {body}"
    );
    let stated = requirement(label, member, body);
    assert!(
        stated.starts_with(&case.clause),
        "case {label:?}: expected the refusal to state {:?}, got {stated:?}",
        case.clause
    );
    assert!(
        stated.contains(&case.stated.to_string()),
        "case {label:?}: expected the refusal to state the count the rule names ({}), got \
         {stated:?}",
        case.stated
    );
    for other in &case.not_stated {
        assert!(
            !stated.contains(&other.to_string()),
            "case {label:?}: the refusal states {other}, the count of ANOTHER violation in \
             the same request, got {stated:?}"
        );
    }
    stated
}

/// RULE, on the merging writer: `TagResource` answers a map breaking several bounds with one
/// refusal, and the same one every time that request is sent — over repeated calls and on a
/// second, independent emulator — leaving the resource's tags as they were.
#[tokio::test]
async fn tag_resource_answers_a_multi_violation_map_with_one_stable_refusal() {
    // Two independent emulators, each parsing maps of its own: a sentence that depended on
    // how a map was laid out rather than on the request would differ between them.
    let emulators = [Emulator::new(), Emulator::new()];

    for (index, case) in violation_cases().iter().enumerate() {
        let mut sentences: BTreeSet<String> = BTreeSet::new();
        for (ordinal, emulator) in emulators.iter().enumerate() {
            let arn = seeded_group(emulator, &format!("mv-{index}-{ordinal}")).await;
            for _ in 0..REPLAYS {
                let (status, body) = emulator.tag(&arn, &case.tags).await;
                sentences.insert(assert_bounds_refusal(case, "tags", status, &body));
            }
            let reported = listed_tags(emulator, &arn, &case.label).await;
            assert_eq!(
                reported,
                map_of(&[SEEDED]),
                "case {:?}: a refused TagResource must leave the stored tags alone, got \
                 {reported:?}",
                case.label
            );
        }
        assert_eq!(
            sentences.len(),
            1,
            "case {:?}: byte-identical requests earned {} different refusals: {sentences:?}",
            case.label,
            sentences.len()
        );
    }
}

/// The four tag-on-create paths, which judge the same bounds on the map their body carried.
/// `UntagResource` is not among them: it names keys without values, so a map breaking
/// several clauses cannot arrive there at all.
const MAP_CREATE_SITES: [Site; 4] = [
    Site::ChannelGroup,
    Site::Channel,
    Site::OriginEndpoint,
    Site::HarvestJob,
];

/// Send one create at `site`, naming the child `child` and carrying `tags`, under the
/// hierarchy rooted at `host`.
async fn create_with_tags(
    emulator: &Emulator,
    site: Site,
    host: (&str, &str, &str),
    child: &str,
    tags: &BTreeMap<String, String>,
) -> (u16, Value) {
    let (group, channel, endpoint) = host;
    match site {
        Site::ChannelGroup => emulator.create_group(child, json!({ "tags": tags })).await,
        Site::Channel => {
            emulator
                .create_channel(group, child, json!({ "tags": tags }))
                .await
        }
        Site::OriginEndpoint => {
            let mut body = minimal_endpoint("TS");
            body["Tags"] = json!(tags);
            emulator.create_endpoint(group, channel, child, body).await
        }
        Site::HarvestJob => {
            let start = epoch_seconds_from_now(60.0);
            let mut body = harvest_body(start, start + 600.0, &[PUBLISHED_MANIFEST]);
            body["HarvestJobName"] = json!(child);
            body["Tags"] = json!(tags);
            emulator
                .call(
                    "POST",
                    &format!(
                        "/channelGroup/{group}/channel/{channel}/originEndpoint/{endpoint}\
                         /harvestJob"
                    ),
                    Some(body),
                )
                .await
        }
        Site::TagResource | Site::UntagResource => {
            unreachable!("the tagging doors are not tag-on-create paths")
        }
    }
}

/// Read back what a refused create would have minted.
async fn read_child(
    emulator: &Emulator,
    site: Site,
    host: (&str, &str, &str),
    child: &str,
) -> (u16, Value) {
    let (group, channel, endpoint) = host;
    match site {
        Site::ChannelGroup => emulator.get_group(child).await,
        Site::Channel => emulator.get_channel(group, child).await,
        Site::OriginEndpoint => emulator.get_endpoint(group, channel, child).await,
        Site::HarvestJob => {
            emulator
                .call(
                    "GET",
                    &format!(
                        "/channelGroup/{group}/channel/{channel}/originEndpoint/{endpoint}\
                         /harvestJob/{child}"
                    ),
                    None,
                )
                .await
        }
        Site::TagResource | Site::UntagResource => {
            unreachable!("the tagging doors mint no resource")
        }
    }
}

/// RULE, on every tag-on-create path: the same multi-violation map earns the same single
/// refusal wherever a tag map arrives on a create — the same clause and the same count,
/// stable across replays and worded identically at all four paths — and mints nothing.
#[tokio::test]
async fn every_tag_on_create_path_resolves_several_violations_the_same_way() {
    let emulator = Emulator::new();

    // One live hierarchy the children are created under, carrying a tag of its own so a
    // refused create can be shown not to disturb it.
    let host = ("mv-host", "mv-host-channel", "mv-host-endpoint");
    let (group, channel, endpoint) = host;
    let host_arn = seeded_group(&emulator, group).await;
    let (status, body) = emulator.create_channel(group, channel, json!({})).await;
    assert_eq!(
        status, 200,
        "CreateChannel {channel} expected 200, got {status} {body}"
    );
    let (status, body) = emulator
        .create_endpoint(group, channel, endpoint, minimal_endpoint("TS"))
        .await;
    assert_eq!(
        status, 200,
        "CreateOriginEndpoint {endpoint} expected 200, got {status} {body}"
    );

    for (index, case) in violation_cases().iter().enumerate() {
        let mut sentences: BTreeSet<String> = BTreeSet::new();
        for site in MAP_CREATE_SITES {
            let child = format!("mv-{}-{index}", site.slug());
            for _ in 0..REPLAYS {
                let (status, body) =
                    create_with_tags(&emulator, site, host, &child, &case.tags).await;
                sentences.insert(assert_bounds_refusal(case, site.member(), status, &body));
            }
            let (status, body) = read_child(&emulator, site, host, &child).await;
            assert_eq!(
                status, 404,
                "case {:?}: a refused create at {site:?} must leave no resource to read, \
                 got {status} {body}",
                case.label
            );
        }
        assert_eq!(
            sentences.len(),
            1,
            "case {:?}: the tag-on-create paths answered one map with {} different \
             requirements: {sentences:?}",
            case.label,
            sentences.len()
        );
    }

    // Nothing the refused creates addressed moved.
    let reported = listed_tags(&emulator, &host_arn, "the host group after the refusals").await;
    assert_eq!(
        reported,
        map_of(&[SEEDED]),
        "a refused create must leave the addressed parent's tags alone, got {reported:?}"
    );
}
