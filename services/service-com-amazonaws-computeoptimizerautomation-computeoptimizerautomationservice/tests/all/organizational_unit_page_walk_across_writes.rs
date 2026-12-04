// SPDX-License-Identifier: CC0-1.0

//! The pages of ONE `ListOrganizationalUnits` walk across a write to the
//! organization hierarchy.
//!
//! The rule under test: a listing whose sequence is re-derived on every call and
//! ordered by a key its items carry resumes a walk at the first item whose key
//! sorts AFTER the last key the previous page reported — the `nextToken` names
//! the item the page stopped after, not a count off the front. The nodes this
//! listing reports are the organization root and its OUs, read per call from the
//! Organizations control plane ("the operation returns the organization root and
//! every OU",
//! `smithy_query(query="doc",shape="ListOrganizationalUnitsRequest",member="organizationalUnitIds")`),
//! and that control plane can both lengthen and shorten the sequence anywhere in
//! the middle: an OU created there lands wherever its id sorts, an OU deleted
//! there vanishes from wherever it sat. So a write performed between two pages of
//! one walk, wherever in the sequence it lands, must leave the walk reporting each
//! node at most once and skipping no node that outlives the write.
//!
//! The rows span what the rule generalises over: the kind of write (one that
//! LENGTHENS the sequence and one that SHORTENS it), where it lands relative to
//! the cursor (inside the prefix the walk already served, on the cursor's own
//! node, after it, and past the end of the sequence), the page size the walk is
//! driven at, and whether the walk is over every node or over a selection of
//! them.
//!
//! Every case drives the service the way a client does — an awsJson1_0 `POST /`
//! through the same [`MultiServiceRouter`] the emulator binary mounts — using the
//! harness `automation_rule_lifecycle` owns. The hierarchy itself is written where
//! the Organizations control plane writes it, because the root and the OUs are
//! records THAT service owns and this one only reads
//! (`state::OrganizationHierarchy`).

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_computeoptimizerautomation_computeoptimizerautomationservice::state as automation_state;
use service_com_amazonaws_organizations_awsorganizationsv20161128::state as organizations_state;
use smithy_server_runtime::MultiServiceRouter;

use crate::automation_rule_lifecycle::{call_ok, emulator_with_engine, is_next_token, member};

/// The OU id suffixes the baseline organization holds, spaced so a write can land
/// before the first of them, between any two and after the last. Each is eight
/// digits, which `OrganizationalUnitId`'s pattern admits as the segment after the
/// root suffix (`^(r-[0-9a-z]{4,32}|ou-[0-9a-z]{4,32}-[a-z0-9]{8,32})$`,
/// `smithy_query(query="shape",shape="OrganizationalUnitId")`).
const BASELINE: [&str; 3] = ["20000000", "40000000", "60000000"];

/// A ceiling on the pages of one walk, so a non-advancing token fails a case
/// instead of hanging it.
const MAX_PAGES: usize = 20;

/// A page size above every total these cases leave, inside this operation's
/// modelled `range(min: 1, max: 1000)`, so one request serves the whole sequence.
const WHOLE_LISTING: i32 = 100;

/// The organization these cases walk, as the Organizations control plane minted
/// it: the root's id, and the middle segment every OU id under it carries.
#[derive(Debug, Clone)]
struct Organization {
    root_id: String,
    root_suffix: String,
}

impl Organization {
    /// The id an OU with suffix `suffix` has under this root.
    fn unit_id(&self, suffix: &str) -> String {
        format!("ou-{}-{suffix}", self.root_suffix)
    }
}

