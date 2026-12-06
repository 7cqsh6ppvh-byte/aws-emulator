// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the INVOKE ADDRESS the artifacts of a deployed stage advertise: the
//! `host` of a Swagger 2.0 export, the `servers[].url` of an OpenAPI 3.0 export, and the
//! endpoint a generated client SDK is bound to.
//!
//! ONE rule about the SHAPE of every one of them:
//!
//! > An address an artifact of a deployed stage advertises is an AUTHORITY followed by the
//! > stage's own base path, and this emulator SERVES the api at it. An artifact whose reader
//! > dials the authority and appends only the artifact's own base path — an exported
//! > definition, in both dialects — therefore carries no path segment of this emulator's own
//! > between the two, while an artifact whose reader appends the whole of the rest of the
//! > invoke path — the endpoint a generated client SDK is bound to — carries whatever names
//! > the api on the address it states.
//!
//! WHICH authority each member states follows that member, the contents of an exported
//! definition being recorded behavior only (the model documents `ExportResponse$body` as the
//! exported definition and says nothing about what is in it):
//!
//! * a 2.0 document's `host` is "the host (name or ip) serving the API", a bare authority a
//!   client of that document DIALS as given, so it is the address this emulator answers the
//!   stage at — the endpoint the request reached, and the api's own `execute-api` host for a
//!   client that resolves AWS's own hosts;
//! * a 3.0 document's ONE Server Object states "a URL to the target host" of the API, which is
//!   the api's own default `execute-api` endpoint
//!   (`{api-id}.execute-api.{region}.amazonaws.com`, the endpoint
//!   `RestApi$disableExecuteApiEndpoint` documents): the exported definition is diffed against,
//!   re-imported from and generated against definitions of the same API taken elsewhere, and
//!   that is the url AWS's own export carries;
//! * a generated client SDK is bound to the whole invoke URL of the stage at the address the
//!   request reached, which is the address that client dials.
//!
//! Both advertised authorities are ones this data plane CLAIMS: it answers an invoke host-style
//! on `{api-id}.execute-api.{region}.amazonaws.com`, by the STAGE the path names on the
//! emulator's own endpoint, and behind the reserved `/_aws/execute-api/{api-id}` prefix.
//!
//! Every case drives the real wire path — an HTTP request through the multi-service router
//! into the mounted service — and then CALLS the address the artifact advertised, so what is
//! asserted is that the advertised endpoint serves the api rather than how a handler spelled
//! it.
//!
//! The rows span what the rules generalise over: the endpoint the request was addressed at (a
//! loopback literal with a port, the same endpoint by its loopback NAME on another port, an
//! endpoint a forwarding front end states the client dialled rather than the upstream socket
//! the request arrived on, and one of AWS's own service hosts, signed for two different
//! Regions), the stage name the artifact is of, the artifact that advertises the address (both
//! `exportType` dialects and a generated SDK) and the SERIALIZATION the document is downloaded
//! as (`accepts`: the default, JSON and YAML — an advertised address is a property of the
//! document rather than of the media type it travels in). The recorded case — one export read
//! off a stage reached at the emulator's own endpoint — is ONE row. The unit test beside the
//! reading itself (`src/service/invoke/announced_address.rs`) carries the endpoint FORMS this
//! suite cannot drive end to end, a bracketed IPv6 address among them: the emulator's front
//! door resolves no target service from such a host, so an unsigned data-plane request to one
//! reaches no service to claim it.

use bytes::Bytes;
use serde_json::Value;

use crate::execute_api_data_plane::{deploy, invoke_on_host, json_template, mock_resource};
use crate::rest_api_lifecycle::{create_api, Gateway};

/// The scheme every advertised invoke address carries: this emulator serves HTTPS, and
/// "clients can invoke your API with the default
/// https://{api_id}.execute-api.{region}.amazonaws.com endpoint"
/// (`RestApi$disableExecuteApiEndpoint`).
const SCHEME: &str = "https";

/// The resource path the deployed `MOCK` method answers on, and the body it answers with —
/// reaching it is what "the advertised address is served" means.
const RESOURCE_PATH: &str = "items";
const SERVED_BODY: &str = r#"{"at":"items"}"#;

/// Which host a row's SERVING address is: the one the 2.0 export's `host` and the generated
/// SDK state, because a client of either dials it as given.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Advertised {
    /// The emulator's own endpoint, where this data plane resolves a request by the stage
    /// segment of its path, or behind the reserved data-plane prefix.
    EmulatorEndpoint,
    /// The api's own `{api-id}.execute-api.{region}.amazonaws.com` host, which this data
    /// plane claims host-style.
    ExecuteApiHost,
}

