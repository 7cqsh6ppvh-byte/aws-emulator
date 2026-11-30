// SPDX-License-Identifier: CC0-1.0

//! The ADDRESS an app's hosting is announced at: `App$defaultDomain`, and whether the
//! emulator answers at the address a client composes from it.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! request signed for the `amplify` signing name, then a plain unsigned `GET` of the site
//! — so what is asserted is what a client that was told where its site is sees.
//!
//! The rule under test, one level above the recorded case (one `CreateApp` through a client
//! configured with this emulator's own endpoint):
//!
//! > `App$defaultDomain` is "the default domain for the Amplify app"
//! > (`smithy_query(query="doc",shape="App",member="defaultDomain")`) and
//! > `Branch$displayName` "is used as the default domain prefix"
//! > (`(shape="Branch",member="displayName")`), so the member is the address the app's sites
//! > are published at and a client composes a site's address on it. An address is DIALLED, and
//! > an address nothing answers at serves no site, so what is announced is an address of a
//! > listener THIS emulator serves on — the endpoint this request arrived on, port included,
//! > else the address this process is served at — and never a name this service composed,
//! > which nothing on this machine resolves. What such an address cannot carry — which app,
//! > which branch — is carried in the PATH the plane serves the same site under, so the
//! > complete address of one branch's site is composable from what the API hands back.
//!
//! The table below spans the class that rule generalises over: every spelling of the
//! emulator's own endpoint a client is configured with (the IPv4 loopback address, the
//! loopback name, a bracketed IPv6 literal, each on its own port, and one naming no port),
//! and a host naming this service beside them — the caller that resolves AWS's own hostnames,
//! which is announced the address this process is served at instead. Each row asserts BOTH
//! halves — the address reported, and that a `GET` of the site address built from it is
//! answered by the site that branch deployed — because the two together are what a client
//! told the address can do.
//!
//! The suite's last two tests assert the FORM of the announced address over a table of app
//! names, and that the apps of one emulator are announced at the one address it answers on
//! while each app's site keeps an address of its own, because the path names the app.
//!
//! The harness (`Emulator`) and the deployment driver (`Hosted`) are the ones
//! `app_branch_lifecycle` and `hosted_branch_site` already drive.

use serde_json::{json, Value};

use crate::app_branch_lifecycle::{announced_domain, list_member, string_member, Emulator, REGION};
use crate::hosted_branch_site::{Hosted, SUCCEED};

/// The root document the rows deploy, so a `GET` of the site has something to answer with.
const ROOT_DOCUMENT: &str = "index.html";

/// The path prefix an app's sites are served under on the address it is announced at: the
/// reserved data-plane marker and the label naming the hosting plane. Written here
/// independently of the service, so the suite pins the address and not the code.
const LOCAL_MARKER: &str = "/_aws/amplify";

/// One row: the endpoint a client was pointed at, and what an app created through it
/// announces — the class the rule generalises over.
struct Row {
    /// What the row is, named in every assertion.
    case: &'static str,
    /// The `Host` the control-plane calls address.
    endpoint: &'static str,
}

/// The rows: every addressing a client of this emulator uses, and a host naming this
/// service beside them.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the IPv4 loopback address with a port",
            endpoint: "127.0.0.1:44285",
        },
        Row {
            case: "the loopback name with another port",
            endpoint: "localhost:9297",
        },
        Row {
            case: "a bracketed IPv6 loopback",
            endpoint: "[::1]:38199",
        },
        Row {
            case: "the loopback address naming no port",
            endpoint: "127.0.0.1",
        },
        Row {
            case: "a client that resolves AWS's own hosts: this service's published host",
            endpoint: "amplify.us-east-1.amazonaws.com",
        },
    ]
}

/// The `app` record `GetApp` reports, addressed at `endpoint`.
async fn read_app(emulator: &Emulator, endpoint: &str, app_id: &str) -> Value {
    let reply = emulator
        .call_at(endpoint, "GET", &format!("/apps/{app_id}"), None)
        .await;
    assert_eq!(
        reply.status, 200,
        "app {app_id:?}: expected HTTP 200 from GetApp, got {reply:?}"
    );
    reply.member("app")
}

