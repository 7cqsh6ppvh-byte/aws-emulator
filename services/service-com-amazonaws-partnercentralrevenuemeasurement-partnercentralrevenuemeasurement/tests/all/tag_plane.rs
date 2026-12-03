// SPDX-License-Identifier: CC0-1.0

//! The tag plane, driven over this service's own `rpcv2Cbor` wire protocol
//! through the same `MultiServiceRouter` the production emulator dispatches
//! with.
//!
//! The rule: `TagResource`, `UntagResource` and `ListTagsForResource` address a
//! resource by the ONE `ResourceARN` shape, which admits the ARN of either
//! resource this service holds, and they read and write the tag set that
//! resource holds. So:
//!
//! * a resource that exists and carries no tags is a SUCCESS with `tags`
//!   present and empty, never a `ResourceNotFoundException`;
//! * `UntagResource` answers an empty body, and removing a key the resource does
//!   not hold is still a success — the call is idempotent;
//! * a tag write is observable by the next read, and a key written twice keeps
//!   the later value;
//! * an ARN the `@pattern` admits but no resource wears is the modelled `404`,
//!   so the empty-tag-set success and the genuine miss stay apart.
//!
//! Each rule is asserted over BOTH resource kinds — a revenue attribution and a
//! marketplace revenue share — because the rule is about the ARN's resource and
//! not about one of them.

use service_com_amazonaws_partnercentralrevenuemeasurement_partnercentralrevenuemeasurement as prm;

use crate::prm_calls::{attribution_arn, share_arn, Emulator};
use prm::ops::types::{
    CreateMarketplaceRevenueShareInput, CreateMarketplaceRevenueShareOutput,
    CreateRevenueAttributionInput, CreateRevenueAttributionOutput, ListTagsForResourceInput,
    ListTagsForResourceOutput, MarketplaceRevenueShareProductEntry, Tag, TagResourceInput,
    UntagResourceInput, CREATE_MARKETPLACE_REVENUE_SHARE_INPUT_SCHEMA,
    CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA, LIST_TAGS_FOR_RESOURCE_INPUT_SCHEMA,
    TAG_RESOURCE_INPUT_SCHEMA, UNTAG_RESOURCE_INPUT_SCHEMA,
};

/// The catalog every call below works in.
const CATALOG: &str = "Sandbox";

/// A tag, as a pair.
fn tag(key: &str, value: &str) -> Tag {
    Tag {
        key: key.to_string(),
        value: value.to_string(),
    }
}

impl Emulator {
    /// The tag set the resource `arn` names holds, read back through the
    /// implemented reader.
    async fn tags_of(&self, case: &str, arn: &str) -> Vec<(String, String)> {
        let page: ListTagsForResourceOutput = self
            .call(
                "ListTagsForResource",
                LIST_TAGS_FOR_RESOURCE_INPUT_SCHEMA,
                &ListTagsForResourceInput {
                    resource_arn: arn.to_string(),
                },
            )
            .await
            .ok(case);
        let tags = page.tags.unwrap_or_else(|| {
            panic!("case {case:?}: the output member `tags` must be present, even when empty")
        });
        tags.into_iter()
            .map(|tag| (tag.key, tag.value))
            .collect()
    }
}

/// One revenue attribution and one marketplace revenue share, with their ARNs:
/// the two resource kinds the one `ResourceARN` shape admits.
async fn two_resources(emulator: &Emulator) -> Vec<(&'static str, String)> {
    let attribution: CreateRevenueAttributionOutput = emulator
        .call(
            "CreateRevenueAttribution",
            CREATE_REVENUE_ATTRIBUTION_INPUT_SCHEMA,
            &CreateRevenueAttributionInput {
                catalog: CATALOG.to_string(),
                client_token: Some("token-attribution".to_string()),
                name: "tagged".to_string(),
                tenancy_model: "SINGLE_TENANT".to_string(),
                ..Default::default()
            },
        )
        .await
        .ok("create the attribution");
    let share: CreateMarketplaceRevenueShareOutput = emulator
        .call(
            "CreateMarketplaceRevenueShare",
            CREATE_MARKETPLACE_REVENUE_SHARE_INPUT_SCHEMA,
            &CreateMarketplaceRevenueShareInput {
                catalog: CATALOG.to_string(),
                client_token: Some("token-share".to_string()),
                products: vec![MarketplaceRevenueShareProductEntry {
                    product_id: "prod-abc1234567890".to_string(),
                    accounts: None,
                }],
                ..Default::default()
            },
        )
        .await
        .ok("create the share");
    // Built from the id the create answered, and compared against the ARN the
    // create answered, so the ARN a tag call addresses is the resource's own.
    let attribution_by_id = attribution_arn(CATALOG, &attribution.id);
    assert_eq!(
        attribution_by_id, attribution.arn,
        "case \"create the attribution\": expected the ARN this suite addresses to be the one the \
         create answered, got {:?}",
        attribution.arn
    );
    let share_by_id = share_arn(CATALOG, &share.id);
    assert_eq!(
        share_by_id, share.arn,
        "case \"create the share\": expected the ARN this suite addresses to be the one the create \
         answered, got {:?}",
        share.arn
    );
    vec![
        ("revenue attribution", attribution_by_id),
        ("marketplace revenue share", share_by_id),
    ]
}