/// One row: the endpoint the control-plane request is addressed at, the address a forwarding
/// front end states the client dialled, the Region the request is signed for, the stage the
/// artifacts are of, and which host the serving address is.
struct Row {
    case: &'static str,
    /// The `Host` the control-plane request carries — the endpoint the client is configured
    /// with, or the upstream socket a front end re-addressed the request to.
    host: &'static str,
    /// The address a forwarding front end states the client dialled
    /// (`x-forwarded-host`), for a row that arrives through one: it is the only statement of
    /// that address which survives the hop, so it is the address an artifact advertises.
    forwarded: Option<&'static str>,
    region: &'static str,
    stage: &'static str,
    advertised: Advertised,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the recorded case: a client configured with the emulator's loopback \
                   endpoint",
            host: "127.0.0.1:39461",
            forwarded: None,
            region: "us-west-2",
            stage: "prod",
            advertised: Advertised::EmulatorEndpoint,
        },
        Row {
            case: "the same endpoint by its loopback NAME on another port, another stage",
            host: "localhost:9297",
            forwarded: None,
            region: "ap-south-1",
            stage: "beta-2",
            advertised: Advertised::EmulatorEndpoint,
        },
        Row {
            case: "a request a front end re-addressed: the address it states the client \
                   dialled, not the upstream socket",
            host: "127.0.0.1:39697",
            forwarded: Some("127.0.0.1:41299"),
            region: "us-west-2",
            stage: "live",
            advertised: Advertised::EmulatorEndpoint,
        },
        Row {
            case: "a client that resolves AWS's own hosts: the api's own execute-api host",
            host: "apigateway.us-east-1.amazonaws.com",
            forwarded: None,
            region: "us-east-1",
            stage: "prod",
            advertised: Advertised::ExecuteApiHost,
        },
        Row {
            case: "the same client in another Region, whose host names that Region",
            host: "apigateway.eu-west-1.amazonaws.com",
            forwarded: None,
            region: "eu-west-1",
            stage: "v1",
            advertised: Advertised::ExecuteApiHost,
        },
    ]
}

impl Row {
    /// The api's own default `execute-api` host for the Region the export was asked for — the
    /// authority an exported 3.0 document's Server Object states, whatever address the request
    /// reached, and the serving host of a client that resolves AWS's own hosts.
    fn execute_api_authority(&self, api: &str) -> String {
        format!("{api}.execute-api.{}.amazonaws.com", self.region)
    }

    /// The address this emulator SERVES the stage at for this row: the endpoint the client
    /// dialled — which a front end states for a request it re-addressed — and the api's own
    /// `execute-api` host for a client that resolves AWS's own hosts.
    fn serving_authority(&self, api: &str) -> String {
        match self.advertised {
            Advertised::EmulatorEndpoint => self.forwarded.unwrap_or(self.host).to_string(),
            Advertised::ExecuteApiHost => self.execute_api_authority(api),
        }
    }

    /// The path that names the api on the dialled host ahead of the stage: the reserved
    /// data-plane prefix on the emulator's own endpoint, and nothing on the api's own
    /// `execute-api` host, whose whole path space is one api's invoke path.
    fn path_prefix(&self, api: &str) -> String {
        match self.advertised {
            Advertised::EmulatorEndpoint => format!("/_aws/execute-api/{api}"),
            Advertised::ExecuteApiHost => String::new(),
        }
    }

    /// The base path of the row's stage, which a 2.0 `basePath` states ("MUST start with a
    /// leading slash"): the stage's own segment, which this emulator resolves on its own
    /// endpoint by the stage the path names.
    fn base_path(&self) -> String {
        format!("/{}", self.stage)
    }

    /// The whole invoke URL of the row's stage as a generated client calls it: the serving
    /// address, whatever names the api on it, and the stage.
    fn invoke_url(&self, api: &str) -> String {
        format!(
            "{SCHEME}://{}{}{}",
            self.serving_authority(api),
            self.path_prefix(api),
            self.base_path()
        )
    }

    /// The URL a reader of the exported 3.0 document resolves once it fills the `{basePath}`
    /// variable in: the api's own `execute-api` endpoint and the stage, with nothing in
    /// between.
    fn definition_invoke_url(&self, api: &str) -> String {
        format!(
            "{SCHEME}://{}{}",
            self.execute_api_authority(api),
            self.base_path()
        )
    }
}

