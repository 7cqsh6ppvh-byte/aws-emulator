// SPDX-License-Identifier: CC0-1.0

//! `ListGateways`, driven end to end over HTTP: the gateways this account holds, reported off
//! the records `CreateGateway` wrote.
//!
//! The rules under test:
//!
//! 1. The listing reports EVERY stored gateway, each through the summary its own record
//!    carries — "a summary of a gateway that is returned by the `ListGateways` operation" —
//!    so the ARN, the name, the status and the creation instant it reports are the ones
//!    `DescribeGateway` reports for the same gateway.
//! 2. `names` and `status` FILTER that set: "The gateway names to filter the results by" and
//!    "The gateway statuses to filter the results by", and a request naming both reports the
//!    gateways that match both.
//! 3. The results are paginated: a page holds at most `maxResults` summaries, its `nextToken`
//!    resumes the walk where the page stopped, the walk reports every matching gateway exactly
//!    once, and "this value is null when there are no more results to return". The token names
//!    a POSITION, so a gateway created before a resumed page does not shift it.
//! 4. A request this listing cannot serve — a filter longer than the member documents, a page
//!    size that is no page size, a `nextToken` this listing never minted — is refused with the
//!    modelled error of the class and that class's own sentence, and changes nothing.
//! 5. The listing is a READ: calling it leaves what a later caller sees untouched.
//!
//! Every case goes through the shared wire harness in [`crate::ecs_wire`], the same front door
//! a client uses, so nothing reaches into the state struct and a response that is not computed
//! from persisted state cannot pass.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    assert_millisecond_resolution, create_cluster, list, ok, refusal, service, string, ACCOUNT,
    SIGNED_REGION,
};
use crate::express_gateway_services::infrastructure_role;

/// `GatewayStatus` of a gateway a create left — `CreateGateway`: "the gateway is returned with
/// a status of ACTIVE".
const ACTIVE: &str = "ACTIVE";

/// Every value `GatewayStatus` publishes
/// (`smithy_query(query="shape",shape="GatewayStatus")` -> ACTIVE, UPDATE_IN_PROGRESS,
/// UPDATE_COMPLETE, UPDATE_FAILED, DELETED), which is also exactly as many as the filter's own
/// length constraint allows in one request.
const EVERY_STATUS: [&str; 5] = [
    "ACTIVE",
    "UPDATE_IN_PROGRESS",
    "UPDATE_COMPLETE",
    "UPDATE_FAILED",
    "DELETED",
];

/// How many names ONE request may filter by — `ListGatewaysRequest$names`: "You can specify up
/// to 10 names."
const MAX_NAMES: usize = 10;

/// The sentence a `names` filter longer than that is refused with.
const TOO_MANY_NAMES: &str = "gateway names can have at most 10 items.";

/// The sentence a `maxResults` below a single result is refused with.
const PAGE_SIZE_BELOW_ONE: &str = "Max results can not be lesser than 1";

/// The sentence a `nextToken` this listing never minted is refused with.
const INVALID_NEXT_TOKEN: &str = "Invalid nextToken.";

/// The ARN a gateway of `name` carries, as a client builds one to compare against.
fn gateway_arn(name: &str) -> String {
    format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:gateway/{name}")
}

/// Create one gateway, with the smallest request `CreateGateway` accepts.
async fn create_gateway(router: &MultiServiceRouter, name: &str, case: &str) {
    ok(
        router,
        "CreateGateway",
        json!({
            "name": name,
            "infrastructureRoleArn": infrastructure_role(),
            "configuration": { "hostSharedAlb": {} },
        }),
        case,
    )
    .await;
}

/// ONE `ListGateways` page: the summaries it carries and the `nextToken` it hands back.
struct Page {
    gateways: Vec<Value>,
    next_token: Option<String>,
}

impl Page {
    /// The names the page reports, in the order it reported them.
    fn names(&self, case: &str) -> Vec<String> {
        self.gateways
            .iter()
            .map(|gateway| string(gateway, "name", case))
            .collect()
    }
}

/// One page of the listing for `request`.
async fn page(router: &MultiServiceRouter, request: Value, case: &str) -> Page {
    let body = ok(router, "ListGateways", request, case).await;
    Page {
        gateways: list(&body, "gateways", case),
        next_token: body["nextToken"].as_str().map(str::to_string),
    }
}

