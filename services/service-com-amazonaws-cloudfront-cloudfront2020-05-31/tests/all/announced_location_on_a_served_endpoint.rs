// SPDX-License-Identifier: CC0-1.0

//! The `Location` URI a create announces while this emulator IS SERVED on a port of its own,
//! end to end over HTTP.
//!
//! RULE: the URI a create announces is the new resource's own path under the endpoint the
//! request REACHED — the authority the request ADDRESSED when that authority is one of this
//! emulator's own, port and all, and the address this process is SERVED at for a caller that
//! resolves AWS's own hostnames — ending at the identifier that create's own answer publishes
//! for the resource it just made. The socket this process happens to be bound to does not
//! decide the authority on its own: a client that dialled another of this emulator's addresses
//! is handed back the address it dialled, so following the announced URI leads back to where
//! that client is already talking rather than to a port it never reached.
//!
//! [`crate::announced_location_uri`] drives that rule on a router served at no address of its
//! own, where every announced authority is either the addressed one or this service's
//! published endpoint. This suite drives it on a router SERVED at a known base
//! (`MultiServiceRouter::set_url_base`, which is what the core does when it publishes the data
//! port) whose port no row addresses — the configuration an emulator under replay runs in — so
//! the announced authority is pinned against the SERVED port as well as against the addressed
//! one: the own-endpoint rows must be announced the port their request reached and not the
//! served one, and the AWS-host rows the served one.
//!
//! The rows span what the rule generalises over: the host a client addresses this emulator by
//! (the served address itself, another of this emulator's own addresses as a loopback LITERAL,
//! the same by its loopback NAME on a third port, this service's published host, and that host
//! in a regional spelling) crossed with the three creates whose announced path carries an
//! identifier BESIDE the new resource's own — an invalidation nested under a distribution, an
//! invalidation nested under a distribution TENANT, and a connection function named by the ARN
//! its create minted. Each announced URI is then proved to name the resource that create made:
//! by FOLLOWING it on the authority it was announced to where its path is a read route, and
//! through the record's own describe where the identifier is an ARN (an ARN carries a `/`, so
//! the announced path is not one route label).
//!
//! The wire harness (the router, the request helpers and the element scanner) is the one
//! [`crate::distribution_lifecycle`] builds, the tenant is [`crate::tenant_invalidations`]'s
//! and the connection-function request document and describe route are
//! [`crate::connection_function_lifecycle`]'s, so nothing here is a second spelling of them.

use smithy_server_runtime::EndpointUrl;

use crate::announced_location_uri::held_loopback_port;
use crate::connection_function_lifecycle::{
    describe_connection_function, Create as ConnectionFunctionCreate,
};
use crate::distribution_lifecycle::{
    batch_xml, call_from_host, config, create_distribution, emulator, is_invalidation_id, Answer,
    ACCOUNT_ID, API_VERSION, HOST,
};
use crate::tenant_invalidations::distribution_with_tenant;

/// One host a row addresses this emulator by, and the authority the `Location` it is answered
/// with has to be rooted at.
struct Addressed {
    case: &'static str,
    /// The `Host` the request carries.
    host: String,
    /// The authority the announced URI must name.
    authority: String,
    /// Whether that authority is the address this process is SERVED at. It is, for the row
    /// that addressed that address itself and for the rows that addressed one of AWS's own
    /// hostnames; the rows that addressed ANOTHER of this emulator's own addresses must be
    /// announced the address they reached instead.
    names_the_served_address: bool,
}

/// How the identifier the announced path ends at is proved to name the resource the create
/// just made.
enum ReadBack {
    /// The announced path is the resource's own read route, so FOLLOWING it — on the very
    /// authority it was announced to — reaches the resource and reports that identifier.
    Follow,
    /// The announced identifier is an ARN, which carries a `/` and so is not one path label:
    /// the record is read through its describe route by the id the create reported, and must
    /// report the announced ARN.
    ConnectionFunction,
}

/// One create a row issues.
struct Create {
    case: &'static str,
    /// The collection path the new resource lives under, between the API version and the
    /// identifier its announced path ends at.
    collection: String,
    /// The request document.
    body: String,
    /// The member of the answer that publishes the identifier the announced path ends at.
    identifier_member: &'static str,
    /// A value the REQUEST supplied, which the announced path must not end at.
    caller_input: String,
    read_back: ReadBack,
}

