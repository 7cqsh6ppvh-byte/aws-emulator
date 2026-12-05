// SPDX-License-Identifier: CC0-1.0

//! What one response of a monitor-template listing carries when the region holds
//! both provenances: the catalog the SERVICE publishes, in full, BESIDE a page of
//! the resources the ACCOUNT created — end to end over the restJson1 wire.
//!
//! The resources AWS provides are no collection of the account's: every account
//! and every region reads the same catalog, no caller adds to it or removes from
//! it, and nothing in it names a place a caller could resume at. So `MaxResults`
//! and `NextToken` walk what the account created, and a response reports the
//! catalog beside the page it cuts — which is why a client that creates a group
//! and lists with a page size smaller than the catalog is still handed the group
//! it just created.
//!
//! The suites are TABLES over what the rule generalises over: the COLLECTION
//! (both listings that report a published catalog — the alarm template groups and
//! the alarm templates inside them), the page size asked for (one, two, a size
//! that divides what the account holds unevenly, a size past everything stored,
//! and none at all) and how many resources the account created.
//! `managed_monitor_catalog.rs` is about the catalog's own content;
//! `shared_page_size_rule.rs` about the page size every paginated operation of
//! this service reads.
//!
//! Every test drives the service the way a client does, through
//! `MultiServiceRouter::dispatch`, so what is asserted is the emulator's wire
//! behaviour rather than an internal function's return value.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloud_watch_alarm_template_listing::required_members;
use crate::support::{account_owned, create_in, is_aws_provided, GROUPS, TEMPLATES};
use crate::wire::{call_in_region, medialive, DEFAULT_REGION};

/// One monitor-template collection: the two listings whose response carries a
/// published catalog beside its page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Collection {
    /// `ListCloudWatchAlarmTemplateGroups` (`smithy_query(query="operation",
    /// operation="ListCloudWatchAlarmTemplateGroups")`: GET
    /// /prod/cloudwatch-alarm-template-groups).
    Groups,
    /// `ListCloudWatchAlarmTemplates` (`smithy_query(query="operation",
    /// operation="ListCloudWatchAlarmTemplates")`: GET
    /// /prod/cloudwatch-alarm-templates).
    Templates,
}

impl Collection {
    /// The collection's URI.
    fn uri(self) -> &'static str {
        match self {
            Self::Groups => GROUPS,
            Self::Templates => TEMPLATES,
        }
    }

    /// The member the listing reports its page in (the `jsonName` of the
    /// operation's output list member).
    fn member(self) -> &'static str {
        match self {
            Self::Groups => "cloudWatchAlarmTemplateGroups",
            Self::Templates => "cloudWatchAlarmTemplates",
        }
    }
}

/// One listing of `collection` in [`DEFAULT_REGION`], with `query` appended
/// verbatim: the summaries it reported and the `NextToken` beside them.
async fn list(
    router: &MultiServiceRouter,
    case: &str,
    collection: Collection,
    query: &str,
) -> (Vec<Value>, Option<String>) {
    let uri = format!("{}{query}", collection.uri());
    let (status, body) = call_in_region(router, DEFAULT_REGION, "GET", &uri, None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GET {uri} to be served, got {status}: {body}"
    );
    let page = body[collection.member()]
        .as_array()
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a {} list, got {body}",
                collection.member()
            )
        });
    let token = body["nextToken"].as_str().map(ToString::to_string);
    (page, token)
}

/// Create `count` resources of `collection` in [`DEFAULT_REGION`], answering the
/// names they were created with, in creation order.
///
/// A template lives in a group, so a template row creates one group of the
/// account's own first and puts every template in it. That group is an entry of
/// the GROUP collection and not of this one, which is why each suite below counts
/// the account's entries of the collection it is actually listing.
async fn create(
    router: &MultiServiceRouter,
    case: &str,
    collection: Collection,
    count: usize,
) -> Vec<String> {
    let group = if collection == Collection::Templates {
        let (status, created) =
            create_in(router, DEFAULT_REGION, json!({ "name": "host-group" })).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected the host group to be created, got {status}: {created}"
        );
        created["id"].as_str().unwrap_or_default().to_string()
    } else {
        String::new()
    };

    let mut names: Vec<String> = Vec::new();
    for index in 0..count {
        // Zero-padded, so the names sort in the order the ids were minted and a
        // page of the first `n` entries is known without reading it back.
        let name = format!("probe-{index:03}");
        let (status, created) = match collection {
            Collection::Groups => {
                create_in(router, DEFAULT_REGION, json!({ "name": name.clone() })).await
            }
            Collection::Templates => {
                let mut body = required_members(&name);
                body["groupIdentifier"] = json!(group);
                call_in_region(router, DEFAULT_REGION, "POST", TEMPLATES, Some(body)).await
            }
        };
        assert_eq!(
            status, 201,
            "case {case:?}: expected {name:?} to be created, got {status}: {created}"
        );
        names.push(name);
    }
    names
}

