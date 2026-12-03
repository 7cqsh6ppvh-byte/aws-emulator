// SPDX-License-Identifier: CC0-1.0

//! What an exported definition ADVERTISES as the address its api is called at, over real
//! connections to that address.
//!
//! The rule, one level above the recorded case (an HTTP api created and then exported through a
//! client configured with this emulator's own endpoint):
//!
//! > The one Server Object of an exported OpenAPI definition advertises an address THIS EMULATOR
//! > serves THAT api's invoke traffic on, as the scheme and authority a client dials followed by
//! > the `{basePath}` template and nothing else. A reader of the document dials the url's
//! > authority and appends only the document's own base path, so every part of the url belongs to
//! > the API: the authority is the address of the socket that api's own endpoint is served on — an
//! > address literal of this machine with the port that socket landed on, dialled as it stands —
//! > and no segment of this emulator's own addressing stands between it and the template.
//! > Substituting the variable and appending a route's path therefore reaches that route's
//! > integration, each api of the account is advertised at an address of its own, and the address
//! > is the API's rather than the caller's: it is the same whichever endpoint asked for the
//! > document, and exporting changes nothing the api itself reports.
//!
//! The rows span what the rule generalises over: the Region the api was created in and the
//! operation that minted it (`published_endpoint_documented_host::rows`, which covers
//! `CreateApi` and `ImportApi` across four Regions, the emulator's own default among them), the
//! configuration the export selects (the api's latest, served under no base path, and a NAMED
//! stage, served under its own), and the endpoint the export request was addressed at (this
//! emulator's own, and one of AWS's own service hosts).
//!
//! What an emulator served on NO port at all advertises — one that nobody dials, so no api has a
//! socket of its own — is `api_export_published_server`'s.
//!
//! Three rules in all: the address a document advertises and what it serves (the table above),
//! that each api of one account is advertised at an address of its own, and that DELETING the api
//! closes the address its documents advertised.

use serde_json::Value;
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

use crate::api_export_published_server::{export_text, OAS30};
use crate::api_lifecycle::{as_str, call_at_host};
use crate::custom_domain_mapping_invoke::ANSWER_DEADLINE;
use crate::published_endpoint_documented_host::{
    emulator_served_on_a_port, host_of, minted, published_parts, rows, MintedBy, Row,
    EMULATOR_HOST, LOCAL_MARKER, NAMED_STAGE, ROUTE_PATH, SERVED, UPSTREAM,
};
use crate::published_invoke_socket_front_door::request;

/// The endpoint the emulator built below is taken to be served at — which is what makes an api
/// get a socket of its own — spelled as `published_endpoint_documented_host` spells it, and
/// never dialled: every case dials the port an api's own socket landed on.
const SERVED_AT: &str = "https://127.0.0.1:9297";

/// The server variable an exported document templates its one url's base path with, written out
/// here rather than taken from the service so the table asserts the rule.
const BASE_PATH_TEMPLATE: &str = "/{basePath}";

/// The status and sentence an api's endpoint answers a request it serves nothing for, which is
/// what an address advertised for ANOTHER api of the account answers this route's path with.
const NOT_FOUND: u16 = 404;
const NOT_FOUND_MESSAGE: &str = "Not Found";

/// One of AWS's own service hosts in `region`, which is what a client that resolves them sends.
fn aws_own_host(region: &str) -> String {
    format!("apigateway.{region}.amazonaws.com")
}

/// The `servers[0].url` of the document `ExportApi` answers for `api_id`, exported through
/// `export_host` and selecting `stage_name` (or the api's latest configuration for `None`),
/// beside the base path the document declares for it.
async fn advertised(
    emulator: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    region: &str,
    export_host: &str,
    stage_name: Option<&str>,
) -> (String, String) {
    let selection = stage_name
        .map(|stage_name| format!("&stageName={stage_name}"))
        .unwrap_or_default();
    let (status, text) = export_text(
        emulator,
        export_host,
        region,
        &format!("/v2/apis/{api_id}/exports/{OAS30}?outputType=JSON{selection}"),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ExportApi must answer 200, got {status} {text}"
    );
    let document: Value = serde_json::from_str(&text).unwrap_or_else(|error| {
        panic!("case {case:?}: the JSON output type must parse as JSON, got {error}: {text}")
    });
    let servers = document
        .get("servers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        servers.len(),
        1,
        "case {case:?}: an exported document names one server, got {document}"
    );
    let url = document
        .pointer("/servers/0/url")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let base_path = document
        .pointer("/servers/0/variables/basePath/default")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the server must declare the basePath variable its url templates, \
                 got {document}"
            )
        })
        .to_string();
    (url, base_path)
}