/// Every gateway name `request` reaches, in page order, walking `nextToken` to the end.
///
/// The walk is bounded by the gateways that can exist, so a listing that handed back the same
/// token forever would end the walk rather than hanging it.
async fn every_name(router: &MultiServiceRouter, request: Value, case: &str) -> Vec<String> {
    let mut reached = Vec::new();
    let mut token: Option<String> = None;
    for _ in 0..64 {
        let mut this_page = request.clone();
        if let Some(token) = token.as_deref() {
            this_page["nextToken"] = json!(token);
        }
        let answered = page(router, this_page, case).await;
        reached.extend(answered.names(case));
        match answered.next_token {
            Some(next) => token = Some(next),
            None => return reached,
        }
    }
    panic!("case {case:?}: the walk never ran out of pages, reached {reached:?}")
}

/// One gateway as `DescribeGateway` reports it.
async fn describe_gateway(router: &MultiServiceRouter, name: &str, case: &str) -> Value {
    let body = ok(router, "DescribeGateway", json!({ "gateway": name }), case).await;
    body["gateway"].clone()
}

#[tokio::test]
async fn every_stored_gateway_is_reported_through_its_own_record() {
    let case = "the gateways of one account";
    let router = service();

    // Names spanning the forms the name rule admits, in an order that is NOT the order the
    // listing reports them in: the sequence the listing walks is its own.
    let created = [
        "zulu",
        "GW-1",
        "edge_gateway",
        "alpha",
        &"g".repeat(255),
        "mid-9",
    ];
    for name in created {
        create_gateway(&router, name, case).await;
    }

    let first = page(&router, json!({}), case).await;
    assert_eq!(
        first.next_token, None,
        "case {case:?}: expected no nextToken while the default page holds every gateway, got \
         {:?}",
        first.next_token
    );

    let mut expected: Vec<String> = created.iter().map(|name| (*name).to_string()).collect();
    expected.sort();
    assert_eq!(
        first.names(case),
        expected,
        "case {case:?}: expected every stored gateway once, in name order"
    );

    // Each summary is the stored record's own: the describe of the same gateway reports the
    // same ARN, name, status and creation instant.
    for summary in &first.gateways {
        let name = string(summary, "name", case);
        let case = &format!("{case}/{name}");
        let gateway = describe_gateway(&router, &name, case).await;
        assert_eq!(
            string(summary, "gatewayArn", case),
            gateway_arn(&name),
            "case {case:?}: expected the gateway's own ARN, got {summary}"
        );
        assert_eq!(
            string(summary, "gatewayArn", case),
            string(&gateway, "gatewayArn", case),
            "case {case:?}: expected the ARN the describe reports, got {summary}"
        );
        assert_eq!(
            string(summary, "status", case),
            ACTIVE,
            "case {case:?}: expected a created gateway to be {ACTIVE}, got {summary}"
        );
        assert_eq!(
            summary["createdAt"], gateway["createdAt"],
            "case {case:?}: expected the stored creation instant, got {summary}"
        );
        assert_millisecond_resolution(case, "createdAt", &summary["createdAt"]);
        // The summary carries the four members its shape declares and nothing else.
        assert_eq!(
            summary.as_object().map(|members| members.len()),
            Some(4),
            "case {case:?}: expected a summary of exactly gatewayArn, name, status and \
             createdAt, got {summary}"
        );
    }

    // A listing is a READ: the second call answers exactly what the first did.
    let again = page(&router, json!({}), case).await;
    assert_eq!(
        again.gateways, first.gateways,
        "case {case:?}: expected a read to leave the listing untouched"
    );
}

/// One row of the filter table: the filters the request carries, and the gateways they select.
#[derive(Debug)]
struct FilterCase {
    case: &'static str,
    names: Option<Vec<String>>,
    status: Option<Vec<&'static str>>,
    expected: &'static [&'static str],
}