/// Send one request to the control plane at the row's own endpoint, signed for its Region,
/// answering the status and the body bytes.
///
/// Built here rather than through the shared `call` helper because what every case varies is
/// exactly the endpoint the request is ADDRESSED at, which that helper fixes.
async fn call_at(row: &Row, gateway: &Gateway, uri: &str) -> (u16, Vec<u8>) {
    call_at_accepting(row, gateway, uri, None).await
}

/// [`call_at`] with the `Accept` header `GetExport$accepts` is bound to, for the cases that
/// ask for one serialization of the document rather than the default.
async fn call_at_accepting(
    row: &Row,
    gateway: &Gateway,
    uri: &str,
    accepts: Option<&str>,
) -> (u16, Vec<u8>) {
    let mut builder = http::Request::builder()
        .method("GET")
        .uri(uri)
        .header("host", row.host)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{}/apigateway/aws4_request, \
                 SignedHeaders=host, Signature=0",
                row.region
            ),
        );
    if let Some(forwarded) = row.forwarded {
        builder = builder.header("x-forwarded-host", forwarded);
    }
    if let Some(accepts) = accepts {
        builder = builder.header("accept", accepts);
    }
    let request = builder
        .body(Bytes::new())
        .expect("the test request is well formed");
    let response = gateway.send(request).await;
    let status = response.status().as_u16();
    (status, response.into_body().to_vec())
}

/// The export document of the row's stage in `dialect`, as the JSON file a caller downloads.
async fn export_document(row: &Row, gateway: &Gateway, api: &str, dialect: &str) -> Value {
    let (status, body) = call_at(
        row,
        gateway,
        &format!("/restapis/{api}/stages/{}/exports/{dialect}", row.stage),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?} as {dialect}: expected 200 from GetExport, got {status} with {:?}",
        row.case,
        String::from_utf8_lossy(&body)
    );
    serde_json::from_slice(&body).unwrap_or_else(|error| {
        panic!(
            "case {:?} as {dialect}: expected a JSON export, got {error} for {:?}",
            row.case,
            String::from_utf8_lossy(&body)
        )
    })
}

/// Every file of the SDK generated for the row's stage, as one text — what a
/// language-independent assertion about the generated sources reads.
async fn sdk_project(row: &Row, gateway: &Gateway, api: &str, sdk_type: &str) -> String {
    let (status, body) = call_at(
        row,
        gateway,
        &format!("/restapis/{api}/stages/{}/sdks/{sdk_type}", row.stage),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {:?} as {sdk_type}: expected 200 from GetSdk, got {status} with {:?}",
        row.case,
        String::from_utf8_lossy(&body)
    );
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(body)).unwrap_or_else(|error| {
        panic!(
            "case {:?} as {sdk_type}: expected a zip archive, got {error}",
            row.case
        )
    });
    let mut text = String::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap_or_else(|error| {
            panic!(
                "case {:?} as {sdk_type}: expected entry {index}, got {error}",
                row.case
            )
        });
        std::io::Read::read_to_string(&mut entry, &mut text).unwrap_or_else(|error| {
            panic!(
                "case {:?} as {sdk_type}: expected the text of entry {index}, got {error}",
                row.case
            )
        });
        text.push('\n');
    }
    text
}

/// Stand the row's api up: one `MOCK` method under [`RESOURCE_PATH`], deployed to the row's
/// stage. Answers the api id.
async fn deployed_api(row: &Row, gateway: &Gateway) -> String {
    let (api, root) = create_api(gateway, row.case).await;
    mock_resource(
        gateway,
        &api,
        &root,
        RESOURCE_PATH,
        "GET",
        "200",
        json_template(SERVED_BODY),
    )
    .await;
    deploy(gateway, &api, row.stage).await;
    api
}

/// Assert the address an artifact advertised is one this emulator SERVES: a request to
/// `invoke_path` on `authority` reaches the method the stage deployed.
async fn assert_served(
    row: &Row,
    gateway: &Gateway,
    authority: &str,
    artifact: &str,
    invoke_path: &str,
) {
    let path = format!("{invoke_path}/{RESOURCE_PATH}");
    let answered = invoke_on_host(gateway, authority, "GET", &path, &[]).await;
    assert_eq!(
        answered.status, 200,
        "case {:?}: the address {artifact} advertised ({SCHEME}://{authority}{path}) must \
         serve the api, got {} with {:?}",
        row.case, answered.status, answered.body
    );
    assert_eq!(
        answered.body, SERVED_BODY,
        "case {:?}: expected the deployed method's body at the address {artifact} \
         advertised, got {:?}",
        row.case, answered.body
    );
}