/// Assert `announced` is an ADDRESS and nothing else: a `host[:port]` a client dials as
/// given, carrying no scheme, no userinfo and no path.
fn assert_is_an_address(case: &str, announced: &str) {
    assert!(
        !announced.is_empty(),
        "case {case:?}: every app announces an address, got {announced:?}"
    );
    for carried in ["://", " ", "@", "?", "/"] {
        assert!(
            !announced.contains(carried),
            "case {case:?}: an address carries no {carried:?}, got {announced:?}"
        );
    }
}

/// Rule: an app's hosting is announced at the address this emulator answered the create at,
/// and the site of a branch of that app is served at the addresses a client composes from
/// what the API reported — the path that names the app and the branch on that address, and
/// the host composed by prefixing the branch's label to it.
#[tokio::test]
async fn an_app_announces_the_address_this_emulator_answered_at() {
    for row in rows() {
        let case = row.case;
        let emulator = Emulator::new();
        let created = emulator
            .call_at(
                row.endpoint,
                "POST",
                "/apps",
                Some(&json!({ "name": format!("hosting-{case}") })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected HTTP 200 from CreateApp, got {created:?}"
        );
        let app = created.member("app");
        let app_id = string_member(&app, "appId");
        let reported = string_member(&app, "defaultDomain");

        let expected = announced_domain(row.endpoint);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the announced address {expected:?}, got {reported:?}"
        );
        assert_is_an_address(case, &reported);

        // The same value is reported by every reader, and by one addressed somewhere
        // else: it is the app's record, resolved once by the create, not a function of the
        // reading request.
        let read_back = read_app(&emulator, row.endpoint, &app_id).await;
        assert_eq!(
            string_member(&read_back, "defaultDomain"),
            reported,
            "case {case:?}: GetApp must report the app's address, got {read_back:?}"
        );
        let elsewhere = read_app(&emulator, &format!("amplify.{REGION}.amazonaws.com"), &app_id)
            .await;
        assert_eq!(
            string_member(&elsewhere, "defaultDomain"),
            reported,
            "case {case:?}: a read addressed elsewhere must report the same address, got \
             {elsewhere:?}"
        );
        let listed = emulator.list_apps("").await;
        let first = list_member(&listed.body, "apps")
            .iter()
            .find(|listed| listed.get("appId").and_then(Value::as_str) == Some(app_id.as_str()))
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: ListApps must report the created app"));
        assert_eq!(
            string_member(&first, "defaultDomain"),
            reported,
            "case {case:?}: ListApps must report the app's address, got {first:?}"
        );

        // The address a client composes from what the API reported is the address the
        // hosting edge serves: a branch of that app, deployed to, answers there.
        let display_name = "main";
        let hosted = Hosted::adopt(
            emulator,
            app_id.clone(),
            &json!({ "branchName": display_name }),
        )
        .await;
        let body = format!("<html>{case}</html>").into_bytes();
        let status = hosted
            .deploy(case, &[(ROOT_DOCUMENT, body.as_slice())])
            .await;
        assert_eq!(
            status, SUCCEED,
            "case {case:?}: the deployment must succeed, got {status}"
        );
        // BOTH addressings answer, whatever endpoint the app was created at: the PATH that
        // names the app and the branch on the announced address, and the host a client
        // composes by prefixing the branch's label to that address.
        let addressings = vec![
            (
                "the path this plane serves the site under",
                reported.clone(),
                format!("{LOCAL_MARKER}/{app_id}/{display_name}/"),
                reported.clone(),
                format!("{LOCAL_MARKER}/{app_id}/another-branch/"),
            ),
            (
                "the host composed from the two members",
                format!("{display_name}.{reported}"),
                "/".to_string(),
                format!("another-branch.{reported}"),
                "/".to_string(),
            ),
        ];
        for (addressing, visited_host, visited_path, other_host, other_path) in addressings {
            let visited = hosted
                .visit_host("GET", &visited_host, &visited_path)
                .await;
            assert_eq!(
                visited.status, 200,
                "case {case:?} via {addressing:?}: a GET of {visited_host:?}{visited_path:?} \
                 must be answered, got {visited:?}"
            );
            assert_eq!(
                visited.body, body,
                "case {case:?} via {addressing:?}: expected the deployed document, got {:?}",
                String::from_utf8_lossy(&visited.body)
            );

            // And nothing else is served there: a branch label this app has no branch
            // under is not served at all, so the edge answers for the branch the address
            // names rather than for the app. What such a request earns instead is the
            // framework's, and depends on the endpoint it was addressed at, so what is
            // pinned here is that the site was not served.
            let missed = hosted.visit_host("GET", &other_host, &other_path).await;
            assert_ne!(
                missed.status, 200,
                "case {case:?} via {addressing:?}: a branch this app does not have must not \
                 be served, got {missed:?}"
            );
            assert_ne!(
                missed.body, body,
                "case {case:?} via {addressing:?}: a branch this app does not have must not \
                 answer this site's document"
            );
        }

        // The announced address ITSELF names no branch, so the site is not served there:
        // the control plane keeps answering at the address it answered the create at.
        let apex = hosted.visit_host("GET", &reported, "/").await;
        assert_ne!(
            apex.body, body,
            "case {case:?}: the announced address names no branch, so no site is served at \
             its root, got {apex:?}"
        );
    }
}

