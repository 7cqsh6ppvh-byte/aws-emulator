// SPDX-License-Identifier: CC0-1.0

//! Athena's workgroups are REGIONAL, driven end to end over the same router the emulator boots
//! (`restJson1`: the method and URI the model binds each operation to), each request addressed
//! to — and signed for — the Region of the endpoint a client configured, which is where this
//! service reads the Region of a call from.
//!
//! THE RULE UNDER TEST: a workgroup exists only in the Region it was created in. The model has
//! no member naming a Region — Athena's endpoint carries it — so the Region of the request is
//! what a workgroup name is resolved in: a read of it from another Region resolves nothing and
//! is refused with `InvalidRequestException` (HTTP 400) and the one sentence this service
//! states a workgroup miss with
//! ([`service_com_amazonaws_athena_amazonathena::state::WORK_GROUP_NOT_FOUND`]), a listing in
//! another Region does not report it, and every operation addressed to a `WorkGroup` — and so
//! everything a workgroup OWNS — resolves it the same way.
//!
//! A workgroup's NAME, on the other hand, is held for the whole account: what a workgroup owns
//! is addressed together with it and held under its name, so a create under a name this account
//! already holds anywhere is refused rather than registering a second workgroup whose contents
//! could not be told from the first one's. That is this EMULATOR's bound on the name space, and
//! the conservative side of it — a name it holds nowhere is free in every Region.
//!
//! The account's default workgroup is the exception every Region shares: Athena gives every
//! account that workgroup in every Region it serves, so it reads and lists everywhere.
//!
//! The rows differ along the Region the second client called from (another Region of the same
//! continent, one of another continent, one of another partition's naming), the operation the
//! cross-Region request addressed, and whether the account holds the name anywhere.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{
    DEFAULT_WORK_GROUP, ERROR_CODE_INVALID_INPUT, WORK_GROUP_ALREADY_CREATED,
    WORK_GROUP_NOT_FOUND, WORK_GROUP_STATE_ENABLED,
};
use service_com_amazonaws_athena_amazonathena::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{assert_refusal, call_in};

/// The Region the workgroups of this suite are created in: the HOME Region of every row.
const HOME_REGION: &str = "us-west-2";

/// The Regions a second client calls from. Every one of them is a Region Athena serves and
/// none of them is [`HOME_REGION`]: another Region of the same continent, one of another
/// continent, and one whose name belongs to another partition's scheme.
const OTHER_REGIONS: &[&str] = &["us-east-2", "eu-west-1", "ap-southeast-1", "cn-north-1"];

/// The workgroup name every row addresses.
const WORK_GROUP: &str = "regional-work-group";

