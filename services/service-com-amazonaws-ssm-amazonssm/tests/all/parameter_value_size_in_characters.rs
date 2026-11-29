// SPDX-License-Identifier: CC0-1.0

//! The content size limit a tier holds a parameter value to, end to end over the front door.
//!
//! RULE under test: **a tier's content size limit is counted in CHARACTERS — the unit the
//! refusal of a value past it states ("Standard tier parameters support a maximum parameter
//! value of 4096 characters") — so a value of at most that many characters is stored and read
//! back whole however many bytes its UTF-8 encoding takes, and one character past it is
//! refused.**
//!
//! The rows differ along what the rule generalises over: the TIER the put is served in (the
//! standard tier and its published 4 KB limit, the advanced tier and its 8 KB one), the SIZE
//! of the value (one character inside the limit, exactly at it, one past it) and the WIDTH of
//! the characters filling it — one, two, three and four UTF-8 bytes each — so a value at the
//! limit is tested well past the limit in bytes. The limits are the published ones
//! (`smithy_query(query="doc", shape="PutParameterRequest", member="Tier")`: "Standard
//! parameters have a content size limit of 4 KB … Advanced parameters have a content size
//! limit of 8 KB").
//!
//! Every case goes through the front door a client uses — `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` and an `awsJson1_1` body. Nothing reaches into the
//! state struct: every read follows the put that stored the value it reports.

use serde_json::json;

use crate::parameter_store::{call, error_code, router};

/// The standard tier's published content size limit, in characters
/// (`smithy_query(query="doc", shape="PutParameterRequest", member="Tier")`: 4 KB).
const STANDARD_LIMIT: usize = 4 * 1024;

/// The advanced tier's published content size limit, in characters (same doc: 8 KB).
const ADVANCED_LIMIT: usize = 8 * 1024;

/// The tier a value over the standard limit is served in under `Intelligent-Tiering`: that
/// tier evaluates the request against the options "that require an advanced parameter",
/// content over 4 KB among them (same doc).
const TIER_ADVANCED: &str = "Advanced";

/// See [`TIER_ADVANCED`].
const TIER_STANDARD: &str = "Standard";

/// One filler character per UTF-8 width, so a value of `n` characters is `n`, `2n`, `3n` and
/// `4n` bytes in turn. None of them is part of a parameter reference ("You can't include
/// values wrapped in double brackets", same shape's `Value` doc), which is what a value may
/// not carry.
const FILLERS: &[(&str, char)] = &[
    ("one-byte", 'a'),
    ("two-byte", 'é'),
    ("three-byte", '€'),
    ("four-byte", '𝄞'),
];

/// RULE: at most the tier's limit in CHARACTERS is stored and reads back whole, whatever the
/// value's byte length; one character past it is refused and stores nothing.
#[tokio::test]
async fn a_tier_counts_its_content_limit_in_characters() {
    let router = router();

    // (the tier the put names, that tier's published limit in characters)
    let tiers: &[(&str, usize)] = &[
        (TIER_STANDARD, STANDARD_LIMIT),
        (TIER_ADVANCED, ADVANCED_LIMIT),
    ];

    for (tier, limit) in tiers {
        for (width, filler) in FILLERS {
            // One character inside the limit, exactly at it, and one past it: the published
            // bound and each side of it.
            for (size, served) in [(limit - 1, true), (*limit, true), (limit + 1, false)] {
                let case = format!("{tier} tier, {width} characters, {size} of them");
                let name = format!("/size/{tier}/{width}/{size}");
                let value: String = filler.to_string().repeat(size);
                let (status, body) = call(
                    &router,
                    "PutParameter",
                    &json!({
                        "Name": name,
                        "Type": "String",
                        "Value": value,
                        "Tier": tier,
                    }),
                )
                .await;
                if !served {
                    assert_eq!(
                        (status, error_code(&body).as_str()),
                        (400, "ValidationException"),
                        "case {case:?}: a value past the limit must be refused, got {status} \
                         {body}"
                    );
                    let (status, read) = call(&router, "GetParameter", &json!({ "Name": name }))
                        .await;
                    assert_eq!(
                        (status, error_code(&read).as_str()),
                        (400, "ParameterNotFound"),
                        "case {case:?}: the refused put must store nothing, got {status} {read}"
                    );
                    continue;
                }
                assert_eq!(
                    (status, body["Tier"].as_str(), body["Version"].as_i64()),
                    (200, Some(*tier), Some(1)),
                    "case {case:?}: a value within the limit must be served in the tier it \
                     named, got {status} {body}"
                );
                // The whole value reads back: nothing was truncated to fit a byte count.
                let (status, read) = call(&router, "GetParameter", &json!({ "Name": name })).await;
                let reported = read["Parameter"]["Value"].as_str().unwrap_or_default();
                assert_eq!(
                    (status, reported.chars().count(), reported == value),
                    (200, size, true),
                    "case {case:?}: expected the stored value of {size} characters \
                     ({} bytes) to read back whole, got {status} {}",
                    value.len(),
                    read["Parameter"]["Value"]
                        .as_str()
                        .map_or_else(|| "<no Value>".to_string(), |value| format!(
                            "{} characters / {} bytes",
                            value.chars().count(),
                            value.len()
                        ))
                );
            }
        }
    }
}

/// RULE, read through the tier the request does not name: `Intelligent-Tiering` weighs the
/// value against the standard tier's limit by the same count, so a value of more characters
/// than that limit is served in the advanced tier and one of the same byte length but fewer
/// characters stays standard.
#[tokio::test]
async fn intelligent_tiering_weighs_the_value_by_the_same_count() {
    let router = router();

    // (case, how many characters the value holds, the filler's width, the tier the put is
    // served in) — the pairs are chosen so the two-byte rows are the same BYTE length as the
    // one-byte rows above them and resolve differently.
    let rows: &[(&str, usize, char, &str)] = &[
        ("at the standard limit in one-byte characters", STANDARD_LIMIT, 'a', TIER_STANDARD),
        ("one character past it", STANDARD_LIMIT + 1, 'a', TIER_ADVANCED),
        (
            "half the standard limit in two-byte characters: the same bytes, half the count",
            STANDARD_LIMIT / 2,
            'é',
            TIER_STANDARD,
        ),
        (
            "past the standard limit in two-byte characters",
            STANDARD_LIMIT + 1,
            'é',
            TIER_ADVANCED,
        ),
    ];

    for (index, (case, size, filler, tier)) in rows.iter().enumerate() {
        let name = format!("/size/intelligent/{index}");
        let value: String = filler.to_string().repeat(*size);
        let (status, body) = call(
            &router,
            "PutParameter",
            &json!({
                "Name": name,
                "Type": "String",
                "Value": value,
                "Tier": "Intelligent-Tiering",
            }),
        )
        .await;
        assert_eq!(
            (status, body["Tier"].as_str()),
            (200, Some(*tier)),
            "case {case:?} ({size} characters, {} bytes): expected the {tier} tier, got \
             {status} {body}",
            value.len()
        );
        // The tier a put was served in is the parameter's, so a read reports it too.
        let (status, read) = call(&router, "GetParameter", &json!({ "Name": name })).await;
        assert_eq!(
            (status, read["Parameter"]["Value"].as_str() == Some(value.as_str())),
            (200, true),
            "case {case:?}: expected the value to read back whole, got {status} {}",
            read["Parameter"]["Value"]
                .as_str()
                .map_or(0, |value| value.chars().count())
        );
    }
}