/// The authority a reader of `url` dials and the invoke path it reaches `route_path` at once the
/// `{basePath}` variable is substituted with `base_path` — the composition a reader of a Server
/// Object makes, and nothing else.
fn resolved(url: &str, base_path: &str, route_path: &str) -> (String, String) {
    let substituted = url.replace(BASE_PATH_TEMPLATE, &format!("/{base_path}"));
    let (authority, path) = published_parts(&substituted);
    (
        authority,
        format!("{}{route_path}", path.trim_end_matches('/')),
    )
}

/// Assert that `url` is a scheme, an authority a client of this machine dials as it stands, and
/// the base-path template — with nothing of this emulator's own addressing in between — and
/// answer the authority it names.
fn dialable_authority(case: &str, url: &str) -> String {
    assert!(
        url.starts_with("https://"),
        "case {case:?}: an HTTP api is invoked over https, got {url:?}"
    );
    let (authority, path) = published_parts(url);
    assert_eq!(
        path, BASE_PATH_TEMPLATE,
        "case {case:?}: the advertised url carries the base-path template as its whole path, so \
         a reader that substitutes it addresses the api and nothing of this emulator's own, got \
         {url:?}"
    );
    assert!(
        !url.contains(LOCAL_MARKER),
        "case {case:?}: no segment of this emulator's own addressing may stand ahead of the base \
         path, got {url:?}"
    );
    assert!(
        !url.contains("amazonaws.com"),
        "case {case:?}: a name AWS publishes its own endpoints under resolves nowhere near this \
         process, so it is advertised nowhere, got {url:?}"
    );
    // The authority is an ADDRESS, not a name this service minted: a client resolves nothing to
    // reach it, and the interface is the one the core binds its listeners on.
    let host = host_of(&authority);
    let address: std::net::IpAddr = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse()
        .unwrap_or_else(|_| {
            panic!("case {case:?}: expected the address the api's socket landed on, got {url:?}")
        });
    assert!(
        address.is_loopback(),
        "case {case:?}: expected the interface the core binds its listeners on, got {url:?}"
    );
    assert!(
        authority
            .rsplit_once(':')
            .is_some_and(|(_host, port)| port.parse::<u16>().is_ok_and(|port| port != 0)),
        "case {case:?}: the advertised address names the port it is served on, got {url:?}"
    );
    authority
}

/// RULE: an exported definition advertises the address this emulator serves that api's invoke
/// traffic on — authority plus the base-path template, with no path of the emulator's own — and
/// resolving the template reaches the exported configuration's own route.
#[tokio::test(flavor = "multi_thread")]
async fn an_exported_document_advertises_an_address_that_serves_the_exported_configuration() {
    for row in rows() {
        let case = row.case;
        let emulator = emulator_served_on_a_port();
        let api = minted(&emulator, &row).await;
        let mut authorities: Vec<(String, String)> = Vec::new();

        for export_host in [EMULATOR_HOST.to_string(), aws_own_host(row.region)] {
            // The configuration the export selects: the api's latest, which is served under no
            // base path at all, and a NAMED stage, which is served under its own name.
            for (selection, stage_name, expected_base_path) in [
                ("the api's latest configuration", None, ""),
                ("a named stage", Some(NAMED_STAGE), NAMED_STAGE),
            ] {
                let case = &format!("{case} / {selection} exported at {export_host}");
                let (url, base_path) = advertised(
                    &emulator,
                    case,
                    &api.api_id,
                    row.region,
                    &export_host,
                    stage_name,
                )
                .await;
                let authority = dialable_authority(case, &url);
                assert_eq!(
                    base_path, expected_base_path,
                    "case {case:?}: the basePath variable must default to the base path the \
                     exported configuration is served under, got {url:?} with {base_path:?}"
                );

                // And the advertised address SERVES that configuration: the url a reader
                // resolves, with the route's own path appended, reaches the route's integration
                // over a real connection to the address the document named.
                let (dialled, invoke_path) = resolved(&url, &base_path, ROUTE_PATH);
                let answered = request(case, &dialled, "GET", &invoke_path, &dialled, &[]).await;
                assert_eq!(
                    answered.status, SERVED,
                    "case {case:?}: expected {dialled}{invoke_path} to reach the route's \
                     integration, got {answered:?}"
                );
                assert_eq!(
                    answered.field("location"),
                    Some(UPSTREAM),
                    "case {case:?}: expected the request sent to the upstream the route's \
                     integration names, got {answered:?}"
                );
                authorities.push((case.to_string(), authority));
            }
        }

        // The address is the API's rather than the caller's: every export of one api advertises
        // one address, whichever endpoint asked for the document and whichever configuration it
        // selected, so a document handed on stays dialable.
        let (first_case, first) = authorities
            .first()
            .cloned()
            .expect("every row exports at least once");
        for (other_case, authority) in &authorities {
            assert_eq!(
                *authority, first,
                "case {case:?}: expected one address for one api, got {authority:?} for \
                 {other_case:?} and {first:?} for {first_case:?}"
            );
        }

        // Exporting a definition REPORTS: the address the api itself publishes is untouched by
        // it, so a client reading the api after the export is told what it was told before.
        let (status, read) = call_at_host(
            &emulator,
            EMULATOR_HOST,
            row.region,
            "GET",
            &format!("/v2/apis/{}", api.api_id),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetApi must answer 200, got {status} {read}"
        );
        assert_eq!(
            as_str(&read, "apiEndpoint"),
            api.api_endpoint,
            "case {case:?}: GetApi must report the endpoint the create published, got {read}"
        );
    }
}

