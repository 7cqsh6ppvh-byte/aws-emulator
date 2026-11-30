// SPDX-License-Identifier: CC0-1.0

//! The SPA ESTATE behind one CloudFront distribution — an Amazon S3 shell origin and an API
//! Gateway REST stage whose `AWS_PROXY` methods write Amazon DynamoDB — reached at the
//! `DomainName` the create published by a viewer that OPENS AN ENCRYPTED CONNECTION there, and
//! by one that sends its request in the clear, with no AWS credential of any kind.
//!
//! RULE: **the address a resource publishes for a client to dial is an address this emulator
//! answers on under the scheme the client opens the connection with, and what answers there is
//! that resource's own data plane: the cache behaviour the viewer path matches decides which
//! origin answers, and the origin's own status and body are what the viewer is served —
//! whichever scheme carried the request.**
//! `Distribution$DomainName` is "the domain name that corresponds to the distribution … such as
//! `d111111abcdef8.cloudfront.net`", the value a client composes `https://<DomainName>/<object>`
//! from, and `CacheBehavior$ViewerProtocolPolicy` `allow-all` is the policy under which
//! "viewers can use HTTP or HTTPS" — so one published address serves both, and a client that
//! follows AWS's own contract (read the name, address the viewer there over TLS) loads the
//! application rather than meeting a refused connection.
//!
//! The encrypted half is what makes the published value usable to a stock client: an `https://`
//! URL is what a browser, an SDK or `requests` composes from a domain name, and a published
//! address that answers only in the clear is one such a client cannot reach at all. The
//! connection here is a real socket carrying a real handshake, verified against the ONE
//! certificate this emulator's listeners present — nothing is accepted blindly — so what is
//! shown is that the published address terminates TLS and serves the same edge behind it.
//!
//! The rows differ along what the rule generalises over: the SCHEME the viewer dialled with
//! (the `http://` and the `https://` halves of the one address), crossed with which cache
//! behaviour the path matches (the default one and the path-pattern one), the kind of origin
//! behind it (an S3 bucket and a deployed REST stage), the viewer's method (a read and a
//! write), the path form (the distribution root under its `DefaultRootObject`, a nested key, a
//! resource under the api), and whether the integration behind the api path may be performed at
//! all (the stage's proxy function grants the gateway `lambda:InvokeFunction`, or grants it
//! nothing). Every request is then held to answering the SAME thing over both schemes, which is
//! what "one address, both halves, one data plane" means.
//!
//! The estate is [`crate::cloudfront_spa_estate_published_edge_address`]'s — its router, its
//! stack, its api, its bucket, its distribution and its deployment poll loop — and the viewer is
//! the one stock client every suite dials a published address with
//! ([`crate::cloudfront_dialled_edge_scheme_publishes_its_series::dial_as_a_viewer`]), carrying a
//! method and an entity of this suite's own; what this suite adds is the estate behind the
//! encrypted half of the address and the comparison between the two halves.

use std::net::SocketAddr;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudfront_dialled_edge_scheme_publishes_its_series::dial_as_a_viewer;
use crate::cloudfront_oac_s3_origin_edge::{edge_listener_authority, is_published_edge_address};
use crate::cloudfront_spa_estate_published_edge_address::{
    awaited_deployment, create_distribution, deployed_api, dynamodb, emulator,
    grant_shell_reads, origin_access_control, provisioned_estate, shell_bucket, API_PREFIX,
    ASSET_BODY, ASSET_KEY, CONFIGURATION_ERROR_BODY, CONFIGURATION_ERROR_STATUS, GRANTED_PATH,
    MISS, SHELL_BODY, UNGRANTED_PATH,
};

// ---------------------------------------------------------------------------
// The viewer, over each half of the one published address
// ---------------------------------------------------------------------------

/// The scheme a viewer opens the connection to the published address with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scheme {
    /// The request sent in the clear, as a client that does not encrypt sends it.
    Cleartext,
    /// The request sent inside a TLS session, which is what an `https://` URL composed from a
    /// published domain name opens.
    Encrypted,
}

impl Scheme {
    /// How a row names the scheme it dialled with.
    fn case(self) -> &'static str {
        match self {
            Scheme::Cleartext => "dialled in the clear",
            Scheme::Encrypted => "dialled over TLS",
        }
    }

    /// The scheme of the URL a client composes from the published name.
    fn url_scheme(self) -> &'static str {
        match self {
            Scheme::Cleartext => "http",
            Scheme::Encrypted => "https",
        }
    }

    /// How this half names the write it carries, so no two rows post the same item.
    fn posted_by(self) -> &'static str {
        match self {
            Scheme::Cleartext => "cleartext",
            Scheme::Encrypted => "encrypted",
        }
    }
}

/// Every half of the one published address.
const SCHEMES: [Scheme; 2] = [Scheme::Cleartext, Scheme::Encrypted];

/// What one viewer request was answered: the status, the entity, and the two headers the EDGE
/// puts on an answer of its own — the identifier it stamps on the request it served and where
/// the answer came from.
#[derive(Debug)]
struct Viewed {
    status: u16,
    body: String,
    cf_id: String,
    cache: String,
}