/// Rule: the announced address is an address of this emulator and nothing a request carried,
/// so it follows neither the app's name nor anything else the create stated — and it stays an
/// address: a `host[:port]`, with no scheme, userinfo or path.
///
/// The rows differ along the one thing a request can vary that the member might have
/// followed — the app's `name` (a plain one, one carrying digits, hyphens and mixed case,
/// the shortest and the longest the member allows) — crossed with the endpoint the create
/// was addressed at, which is the one thing it DOES follow.
#[tokio::test]
async fn an_apps_announced_address_follows_the_endpoint_and_not_the_request() {
    // "The name of the Amplify app" is `length 1..255`
    // (`smithy_query(query="shape",shape="CreateAppRequest")`), so the rows below are the
    // ends of that range beside two ordinary names.
    let names: Vec<(&str, String)> = vec![
        ("a plain name", "hosting-plain".to_string()),
        (
            "a name carrying digits, hyphens and mixed case",
            "Hosting-2nd-App-9".to_string(),
        ),
        ("the shortest name a request may send", "a".to_string()),
        ("the longest name a request may send", "n".repeat(255)),
    ];
    for (name_case, name) in names {
        for row in rows() {
            let case = format!("{name_case} at {}", row.endpoint);
            let emulator = Emulator::new();
            let created = emulator
                .call_at(row.endpoint, "POST", "/apps", Some(&json!({ "name": name })))
                .await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: expected HTTP 200 from CreateApp, got {created:?}"
            );
            let app = created.member("app");
            let app_id = string_member(&app, "appId");
            let reported = string_member(&app, "defaultDomain");

            // The address this emulator answered that create at, whatever else the request
            // carried.
            let expected = announced_domain(row.endpoint);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected the announced address {expected:?}, got {reported:?}"
            );
            assert_is_an_address(&case, &reported);
            // ROUND TRIP: the same address is what a later read of the app reports.
            let read_back = read_app(&emulator, row.endpoint, &app_id).await;
            assert_eq!(
                string_member(&read_back, "defaultDomain"),
                reported,
                "case {case:?}: GetApp must report the app's own address, got {read_back:?}"
            );
        }
    }
}