/// The three creates of this suite, under identifiers of their own per `row` so no two rows
/// collide on a caller reference or a name.
fn creates(row: usize, distribution: &str, tenant: &str) -> Vec<Create> {
    let distribution_reference = format!("served-location-distribution-{row}");
    let tenant_reference = format!("served-location-tenant-{row}");
    let function_name = format!("served-location-function-{row}");
    vec![
        Create {
            case: "CreateInvalidation",
            collection: format!("distribution/{distribution}/invalidation"),
            body: batch_xml(&distribution_reference, &["/index.html"]),
            identifier_member: "Id",
            caller_input: distribution_reference,
            read_back: ReadBack::Follow,
        },
        Create {
            case: "CreateInvalidationForDistributionTenant",
            collection: format!("distribution-tenant/{tenant}/invalidation"),
            body: batch_xml(&tenant_reference, &["/assets/*", "/index.html"]),
            identifier_member: "Id",
            caller_input: tenant_reference,
            read_back: ReadBack::Follow,
        },
        Create {
            case: "CreateConnectionFunction",
            collection: "connection-function".to_string(),
            body: ConnectionFunctionCreate {
                case: "the announced location",
                name: function_name.clone(),
                comment: "announced location".to_string(),
                runtime: "cloudfront-js-2.0",
                code: b"function handler(event) { return event.request; }".to_vec(),
                associations: Vec::new(),
                tags: Vec::new(),
            }
            .xml(),
            identifier_member: "ConnectionFunctionArn",
            caller_input: function_name,
            read_back: ReadBack::ConnectionFunction,
        },
    ]
}

/// The text of the member `name` the answer reports, which is the identifier the SERVICE
/// published for the new resource.
fn member(answer: &Answer, name: &str, case: &str) -> String {
    answer
        .root()
        .find_text(name)
        .unwrap_or_else(|| panic!("case {case}: the answer carries no {name}: {}", answer.raw))
        .to_string()
}

/// The authority and the path of an announced `https` URI.
fn split_uri(location: &str, case: &str) -> (String, String) {
    let rest = location
        .strip_prefix("https://")
        .unwrap_or_else(|| panic!("case {case}: Location is not an absolute https URI: {location:?}"));
    let (authority, path) = rest
        .split_once('/')
        .unwrap_or_else(|| panic!("case {case}: Location carries no path: {location:?}"));
    (authority.to_string(), format!("/{path}"))
}