/// The tag set of an existing resource nobody has tagged is the EMPTY set, and
/// every write is observable by the next read.
#[tokio::test]
async fn a_tag_set_round_trips_for_either_resource_an_arn_can_name() {
    let emulator = Emulator::new();
    for (kind, arn) in two_resources(&emulator).await {
        let case = format!("{kind}: untagged");
        let tags = emulator.tags_of(&case, &arn).await;
        assert!(
            tags.is_empty(),
            "case {case:?}: an existing resource nobody tagged reports the empty set, got {tags:?}"
        );

        // A write of two keys, then the same key again with another value: the
        // later value is what the resource holds.
        /// One write and the set the resource holds after it.
        struct Row {
            what: &'static str,
            written: Vec<Tag>,
            expected: Vec<(&'static str, &'static str)>,
        }
        let rows = vec![
            Row {
                what: "two keys written",
                written: vec![tag("team", "measurement"), tag("tier", "gold")],
                expected: vec![("team", "measurement"), ("tier", "gold")],
            },
            Row {
                what: "one key rewritten",
                written: vec![tag("tier", "silver")],
                expected: vec![("team", "measurement"), ("tier", "silver")],
            },
            Row {
                what: "a third key added",
                written: vec![tag("owner", "partner")],
                expected: vec![
                    ("team", "measurement"),
                    ("tier", "silver"),
                    ("owner", "partner"),
                ],
            },
        ];
        for Row {
            what,
            written,
            expected,
        } in rows
        {
            let case = format!("{kind}: {what}");
            let answer = emulator
                .call(
                    "TagResource",
                    TAG_RESOURCE_INPUT_SCHEMA,
                    &TagResourceInput {
                        resource_arn: arn.clone(),
                        tags: written,
                    },
                )
                .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the tag write to be served, got {} with body {}",
                answer.status,
                answer.render()
            );
            let mut held = emulator.tags_of(&case, &arn).await;
            held.sort();
            let mut wanted: Vec<(String, String)> = expected
                .into_iter()
                .map(|(key, value)| (key.to_string(), value.to_string()))
                .collect();
            wanted.sort();
            assert_eq!(
                held, wanted,
                "case {case:?}: expected the set the writes so far left, got {held:?}"
            );
        }

        // Removing a key the resource does not hold leaves the set it already
        // was: the call is idempotent.
        let case = format!("{kind}: remove a key it does not hold");
        let answer = emulator
            .call(
                "UntagResource",
                UNTAG_RESOURCE_INPUT_SCHEMA,
                &UntagResourceInput {
                    resource_arn: arn.clone(),
                    tag_keys: vec!["never-written".to_string()],
                },
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: removing an absent key is a success, got {} with body {}",
            answer.status,
            answer.render()
        );
        let held = emulator.tags_of(&case, &arn).await;
        assert_eq!(
            held.len(),
            3,
            "case {case:?}: expected the three tags still there, got {held:?}"
        );

        // Removing keys it DOES hold removes exactly those, twice over for the
        // same keys.
        for round in ["first", "repeated"] {
            let case = format!("{kind}: remove two keys, {round} time");
            let answer = emulator
                .call(
                    "UntagResource",
                    UNTAG_RESOURCE_INPUT_SCHEMA,
                    &UntagResourceInput {
                        resource_arn: arn.clone(),
                        tag_keys: vec!["tier".to_string(), "owner".to_string()],
                    },
                )
                .await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected the removal to be served, got {} with body {}",
                answer.status,
                answer.render()
            );
            let held = emulator.tags_of(&case, &arn).await;
            assert_eq!(
                held,
                vec![("team".to_string(), "measurement".to_string())],
                "case {case:?}: expected only the key that was not removed, got {held:?}"
            );
        }

        // And removing the last key leaves the empty set the read started with.
        let case = format!("{kind}: remove the last key");
        let answer = emulator
            .call(
                "UntagResource",
                UNTAG_RESOURCE_INPUT_SCHEMA,
                &UntagResourceInput {
                    resource_arn: arn.clone(),
                    tag_keys: vec!["team".to_string()],
                },
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the removal to be served, got {} with body {}",
            answer.status,
            answer.render()
        );
        let held = emulator.tags_of(&case, &arn).await;
        assert!(
            held.is_empty(),
            "case {case:?}: expected the empty set again, got {held:?}"
        );
    }
}