/// Assert the SERVING address a client dials as given names no AWS host for a client that
/// resolves none.
fn assert_reachable_authority(row: &Row, authority: &str, artifact: &str) {
    if row.advertised == Advertised::EmulatorEndpoint {
        assert!(
            !authority.ends_with("amazonaws.com"),
            "case {:?}: {artifact} must not advertise an AWS host no client of this emulator \
             resolves, got {authority:?}",
            row.case
        );
    }
}

#[tokio::test]
async fn a_swagger_export_advertises_the_host_the_emulator_serves_the_stage_on() {
    for row in rows() {
        let gateway = Gateway::new();
        let api = deployed_api(&row, &gateway).await;
        let document = export_document(&row, &gateway, &api, "swagger").await;

        let host = document["host"].as_str().unwrap_or_default();
        assert_eq!(
            host,
            row.serving_authority(&api),
            "case {:?}: expected the swagger export's host to be the address the stage is \
             served at, got {document}",
            row.case
        );
        assert_reachable_authority(&row, host, "the swagger export's host");
        // A bare authority: a 2.0 `host` "MUST be the host only and does not include the
        // scheme nor sub-paths", so no segment of this emulator's own addressing is in it.
        assert!(
            !host.contains('/'),
            "case {:?}: expected a bare authority as the swagger export's host, got {host:?}",
            row.case
        );
        assert_eq!(
            document["basePath"].as_str().unwrap_or_default(),
            row.base_path(),
            "case {:?}: expected the stage as the basePath, got {document}",
            row.case
        );
        assert_eq!(
            document["schemes"],
            serde_json::json!([SCHEME]),
            "case {:?}: expected the https invoke scheme, got {document}",
            row.case
        );
        assert_served(
            &row,
            &gateway,
            &row.serving_authority(&api),
            "the swagger export",
            &row.base_path(),
        )
        .await;
    }
}

#[tokio::test]
async fn an_oas30_export_advertises_the_apis_own_execute_api_endpoint() {
    for row in rows() {
        let gateway = Gateway::new();
        let api = deployed_api(&row, &gateway).await;
        let document = export_document(&row, &gateway, &api, "oas30").await;

        let server = &document["servers"][0];
        let url = server["url"].as_str().unwrap_or_default();
        // The `{basePath}` variable stands where the stage goes and carries the stage name as
        // its default, so the url a reader resolves is the stage's own invoke URL on the api's
        // own `execute-api` endpoint — the api id as the authority's leading DNS label, and no
        // path segment of this emulator's own ahead of the variable.
        assert_eq!(
            url,
            format!("{SCHEME}://{}/{{basePath}}", row.execute_api_authority(&api)),
            "case {:?}: expected the oas30 export to name the api's own execute-api endpoint, \
             got {document}",
            row.case
        );
        assert_eq!(
            server["variables"]["basePath"]["default"]
                .as_str()
                .unwrap_or_default(),
            row.stage,
            "case {:?}: expected the stage as the basePath variable's default, got {document}",
            row.case
        );
        assert_eq!(
            document["servers"].as_array().map(Vec::len),
            Some(1),
            "case {:?}: expected exactly one server, got {document}",
            row.case
        );
        let authority = url
            .trim_start_matches("https://")
            .split('/')
            .next()
            .unwrap_or_default();
        assert_eq!(
            authority.split('.').next(),
            Some(api.as_str()),
            "case {:?}: expected the api id as the leading DNS label of the server URL, got \
             {authority:?}",
            row.case
        );
        // Nothing but the document's own base-path variable stands under the authority: a
        // reader that dials it and appends one base path addresses the API and no addressing
        // of this emulator's own.
        let under_the_authority = url
            .strip_prefix(&format!("{SCHEME}://{authority}"))
            .unwrap_or_default();
        assert_eq!(
            under_the_authority, "/{basePath}",
            "case {:?}: expected nothing but the base path under the authority, got \
             {under_the_authority:?}",
            row.case
        );
        let resolved = url.replace("{basePath}", row.stage);
        assert_eq!(
            resolved,
            row.definition_invoke_url(&api),
            "case {:?}: expected the resolved server URL to be the stage's invoke URL on the \
             api's own endpoint, got {resolved:?}",
            row.case
        );
        // The endpoint the document names is one this emulator answers for, host-style: the
        // resolved URL reaches the deployed method.
        assert_served(
            &row,
            &gateway,
            &row.execute_api_authority(&api),
            "the oas30 export",
            &row.base_path(),
        )
        .await;
    }
}

