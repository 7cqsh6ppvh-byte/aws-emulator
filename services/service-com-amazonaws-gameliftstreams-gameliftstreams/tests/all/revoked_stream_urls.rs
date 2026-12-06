// SPDX-License-Identifier: CC0-1.0

//! A stream URL outlives the stream group that backs it, reported `REVOKED`.
//!
//! The rule, from the model: "if you delete the stream group or application that
//! backs the stream URL, this operation updates the status of the stream URL to
//! REVOKED" (`GetStreamUrl` documentation), for the reason the model declares for
//! that cause — "streamGroupDeleted: The stream group was deleted, which revoked the
//! stream URL" (`StreamUrlStatusReason`). So the stream URL record is still read,
//! with everything it names, once the group's own record is gone: the delete revokes
//! the stream URL, it does not destroy it.
//!
//! The table spans how a reader asks for those records — unfiltered, by `Status`, and
//! by `StreamGroupIdentifier` in both the bare-id and the ARN form a stream group is
//! named by — and how many stream URLs the deleted group handed out. Every wait polls
//! for the CONDITION it needs under one generous deadline.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::application_read_projection::poll_until_gone;
use super::control_plane_rules::{active_stream_group, application_ready_to_stream, error_code};
use super::stream_workflow::{as_label, call, emulator, text, REGION};

/// How many stream URLs the deleted group hands out before it is deleted: more than
/// one, so the reader below has to report a SET of revoked records rather than one.
const URLS_PER_GROUP: usize = 3;

/// `GET /streamurls<query>`, asserting the 200, answering the `Items`.
async fn list_stream_urls(router: &MultiServiceRouter, query: &str, case: &str) -> Vec<Value> {
    let (status, listed) = call(router, "GET", &format!("/streamurls{query}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ListStreamUrls 200, got {status} {listed}"
    );
    listed["Items"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected an Items list, got {listed}"))
        .clone()
}

/// The `StreamUrlId`s of a page, sorted, so two listings compare as sets.
fn ids_of(items: &[Value]) -> Vec<String> {
    let mut ids: Vec<String> = items
        .iter()
        .map(|item| item["StreamUrlId"].as_str().unwrap_or_default().to_string())
        .collect();
    ids.sort();
    ids
}

#[tokio::test]
async fn the_stream_urls_of_a_deleted_stream_group_are_reported_revoked() {
    let router = emulator();
    let (_, application) = application_ready_to_stream(&router, "revoked-url-app").await;

    // The group whose delete revokes its stream URLs, and a second group that keeps
    // serving — so the reader below has to tell one group's records from another's.
    let (group_id, group_arn) =
        active_stream_group(&router, "revoked-url-group", "gen5n_ultra", &application, 1).await;
    let (other_group, _) =
        active_stream_group(&router, "surviving-url-group", "gen5n_ultra", &application, 1).await;

    let mut created: Vec<Value> = Vec::new();
    for index in 0..URLS_PER_GROUP {
        let case = format!("stream URL {index} of the deleted group");
        let (status, url) = call(
            &router,
            "POST",
            &format!("/streamgroups/{group_id}/streamurls"),
            Some(json!({
                "ApplicationIdentifier": application,
                "Protocol": "WebRTC",
                "Locations": [REGION],
                "UrlExpiresAfterMinutes": 60,
                "UsageLimit": i64::try_from(index).unwrap_or(0) + 1,
                "Description": case,
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected CreateStreamUrl 201, got {status} {url}"
        );
        created.push(url);
    }
    let case = "a stream URL of the surviving group";
    let (status, surviving) = call(
        &router,
        "POST",
        &format!("/streamgroups/{other_group}/streamurls"),
        Some(json!({
            "ApplicationIdentifier": application,
            "Protocol": "WebRTC",
            "Locations": [REGION],
            "UrlExpiresAfterMinutes": 60,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected CreateStreamUrl 201, got {status} {surviving}"
    );
    let surviving_id = text(&surviving, "/StreamUrlId", case);

    let (status, answer) = call(&router, "DELETE", &format!("/streamgroups/{group_id}"), None).await;
    assert_eq!(
        status, 204,
        "DeleteStreamGroup: expected 204, got {status} {answer}"
    );
    // The group's own record is released by the clock; its stream URLs are not.
    poll_until_gone(
        &router,
        &format!("/streamgroups/{group_id}"),
        "the deleted stream group",
    )
    .await;

    let deleted_ids: Vec<String> = ids_of(&created);
    // (case, query) — every way a reader asks for those records.
    let queries = [
        ("no filter at all", String::new()),
        ("the REVOKED status filter", "?Status=REVOKED".to_string()),
        (
            "the deleted group by bare id",
            format!("?StreamGroupIdentifier={group_id}"),
        ),
        (
            "the deleted group by ARN",
            format!("?StreamGroupIdentifier={}", as_label(&group_arn)),
        ),
    ];
    for (case, query) in &queries {
        let items = list_stream_urls(&router, query, case).await;
        let listed = ids_of(&items);
        let expected: Vec<String> = if query.contains("StreamGroupIdentifier")
            || query.contains("Status=REVOKED")
        {
            // Both filters select exactly the deleted group's revoked records.
            deleted_ids.clone()
        } else {
            let mut all = deleted_ids.clone();
            all.push(surviving_id.clone());
            all.sort();
            all
        };
        assert_eq!(
            listed, expected,
            "case {case:?}: expected the revoked records to still be listed, got {items:?}"
        );
        for item in &items {
            let id = item["StreamUrlId"].as_str().unwrap_or_default().to_string();
            if !deleted_ids.contains(&id) {
                continue;
            }
            // Each record keeps its status reason and every resource it names.
            let created = created
                .iter()
                .find(|url| url["StreamUrlId"].as_str() == Some(id.as_str()))
                .expect("the listed record is one of the created ones");
            assert_eq!(
                (
                    item["Status"].as_str(),
                    item["StatusReason"].as_str(),
                    item["StreamGroupArn"].as_str(),
                    item["ApplicationArn"].as_str(),
                    item["UsageLimit"].as_i64(),
                ),
                (
                    Some("REVOKED"),
                    Some("streamGroupDeleted"),
                    Some(group_arn.as_str()),
                    created["ApplicationArn"].as_str(),
                    created["UsageLimit"].as_i64(),
                ),
                "case {case:?}: the record of {id} must keep what it named, got {item}"
            );
        }
    }

    // The surviving group's stream URL is untouched by the other group's delete.
    let items = list_stream_urls(
        &router,
        &format!("?StreamGroupIdentifier={other_group}"),
        "the surviving group",
    )
    .await;
    assert_eq!(
        items.len(),
        1,
        "the surviving group keeps its own stream URL, got {items:?}"
    );
    assert_eq!(
        items[0]["Status"].as_str(),
        Some("ACTIVE"),
        "the surviving group's stream URL stays usable, got {items:?}"
    );

    // And each revoked record still reads back through GetStreamUrl, by the group it
    // names — the group's record being gone is not a missing stream URL.
    for id in &deleted_ids {
        let (status, read) = call(
            &router,
            "GET",
            &format!("/streamgroups/{group_id}/streamurls/{id}"),
            None,
        )
        .await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (200, ""),
            "case {id:?}: expected GetStreamUrl to report the revoked record, got {status} {read}"
        );
        assert_eq!(
            (read["Status"].as_str(), read["StatusReason"].as_str()),
            (Some("REVOKED"), Some("streamGroupDeleted")),
            "case {id:?}: expected REVOKED/streamGroupDeleted, got {read}"
        );
    }
}