/// The `name` of every summary the ACCOUNT owns, in the order the listing
/// reported them.
fn own_names(page: &[Value]) -> Vec<String> {
    account_owned(page)
        .iter()
        .map(|summary| summary["name"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// How many published entries a listing of `collection` reports to an account
/// that has created nothing — the catalog's size, read through the wire rather
/// than written down here, so these suites do not pin the catalog's content (that
/// is `managed_monitor_catalog.rs`'s subject).
async fn catalog_size(collection: Collection) -> usize {
    let router = medialive();
    let (page, _) = list(&router, "the catalog alone", collection, "").await;
    page.iter()
        .filter(|summary| is_aws_provided(summary))
        .count()
}

/// Rule: one response of a monitor-template listing reports the published catalog
/// in FULL beside at most `MaxResults` of the resources the account created, so a
/// resource the account just created is reported by the very next listing however
/// small the page it asks for is, and a token is handed out only while entries of
/// the ACCOUNT's own collection are left over.
///
/// The rows differ along the collection, the number of resources the account
/// holds and the page size asked for — page sizes far below the catalog's size, a
/// size that divides what the account holds unevenly, a size above everything
/// stored, and no size at all.
#[tokio::test]
async fn the_published_catalog_is_reported_beside_the_page_of_the_accounts_own() {
    for collection in [Collection::Groups, Collection::Templates] {
        let published = catalog_size(collection).await;
        assert!(
            published > 2,
            "setup: expected {collection:?} to publish a catalog larger than the page sizes \
             below, got {published}"
        );

        // (how many the account creates, the page size asked for)
        let rows: [(usize, Option<usize>); 6] = [
            (1, Some(1)),
            (1, Some(2)),
            (3, Some(1)),
            (3, Some(2)),
            (3, None),
            (3, Some(published + 7)),
        ];

        for (count, page_size) in rows {
            let case = format!("{collection:?}, {count} created, maxResults={page_size:?}");
            let router = medialive();
            let created = create(&router, &case, collection, count).await;

            let query = page_size.map_or(String::new(), |size| format!("?maxResults={size}"));
            let (page, token) = list(&router, &case, collection, &query).await;

            // The catalog, whatever the page size: it is not the collection the
            // size cuts.
            let reported_published = page
                .iter()
                .filter(|summary| is_aws_provided(summary))
                .count();
            assert_eq!(
                reported_published, published,
                "case {case:?}: expected all {published} published entries beside the page, \
                 got {reported_published}"
            );

            // The account's own, cut at the size asked for: the page carries the
            // first `maxResults` of them, in the order their ids were minted.
            let cut_at = page_size.unwrap_or(count);
            let on_page = count.min(cut_at);
            let own = own_names(&page);
            assert_eq!(
                own,
                created[..on_page].to_vec(),
                "case {case:?}: expected the first {on_page} of the account's own entries, \
                 in mint order, got {own:?}"
            );
            assert_eq!(
                token.is_some(),
                count > cut_at,
                "case {case:?}: expected a token only while the account has entries left over, \
                 got {token:?}"
            );
        }
    }
}

/// Rule: `NextToken` walks the account's own collection and the catalog travels
/// with the page that starts the walk, so a client paging the whole listing is
/// handed every resource exactly once — each published entry once, each of the
/// account's own once.
///
/// The rows differ along the collection and the page size the walk is cut at,
/// which is what the rule generalises over.
#[tokio::test]
async fn paging_the_whole_listing_reports_every_resource_exactly_once() {
    for collection in [Collection::Groups, Collection::Templates] {
        let published = catalog_size(collection).await;

        for page_size in [1usize, 2, 4] {
            let case = format!("{collection:?}, maxResults={page_size}");
            let router = medialive();
            let created = create(&router, &case, collection, 5).await;
            // The group a template row creates to hold its templates is an entry
            // of the GROUP collection, so what this walk must report is what was
            // created in the collection being listed.
            let own_entries = created.len();

            let mut seen: Vec<String> = Vec::new();
            let mut token: Option<String> = None;
            let mut pages = 0;
            loop {
                let mut query = format!("?maxResults={page_size}");
                if let Some(next) = &token {
                    query.push_str(&format!("&nextToken={next}"));
                }
                let (page, next) = list(&router, &case, collection, &query).await;
                for summary in &page {
                    seen.push(summary["id"].as_str().unwrap_or_default().to_string());
                }
                pages += 1;
                assert!(
                    pages <= 32,
                    "case {case:?}: expected the walk to terminate, got {pages} pages"
                );
                token = next;
                if token.is_none() {
                    break;
                }
            }

            let mut unique = seen.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(
                unique.len(),
                seen.len(),
                "case {case:?}: expected no resource twice across the walk, got {seen:?}"
            );
            let own = seen
                .iter()
                .filter(|id| !id.starts_with(crate::support::AWS_PROVIDED_ID_PREFIX))
                .count();
            assert_eq!(
                own, own_entries,
                "case {case:?}: expected the account's {own_entries} entries once each, \
                 got {own} across {seen:?}"
            );
            assert_eq!(
                seen.len() - own,
                published,
                "case {case:?}: expected the published catalog exactly once across the walk, \
                 got {} published entries",
                seen.len() - own
            );
        }
    }
}