/// RULE: each api of one account is advertised at an address of its OWN, and that address serves
/// that api's records alone — the path a route of ANOTHER api answers is served nothing there.
#[tokio::test(flavor = "multi_thread")]
async fn each_api_of_one_account_is_advertised_at_an_address_of_its_own() {
    let case = "two apis of one account, exported one after the other";
    let emulator = emulator_served_on_a_port();
    let region = rows()[0].region;
    let row = Row {
        case,
        region,
        minted_by: MintedBy::Create,
    };
    let first = minted(&emulator, &row).await;
    // The second api carries no route at all, so the path the first api's route answers is one
    // this api serves nothing for: an address advertised for it that served that path would be
    // answering for another api's records.
    let second = routeless_api(&emulator, case, region).await;

    let first_authority = advertised_authority(&emulator, case, &first.api_id, region).await;
    let second_authority = advertised_authority(&emulator, case, &second, region).await;
    assert_ne!(
        first_authority, second_authority,
        "case {case:?}: expected each api advertised at an address of its own, got \
         {first_authority:?} for both"
    );
    // Dialled as the document states it, each address answers from the api it was advertised
    // for: the first serves its route, and the second — whose api holds none — serves nothing
    // at that path.
    let served = request(
        case,
        &first_authority,
        "GET",
        ROUTE_PATH,
        &first_authority,
        &[],
    )
    .await;
    assert_eq!(
        served.status, SERVED,
        "case {case:?}: expected the first api's own route at {first_authority}{ROUTE_PATH}, got \
         {served:?}"
    );
    let refused = request(
        case,
        &second_authority,
        "GET",
        ROUTE_PATH,
        &second_authority,
        &[],
    )
    .await;
    assert_eq!(
        (refused.status, refused.message().as_str()),
        (NOT_FOUND, NOT_FOUND_MESSAGE),
        "case {case:?}: expected the second api to serve nothing at {second_authority}{ROUTE_PATH}, \
         got {refused:?}"
    );
}

/// RULE: deleting the api closes the address its exported documents advertised, and withdraws the
/// engine-wide record that said which service answers there — a document a client is still holding
/// stops reaching anything, rather than reaching whatever the port is reused for.
#[tokio::test(flavor = "multi_thread")]
async fn deleting_the_api_closes_the_address_its_document_advertised() {
    let case = "an api exported and then deleted";
    let (emulator, engine) = served_emulator_with_its_engine();
    let region = rows()[0].region;
    let api = minted(
        &emulator,
        &Row {
            case,
            region,
            minted_by: MintedBy::Create,
        },
    )
    .await;
    let authority = advertised_authority(&emulator, case, &api.api_id, region).await;
    // While the api exists, the advertised address serves its route, and the register every
    // reader of an address looks in names this service as the one answering there.
    let served = request(case, &authority, "GET", ROUTE_PATH, &authority, &[]).await;
    assert_eq!(
        served.status, SERVED,
        "case {case:?}: expected the api's own route at {authority}{ROUTE_PATH} while the api \
         exists, got {served:?}"
    );
    assert!(
        answering_service(&engine, &authority).is_some(),
        "case {case:?}: expected the advertised address {authority:?} recorded as a plane this \
         emulator answers"
    );

    let (status, deleted) = call_at_host(
        &emulator,
        EMULATOR_HOST,
        region,
        "DELETE",
        &format!("/v2/apis/{}", api.api_id),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "case {case:?}: DeleteApi must answer 204, got {status} {deleted}"
    );

    // The record goes with the port: nothing may name a closed address as a plane of this
    // service, because the port the operating system hands out next belongs to whoever gets it.
    assert_eq!(
        answering_service(&engine, &authority),
        None,
        "case {case:?}: expected the record of {authority:?} withdrawn with the api's socket, \
         got {:?}",
        answering_service(&engine, &authority)
    );
    // The port the document advertised is closed, so a client holding that document is refused
    // the connection. A port the operating system has not yet released may still accept one, and
    // the connection may then be severed as the listener goes; what must never happen is that
    // the route is SERVED there, so whatever comes back is read tolerantly and held to that.
    match crate::websocket_transport_data_plane::dial_loopback(case, &authority).await {
        Err(_refused) => {}
        Ok(stream) => {
            let answered = read_tolerantly(stream, &authority, ROUTE_PATH).await;
            assert!(
                !answered.contains(&SERVED.to_string()) && !answered.contains(UPSTREAM),
                "case {case:?}: a deleted api's address must reach no route of it, got \
                 {answered:?}"
            );
        }
    }
}