/// Every create announces its new resource under the endpoint the request reached — the
/// address the request addressed when that is one of this emulator's own, and the address this
/// process is served at for a caller that resolves AWS's own hostnames — never under some
/// other port of this process; the path beneath it ends at the identifier the create's own
/// answer publishes, and following that URI reaches the resource the create just made.
#[tokio::test]
async fn a_create_on_a_served_emulator_announces_the_endpoint_the_request_reached() {
    // The port this emulator is SERVED at, held by this process for the whole test: no
    // listener this emulator opens can be given it, and no row addresses it except the row
    // whose case is addressing it.
    let (_served_socket, served_port) = held_loopback_port();
    let served_authority = format!("127.0.0.1:{served_port}");
    let mut router = emulator();
    router.set_url_base(
        EndpointUrl::parse(&format!("https://{served_authority}"))
            .expect("the suite's served base is a usable endpoint"),
    );

    // Two further ports of this emulator's own interface, each held for the same reason: a
    // request addressed to one of them reached this emulator at an address that is not the one
    // it is served at, which is what these rows are about.
    let (_literal_socket, literal_port) = held_loopback_port();
    let (_named_socket, named_port) = held_loopback_port();
    let rows = [
        Addressed {
            case: "the address this emulator is served at",
            host: served_authority.clone(),
            authority: served_authority.clone(),
            names_the_served_address: true,
        },
        Addressed {
            case: "another of this emulator's own addresses, by its loopback literal",
            host: format!("127.0.0.1:{literal_port}"),
            authority: format!("127.0.0.1:{literal_port}"),
            names_the_served_address: false,
        },
        Addressed {
            case: "the same interface by its loopback name, on a third port",
            host: format!("localhost:{named_port}"),
            authority: format!("localhost:{named_port}"),
            names_the_served_address: false,
        },
        Addressed {
            case: "this service's published host",
            host: HOST.to_string(),
            authority: served_authority.clone(),
            names_the_served_address: true,
        },
        Addressed {
            case: "that host in a regional spelling",
            host: "cloudfront.us-east-1.amazonaws.com".to_string(),
            authority: served_authority.clone(),
            names_the_served_address: true,
        },
    ];

    // The resources the two nested creates hang their collections under, made once: what the
    // rows vary is the host the create under test is issued from, not the holder it is issued
    // against.
    let holder = create_distribution(
        &router,
        &config(
            "the distribution an invalidation belongs to",
            "ref-served-location-holder",
        )
        .xml(),
    )
    .await;
    assert_eq!(
        holder.status, 201,
        "case the holder: expected the distribution to be created, got {} with {}",
        holder.status, holder.raw
    );
    let distribution = member(&holder, "Id", "the holder");
    let tenant = distribution_with_tenant(&router, "served-location").await;

    for (row, addressed) in rows.iter().enumerate() {
        let Addressed {
            case: host_case,
            host,
            authority,
            names_the_served_address,
        } = addressed;
        for create in creates(row, &distribution, &tenant) {
            let case = format!("{host_case} / {}", create.case);
            let answer = call_from_host(
                &router,
                host,
                "POST",
                &format!("/{API_VERSION}/{}", create.collection),
                Some(&create.body),
                &[],
            )
            .await;
            assert_eq!(
                answer.status, 201,
                "case {case}: expected the create to be accepted with HTTP 201, got {} with {}",
                answer.status, answer.raw
            );

            // The identifier the answer publishes for the new resource, which is what its
            // announced path ends at.
            let identifier = member(&answer, create.identifier_member, &case);
            let path = format!("/{API_VERSION}/{}/{identifier}", create.collection);
            let location = answer.header("location").to_string();
            assert_eq!(
                location,
                format!("https://{authority}{path}"),
                "case {case}: expected the new resource's path rooted at the endpoint the \
                 request reached ({authority}), got {location:?}"
            );
            // The authority is the one the request REACHED: a request that addressed another
            // of this emulator's own addresses is announced that address, not the port this
            // process is served at.
            let (announced_authority, announced_path) = split_uri(&location, &case);
            assert_eq!(
                announced_authority == served_authority,
                *names_the_served_address,
                "case {case}: expected the announced authority to name the served address \
                 ({served_authority}) only where the request addressed no other address of \
                 this emulator, got {announced_authority:?}"
            );
            // And the path ends at the identifier the SERVICE published, never at a value the
            // request supplied.
            assert!(
                announced_path.ends_with(&format!("/{identifier}")),
                "case {case}: expected the announced path to end at {identifier:?}, got \
                 {announced_path:?}"
            );
            assert_ne!(
                announced_path.rsplit('/').next().unwrap_or_default(),
                create.caller_input,
                "case {case}: the announced URI must not address the resource by the request's \
                 own value {:?}",
                create.caller_input
            );

            match create.read_back {
                ReadBack::Follow => {
                    assert!(
                        is_invalidation_id(&identifier),
                        "case {case}: expected a minted invalidation id, got {identifier:?}"
                    );
                    // Followed on the very authority it was announced to, which is the whole
                    // point of the header: the resource the create just made answers there.
                    let followed = call_from_host(
                        &router,
                        &announced_authority,
                        "GET",
                        &announced_path,
                        None,
                        &[],
                    )
                    .await;
                    assert_eq!(
                        followed.status, 200,
                        "case {case}: following {location:?} must reach the resource, got {} \
                         with {}",
                        followed.status, followed.raw
                    );
                    let read = member(&followed, "Id", &case);
                    assert_eq!(
                        read, identifier,
                        "case {case}: following the announced URI must reach {identifier:?}, \
                         got {read:?}"
                    );
                }
                ReadBack::ConnectionFunction => {
                    let id = member(&answer, "Id", &case);
                    assert_eq!(
                        identifier,
                        format!("arn:aws:cloudfront::{ACCOUNT_ID}:connection-function/{id}"),
                        "case {case}: expected the ARN the create minted for the connection \
                         function {id:?}, got {identifier:?}"
                    );
                    let described = describe_connection_function(&router, &id, None).await;
                    assert_eq!(
                        described.status, 200,
                        "case {case}: expected the describe of {id} to answer 200, got {} with {}",
                        described.status, described.raw
                    );
                    let stored = member(&described, "ConnectionFunctionArn", &case);
                    assert_eq!(
                        stored, identifier,
                        "case {case}: the announced URI must name the connection function by \
                         the ARN its record reports, got {identifier:?} against {stored:?}"
                    );
                }
            }
        }
    }
}