/// Rule, read the other way: the announced address is the ADDRESS this emulator answers on,
/// which the apps of one emulator share — so what names ONE app's site is the PATH the plane
/// serves it under, and a host that names a branch label alone, which two apps both hold a
/// branch under, addresses no single site and serves none.
#[tokio::test]
async fn one_emulators_apps_share_its_address_and_are_named_by_the_path() {
    let endpoint = "127.0.0.1:44285";
    let display_name = "main";
    let emulator = Emulator::new();
    let first = emulator
        .call_at(
            endpoint,
            "POST",
            "/apps",
            Some(&json!({ "name": "hosting-sibling" })),
        )
        .await;
    assert_eq!(
        first.status, 200,
        "case \"the first app\": expected HTTP 200 from CreateApp, got {first:?}"
    );
    let first_app = first.member("app");
    let first_id = string_member(&first_app, "appId");
    let announced = string_member(&first_app, "defaultDomain");
    assert_eq!(
        announced,
        announced_domain(endpoint),
        "case \"the first app\": expected the address this emulator answered at, got \
         {announced:?}"
    );

    let hosted = Hosted::adopt(
        emulator,
        first_id.clone(),
        &json!({ "branchName": display_name }),
    )
    .await;
    let body = b"<html>the first app</html>".to_vec();
    let status = hosted.deploy("the first app", &[(ROOT_DOCUMENT, body.as_slice())]).await;
    assert_eq!(
        status, SUCCEED,
        "case \"the first app\": the deployment must succeed, got {status}"
    );

    // While ONE branch answers at the composed host, that host is that branch's site.
    let composed = format!("{display_name}.{announced}");
    let visited = hosted.visit_host("GET", &composed, "/").await;
    assert_eq!(
        visited.status, 200,
        "case \"one app answering at the composed host\": a GET of {composed:?} must be \
         answered, got {visited:?}"
    );
    assert_eq!(
        visited.body, body,
        "case \"one app answering at the composed host\": expected the deployed document, got \
         {:?}",
        String::from_utf8_lossy(&visited.body)
    );

    // A SECOND app of the same emulator is announced at the same address — the one address
    // this emulator answers on — and its branch carries the same label.
    let second = hosted
        .emulator
        .call_at(
            endpoint,
            "POST",
            "/apps",
            Some(&json!({ "name": "hosting-sibling" })),
        )
        .await;
    assert_eq!(
        second.status, 200,
        "case \"the second app\": expected HTTP 200 from CreateApp, got {second:?}"
    );
    let second_app = second.member("app");
    let second_id = string_member(&second_app, "appId");
    assert_eq!(
        string_member(&second_app, "defaultDomain"),
        announced,
        "case \"the second app\": every app of one emulator is announced at the address it \
         answers on, got {second_app:?}"
    );
    assert_ne!(
        second_id, first_id,
        "case \"the second app\": expected a second app, got one id twice"
    );
    let branched = hosted
        .emulator
        .call_at(
            endpoint,
            "POST",
            &format!("/apps/{second_id}/branches"),
            Some(&json!({ "branchName": display_name })),
        )
        .await;
    assert_eq!(
        branched.status, 200,
        "case \"the second app's branch\": expected HTTP 200 from CreateBranch, got {branched:?}"
    );

    // The PATH names the app, so each app's site keeps an address of its own: the first
    // app's path still answers its document, and the second app's own path never answers it.
    let by_path = hosted
        .visit_host(
            "GET",
            &announced,
            &format!("{LOCAL_MARKER}/{first_id}/{display_name}/"),
        )
        .await;
    assert_eq!(
        by_path.status, 200,
        "case \"the first app's own path\": a GET of its site path must be answered, got \
         {by_path:?}"
    );
    assert_eq!(
        by_path.body, body,
        "case \"the first app's own path\": expected the deployed document, got {:?}",
        String::from_utf8_lossy(&by_path.body)
    );
    let others_path = hosted
        .visit_host(
            "GET",
            &announced,
            &format!("{LOCAL_MARKER}/{second_id}/{display_name}/"),
        )
        .await;
    assert_ne!(
        others_path.body, body,
        "case \"the second app's own path\": another app's site must never answer this app's \
         document, got {others_path:?}"
    );

    // And the host that names the branch label ALONE now addresses no single site — two
    // apps hold a branch under it — so none is served there.
    let ambiguous = hosted.visit_host("GET", &composed, "/").await;
    assert_ne!(
        ambiguous.status, 200,
        "case \"a label two apps both hold a branch under\": {composed:?} addresses no single \
         site, got {ambiguous:?}"
    );
    assert_ne!(
        ambiguous.body, body,
        "case \"a label two apps both hold a branch under\": no site must be served at \
         {composed:?}, got {ambiguous:?}"
    );
}