#[tokio::test]
async fn the_filters_select_the_gateways_they_name() {
    let case = "filtered listings";
    let router = service();
    for name in ["alpha", "bravo", "charlie", "delta"] {
        create_gateway(&router, name, case).await;
    }

    // A filter at the documented bound: ten names, three of which this account holds.
    let mut ten_names: Vec<String> = (0..MAX_NAMES - 3)
        .map(|index| format!("held-by-nobody-{index}"))
        .collect();
    ten_names.extend(["delta".to_string(), "alpha".to_string(), "bravo".to_string()]);

    let cases = [
        FilterCase {
            case: "no filter at all",
            names: None,
            status: None,
            expected: &["alpha", "bravo", "charlie", "delta"],
        },
        FilterCase {
            case: "one name",
            names: Some(vec!["charlie".to_string()]),
            status: None,
            expected: &["charlie"],
        },
        FilterCase {
            case: "two names, in neither the stored nor the reported order",
            names: Some(vec!["delta".to_string(), "bravo".to_string()]),
            status: None,
            expected: &["bravo", "delta"],
        },
        FilterCase {
            case: "a name this account holds no gateway under",
            names: Some(vec!["held-by-nobody".to_string()]),
            status: None,
            expected: &[],
        },
        FilterCase {
            case: "a name it holds beside one it does not",
            names: Some(vec!["alpha".to_string(), "held-by-nobody".to_string()]),
            status: None,
            expected: &["alpha"],
        },
        FilterCase {
            case: "names at the documented bound",
            names: Some(ten_names.clone()),
            status: None,
            expected: &["alpha", "bravo", "delta"],
        },
        FilterCase {
            case: "the status every created gateway is in",
            names: None,
            status: Some(vec![ACTIVE]),
            expected: &["alpha", "bravo", "charlie", "delta"],
        },
        FilterCase {
            case: "a status no gateway of this account is in",
            names: None,
            status: Some(vec!["DELETED"]),
            expected: &[],
        },
        FilterCase {
            case: "two statuses, one of them the created one",
            names: None,
            status: Some(vec!["UPDATE_FAILED", ACTIVE]),
            expected: &["alpha", "bravo", "charlie", "delta"],
        },
        FilterCase {
            case: "every status the enum publishes",
            names: None,
            status: Some(EVERY_STATUS.to_vec()),
            expected: &["alpha", "bravo", "charlie", "delta"],
        },
        FilterCase {
            case: "both filters, selecting what matches both",
            names: Some(vec!["bravo".to_string(), "charlie".to_string()]),
            status: Some(vec![ACTIVE]),
            expected: &["bravo", "charlie"],
        },
        FilterCase {
            case: "both filters, where no gateway matches both",
            names: Some(vec!["bravo".to_string()]),
            status: Some(vec!["UPDATE_IN_PROGRESS"]),
            expected: &[],
        },
    ];

    for row in cases {
        let case = row.case;
        let mut request = json!({});
        if let Some(names) = &row.names {
            request["names"] = json!(names);
        }
        if let Some(status) = &row.status {
            request["status"] = json!(status);
        }

        let reached = every_name(&router, request.clone(), case).await;
        let expected: Vec<String> = row
            .expected
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        assert_eq!(
            reached, expected,
            "case {case:?}: expected the filter {request} to select {expected:?}, got {reached:?}"
        );

        // The same set, however it is cut into pages: a filter and a page size are independent.
        let mut paged = request.clone();
        paged["maxResults"] = json!(1);
        let walked = every_name(&router, paged, case).await;
        assert_eq!(
            walked, expected,
            "case {case:?}: expected one-entry pages to reach the same gateways, got {walked:?}"
        );
    }
}

#[tokio::test]
async fn a_walk_reports_every_gateway_once_whatever_the_page_size() {
    let case = "paged listings";
    let router = service();
    let stored = ["gw-1", "gw-2", "gw-3", "gw-4", "gw-5", "gw-6", "gw-7"];
    for name in stored {
        create_gateway(&router, name, case).await;
    }
    let expected: Vec<String> = stored.iter().map(|name| (*name).to_string()).collect();

    // Page sizes spanning the span: one entry, a size that divides the set, one that does not,
    // exactly the set, one past it, and the documented default.
    for size in [1, 2, 3, 7, 8, 100] {
        let case = &format!("{case}/maxResults={size}");
        let mut token: Option<String> = None;
        let mut reached: Vec<String> = Vec::new();
        loop {
            let mut request = json!({ "maxResults": size });
            if let Some(token) = token.as_deref() {
                request["nextToken"] = json!(token);
            }
            let answered = page(&router, request, case).await;
            let names = answered.names(case);
            assert!(
                names.len() <= size,
                "case {case:?}: expected at most {size} summaries in a page, got {names:?}"
            );
            reached.extend(names);
            // "This value is null when there are no more results to return."
            assert_eq!(
                answered.next_token.is_some(),
                reached.len() < expected.len(),
                "case {case:?}: a nextToken must be present exactly while gateways remain, got \
                 {:?} after {reached:?}",
                answered.next_token
            );
            match answered.next_token {
                Some(next) => token = Some(next),
                None => break,
            }
        }
        assert_eq!(
            reached, expected,
            "case {case:?}: expected the walk to report every gateway exactly once"
        );
    }

    // The token names a POSITION, not an offset: a gateway created before the page it resumes
    // does not shift the remainder it reports.
    let case = "a gateway created mid-walk";
    let first = page(&router, json!({ "maxResults": 2 }), case).await;
    let token = first
        .next_token
        .clone()
        .unwrap_or_else(|| panic!("case {case:?}: expected a nextToken while gateways remain"));
    create_gateway(&router, "gw-0", case).await;
    let resumed = every_name(
        &router,
        json!({ "maxResults": 2, "nextToken": token }),
        case,
    )
    .await;
    assert_eq!(
        resumed,
        expected[2..].to_vec(),
        "case {case:?}: expected the walk to resume where the page stopped"
    );
    // The new gateway is in the set a fresh walk reports.
    let mut with_new = expected.clone();
    with_new.insert(0, "gw-0".to_string());
    assert_eq!(
        every_name(&router, json!({ "maxResults": 3 }), case).await,
        with_new,
        "case {case:?}: expected a fresh walk to report the gateway created since"
    );
}