/// One emulator served on a port — which is what makes an api get a socket of its own — with the
/// ENGINE it was built on.
///
/// The same router `published_endpoint_documented_host::emulator_served_on_a_port` stands up; the
/// engine comes back too because the register of WHICH SERVICE answers at an address lives there
/// (`service_common::published_data_planes`), and that record's lifetime is what the delete case
/// above is about.
fn served_emulator_with_its_engine() -> (MultiServiceRouter, std::sync::Arc<engine::InMemoryEngine>)
{
    let engine = std::sync::Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.set_url_base(
        EndpointUrl::parse(SERVED_AT).expect("the endpoint base is a URL this emulator serves"),
    );
    router.register_service(
        service_com_amazonaws_apigatewayv2_apigatewayv2::EmulatedService::new(
            std::sync::Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// The service this emulator records as answering at `authority`, or `None` for an address it
/// publishes nothing at — read through the one register such a reader looks in.
fn answering_service(engine: &engine::InMemoryEngine, authority: &str) -> Option<String> {
    ::service_common::published_data_planes::PublishedPlanes::of(engine)
        .and_then(|planes| planes.answering_service(authority))
}

/// Write one plain `GET path` on a connection already opened to `authority` and answer whatever
/// comes back, as text — tolerating a far end that closed or reset the connection instead of
/// answering.
///
/// The suites that assert on an ANSWER read it with the one raw client this crate's socket suites
/// share (`published_invoke_socket_front_door::request`, which panics on a severed connection,
/// because for them a severed connection is the defect). Here the assertion is that nothing SERVES
/// the route at a deleted api's address, and a connection severed as its listener goes is the
/// strongest form of that rather than a failure.
async fn read_tolerantly(stream: tokio::net::TcpStream, authority: &str, path: &str) -> String {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let mut stream = stream;
    let wire = format!("GET {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n");
    let written = tokio::time::timeout(ANSWER_DEADLINE, stream.write_all(wire.as_bytes())).await;
    if written.is_err() || written.is_ok_and(|written| written.is_err()) {
        return String::new();
    }
    let mut raw = Vec::new();
    let _ = tokio::time::timeout(ANSWER_DEADLINE, stream.read_to_end(&mut raw)).await;
    String::from_utf8_lossy(&raw).to_string()
}

/// The authority the document exported for `api_id` advertises, for a case that asserts nothing
/// else about the document.
async fn advertised_authority(
    emulator: &MultiServiceRouter,
    case: &str,
    api_id: &str,
    region: &str,
) -> String {
    let (url, _base_path) = advertised(emulator, case, api_id, region, EMULATOR_HOST, None).await;
    dialable_authority(case, &url)
}

/// Create an HTTP api carrying NO route, with the stage that serves an api's root released over
/// it, and answer its id.
async fn routeless_api(emulator: &MultiServiceRouter, case: &str, region: &str) -> String {
    let (status, created) = call_at_host(
        emulator,
        EMULATOR_HOST,
        region,
        "POST",
        "/v2/apis",
        Some(serde_json::json!({
            "name": "export-advertised-routeless",
            "protocolType": "HTTP"
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi must answer 201, got {status} {created}"
    );
    let api_id = as_str(&created, "apiId");
    let (status, stage) = call_at_host(
        emulator,
        EMULATOR_HOST,
        region,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(serde_json::json!({ "stageName": "$default", "autoDeploy": true })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage must answer 201, got {status} {stage}"
    );
    api_id
}