/// Send one viewer request for `path` to the published address `domain` over `scheme`, carrying
/// `body` as a JSON entity when the row posts one, and answer what came back.
///
/// The ONE stock client every suite's viewer dials a published address with
/// ([`dial_as_a_viewer`]) carries it: the published value is used VERBATIM as the authority of
/// the URL and as the host the request states, which is the one thing a client handed a domain
/// name does with it, and the encrypted half is verified against this emulator's own
/// certificate.
async fn view(
    case: &str,
    scheme: Scheme,
    domain: &str,
    method: &str,
    path: &str,
    body: &str,
) -> Viewed {
    let answered = dial_as_a_viewer(
        case,
        scheme.url_scheme(),
        domain,
        domain,
        method,
        path,
        body,
    )
    .await;
    Viewed {
        status: answered.status,
        cf_id: answered.header("x-amz-cf-id"),
        cache: answered.header("x-cache"),
        body: answered.body,
    }
}

// ---------------------------------------------------------------------------
// The rows
// ---------------------------------------------------------------------------

/// What a row expects the published address to answer, whichever scheme carried the request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expected {
    /// The shell origin's object with these exact bytes, under HTTP 200.
    ShellObject(&'static str),
    /// The api's own answer: the proxy function ran and the item it posted is in the table.
    ApiWrite,
    /// The gateway's own configuration-error answer, with nothing written to the table.
    GatewayRefusal,
}

/// One viewer request, carried to the published address over each scheme in turn.
struct Request {
    case: &'static str,
    method: &'static str,
    /// The path the viewer asks for, built from the object or resource it addresses so a row
    /// cannot drift from what the setup created.
    path: String,
    /// Whether the row posts an item — the write rows do, and each posts its own id.
    posts: bool,
    expected: Expected,
}

fn requests() -> Vec<Request> {
    vec![
        Request {
            case: "the distribution root under its default root object",
            method: "GET",
            path: "/".to_string(),
            posts: false,
            expected: Expected::ShellObject(SHELL_BODY),
        },
        Request {
            case: "a nested asset of the shell origin",
            method: "GET",
            path: format!("/{ASSET_KEY}"),
            posts: false,
            expected: Expected::ShellObject(ASSET_BODY),
        },
        Request {
            case: "a write through the api behaviour, whose function the gateway may invoke",
            method: "POST",
            path: format!("/{API_PREFIX}/{GRANTED_PATH}"),
            posts: true,
            expected: Expected::ApiWrite,
        },
        Request {
            case: "the same behaviour over a function that grants the gateway nothing",
            method: "POST",
            path: format!("/{API_PREFIX}/{UNGRANTED_PATH}"),
            posts: true,
            expected: Expected::GatewayRefusal,
        },
    ]
}

/// The item one row's viewer posts over one scheme: its own id, so no two writes of this suite
/// are ever the same write.
fn posted(request: usize, scheme: Scheme) -> (String, String, String) {
    let half = scheme.posted_by();
    let id = format!("edge-item-{request}-{half}");
    let data = format!("written through the {half} half of the published address {request}");
    let body = json!({ "id": id, "data": data }).to_string();
    (id, data, body)
}

/// What the table holds under `id`, as DynamoDB itself reports it: `Null` when it holds nothing.
async fn stored_item(router: &MultiServiceRouter, case: &str, table: &str, id: &str) -> Value {
    let read = dynamodb(
        router,
        "GetItem",
        json!({
            "TableName": table,
            "Key": { "id": { "S": id } },
            "ConsistentRead": true,
        }),
    )
    .await;
    assert_eq!(
        read.status, 200,
        "case {case:?}: expected HTTP 200 from GetItem, got {} with {:?}",
        read.status,
        read.text()
    );
    read.json().get("Item").cloned().unwrap_or(Value::Null)
}