/// One row of the refusal table: the request, and the sentence it earns.
#[derive(Debug)]
struct RefusalCase {
    case: &'static str,
    request: Value,
    message: String,
}

#[tokio::test]
async fn a_request_the_listing_cannot_serve_is_refused_and_changes_nothing() {
    let case = "refused listings";
    let router = service();
    for name in ["alpha", "bravo"] {
        create_gateway(&router, name, case).await;
    }

    // A token another listing of this store minted: it names a position in THAT listing, and
    // no page of this one.
    for cluster in ["one", "two"] {
        create_cluster(&router, cluster, case).await;
    }
    let clusters = ok(&router, "ListClusters", json!({ "maxResults": 1 }), case).await;
    let other_listing_token = string(&clusters, "nextToken", case);
    // A token THIS listing minted, so the table's forgeries are read against a real one.
    let minted = page(&router, json!({ "maxResults": 1 }), case)
        .await
        .next_token
        .unwrap_or_else(|| panic!("case {case:?}: expected a nextToken while gateways remain"));

    let cases = [
        RefusalCase {
            case: "one name past the documented bound",
            request: json!({
                "names": (0..=MAX_NAMES).map(|index| format!("gw-{index}")).collect::<Vec<_>>(),
            }),
            message: TOO_MANY_NAMES.to_string(),
        },
        RefusalCase {
            case: "a page of no results",
            request: json!({ "maxResults": 0 }),
            message: PAGE_SIZE_BELOW_ONE.to_string(),
        },
        RefusalCase {
            case: "a page size far below one result",
            request: json!({ "maxResults": -37 }),
            message: PAGE_SIZE_BELOW_ONE.to_string(),
        },
        RefusalCase {
            case: "a nextToken that is not a token at all",
            request: json!({ "nextToken": "not-a-token" }),
            message: INVALID_NEXT_TOKEN.to_string(),
        },
        RefusalCase {
            case: "a nextToken that spells nothing",
            request: json!({ "nextToken": "" }),
            message: INVALID_NEXT_TOKEN.to_string(),
        },
        RefusalCase {
            case: "a nextToken spelled as the gateway name a page could resume at",
            request: json!({ "nextToken": "alpha" }),
            message: INVALID_NEXT_TOKEN.to_string(),
        },
        RefusalCase {
            case: "a nextToken another listing of this store minted",
            request: json!({ "nextToken": other_listing_token }),
            message: INVALID_NEXT_TOKEN.to_string(),
        },
        RefusalCase {
            case: "a minted nextToken with its last byte dropped",
            request: json!({ "nextToken": minted[..minted.len() - 2].to_string() }),
            message: INVALID_NEXT_TOKEN.to_string(),
        },
    ];

    for row in cases {
        let case = row.case;
        let (code, message) = refusal(&router, "ListGateways", row.request.clone(), case).await;
        assert_eq!(
            code, "InvalidParameterException",
            "case {case:?}: expected an InvalidParameterException, got {code} with {message:?}"
        );
        assert_eq!(
            message, row.message,
            "case {case:?}: expected the refusal {:?}, got {message:?}",
            row.message
        );
    }

    // A refusal changes nothing: the listing still reports both gateways.
    assert_eq!(
        every_name(&router, json!({}), case).await,
        vec!["alpha".to_string(), "bravo".to_string()],
        "case {case:?}: expected the refusals to have left the account's gateways alone"
    );
}