/// A write to the hierarchy a case performs between two pages of one walk, named
/// by the OU id suffix it lands at.
#[derive(Debug, Clone, Copy)]
enum Write {
    /// `organizations:CreateOrganizationalUnit`: a node the sequence gains,
    /// wherever its id sorts.
    Create(&'static str),
    /// `organizations:DeleteOrganizationalUnit`: a node the sequence loses,
    /// wherever it sat.
    Delete(&'static str),
}

/// Create the organization every case starts from: a root with the [`BASELINE`]
/// OUs directly under it.
///
/// A test PRECONDITION written where the Organizations control plane writes it, so
/// this suite needs no second service mounted; the ids, paths and ARNs are the
/// ones that store's own writers mint, so the fixture describes a hierarchy
/// `CreateOrganizationalUnit` could have produced. The OU ids are chosen rather
/// than minted because a case has to know which of them a write sorts before.
fn seed_organization(engine: &Arc<engine::InMemoryEngine>) -> Organization {
    let organizations = organizations_state::service_state(&**engine)
        .expect("the engine bears the Organizations store");
    let root = {
        let mut guard = organizations.lock();
        guard.create_organization(organizations_state::DEFAULT_FEATURE_SET);
        guard
            .root()
            .expect("a created organization has a root")
            .clone()
    };
    let organization = Organization {
        root_id: root.id.clone(),
        root_suffix: root.suffix().to_string(),
    };
    for suffix in BASELINE {
        store_unit(engine, &organization, suffix);
    }
    organization
}

/// Store one OU with suffix `suffix` directly under the root, and answer its id.
fn store_unit(
    engine: &Arc<engine::InMemoryEngine>,
    organization: &Organization,
    suffix: &str,
) -> String {
    let organizations = organizations_state::service_state(&**engine)
        .expect("the engine bears the Organizations store");
    let mut guard = organizations.lock();
    let organization_id = guard
        .organization
        .as_ref()
        .expect("a created organization has a record")
        .id
        .clone();
    let id = organization.unit_id(suffix);
    let path = guard
        .path_under(&organization.root_id, &id)
        .expect("the root has a path in the organization");
    guard.insert_organizational_unit(organizations_state::OrganizationalUnitRecord {
        arn: engine::emulator_arn(
            organizations_state::ARN_SERVICE,
            organizations_state::ARN_REGION,
            &format!("ou/{organization_id}/{id}"),
        ),
        id: id.clone(),
        name: format!("page-walk-ou-{suffix}"),
        parent_id: organization.root_id.clone(),
        path,
        tags: Vec::new(),
    });
    id
}

/// Perform `write` on the hierarchy, and answer the OU id it landed at.
fn perform(
    engine: &Arc<engine::InMemoryEngine>,
    organization: &Organization,
    write: Write,
    case: &str,
) -> String {
    match write {
        Write::Create(suffix) => store_unit(engine, organization, suffix),
        Write::Delete(suffix) => {
            let id = organization.unit_id(suffix);
            let organizations = organizations_state::service_state(&**engine)
                .expect("the engine bears the Organizations store");
            let removed = organizations.lock().remove_organizational_unit(&id);
            assert!(
                removed.is_some(),
                "case {case:?}: the baseline holds {id:?} to delete"
            );
            id
        }
    }
}

/// Where a node sits in the order this listing reports its nodes: the
/// organization root leads, because it is the parent of everything else, and the
/// OUs follow in ascending id order.
fn position<'a>(root_id: &str, node_id: &'a str) -> (u8, &'a str) {
    if node_id == root_id {
        (0, "")
    } else {
        (1, node_id)
    }
}

/// The node ids one response reports, in the order it reported them.
fn nodes_of(body: &Value) -> Vec<String> {
    member(body, "organizationalUnits")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|node| {
            node.get("organizationalUnitId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

/// One page of the listing, as `(the node ids it reported, the token it minted)`.
async fn page(
    router: &MultiServiceRouter,
    selection: Option<&[String]>,
    page_size: usize,
    token: Option<&str>,
    case: &str,
) -> (Vec<String>, Option<String>) {
    let mut request = json!({"maxResults": page_size});
    if let Some(ids) = selection {
        request["organizationalUnitIds"] = json!(ids);
    }
    if let Some(token) = token {
        request["nextToken"] = json!(token);
    }
    let body = call_ok(router, "ListOrganizationalUnits", &request, case).await;
    let minted = body
        .get("nextToken")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    if let Some(token) = &minted {
        assert!(
            is_next_token(token),
            "case {case:?}: nextToken must match ^[A-Za-z0-9+/=]+$, got {token:?}"
        );
    }
    (nodes_of(&body), minted)
}

/// Every node the listing reports right now, in one page.
async fn whole_listing(
    router: &MultiServiceRouter,
    selection: Option<&[String]>,
    case: &str,
) -> Vec<String> {
    let mut request = json!({"maxResults": WHOLE_LISTING});
    if let Some(ids) = selection {
        request["organizationalUnitIds"] = json!(ids);
    }
    let body = call_ok(router, "ListOrganizationalUnits", &request, case).await;
    assert!(
        body.get("nextToken").is_none(),
        "case {case:?}: a page of {WHOLE_LISTING} must serve the whole sequence, got {body}"
    );
    nodes_of(&body)
}

/// Walk the rest of one walk from `token`, and assert what the whole walk
/// reported: the nodes the first page served, then the nodes the sequence now
/// holds that sort after the one it stopped after — each node once, in the
/// listing's own order.
async fn assert_walk_is_one_window(
    router: &MultiServiceRouter,
    organization: &Organization,
    selection: Option<&[String]>,
    page_size: usize,
    first: Vec<String>,
    token: String,
    case: &str,
) {
    let stopped_after = first
        .last()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the first page reports nodes"));

    let mut served = first.clone();
    let mut next = Some(token);
    let mut pages = 1usize;
    while let Some(token) = next {
        let (nodes, minted) = page(router, selection, page_size, Some(&token), case).await;
        assert!(
            nodes.len() <= page_size,
            "case {case:?}: a page holds at most {page_size} nodes, got {nodes:?}"
        );
        served.extend(nodes);
        next = minted;
        pages += 1;
        assert!(
            pages <= MAX_PAGES,
            "case {case:?}: the walk must terminate, served {served:?} over {pages} pages"
        );
    }

    let after = position(&organization.root_id, &stopped_after);
    let remaining: Vec<String> = whole_listing(router, selection, case)
        .await
        .into_iter()
        .filter(|node| position(&organization.root_id, node) > after)
        .collect();
    let expected: Vec<String> = first.iter().cloned().chain(remaining).collect();
    assert_eq!(
        served, expected,
        "case {case:?}: a walk whose hierarchy was written to between its pages must report the \
         nodes after {stopped_after:?} once each; expected {expected:?}, got {served:?}"
    );

    let mut once = served.clone();
    once.sort();
    once.dedup();
    assert_eq!(
        once.len(),
        served.len(),
        "case {case:?}: no node may be served twice in one walk, got {served:?}"
    );
    assert!(
        served
            .windows(2)
            .all(|pair| position(&organization.root_id, &pair[0])
                < position(&organization.root_id, &pair[1])),
        "case {case:?}: the walk reports its nodes in the listing's one order — the root, then \
         the OUs by id — got {served:?}"
    );
}

/// A write to the organization hierarchy between two pages of one walk leaves the
/// walk a window onto one sequence: the resumed pages are the nodes that sort
/// after the node the first page stopped after, so no node is served twice and
/// none that outlives the write is skipped.
#[tokio::test]
async fn a_walk_interrupted_by_a_hierarchy_write_serves_no_node_twice() {
    // (case, the page size the walk is driven at, the write performed between
    // two pages)
    //
    // The writes span where one can land relative to the cursor a first page of
    // that size leaves: inside the prefix the walk already served, on the very
    // node the cursor names, after it, and past the end of the sequence.
    let rows: [(&str, usize, Write); 8] = [
        ("an-ou-created-just-after-the-cursor", 1, Write::Create("10000000")),
        ("an-ou-created-before-the-cursor", 2, Write::Create("10000000")),
        (
            "an-ou-created-between-the-nodes-already-served",
            3,
            Write::Create("30000000"),
        ),
        ("an-ou-created-among-the-nodes-still-to-come", 2, Write::Create("50000000")),
        ("an-ou-created-past-the-end", 2, Write::Create("70000000")),
        ("an-ou-deleted-before-the-cursor", 3, Write::Delete(BASELINE[0])),
        ("an-ou-deleted-on-the-cursor-itself", 2, Write::Delete(BASELINE[0])),
        ("an-ou-deleted-after-the-cursor", 1, Write::Delete(BASELINE[2])),
    ];

    for (case, page_size, write) in rows {
        let (router, engine) = emulator_with_engine();
        let organization = seed_organization(&engine);

        // The first page, and the token that resumes the walk after it.
        let (first, token) = page(&router, None, page_size, None, case).await;
        let token = token.unwrap_or_else(|| {
            panic!("case {case:?}: a page of {page_size} must leave nodes behind it, got {first:?}")
        });

        // The write, between the two pages of this one walk.
        perform(&engine, &organization, write, case);

        assert_walk_is_one_window(
            &router,
            &organization,
            None,
            page_size,
            first,
            token,
            case,
        )
        .await;
    }
}

/// The same rule for a walk over a SELECTION of nodes: the ids a request names
/// narrow the sequence, and the cursor still names the node its page stopped
/// after, so a write between two pages neither duplicates nor skips one.
#[tokio::test]
async fn a_selected_walk_interrupted_by_a_hierarchy_write_is_one_window() {
    // (case, the page size, the write between the pages)
    let rows: [(&str, usize, Write); 3] = [
        ("selected-ou-deleted-on-the-cursor-itself", 1, Write::Delete(BASELINE[0])),
        ("selected-ou-deleted-after-the-cursor", 1, Write::Delete(BASELINE[2])),
        // A created OU the selection does not name is reported by no page of
        // this walk, and must not move the nodes the selection does name.
        ("ou-created-outside-the-selection", 1, Write::Create("10000000")),
    ];

    for (case, page_size, write) in rows {
        let (router, engine) = emulator_with_engine();
        let organization = seed_organization(&engine);
        // Every OU, and NOT the root: a selection whose order starts one node
        // into the full sequence.
        let selection: Vec<String> = BASELINE
            .iter()
            .map(|suffix| organization.unit_id(suffix))
            .collect();

        let (first, token) = page(&router, Some(&selection), page_size, None, case).await;
        let token = token.unwrap_or_else(|| {
            panic!("case {case:?}: a page of {page_size} must leave nodes behind it, got {first:?}")
        });

        perform(&engine, &organization, write, case);

        assert_walk_is_one_window(
            &router,
            &organization,
            Some(&selection),
            page_size,
            first,
            token,
            case,
        )
        .await;
    }
}

/// The cursor this listing mints NAMES the node its page stopped after, which is
/// what a walk over a re-derived sequence resumes by, and the token resumes the
/// walk at the node after it.
#[tokio::test]
async fn a_minted_cursor_names_the_node_the_page_stopped_after() {
    for page_size in [1usize, 2, 3] {
        let case = format!("ListOrganizationalUnits at maxResults={page_size}");
        let case = case.as_str();
        let (router, engine) = emulator_with_engine();
        let organization = seed_organization(&engine);
        // The whole sequence this walk pages over, in the order the listing
        // reports it: the organization root leads, then its OUs by id.
        let every_node = whole_listing(&router, None, case).await;
        assert_eq!(
            every_node.first().map(String::as_str),
            Some(organization.root_id.as_str()),
            "case {case:?}: the root leads the sequence, got {every_node:?}"
        );

        let (first, token) = page(&router, None, page_size, None, case).await;
        let token = token
            .unwrap_or_else(|| panic!("case {case:?}: a cut page mints a token, got {first:?}"));
        assert_eq!(
            first.as_slice(),
            &every_node[..page_size],
            "case {case:?}: the first page is the front of the sequence, got {first:?} of \
             {every_node:?}"
        );
        let cursor = automation_state::decode_page_token(&token)
            .unwrap_or_else(|| panic!("case {case:?}: a minted token decodes, got {token:?}"));
        let stopped_after = first
            .last()
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the first page reports nodes"));
        let key = cursor.resume_after.clone().unwrap_or_else(|| {
            panic!("case {case:?}: the cursor must name the node the page stopped after, got {cursor:?}")
        });
        assert!(
            key.ends_with(&stopped_after),
            "case {case:?}: the cursor's key must name {stopped_after:?}, got {key:?}"
        );
        assert_eq!(
            automation_state::encode_page_token(&cursor),
            token,
            "case {case:?}: the cursor must re-encode to the token it was decoded from"
        );

        let (resumed, _) = page(&router, None, page_size, Some(&token), case).await;
        assert!(
            resumed.iter().all(|node| !first.contains(node)),
            "case {case:?}: the token resumes after the nodes the first page served; got \
             {resumed:?} after {first:?}"
        );
    }
}