// ---------------------------------------------------------------------------
// The rule
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_published_domain_name_serves_the_spa_estate_over_either_scheme_a_viewer_dials() {
    let (router, engine) = emulator();

    // The estate: the two functions and the table they write, the deployed api in front of
    // them, and the bucket the shell is served from.
    let (granted_arn, ungranted_arn, table) = provisioned_estate(&router).await;
    let api = deployed_api(&router, &granted_arn, &ungranted_arn).await;
    shell_bucket(&router).await;
    let control = origin_access_control(&router).await;
    let (id, domain, arn) = create_distribution(&router, &control, &api).await;
    grant_shell_reads(&router, &arn).await;

    // The published value is the address a client on this machine opens a connection to — the
    // authority of the listener this emulator really opened for the distribution — or there is
    // nothing for a viewer to dial at all.
    assert!(
        is_published_edge_address(&domain),
        "expected an address this emulator answers on (host:port) as the published DomainName, \
         got {domain:?}"
    );
    let address = edge_listener_authority(&engine, &id)
        .expect("this emulator opened an address for the distribution");
    assert_eq!(
        address, domain,
        "expected the published DomainName to be the authority of the opened listener \
         {address:?}, got {domain:?}"
    );
    // Every connection this suite opens goes to that one address, and it is a `host:port` on
    // this machine's own loopback interface — the interface this emulator's listeners are bound
    // on — which is what a client reaches without resolving a name.
    let dialled: SocketAddr = domain
        .parse()
        .unwrap_or_else(|error| panic!("the published address {domain:?} is no address: {error}"));
    assert!(
        dialled.ip().is_loopback(),
        "expected the published address to be on this machine's loopback interface, got \
         {dialled:?}"
    );
    // A configuration that has not reached the edge locations serves no viewer, and the name
    // CloudFront reports on a READ is the same one the create published.
    let read_back = awaited_deployment(&router, &id).await;
    assert_eq!(
        read_back, domain,
        "expected GetDistribution to report the published name {domain:?}, got {read_back:?}"
    );

    for (index, request) in requests().iter().enumerate() {
        // What each half of the address answered this one request, so the two can be compared.
        let mut answers: Vec<(Scheme, u16, String)> = Vec::new();
        for scheme in SCHEMES {
            let case = format!("{}, {}", request.case, scheme.case());
            let (item_id, item_data, entity) = posted(index, scheme);
            let sent = if request.posts { entity.as_str() } else { "" };
            let answer = view(
                &case,
                scheme,
                &domain,
                request.method,
                &request.path,
                sent,
            )
            .await;
            // Whatever the answer is, it is the EDGE's: CloudFront identifies the request it
            // served, which is what says this address is a distribution's data plane and not
            // some other listener that happened to accept the connection.
            assert!(
                !answer.cf_id.is_empty(),
                "case {case:?}: expected the edge's own X-Amz-Cf-Id on the answer, got {answer:?}"
            );
            match request.expected {
                Expected::ShellObject(bytes) => {
                    assert_eq!(
                        answer.status, 200,
                        "case {case:?}: expected the shell origin's object at the published \
                         address, got {} with {:?}",
                        answer.status, answer.body
                    );
                    assert_eq!(
                        answer.body, bytes,
                        "case {case:?}: expected the ORIGIN's own bytes, got {:?}",
                        answer.body
                    );
                    assert_eq!(
                        answer.cache, MISS,
                        "case {case:?}: expected the answer to be the origin's, got X-Cache {:?}",
                        answer.cache
                    );
                }
                Expected::ApiWrite => {
                    assert_eq!(
                        answer.status, 200,
                        "case {case:?}: expected the api origin's own answer at the published \
                         address, got {} with {:?}",
                        answer.status, answer.body
                    );
                    let served: Value =
                        serde_json::from_str(&answer.body).unwrap_or(Value::Null);
                    assert_eq!(
                        served.get("stored").and_then(Value::as_str),
                        Some(item_id.as_str()),
                        "case {case:?}: expected the handler's own result for {item_id:?}, got \
                         {:?}",
                        answer.body
                    );
                    // The work the answer reported is work DynamoDB really did.
                    assert_eq!(
                        stored_item(&router, &case, &table, &item_id).await,
                        json!({ "id": { "S": item_id }, "data": { "S": item_data } }),
                        "case {case:?}: expected the table to hold the posted item under \
                         {item_id:?}"
                    );
                }
                Expected::GatewayRefusal => {
                    assert_eq!(
                        answer.status, CONFIGURATION_ERROR_STATUS,
                        "case {case:?}: expected the gateway's configuration-error answer at the \
                         published address, got {} with {:?}",
                        answer.status, answer.body
                    );
                    assert_eq!(
                        answer.body, CONFIGURATION_ERROR_BODY,
                        "case {case:?}: expected {CONFIGURATION_ERROR_BODY:?}, got {:?}",
                        answer.body
                    );
                    // An integration that was never performed wrote nothing: the table holds no
                    // item under the id this row posted.
                    assert_eq!(
                        stored_item(&router, &case, &table, &item_id).await,
                        Value::Null,
                        "case {case:?}: expected the table to hold nothing under {item_id:?}"
                    );
                }
            }
            answers.push((scheme, answer.status, answer.body));
        }
        // One address, both halves, one data plane: the two schemes answered the same request
        // the same way. The entity is the origin's own, so for the write rows it names the id
        // that row posted — which differs per scheme — and what is compared there is the status
        // alone.
        let [first, second] = answers.as_slice() else {
            unreachable!("one answer per scheme in SCHEMES")
        };
        assert_eq!(
            first.1, second.1,
            "case {:?}: expected {} and {} to answer the same status, got {} and {}",
            request.case,
            first.0.case(),
            second.0.case(),
            first.1,
            second.1
        );
        if !request.posts {
            assert_eq!(
                first.2, second.2,
                "case {:?}: expected {} and {} to serve the same entity, got {:?} and {:?}",
                request.case,
                first.0.case(),
                second.0.case(),
                first.2,
                second.2
            );
        }
    }
}
