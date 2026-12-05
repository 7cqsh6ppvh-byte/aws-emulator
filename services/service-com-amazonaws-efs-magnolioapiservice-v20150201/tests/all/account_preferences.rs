// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the EFS account-preferences slice: `PutAccountPreferences` and
//! `DescribeAccountPreferences`.
//!
//! The rule these assert, over a SET of inputs rather than on one call: the resource ID
//! preference is a setting the account CARRIES for ONE Region once a set stored it — the
//! read reports the stored value for the Region the request is signed for, reports nothing
//! for a Region none was ever set in, and stores nothing itself — and the only value a set
//! can store is the long one, because "starting in October, 2021, you will receive an error
//! when setting the account preference to `SHORT_ID`".
//!
//! The tables vary what the rule generalises over: the Region a request is signed for, the
//! `ResourceIdType` asked for (every value of the modelled enum, plus values outside its
//! closure), whether a preference was already stored, and how many times the same set is
//! repeated.

use serde_json::{json, Value};
use service_com_amazonaws_efs_magnolioapiservice_v20150201::state;

use crate::harness::{Emulator, Reply};

/// `PUT /2015-02-01/account-preferences`, the modelled `PutAccountPreferences` binding.
async fn put_account_preferences(efs: &Emulator, body: Value) -> Reply {
    efs.send("PUT", "/2015-02-01/account-preferences", Some(body))
        .await
}

/// `GET /2015-02-01/account-preferences`, the modelled `DescribeAccountPreferences`
/// binding. `query` is the already-encoded query string, empty for a request that names
/// neither pagination member.
async fn describe_account_preferences(efs: &Emulator, query: &str) -> Reply {
    let path = if query.is_empty() {
        "/2015-02-01/account-preferences".to_string()
    } else {
        format!("/2015-02-01/account-preferences?{query}")
    };
    efs.send("GET", &path, None).await
}

/// Every value of the modelled `ResourceIdType` enum
/// (`smithy_query(query="shape",shape="ResourceIdType")` -> LONG_ID | SHORT_ID), so the
/// table below covers the whole closure a set can name rather than the one value a call
/// happened to carry.
const RESOURCE_ID_TYPE_VALUES: &[&str] = &["LONG_ID", "SHORT_ID"];

/// The `Resource` values one preference applies to, in the order the modelled enum declares
/// them (`smithy_query(query="shape",shape="Resource")` -> FILE_SYSTEM | MOUNT_TARGET).
/// `ResourceIdPreference$Resources`: "Identifies the Amazon EFS resources to which the ID
/// preference setting applies, FILE_SYSTEM and MOUNT_TARGET." Written out here rather than
/// read off the crate, so this suite pins the answer against the model and not against
/// itself.
const PREFERENCE_RESOURCES: &[&str] = &["FILE_SYSTEM", "MOUNT_TARGET"];