/// Athena mounted on its own engine, reached the way the production router reaches it.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// Create the workgroup `name` through `region`'s endpoint, carrying `description`.
async fn given_work_group(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
    description: &str,
) {
    let (status, created) = call_in(
        router,
        region,
        "CreateWorkGroup",
        &json!({ "Name": name, "Description": description }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the workgroup {name} must be created in {region}, got {status} with {created:?}"
    );
}

/// `GetWorkGroup` for `name` through `region`'s endpoint.
async fn read_work_group(
    router: &MultiServiceRouter,
    region: &str,
    name: &str,
) -> (u16, Value) {
    call_in(router, region, "GetWorkGroup", &json!({ "WorkGroup": name })).await
}

/// The workgroup names `ListWorkGroups` reports through `region`'s endpoint, following every
/// page so nothing is missed behind a token.
async fn listed_work_groups(router: &MultiServiceRouter, region: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..50 {
        let mut request = json!({ "MaxResults": 50 });
        if let Some(token) = token.as_deref() {
            request["NextToken"] = json!(token);
        }
        let (status, listed) = call_in(router, region, "ListWorkGroups", &request).await;
        assert_eq!(
            status, 200,
            "ListWorkGroups in {region} must answer 200, got {status} with {listed:?}"
        );
        names.extend(
            listed["WorkGroups"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|entry| entry["Name"].as_str().map(str::to_string)),
        );
        match listed["NextToken"].as_str() {
            Some(next) => token = Some(next.to_string()),
            None => return names,
        }
    }
    panic!("the workgroup listing of {region} never ended");
}

/// RULE: the workgroup reads and lists in the Region it was created in, and in no other.
#[tokio::test]
async fn a_work_group_reads_and_lists_only_in_the_region_it_was_created_in() {
    let router = router();
    given_work_group(&router, HOME_REGION, WORK_GROUP, "home").await;

    // The creating Region reads the whole workgroup out of the record its create persisted.
    let (status, read) = read_work_group(&router, HOME_REGION, WORK_GROUP).await;
    assert_eq!(
        (status, read["WorkGroup"]["Name"].as_str()),
        (200, Some(WORK_GROUP)),
        "case \"the creating Region\": the workgroup must read back, got {status} with {read:?}"
    );
    assert_eq!(
        (
            read["WorkGroup"]["Description"].as_str(),
            read["WorkGroup"]["State"].as_str()
        ),
        (Some("home"), Some(WORK_GROUP_STATE_ENABLED)),
        "case \"the creating Region\": it must report what the create persisted, got {read:?}"
    );
    assert!(
        listed_work_groups(&router, HOME_REGION)
            .await
            .contains(&WORK_GROUP.to_string()),
        "case \"the creating Region\": its listing must report the workgroup"
    );

    for region in OTHER_REGIONS {
        let case = format!("a client calling from {region}");
        let (status, refused) = read_work_group(&router, region, WORK_GROUP).await;
        assert_refusal(
            &case,
            status,
            &refused,
            ERROR_CODE_INVALID_INPUT,
            WORK_GROUP_NOT_FOUND,
        );

        // ... and the listing of that Region does not report it, while the workgroup every
        // account has in every Region is reported there.
        let listed = listed_work_groups(&router, region).await;
        assert!(
            !listed.contains(&WORK_GROUP.to_string()),
            "case {case:?}: another Region's workgroup must not be listed, got {listed:?}"
        );
        assert!(
            listed.contains(&DEFAULT_WORK_GROUP.to_string()),
            "case {case:?}: the account's default workgroup is in every Region, got {listed:?}"
        );
        let (status, default_read) = read_work_group(&router, region, DEFAULT_WORK_GROUP).await;
        assert_eq!(
            (status, default_read["WorkGroup"]["Name"].as_str()),
            (200, Some(DEFAULT_WORK_GROUP)),
            "case {case:?}: the account's default workgroup must read in every Region, got \
             {status} with {default_read:?}"
        );
    }

    // Nothing the cross-Region calls did changed the workgroup its own Region holds.
    let (status, again) = read_work_group(&router, HOME_REGION, WORK_GROUP).await;
    assert_eq!(
        (status, again["WorkGroup"]["Description"].as_str()),
        (200, Some("home")),
        "case \"the creating Region afterwards\": the workgroup must stand unchanged, got \
         {status} with {again:?}"
    );
}

/// RULE: every operation addressed to a `WorkGroup` resolves it in the Region of the request,
/// so a call from another Region reaches none of it — and changes nothing.
#[tokio::test]
async fn every_work_group_addressed_operation_resolves_in_the_requests_region() {
    let router = router();
    given_work_group(&router, HOME_REGION, WORK_GROUP, "home").await;

    // (case, the operation, its input besides the workgroup)
    let rows: Vec<(&str, &str, Value)> = vec![
        ("a read of the workgroup", "GetWorkGroup", json!({})),
        (
            "an update of the workgroup",
            "UpdateWorkGroup",
            json!({ "Description": "rewritten from elsewhere" }),
        ),
        (
            "a delete of the workgroup",
            "DeleteWorkGroup",
            json!({ "RecursiveDeleteOption": true }),
        ),
        (
            "a listing of the workgroup's query history",
            "ListQueryExecutions",
            json!({ "MaxResults": 10 }),
        ),
        (
            "a listing of the workgroup's saved queries",
            "ListNamedQueries",
            json!({ "MaxResults": 10 }),
        ),
        (
            "a listing of the workgroup's prepared statements",
            "ListPreparedStatements",
            json!({ "MaxResults": 10 }),
        ),
        (
            "a create of a prepared statement in the workgroup",
            "CreatePreparedStatement",
            json!({ "StatementName": "from_elsewhere", "QueryStatement": "SELECT 1" }),
        ),
        (
            "a create of a saved query in the workgroup",
            "CreateNamedQuery",
            json!({ "Name": "from_elsewhere", "Database": "default", "QueryString": "SELECT 1" }),
        ),
    ];

    for region in OTHER_REGIONS {
        for (row, operation, extra) in &rows {
            let case = format!("{row} from {region}");
            let mut request = json!({ "WorkGroup": WORK_GROUP });
            if let (Some(body), Some(extra)) = (request.as_object_mut(), extra.as_object()) {
                for (member, value) in extra {
                    body.insert(member.clone(), value.clone());
                }
            }
            let (status, refused) = call_in(&router, region, operation, &request).await;
            assert_refusal(
                &case,
                status,
                &refused,
                ERROR_CODE_INVALID_INPUT,
                WORK_GROUP_NOT_FOUND,
            );
        }
    }

    // The workgroup its own Region holds is untouched by every one of those calls: it is still
    // there, still enabled, and still described as its create described it.
    let (status, read) = read_work_group(&router, HOME_REGION, WORK_GROUP).await;
    assert_eq!(
        (
            status,
            read["WorkGroup"]["Description"].as_str(),
            read["WorkGroup"]["State"].as_str()
        ),
        (200, Some("home"), Some(WORK_GROUP_STATE_ENABLED)),
        "case \"the workgroup afterwards\": nothing from another Region may have changed it, \
         got {status} with {read:?}"
    );
    // And the operations the cross-Region calls would have written through write nothing: the
    // workgroup holds neither the statement nor the saved query they named.
    for (operation, request) in [
        (
            "ListPreparedStatements",
            json!({ "WorkGroup": WORK_GROUP, "MaxResults": 10 }),
        ),
        (
            "ListNamedQueries",
            json!({ "WorkGroup": WORK_GROUP, "MaxResults": 10 }),
        ),
    ] {
        let (status, listed) = call_in(&router, HOME_REGION, operation, &request).await;
        assert_eq!(
            status, 200,
            "{operation} in {HOME_REGION} must answer 200, got {status} with {listed:?}"
        );
        for member in ["PreparedStatements", "NamedQueryIds"] {
            let held = listed[member].as_array().map_or(0, Vec::len);
            assert_eq!(
                held, 0,
                "case \"what a cross-Region write left\": {operation} must report nothing under \
                 {member}, got {listed:?}"
            );
        }
    }
}

/// RULE: a workgroup's NAME is held for the whole account — what a workgroup owns is addressed
/// together with it and held under its name — so a create under a name this account already
/// holds anywhere is refused, while a name it holds nowhere is free in every Region. A refused
/// create tells the asking Region nothing: the workgroup it named is still another Region's.
#[tokio::test]
async fn a_name_this_account_holds_is_not_free_in_another_region() {
    let router = router();
    given_work_group(&router, HOME_REGION, WORK_GROUP, "home").await;

    for region in OTHER_REGIONS {
        let case = format!("a create of the held name from {region}");
        let (status, refused) = call_in(
            &router,
            region,
            "CreateWorkGroup",
            &json!({ "Name": WORK_GROUP, "Description": region }),
        )
        .await;
        assert_refusal(
            &case,
            status,
            &refused,
            ERROR_CODE_INVALID_INPUT,
            WORK_GROUP_ALREADY_CREATED,
        );
        // The refused create registered nothing in the asking Region: the name still resolves
        // to no workgroup there, and the workgroup the other Region holds is untouched.
        let (status, read) = read_work_group(&router, region, WORK_GROUP).await;
        assert_refusal(
            &case,
            status,
            &read,
            ERROR_CODE_INVALID_INPUT,
            WORK_GROUP_NOT_FOUND,
        );
        assert!(
            !listed_work_groups(&router, region)
                .await
                .contains(&WORK_GROUP.to_string()),
            "case {case:?}: a refused create must list nothing"
        );
    }
    let (status, read) = read_work_group(&router, HOME_REGION, WORK_GROUP).await;
    assert_eq!(
        (status, read["WorkGroup"]["Description"].as_str()),
        (200, Some("home")),
        "case \"the creating Region after every refused create\": its workgroup must stand, got \
         {status} with {read:?}"
    );

    // A name this account holds NOWHERE is free in every Region, each create being accepted in
    // the Region that made it and nowhere else.
    for region in OTHER_REGIONS {
        let name = format!("regional-{region}");
        given_work_group(&router, region, &name, region).await;
        let (status, read) = read_work_group(&router, region, &name).await;
        assert_eq!(
            (status, read["WorkGroup"]["Description"].as_str()),
            (200, Some(*region)),
            "case {region:?}: the Region must read the workgroup it created, got {status} with \
             {read:?}"
        );
        let (status, refused) = read_work_group(&router, HOME_REGION, &name).await;
        assert_refusal(
            &format!("{name} read from {HOME_REGION}"),
            status,
            &refused,
            ERROR_CODE_INVALID_INPUT,
            WORK_GROUP_NOT_FOUND,
        );
    }

    // And a delete frees the name again, for whichever Region asks for it next.
    let (status, deleted) = call_in(
        &router,
        HOME_REGION,
        "DeleteWorkGroup",
        &json!({ "WorkGroup": WORK_GROUP, "RecursiveDeleteOption": true }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the workgroup must be deleted in {HOME_REGION}, got {status} with {deleted:?}"
    );
    let (status, refused) = read_work_group(&router, HOME_REGION, WORK_GROUP).await;
    assert_refusal(
        "the deleting Region",
        status,
        &refused,
        ERROR_CODE_INVALID_INPUT,
        WORK_GROUP_NOT_FOUND,
    );
    let elsewhere = OTHER_REGIONS[0];
    given_work_group(&router, elsewhere, WORK_GROUP, elsewhere).await;
    let (status, read) = read_work_group(&router, elsewhere, WORK_GROUP).await;
    assert_eq!(
        (status, read["WorkGroup"]["Description"].as_str()),
        (200, Some(elsewhere)),
        "case \"the freed name created elsewhere\": that Region must read its own workgroup, got \
         {status} with {read:?}"
    );
    let (status, refused) = read_work_group(&router, HOME_REGION, WORK_GROUP).await;
    assert_refusal(
        "the freed name read from the Region that deleted it",
        status,
        &refused,
        ERROR_CODE_INVALID_INPUT,
        WORK_GROUP_NOT_FOUND,
    );
}

/// RULE: what a workgroup OWNS is reachable only through the workgroup, so it is reachable
/// only in the Region the workgroup exists in — and a call from another Region neither reads
/// nor removes any of it.
#[tokio::test]
async fn a_work_groups_contents_are_reachable_only_in_its_region() {
    let router = router();
    given_work_group(&router, HOME_REGION, WORK_GROUP, "home").await;

    // Two things the workgroup owns, created through its own Region: a prepared statement,
    // addressed by its name together with the workgroup, and a saved query.
    let (status, created) = call_in(
        &router,
        HOME_REGION,
        "CreatePreparedStatement",
        &json!({
            "WorkGroup": WORK_GROUP,
            "StatementName": "held_statement",
            "QueryStatement": "SELECT 1",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the prepared statement must be created, got {status} with {created:?}"
    );
    let (status, saved) = call_in(
        &router,
        HOME_REGION,
        "CreateNamedQuery",
        &json!({
            "WorkGroup": WORK_GROUP,
            "Name": "held_query",
            "Database": "default",
            "QueryString": "SELECT 1",
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "the saved query must be created, got {status} with {saved:?}"
    );
    let saved_id = saved["NamedQueryId"]
        .as_str()
        .unwrap_or_else(|| panic!("a create must answer with a NamedQueryId, got {saved:?}"))
        .to_string();

    // (case, the operation, the input that would reach the contents)
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a read of the workgroup's prepared statement",
            "GetPreparedStatement",
            json!({ "WorkGroup": WORK_GROUP, "StatementName": "held_statement" }),
        ),
        (
            "a batch read of it",
            "BatchGetPreparedStatement",
            json!({ "WorkGroup": WORK_GROUP, "PreparedStatementNames": ["held_statement"] }),
        ),
        (
            "a listing of them",
            "ListPreparedStatements",
            json!({ "WorkGroup": WORK_GROUP, "MaxResults": 10 }),
        ),
        (
            "a delete of it",
            "DeletePreparedStatement",
            json!({ "WorkGroup": WORK_GROUP, "StatementName": "held_statement" }),
        ),
        (
            "a listing of the workgroup's saved queries",
            "ListNamedQueries",
            json!({ "WorkGroup": WORK_GROUP, "MaxResults": 10 }),
        ),
        (
            "a recursive delete of the workgroup itself",
            "DeleteWorkGroup",
            json!({ "WorkGroup": WORK_GROUP, "RecursiveDeleteOption": true }),
        ),
    ];
    for region in OTHER_REGIONS {
        for (row, operation, request) in &rows {
            let case = format!("{row} from {region}");
            let (status, refused) = call_in(&router, region, operation, request).await;
            assert_refusal(
                &case,
                status,
                &refused,
                ERROR_CODE_INVALID_INPUT,
                WORK_GROUP_NOT_FOUND,
            );
        }
    }

    // Everything the workgroup owns is still there, in the Region that holds it.
    let (status, listed) = call_in(
        &router,
        HOME_REGION,
        "ListPreparedStatements",
        &json!({ "WorkGroup": WORK_GROUP, "MaxResults": 10 }),
    )
    .await;
    let names: Vec<&str> = listed["PreparedStatements"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry["StatementName"].as_str())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        (status, names),
        (200, vec!["held_statement"]),
        "case \"the workgroup's own Region afterwards\": its statement must still be listed, got \
         {listed:?}"
    );
    let (status, listed) = call_in(
        &router,
        HOME_REGION,
        "ListNamedQueries",
        &json!({ "WorkGroup": WORK_GROUP, "MaxResults": 10 }),
    )
    .await;
    let ids: Vec<&str> = listed["NamedQueryIds"]
        .as_array()
        .map(|entries| entries.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert_eq!(
        (status, ids),
        (200, vec![saved_id.as_str()]),
        "case \"the workgroup's own Region afterwards\": its saved query must still be listed, \
         got {listed:?}"
    );
}