/// `UntagResource`'s output is `Unit`, so its success is an EMPTY body — the
/// empty CBOR map, not a tag set and not an error document.
#[tokio::test]
async fn untag_resource_answers_an_empty_map() {
    let emulator = Emulator::new();
    for (kind, arn) in two_resources(&emulator).await {
        let case = format!("{kind}: the empty success body");
        let answer = emulator
            .call(
                "UntagResource",
                UNTAG_RESOURCE_INPUT_SCHEMA,
                &UntagResourceInput {
                    resource_arn: arn.clone(),
                    tag_keys: vec!["never-written".to_string()],
                },
            )
            .await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected HTTP 200, got {} with body {}",
            answer.status,
            answer.render()
        );
        answer.decodable_cbor(&case);
        // The definite-length CBOR map of zero entries is the single byte
        // `0xa0` (RFC 8949 section 3); an indefinite-length empty map is
        // `0xbf 0xff`.
        let body = answer.body_bytes();
        assert!(
            body == [0xa0] || body == [0xbf, 0xff],
            "case {case:?}: expected the empty CBOR map, got {}",
            answer.render()
        );
    }
}

/// An ARN the `@pattern` admits but no resource of this store wears is the
/// modelled `404` on all three tag operations — which is what keeps the
/// empty-tag-set success apart from a genuine miss.
#[tokio::test]
async fn an_arn_naming_no_resource_is_refused_not_found() {
    let emulator = Emulator::new();
    // One ARN per resource kind, each well-formed and naming nothing.
    let rows = [
        (
            "a revenue attribution ARN",
            attribution_arn(CATALOG, "ra-7c1d4e9b2a60f"),
        ),
        (
            "a marketplace revenue share ARN",
            share_arn(CATALOG, "mrs-7c1d4e9b2a60f"),
        ),
        // The same id in the OTHER catalog, which is a separate namespace.
        (
            "an attribution ARN in the other catalog",
            attribution_arn("AWS", "ra-0000000000001"),
        ),
    ];
    for (what, arn) in rows {
        for operation in ["ListTagsForResource", "TagResource", "UntagResource"] {
            let case = format!("{operation} on {what}");
            let answer = match operation {
                "ListTagsForResource" => {
                    emulator
                        .call(
                            operation,
                            LIST_TAGS_FOR_RESOURCE_INPUT_SCHEMA,
                            &ListTagsForResourceInput {
                                resource_arn: arn.clone(),
                            },
                        )
                        .await
                }
                "TagResource" => {
                    emulator
                        .call(
                            operation,
                            TAG_RESOURCE_INPUT_SCHEMA,
                            &TagResourceInput {
                                resource_arn: arn.clone(),
                                tags: vec![tag("team", "measurement")],
                            },
                        )
                        .await
                }
                _ => {
                    emulator
                        .call(
                            operation,
                            UNTAG_RESOURCE_INPUT_SCHEMA,
                            &UntagResourceInput {
                                resource_arn: arn.clone(),
                                tag_keys: vec!["team".to_string()],
                            },
                        )
                        .await
                }
            };
            assert_eq!(
                answer.status, 404,
                "case {case:?}: expected the modelled 404, got {} with body {}",
                answer.status,
                answer.render()
            );
            answer.decodable_cbor(&case);
            for expected in ["ResourceNotFoundException", "RESOURCE_NOT_FOUND", &arn] {
                assert!(
                    answer.mentions(expected),
                    "case {case:?}: expected {expected:?} in the refusal, got {}",
                    answer.render()
                );
            }
        }
    }
}