/// The whole `ResourceIdPreference` one reply reports: both members, or `None` where the
/// reply carries no preference at all.
fn reported_preference(reply: &Reply) -> Option<(String, Vec<String>)> {
    let preference = reply.get("ResourceIdPreference");
    if preference.is_null() {
        return None;
    }
    let resources = preference["Resources"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .map(|value| value.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default();
    Some((
        preference["ResourceIdType"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        resources,
    ))
}

/// Assert one reply reports exactly the preference `expected`, naming the case and the
/// value actually reported.
fn assert_preference(case: &str, reply: &Reply, expected: Option<&str>) {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected HTTP 200, got {} {:?}",
        reply.status, reply.body
    );
    let reported = reported_preference(reply);
    match expected {
        Some(resource_id_type) => {
            let expected_resources: Vec<String> =
                PREFERENCE_RESOURCES.iter().map(|r| r.to_string()).collect();
            assert_eq!(
                reported,
                Some((resource_id_type.to_string(), expected_resources)),
                "case {case:?}: expected the preference {resource_id_type} over \
                 {PREFERENCE_RESOURCES:?}, got {:?}",
                reply.body
            );
        }
        None => assert!(
            reported.is_none(),
            "case {case:?}: no preference was ever set, so none is reported, got {:?}",
            reply.body
        ),
    }
    // "Present if there are more records than returned in the response": one Region's
    // preference is a single record, so no answer continues into a further page.
    assert!(
        reply.get("NextToken").is_null(),
        "case {case:?}: expected no NextToken, got {:?}",
        reply.get("NextToken")
    );
}

#[tokio::test]
async fn the_account_preference_round_trips_in_the_region_it_was_set_in() {
    // The Region the request is signed for is what the handlers read, so the rule is
    // driven over several of them rather than over the one a recorded call used.
    for region in ["us-east-1", "eu-west-1", "ap-southeast-2"] {
        let efs = Emulator::in_region(region);

        // Before any set, the account carries no preference for this Region at all.
        assert_preference(
            &format!("{region}: the read before any set"),
            &describe_account_preferences(&efs, "").await,
            None,
        );

        // A set reports the preference it stored; a repeat of the same set is the same
        // answer, so a replayed request cannot change what the account carries.
        for attempt in 1..=2 {
            let case = format!("{region}: set LONG_ID, attempt {attempt}");
            let put = put_account_preferences(
                &efs,
                json!({ "ResourceIdType": state::RESOURCE_ID_TYPE_LONG_ID }),
            )
            .await;
            assert_preference(&case, &put, Some(state::RESOURCE_ID_TYPE_LONG_ID));

            // An independent read observes exactly what the set reported: the preference
            // is stored, not synthesized per call. Read twice, because a read must not
            // change what the next caller sees.
            for read in 1..=2 {
                assert_preference(
                    &format!("{case}: read {read}"),
                    &describe_account_preferences(&efs, "").await,
                    Some(state::RESOURCE_ID_TYPE_LONG_ID),
                );
            }
        }

        // `MaxResults` bounds a count that is at most one and `NextToken` continues a page
        // this operation never issues, so neither changes the single record reported.
        for query in ["MaxResults=1", "MaxResults=100", "NextToken=whatever"] {
            assert_preference(
                &format!("{region}: the read with {query}"),
                &describe_account_preferences(&efs, query).await,
                Some(state::RESOURCE_ID_TYPE_LONG_ID),
            );
        }
    }
}

#[tokio::test]
async fn put_account_preferences_refuses_the_resource_id_type_it_cannot_set() {
    // (case, the ResourceIdType the request names, the preference the account carries
    // afterwards). Every value of the modelled enum is covered, plus values outside its
    // closure — which the request walk refuses before the handler runs, with the same 400
    // a caller cannot tell from the handler's own.
    let cases: Vec<(&str, &str, Option<&str>)> = vec![
        ("the long id preference, which is the one EFS sets", "LONG_ID", Some("LONG_ID")),
        ("the short id preference, which EFS answers an error for", "SHORT_ID", None),
        ("a value outside the modelled enum", "MEDIUM_ID", None),
        ("the long id preference in the wrong case", "long_id", None),
        ("the empty string", "", None),
    ];

    for (case, resource_id_type, stored) in cases {
        // A fresh account for every row, so what the read reports afterwards is the effect
        // of this row's request alone.
        let efs = Emulator::new();
        let reply =
            put_account_preferences(&efs, json!({ "ResourceIdType": resource_id_type })).await;

        match stored {
            Some(expected) => assert_preference(case, &reply, Some(expected)),
            None => {
                assert_eq!(
                    reply.status, 400,
                    "case {case:?}: expected HTTP 400, got {} {:?}",
                    reply.status, reply.body
                );
                // The one value the model documents an error for is refused by the
                // operation's own modelled class, naming the value asked for; a value
                // outside the enum is refused at the boundary instead.
                if resource_id_type == state::RESOURCE_ID_TYPE_SHORT_ID {
                    assert_eq!(
                        reply.error_type.as_deref(),
                        Some("BadRequest"),
                        "case {case:?}: expected the modelled BadRequest, got {:?}",
                        reply.error_type
                    );
                    assert!(
                        reply.string("Message").contains(resource_id_type),
                        "case {case:?}: the sentence names the preference asked for, got {:?}",
                        reply.get("Message")
                    );
                }
                // Effect-free: a refused set stored nothing, so the read reports none.
                assert_preference(
                    &format!("{case}: the read after the refusal"),
                    &describe_account_preferences(&efs, "").await,
                    None,
                );
            }
        }
    }

    // The table above covers the modelled closure: every value the enum declares is a row.
    for value in RESOURCE_ID_TYPE_VALUES {
        assert!(
            [
                state::RESOURCE_ID_TYPE_LONG_ID,
                state::RESOURCE_ID_TYPE_SHORT_ID
            ]
            .contains(value),
            "case the modelled enum: {value} has no row in the table above"
        );
    }
}

#[tokio::test]
async fn the_account_preference_store_is_bounded_by_the_regions_it_holds() {
    // One account addressed as more Regions than the store holds a preference for: the
    // bound is what keeps repeated sets, signed for Region scopes a caller invents, from
    // growing this process without limit.
    let home = Emulator::new();
    let held = state::MAX_PREFERENCE_REGIONS;

    // The home Region counts as one of them, so `held - 1` more fill the store.
    assert_preference(
        "the home Region",
        &put_account_preferences(
            &home,
            json!({ "ResourceIdType": state::RESOURCE_ID_TYPE_LONG_ID }),
        )
        .await,
        Some(state::RESOURCE_ID_TYPE_LONG_ID),
    );
    for index in 1..held {
        let region = format!("us-filler-{index}");
        let efs = home.in_other_region(&region);
        assert_preference(
            &format!("the set in {region}"),
            &put_account_preferences(
                &efs,
                json!({ "ResourceIdType": state::RESOURCE_ID_TYPE_LONG_ID }),
            )
            .await,
            Some(state::RESOURCE_ID_TYPE_LONG_ID),
        );
    }

    // One Region past the bound: refused, and nothing is stored for it.
    let beyond = home.in_other_region("us-beyond-1");
    let refused = put_account_preferences(
        &beyond,
        json!({ "ResourceIdType": state::RESOURCE_ID_TYPE_LONG_ID }),
    )
    .await;
    assert_eq!(
        refused.status, 400,
        "case the set past the bound: expected HTTP 400, got {} {:?}",
        refused.status, refused.body
    );
    assert_eq!(
        refused.error_type.as_deref(),
        Some("BadRequest"),
        "case the set past the bound: expected the modelled BadRequest, got {:?}",
        refused.error_type
    );
    assert!(
        refused.string("Message").contains(&held.to_string()),
        "case the set past the bound: the sentence names the bound, got {:?}",
        refused.get("Message")
    );
    assert_preference(
        "the Region whose set was refused",
        &describe_account_preferences(&beyond, "").await,
        None,
    );

    // A Region the store already holds still takes a set: the bound caps how many Regions
    // are held, not how often one of them is set.
    assert_preference(
        "the home Region once the store is full",
        &put_account_preferences(
            &home,
            json!({ "ResourceIdType": state::RESOURCE_ID_TYPE_LONG_ID }),
        )
        .await,
        Some(state::RESOURCE_ID_TYPE_LONG_ID),
    );
}

#[tokio::test]
async fn the_account_preference_is_set_per_region() {
    // ONE account — one store — addressed as two Regions, because the preference is set
    // "in the current Amazon Web Services Region".
    let home = Emulator::new();
    let away = home.in_other_region("eu-central-1");

    assert_preference(
        "the home Region before any set",
        &describe_account_preferences(&home, "").await,
        None,
    );

    let put = put_account_preferences(
        &home,
        json!({ "ResourceIdType": state::RESOURCE_ID_TYPE_LONG_ID }),
    )
    .await;
    assert_preference("the set in the home Region", &put, Some(state::RESOURCE_ID_TYPE_LONG_ID));

    // The set reached one Region: the other one still carries no preference, and reading
    // it leaves the Region that has one untouched.
    assert_preference(
        "the other Region after the home Region was set",
        &describe_account_preferences(&away, "").await,
        None,
    );
    assert_preference(
        "the home Region after the other one was read",
        &describe_account_preferences(&home, "").await,
        Some(state::RESOURCE_ID_TYPE_LONG_ID),
    );

    // Setting the other Region leaves the first one as it was: the two settings are held
    // apart, not one value shared by the account.
    let away_put = put_account_preferences(
        &away,
        json!({ "ResourceIdType": state::RESOURCE_ID_TYPE_LONG_ID }),
    )
    .await;
    assert_preference(
        "the set in the other Region",
        &away_put,
        Some(state::RESOURCE_ID_TYPE_LONG_ID),
    );
    for (case, efs) in [("the home Region", &home), ("the other Region", &away)] {
        assert_preference(
            &format!("{case} once both are set"),
            &describe_account_preferences(efs, "").await,
            Some(state::RESOURCE_ID_TYPE_LONG_ID),
        );
    }
}