#[tokio::test]
async fn a_generated_sdk_is_bound_to_the_host_the_emulator_serves_the_stage_on() {
    for row in rows() {
        let gateway = Gateway::new();
        let api = deployed_api(&row, &gateway).await;
        // One generator is enough for the address: every generator is bound to the same
        // endpoint, and `stage_sdk` holds the table over the generators themselves.
        let project = sdk_project(&row, &gateway, &api, "javascript").await;

        let expected = row.invoke_url(&api);
        assert!(
            project.contains(&expected),
            "case {:?}: expected the generated client to call {expected:?}, got {project}",
            row.case
        );
        assert_reachable_authority(&row, &row.serving_authority(&api), "the generated SDK");
        if row.advertised == Advertised::EmulatorEndpoint {
            let unreachable = format!("{api}.execute-api.{}.amazonaws.com", row.region);
            assert!(
                !project.contains(&unreachable),
                "case {:?}: expected no AWS host this emulator does not serve in the \
                 generated client, got {unreachable:?} in {project}",
                row.case
            );
        }
        assert_served(
            &row,
            &gateway,
            &row.serving_authority(&api),
            "the generated SDK",
            &format!("{}{}", row.path_prefix(&api), row.base_path()),
        )
        .await;
    }
}

/// The reserved path segment this emulator names its own data planes behind
/// (`/_aws/execute-api/{api-id}`), which is addressing of the emulator's own and so belongs in
/// no exported definition: a reader of the document would take it for part of the API's base
/// path.
const EMULATOR_PATH_NAMESPACE: &str = "/_aws/";

/// The serializations `GetExport$accepts` selects between — "the content-type of the export,
/// for example application/json" — plus the request that asks for none and takes the default.
const SERIALIZATIONS: &[Option<&str>] = &[None, Some("application/json"), Some("application/yaml")];

#[tokio::test]
async fn an_exported_definition_advertises_an_authority_and_the_stage_in_every_serialization() {
    for row in rows() {
        let gateway = Gateway::new();
        let api = deployed_api(&row, &gateway).await;
        // The rows of this table are the dialect crossed with the serialization the request
        // asks for, because an advertised address is a property of the DOCUMENT and not of the
        // media type it is downloaded as — the recorded case asks for `application/yaml`,
        // which no parsed-document assertion above reads.
        for dialect in ["swagger", "oas30"] {
            for accepts in SERIALIZATIONS {
                let case = format!(
                    "{:?} as {dialect} accepting {}",
                    row.case,
                    accepts.unwrap_or("the default")
                );
                let (status, body) = call_at_accepting(
                    &row,
                    &gateway,
                    &format!("/restapis/{api}/stages/{}/exports/{dialect}", row.stage),
                    *accepts,
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case}: expected 200 from GetExport, got {status} with {:?}",
                    String::from_utf8_lossy(&body)
                );
                let document = String::from_utf8_lossy(&body).to_string();
                // The defect this rule exists for: no segment of this emulator's own
                // addressing is in the document, whatever the dialect or the serialization.
                assert!(
                    !document.contains(EMULATOR_PATH_NAMESPACE),
                    "case {case}: expected no addressing of this emulator's own in the \
                     exported definition, got {EMULATOR_PATH_NAMESPACE:?} in {document}"
                );
                let advertised = match dialect {
                    // The 3.0 Server Object's url: the api's own `execute-api` endpoint and
                    // the document's own base-path variable, with nothing in between.
                    "oas30" => format!(
                        "https://{}/{{basePath}}",
                        row.execute_api_authority(&api)
                    ),
                    // The 2.0 `host`: the bare authority this emulator serves the stage at.
                    _ => row.serving_authority(&api),
                };
                assert!(
                    document.contains(&advertised),
                    "case {case}: expected the definition to advertise {advertised:?}, got \
                     {document}"
                );
                // The base path the definition is of is asserted in the member that carries
                // it by the parsed-document tests above (`basePath` for 2.0, the base-path
                // variable's default for 3.0); the stage's own text appears in several
                // members, so it is not asserted again here.
            }
        }
        // Both advertised addresses are served: the api's own `execute-api` endpoint, which
        // the 3.0 document names, and the address this emulator serves the stage at, which the
        // 2.0 document names.
        assert_served(
            &row,
            &gateway,
            &row.execute_api_authority(&api),
            "the oas30 export",
            &row.base_path(),
        )
        .await;
        assert_served(
            &row,
            &gateway,
            &row.serving_authority(&api),
            "the swagger export",
            &row.base_path(),
        )
        .await;
    }
}
