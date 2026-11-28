// SPDX-License-Identifier: CC0-1.0

//! Updating a CloudFront VPC origin, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! The rules under test:
//!
//! 1. an update carrying the VPC origin's CURRENT version token REPLACES the stored endpoint
//!    configuration with the submitted one WHOLE — down to the optional members the request
//!    leaves out, which the record then holds none of — while the VPC origin's identity (its
//!    `Id`, its `Arn` and its `CreatedTime`) is untouched; the call answers the record as it
//!    now stands under a freshly minted `ETag`, and `GetVpcOrigin` answers the same document
//!    and the same token afterwards;
//! 2. the configuration an update has just stored has to reach the edge locations before it is
//!    in effect, so the VPC origin re-enters `Deploying` and the CLOCK — not a later call —
//!    owes it `Deployed`, without rewriting anything else about the record;
//! 3. the precondition is the conditional-write rule every mutation of this service runs: an
//!    `If-Match` that is no version token at all is `InvalidIfMatchVersion` (400), a
//!    well-formed token that is not this VPC origin's current one is `PreconditionFailed`
//!    (412) — a sibling's token, one nothing minted, and the token this VPC origin was read at
//!    before a successful update alike — the quoted and weak-comparison forms of the current
//!    token are the current token, and NO refusal rewrites anything;
//! 4. an `Id` outside the form CloudFront writes a VPC origin identifier in is the argument the
//!    service cannot read (`InvalidArgument`, 400), and one of that form the store holds
//!    nothing under is the VPC origin that is absent (`EntityNotFound`, 404) — both decided
//!    before the precondition, since neither addresses a stored version;
//! 5. a document no VPC origin can be built from is refused and stores nothing, by the SAME
//!    rules the create is judged by: an `OriginSslProtocols` whose `Quantity` disagrees with
//!    its `Items` is `InconsistentQuantities` (400), an endpoint `Arn` that is no ARN of a
//!    resource a VPC origin fronts is `InvalidArgument` naming that member's path, and a port
//!    no origin is reached on is `InvalidArgument` as well;
//! 6. `VpcOriginEndpointConfig$Name` identifies ONE VPC origin of the account, so a name
//!    another stored VPC origin holds cannot be moved onto this one (`EntityAlreadyExists`,
//!    409), while a VPC origin keeping the name it already holds conflicts with nothing.
//!
//! The rows span what the rules generalise over: the kind of resource the endpoint fronts (an
//! Application Load Balancer, a Network Load Balancer, an EC2 instance), both ports (the
//! documented defaults and each published bound of the ports an origin is reached on), every
//! value `OriginProtocolPolicy` admits, whether the configuration lists `OriginSslProtocols`
//! and how many protocols it lists, each value `IpAddressType` admits and its absence, the
//! shape of the endpoint name, and the FORM the `If-Match` header is written in.
//!
//! The codes and sentences are LITERALS here rather than the crate's own constants, so a
//! reworded refusal fails this suite. The wire harness (the router, the request helpers and
//! the element scanner) is [`crate::distribution_lifecycle`]'s, and the create is
//! [`crate::vpc_origin_lifecycle`]'s.

use std::time::Instant;

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{
    call, emulator, Answer, Node, ACCOUNT_ID, API_VERSION, POLL_INTERVAL, READY_DEADLINE,
};
use crate::key_value_store_lifecycle::escape;
use crate::vpc_origin_lifecycle::{create_vpc_origin, load_balancer_arn};

// ---------------------------------------------------------------------------
// What the answers read like
// ---------------------------------------------------------------------------

/// `VpcOrigin$Status` while the endpoint is still being deployed to the edge locations, and the
/// terminal status the clock owes it.
const DEPLOYING: &str = "Deploying";
const DEPLOYED: &str = "Deployed";

/// The sentence a read of a VPC origin the store does not hold answers with.
const NOT_FOUND_MESSAGE: &str = "The specified vpc origin does not exist";

/// The sentence an identifier outside the form a VPC origin id is written in answers with: the
/// MODEL's name for the member that carried it ("Id") and nothing the request supplied.
const ID_FORMAT_MESSAGE: &str = "Id format is invalid";

/// The sentence a conditional write carrying no readable version token answers with.
const INVALID_IF_MATCH_MESSAGE: &str =
    "The If-Match version is missing or not valid for the resource.";

/// The sentence a conditional write carrying a well-formed token that is not the current one
/// answers with.
const PRECONDITION_FAILED_MESSAGE: &str = "The request failed because it didn't meet the \
     preconditions in one or more request-header fields.";

/// The sentence a name another VPC origin of the account already holds answers with.
const ALREADY_EXISTS_MESSAGE: &str =
    "Another vpc origin with the same name already exists within the aws account.";

/// The sentence a port no origin is reached on answers with.
const ORIGIN_PORT_MESSAGE: &str = "The parameter origin port is not within allowed range.";

/// The two sentences the endpoint `Arn` is refused with: a value that is no ARN of a service
/// owning a resource a VPC origin fronts failed the member's FORM, and one in that form whose
/// resource part names no such resource failed that member's validation. Both name the member
/// by its PATH in the request.
const ARN_INVALID_FORMAT_MESSAGE: &str = "The parameter VpcOriginEndpointConfig Arn Invalid \
     Format.";
const ARN_VALIDATION_MESSAGE: &str = "The parameter VpcOriginEndpointConfig Arn ValidationError.";

/// A well-formed version token this service never minted: the shape CloudFront writes one in
/// (`E` followed by 13 characters of the identifier alphabet), so what refuses it is the
/// COMPARISON rather than the form.
const UNISSUED_TOKEN: &str = "EZZZZZZZZZZZZ9";

// ---------------------------------------------------------------------------
// The endpoint configurations under test
// ---------------------------------------------------------------------------

/// One `VpcOriginEndpointConfig`, as a create or an update submits it.
#[derive(Debug, Clone)]
struct Config {
    name: String,
    /// "The ARN of the CloudFront VPC origin endpoint configuration" — the resource in the
    /// caller's VPC the origin fronts.
    arn: String,
    http_port: i32,
    https_port: i32,
    /// One of `OriginProtocolPolicy`'s values (`http-only`, `match-viewer`, `https-only`, from
    /// `smithy_query(query="shape",shape="OriginProtocolPolicy")`).
    origin_protocol_policy: &'static str,
    /// The `SslProtocol` values the configuration lists, or `None` where it names no
    /// `OriginSslProtocols` wrapper at all (`SSLv3`, `TLSv1`, `TLSv1.1`, `TLSv1.2`, from
    /// `smithy_query(query="shape",shape="SslProtocol")`).
    ssl_protocols: Option<Vec<&'static str>>,
    /// One of `VpcIpAddressType`'s values (`ipv4`, `dualstack`, from
    /// `smithy_query(query="shape",shape="VpcIpAddressType")`), or `None` where the
    /// configuration names none.
    ip_address_type: Option<&'static str>,
}

impl Config {
    /// The configuration's members, in the order the model declares them.
    ///
    /// `quantity` forces `OriginSslProtocols.Quantity` to a value of its own, which is how one
    /// row states a `Quantity` that disagrees with the `Items` it carries.
    fn members(&self, quantity: Option<i32>) -> String {
        let mut out = String::new();
        out.push_str(&format!("<Name>{}</Name>", escape(&self.name)));
        out.push_str(&format!("<Arn>{}</Arn>", escape(&self.arn)));
        out.push_str(&format!("<HTTPPort>{}</HTTPPort>", self.http_port));
        out.push_str(&format!("<HTTPSPort>{}</HTTPSPort>", self.https_port));
        out.push_str(&format!(
            "<OriginProtocolPolicy>{}</OriginProtocolPolicy>",
            self.origin_protocol_policy
        ));
        if let Some(protocols) = &self.ssl_protocols {
            let stated = quantity.unwrap_or_else(|| i32::try_from(protocols.len()).unwrap_or(0));
            out.push_str(&format!(
                "<OriginSslProtocols><Quantity>{stated}</Quantity><Items>"
            ));
            for protocol in protocols {
                out.push_str(&format!("<SslProtocol>{protocol}</SslProtocol>"));
            }
            out.push_str("</Items></OriginSslProtocols>");
        }
        if let Some(ip_address_type) = self.ip_address_type {
            out.push_str(&format!(
                "<IpAddressType>{ip_address_type}</IpAddressType>"
            ));
        }
        out
    }

    /// The `CreateVpcOriginRequest` document naming this configuration.
    fn create_xml(&self) -> String {
        format!(
            "<CreateVpcOriginRequest xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
             <VpcOriginEndpointConfig>{}</VpcOriginEndpointConfig></CreateVpcOriginRequest>",
            self.members(None)
        )
    }

    /// The `UpdateVpcOrigin` payload: `VpcOriginEndpointConfig` is the operation's
    /// `@httpPayload`, so the document's ROOT is the configuration itself.
    fn update_xml(&self) -> String {
        self.update_xml_with_quantity(None)
    }

    /// The same payload, with `OriginSslProtocols.Quantity` forced to `quantity`.
    fn update_xml_with_quantity(&self, quantity: Option<i32>) -> String {
        format!(
            "<VpcOriginEndpointConfig \
             xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">{}\
             </VpcOriginEndpointConfig>",
            self.members(quantity)
        )
    }

    /// Assert the element `config` is this configuration, member for member — including the
    /// members this configuration does NOT state, which must be absent rather than carried
    /// over from whatever the record held before.
    fn assert_is(&self, config: &Node, case: &str, raw: &str) {
        assert_eq!(
            config.text_at("Name").unwrap_or_default(),
            self.name,
            "case {case}: expected the submitted Name, got {raw}"
        );
        assert_eq!(
            config.text_at("Arn").unwrap_or_default(),
            self.arn,
            "case {case}: expected the submitted Arn, got {raw}"
        );
        assert_eq!(
            config.text_at("HTTPPort").unwrap_or_default(),
            self.http_port.to_string(),
            "case {case}: expected the submitted HTTPPort, got {raw}"
        );
        assert_eq!(
            config.text_at("HTTPSPort").unwrap_or_default(),
            self.https_port.to_string(),
            "case {case}: expected the submitted HTTPSPort, got {raw}"
        );
        assert_eq!(
            config.text_at("OriginProtocolPolicy").unwrap_or_default(),
            self.origin_protocol_policy,
            "case {case}: expected the submitted OriginProtocolPolicy, got {raw}"
        );
        match &self.ssl_protocols {
            None => assert!(
                config.at("OriginSslProtocols").is_none(),
                "case {case}: a configuration naming no OriginSslProtocols must report none, \
                 got {raw}"
            ),
            Some(protocols) => {
                let wrapper = config
                    .at("OriginSslProtocols")
                    .unwrap_or_else(|| panic!("case {case}: expected OriginSslProtocols in {raw}"));
                assert_eq!(
                    wrapper.text_at("Quantity").unwrap_or_default(),
                    protocols.len().to_string(),
                    "case {case}: expected the submitted protocol count, got {raw}"
                );
                let reported: Vec<&str> = wrapper
                    .at("Items")
                    .map(|items| {
                        items
                            .children_named("SslProtocol")
                            .into_iter()
                            .map(Node::text)
                            .collect()
                    })
                    .unwrap_or_default();
                assert_eq!(
                    reported, *protocols,
                    "case {case}: expected the submitted protocols, got {reported:?} in {raw}"
                );
            }
        }
        match self.ip_address_type {
            None => assert!(
                config.at("IpAddressType").is_none(),
                "case {case}: a configuration naming no IpAddressType must report none, got {raw}"
            ),
            Some(expected) => assert_eq!(
                config.text_at("IpAddressType").unwrap_or_default(),
                expected,
                "case {case}: expected the submitted IpAddressType, got {raw}"
            ),
        }
    }
}

/// How the `If-Match` header of an update is written: the forms a caller holding the CURRENT
/// token may send it in.
#[derive(Debug, Clone, Copy)]
enum Form {
    /// Bare, as this service's own `ETag` response header reports it.
    Bare,
    /// Quoted, as HTTP entity tags are normally written.
    Quoted,
    /// Quoted behind the weak-comparison prefix.
    Weak,
}

impl Form {
    /// `token` written in this form.
    fn written(self, token: &str) -> String {
        match self {
            Self::Bare => token.to_string(),
            Self::Quoted => format!("\"{token}\""),
            Self::Weak => format!("W/\"{token}\""),
        }
    }
}

/// One update under test: the configuration the VPC origin is created with, the one it is
/// updated to, and the form the current token is submitted in.
#[derive(Debug, Clone)]
struct Row {
    case: &'static str,
    from: Config,
    to: Config,
    form: Form,
}

/// An Application Load Balancer endpoint on the ports the model documents as the defaults,
/// which is the configuration most rows start from.
fn alb(name: &str) -> Config {
    Config {
        name: name.to_string(),
        arn: load_balancer_arn(name),
        http_port: 80,
        https_port: 443,
        origin_protocol_policy: "http-only",
        ssl_protocols: None,
        ip_address_type: None,
    }
}

/// The updates rules 1 and 2 are asserted over.
///
/// The rows differ along everything the rules generalise over: which members change, the kind
/// of resource the endpoint fronts, both ports (the documented defaults and each published
/// bound of the ports an origin is reached on), the protocol policy, whether the configuration
/// lists `OriginSslProtocols` and how many protocols it lists, each value `IpAddressType`
/// admits and its absence, the shape of the name, and the form of the `If-Match` header.
fn update_table() -> Vec<Row> {
    vec![
        Row {
            case: "every member of the configuration is rewritten at once",
            from: alb("orders-alb"),
            to: Config {
                name: "orders-alb-v2".to_string(),
                arn: format!("arn:aws:ec2:us-east-1:{ACCOUNT_ID}:instance/i-0123456789abcdef0"),
                http_port: 8080,
                https_port: 8443,
                origin_protocol_policy: "https-only",
                ssl_protocols: Some(vec!["TLSv1.2"]),
                ip_address_type: Some("ipv4"),
            },
            form: Form::Bare,
        },
        Row {
            case: "a configuration that adds every SSL protocol and the dualstack address type \
                   at the lowest unprivileged ports",
            from: alb("checkout.internal_1"),
            to: Config {
                name: "checkout.internal_1".to_string(),
                arn: load_balancer_arn("checkout"),
                http_port: 1_024,
                https_port: 1_025,
                origin_protocol_policy: "match-viewer",
                // Every value `SslProtocol` admits, so the stored list is not a chosen few.
                ssl_protocols: Some(vec!["SSLv3", "TLSv1", "TLSv1.1", "TLSv1.2"]),
                ip_address_type: Some("dualstack"),
            },
            form: Form::Quoted,
        },
        Row {
            case: "a configuration that drops the protocol list and the address type the record \
                   held, at the highest port",
            from: Config {
                name: "n".repeat(64),
                arn: format!(
                    "arn:aws:elasticloadbalancing:us-east-1:{ACCOUNT_ID}:loadbalancer/net/edge/\
                     fedcba9876543210"
                ),
                http_port: 8080,
                https_port: 8443,
                origin_protocol_policy: "https-only",
                ssl_protocols: Some(vec!["TLSv1.1", "TLSv1.2"]),
                ip_address_type: Some("dualstack"),
            },
            to: Config {
                name: "a".to_string(),
                arn: format!(
                    "arn:aws:elasticloadbalancing:us-east-1:{ACCOUNT_ID}:loadbalancer/net/edge/\
                     fedcba9876543210"
                ),
                http_port: 65_535,
                https_port: 65_534,
                origin_protocol_policy: "http-only",
                ssl_protocols: None,
                ip_address_type: None,
            },
            form: Form::Weak,
        },
        Row {
            case: "a configuration whose protocol list becomes empty",
            from: Config {
                name: "edge-instance".to_string(),
                arn: format!("arn:aws:ec2:us-east-1:{ACCOUNT_ID}:instance/i-0123456789abcdef0"),
                http_port: 80,
                https_port: 443,
                origin_protocol_policy: "match-viewer",
                ssl_protocols: Some(vec!["TLSv1.2"]),
                ip_address_type: Some("ipv4"),
            },
            to: Config {
                name: "edge-instance".to_string(),
                arn: format!("arn:aws:ec2:us-east-1:{ACCOUNT_ID}:instance/i-0123456789abcdef0"),
                http_port: 80,
                https_port: 443,
                origin_protocol_policy: "match-viewer",
                ssl_protocols: Some(Vec::new()),
                ip_address_type: Some("dualstack"),
            },
            form: Form::Bare,
        },
    ]
}

// ---------------------------------------------------------------------------
// Calling the surface
// ---------------------------------------------------------------------------

/// `GET /2020-05-31/vpc-origin/{Id}`.
async fn get_vpc_origin(router: &MultiServiceRouter, id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/{API_VERSION}/vpc-origin/{id}"),
        None,
        None,
    )
    .await
}

/// `PUT /2020-05-31/vpc-origin/{Id}` with the payload `body` under the `If-Match` header
/// `if_match`.
async fn update_vpc_origin(
    router: &MultiServiceRouter,
    id: &str,
    body: &str,
    if_match: &str,
) -> Answer {
    call(
        router,
        "PUT",
        &format!("/{API_VERSION}/vpc-origin/{id}"),
        Some(body),
        Some(if_match),
    )
    .await
}

/// Create the VPC origin `config` describes and report `(Id, ETag)`.
async fn created(router: &MultiServiceRouter, case: &str, config: &Config) -> (String, String) {
    let answer = create_vpc_origin(router, &config.create_xml()).await;
    assert_eq!(
        answer.status, 202,
        "case {case}: expected HTTP 202 from the create, got {} with {}",
        answer.status, answer.raw
    );
    let id = answer
        .root()
        .find_text("Id")
        .unwrap_or_default()
        .to_string();
    let etag = answer.header("etag").to_string();
    assert!(
        !id.is_empty() && !etag.is_empty(),
        "case {case}: expected a minted id and version token from the create, got {}",
        answer.raw
    );
    (id, etag)
}

/// Look again until the VPC origin `id` reports itself [`DEPLOYED`] — the transition the CLOCK
/// owes it — or [`READY_DEADLINE`] passes, which fails the case. The version token the read
/// reports is handed back, so a caller can show the settlement did not rewrite it.
///
/// The CONDITION is what is waited for, never a span of the host's clock.
async fn awaited_deployment(router: &MultiServiceRouter, case: &str, id: &str) -> String {
    let deadline = Instant::now() + READY_DEADLINE;
    loop {
        let read = get_vpc_origin(router, id).await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected HTTP 200 while waiting for {DEPLOYED}, got {} with {}",
            read.status, read.raw
        );
        if read.root().find_text("Status").unwrap_or_default() == DEPLOYED {
            return read.header("etag").to_string();
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: the VPC origin never reached {DEPLOYED}, last answer {}",
            read.raw
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Assert `answer` is the refusal `code` carries, with status `status` and message `message`.
fn assert_refusal(answer: &Answer, case: &str, status: u16, code: &str, message: &str) {
    assert_eq!(
        answer.status, status,
        "case {case}: expected HTTP {status}, got {} with {}",
        answer.status, answer.raw
    );
    assert_eq!(
        answer.error_code(),
        code,
        "case {case}: expected {code}, got {:?} ({})",
        answer.error_code(),
        answer.raw
    );
    assert_eq!(
        answer.root().find_text("Message").unwrap_or_default(),
        message,
        "case {case}: expected message {message:?}, got {}",
        answer.raw
    );
}

/// Assert the VPC origin `id` still reads back at the version token `etag` carrying the
/// configuration `config` — what every refusal has to leave behind.
async fn assert_untouched(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    etag: &str,
    config: &Config,
) {
    let read = get_vpc_origin(router, id).await;
    assert_eq!(
        read.status, 200,
        "case {case}: expected the VPC origin to still read back, got {} with {}",
        read.status, read.raw
    );
    assert_eq!(
        read.header("etag"),
        etag,
        "case {case}: a refusal must not rewrite the version token, got {:?}",
        read.header("etag")
    );
    let stored = read
        .root()
        .at("VpcOriginEndpointConfig")
        .unwrap_or_else(|| panic!("case {case}: expected the stored configuration in {}", read.raw));
    config.assert_is(stored, case, &read.raw);
}

// ---------------------------------------------------------------------------
// The rules
// ---------------------------------------------------------------------------

/// RULE 1: the current version token replaces the stored endpoint configuration whole, leaves
/// the VPC origin's identity alone, mints a new token, and is what every later read answers
/// from.
#[tokio::test]
async fn an_update_replaces_the_stored_endpoint_configuration() {
    let router = emulator();

    for row in update_table() {
        let case = row.case;
        let (id, created_etag) = created(&router, case, &row.from).await;
        let create_read = get_vpc_origin(&router, &id).await;
        let arn = create_read
            .root()
            .find_text("Arn")
            .unwrap_or_default()
            .to_string();
        let created_time = create_read
            .root()
            .find_text("CreatedTime")
            .unwrap_or_default()
            .to_string();
        assert!(
            !arn.is_empty() && !created_time.is_empty(),
            "case {case}: expected the created record to report an ARN and a creation time, \
             got {}",
            create_read.raw
        );

        let updated = update_vpc_origin(
            &router,
            &id,
            &row.to.update_xml(),
            &row.form.written(&created_etag),
        )
        .await;
        assert_eq!(
            updated.status, 202,
            "case {case}: expected HTTP 202 from the update with {:?}, got {} with {}",
            row.form, updated.status, updated.raw
        );

        // The identity the create minted is the identity the update answers with: an update
        // submits neither, and `CreatedTime` is the instant the create ran.
        assert_eq!(
            updated.root().find_text("Id").unwrap_or_default(),
            id,
            "case {case}: expected the updated VPC origin's own id, got {}",
            updated.raw
        );
        assert_eq!(
            updated.root().find_text("Arn").unwrap_or_default(),
            arn,
            "case {case}: expected the ARN the create minted, got {}",
            updated.raw
        );
        assert_eq!(
            updated.root().find_text("CreatedTime").unwrap_or_default(),
            created_time,
            "case {case}: expected the creation time to stand, got {}",
            updated.raw
        );

        // The submitted document becomes the stored one WHOLE, and a fresh token is minted.
        let answered = updated
            .root()
            .at("VpcOriginEndpointConfig")
            .unwrap_or_else(|| {
                panic!("case {case}: expected the stored configuration in {}", updated.raw)
            });
        row.to.assert_is(answered, case, &updated.raw);
        let updated_etag = updated.header("etag").to_string();
        assert!(
            !updated_etag.is_empty() && updated_etag != created_etag,
            "case {case}: expected a freshly minted version token, got {updated_etag:?}"
        );

        // A later read answers from the record this update wrote, down to the version token
        // and the instant the write stamped on it.
        let read = get_vpc_origin(&router, &id).await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected the updated VPC origin to read back, got {} with {}",
            read.status, read.raw
        );
        assert_eq!(
            read.header("etag"),
            updated_etag,
            "case {case}: expected the token the update handed out, got {:?}",
            read.header("etag")
        );
        assert_eq!(
            read.root().find_text("LastModifiedTime").unwrap_or_default(),
            updated.root().find_text("LastModifiedTime").unwrap_or_default(),
            "case {case}: the update's answer and a later read must report one modification \
             instant, got {}",
            read.raw
        );
        let stored = read
            .root()
            .at("VpcOriginEndpointConfig")
            .unwrap_or_else(|| {
                panic!("case {case}: expected the stored configuration in {}", read.raw)
            });
        row.to.assert_is(stored, case, &read.raw);
    }
}

/// RULE 2: the configuration an update stores has to reach the edge locations, so the VPC
/// origin re-enters `Deploying` and the CLOCK owes it `Deployed` — which rewrites nothing else
/// about the record.
#[tokio::test]
async fn the_clock_owes_an_updated_vpc_origin_the_deployed_status() {
    let router = emulator();

    for row in update_table() {
        let case = row.case;
        let (id, created_etag) = created(&router, case, &row.from).await;
        // Updated from the SETTLED state, so the transient status the update reports is one
        // this call put the VPC origin back into rather than the create's leftover.
        let settled_etag = awaited_deployment(&router, case, &id).await;
        assert_eq!(
            settled_etag, created_etag,
            "case {case}: the deployment must not rewrite the version token"
        );

        let updated = update_vpc_origin(&router, &id, &row.to.update_xml(), &settled_etag).await;
        assert_eq!(
            updated.status, 202,
            "case {case}: expected HTTP 202 from the update, got {} with {}",
            updated.status, updated.raw
        );
        assert_eq!(
            updated.root().find_text("Status").unwrap_or_default(),
            DEPLOYING,
            "case {case}: expected an updated VPC origin to report {DEPLOYING}, got {}",
            updated.raw
        );
        let updated_etag = updated.header("etag").to_string();

        // Nothing asks for the terminal status: the clock owes it, and the settlement is not a
        // mutation, so the token and the configuration the update wrote both stand.
        let deployed_etag = awaited_deployment(&router, case, &id).await;
        assert_eq!(
            deployed_etag, updated_etag,
            "case {case}: the deployment must not rewrite the token the update minted"
        );
        assert_untouched(&router, case, &id, &updated_etag, &row.to).await;
    }
}

/// RULE 3: the precondition. A header that is no version token at all is
/// `InvalidIfMatchVersion`, a well-formed token that is not this VPC origin's current one is
/// `PreconditionFailed` — a sibling's, one nothing minted, and the token superseded by a
/// successful update alike — and no refusal rewrites the record or its token.
#[tokio::test]
async fn an_if_match_that_is_not_the_vpc_origins_own_version_is_refused() {
    let router = emulator();
    let table = update_table();
    let row = table.first().expect("the update table is not empty").clone();
    let sibling = table
        .get(2)
        .expect("the update table has a third row")
        .clone();

    let (id, etag) = created(&router, row.case, &row.from).await;
    // A SIBLING VPC origin, so one row sends a token this service really issued — to another
    // resource.
    let (_, sibling_etag) = created(&router, "the sibling", &sibling.from).await;
    assert_ne!(
        sibling_etag, etag,
        "case the sibling: two VPC origins must not share a version token"
    );

    // Rows along the FORM of the header: a value of no version-token form at all cannot name
    // any version, which is the condition `InvalidIfMatchVersion` states.
    let unreadable: [(&str, String); 5] = [
        ("a bare word", "not-a-version".to_string()),
        ("the VPC origin's own id", id.clone()),
        ("a token too short to be one", "E123".to_string()),
        ("the current token in lower case", etag.to_lowercase()),
        (
            "the current token with a character appended",
            format!("{etag}0"),
        ),
    ];
    for (case, header) in unreadable {
        let refused = update_vpc_origin(&router, &id, &row.to.update_xml(), &header).await;
        assert_refusal(
            &refused,
            case,
            400,
            "InvalidIfMatchVersion",
            INVALID_IF_MATCH_MESSAGE,
        );
        assert_untouched(&router, case, &id, &etag, &row.from).await;
    }

    // Rows along WHERE a well-formed token came from: a sibling's current token and one
    // nothing ever minted are both versions of nothing this record stands at.
    for (case, token) in [
        ("a sibling VPC origin's current token", sibling_etag.clone()),
        ("a token this service never minted", UNISSUED_TOKEN.to_string()),
    ] {
        let refused = update_vpc_origin(&router, &id, &row.to.update_xml(), &token).await;
        assert_refusal(
            &refused,
            case,
            412,
            "PreconditionFailed",
            PRECONDITION_FAILED_MESSAGE,
        );
        assert_untouched(&router, case, &id, &etag, &row.from).await;
    }

    // The token a successful update SUPERSEDES is a well-formed token that is no longer the
    // current one, so replaying that very update is the failed precondition — the write lands
    // once, whatever a retry carries.
    let updated = update_vpc_origin(&router, &id, &row.to.update_xml(), &etag).await;
    assert_eq!(
        updated.status, 202,
        "case the first update: expected HTTP 202, got {} with {}",
        updated.status, updated.raw
    );
    let current = updated.header("etag").to_string();
    let replayed = update_vpc_origin(&router, &id, &row.from.update_xml(), &etag).await;
    assert_refusal(
        &replayed,
        "the superseded token",
        412,
        "PreconditionFailed",
        PRECONDITION_FAILED_MESSAGE,
    );
    assert_untouched(&router, "the superseded token", &id, &current, &row.to).await;
}

/// RULE 4: the identifier. A value outside the form a VPC origin id is written in is the
/// argument the service cannot read, and one of that form the store holds nothing under is the
/// VPC origin that is absent — both decided before the precondition, so an unusable
/// `If-Match` does not change either answer.
#[tokio::test]
async fn an_id_no_vpc_origin_answers_to_is_refused_before_the_precondition() {
    let router = emulator();
    let row = update_table()
        .first()
        .expect("the update table is not empty")
        .clone();
    let (id, etag) = created(&router, row.case, &row.from).await;

    // Values outside the namespace this service writes a VPC origin id in: another resource
    // kind's identifier, a bare word, and the label with nothing behind it.
    for (case, bad_id) in [
        ("a distribution identifier", "E2QWRUHAPOMQZL".to_string()),
        ("a bare word", "orders-alb".to_string()),
        ("the namespace label alone", "vo_".to_string()),
        ("a trust store identifier", "ts_abcdefghijklmnop".to_string()),
    ] {
        for (header_case, header) in [
            ("the current token", etag.clone()),
            ("no readable token", "not-a-version".to_string()),
        ] {
            let refused = update_vpc_origin(&router, &bad_id, &row.to.update_xml(), &header).await;
            assert_refusal(
                &refused,
                &format!("{case} under {header_case}"),
                400,
                "InvalidArgument",
                ID_FORMAT_MESSAGE,
            );
        }
    }

    // A readable id the store holds nothing under: the VPC origin that is absent, answered
    // before any version is compared. The form a minted VPC origin id takes is the `vo_` label
    // and 13 characters of the identifier alphabet (digits and uppercase letters), so this
    // value is one the service CAN read and simply holds nothing under.
    let absent = format!("vo_{}{}", "A".repeat(12), "9");
    for (header_case, header) in [
        ("the sibling's token", etag.clone()),
        ("no readable token", "not-a-version".to_string()),
    ] {
        let refused = update_vpc_origin(&router, &absent, &row.to.update_xml(), &header).await;
        assert_refusal(
            &refused,
            &format!("an absent VPC origin under {header_case}"),
            404,
            "EntityNotFound",
            NOT_FOUND_MESSAGE,
        );
    }

    // None of the refusals above touched the VPC origin that does exist.
    assert_untouched(&router, "the stored VPC origin", &id, &etag, &row.from).await;
}

/// RULE 5: a document no VPC origin can be built from is refused and stores nothing, by the
/// same rules the create is judged by.
#[tokio::test]
async fn a_document_no_vpc_origin_can_be_built_from_is_refused() {
    let router = emulator();
    let row = update_table()
        .first()
        .expect("the update table is not empty")
        .clone();
    let (id, etag) = created(&router, row.case, &row.from).await;

    // The list wrapper states its own length beside its items, and the two have to agree —
    // whichever way they disagree.
    for (case, protocols, stated) in [
        ("a Quantity above the items carried", vec!["TLSv1.2"], 2),
        (
            "a Quantity below the items carried",
            vec!["TLSv1.1", "TLSv1.2"],
            1,
        ),
        ("a Quantity stated for no items", Vec::new(), 1),
    ] {
        let carried = protocols.len();
        let config = Config {
            ssl_protocols: Some(protocols),
            ..row.to.clone()
        };
        let refused = update_vpc_origin(
            &router,
            &id,
            &config.update_xml_with_quantity(Some(stated)),
            &etag,
        )
        .await;
        assert_refusal(
            &refused,
            case,
            400,
            "InconsistentQuantities",
            &format!(
                "The specified quantity of OriginSslProtocols ({stated}) does not match the \
                 actual quantity supplied ({carried})."
            ),
        );
        assert_untouched(&router, case, &id, &etag, &row.from).await;
    }

    // The endpoint `Arn` names the resource in the VPC the origin fronts: a value that is no
    // ARN of a service owning such a resource failed the member's FORM, and one of that form
    // whose resource part names no such resource failed the member's validation.
    for (case, arn, message) in [
        (
            "an endpoint ARN that is no ARN at all",
            "orders-alb".to_string(),
            ARN_INVALID_FORMAT_MESSAGE,
        ),
        (
            "an ARN of a service that owns no resource a VPC origin fronts",
            format!("arn:aws:s3:::bucket-{ACCOUNT_ID}"),
            ARN_INVALID_FORMAT_MESSAGE,
        ),
        (
            "a load balancer ARN carrying a type code no VPC origin fronts",
            format!(
                "arn:aws:elasticloadbalancing:us-east-1:{ACCOUNT_ID}:loadbalancer/gwy/edge/\
                 fedcba9876543210"
            ),
            ARN_VALIDATION_MESSAGE,
        ),
        (
            "an instance ARN whose instance id is no instance id",
            format!("arn:aws:ec2:us-east-1:{ACCOUNT_ID}:instance/i-not-hex"),
            ARN_VALIDATION_MESSAGE,
        ),
    ] {
        let config = Config {
            arn,
            ..row.to.clone()
        };
        let refused = update_vpc_origin(&router, &id, &config.update_xml(), &etag).await;
        assert_refusal(&refused, case, 400, "InvalidArgument", message);
        assert_untouched(&router, case, &id, &etag, &row.from).await;
    }

    // The ports are the ports an ORIGIN is reached on: the documented defaults and the
    // unprivileged range, so each published bound is admitted and the value just outside it is
    // not. Both members carry the rule.
    for (case, http_port, https_port) in [
        ("an HTTP port just below the unprivileged range", 1_023, 443),
        ("an HTTPS port just below the unprivileged range", 80, 1_023),
        ("an HTTP port above the highest port", 65_536, 443),
        ("an HTTPS port above the highest port", 80, 65_536),
        ("a port of zero", 0, 443),
        ("a negative port", 80, -1),
    ] {
        let config = Config {
            http_port,
            https_port,
            ..row.to.clone()
        };
        let refused = update_vpc_origin(&router, &id, &config.update_xml(), &etag).await;
        assert_refusal(&refused, case, 400, "InvalidArgument", ORIGIN_PORT_MESSAGE);
        assert_untouched(&router, case, &id, &etag, &row.from).await;
    }

    // Each published bound of that range, and the documented defaults, are admitted — the rule
    // refuses what is outside it and nothing more. Each admitted update supersedes the version
    // token, so the next row writes under the one the record now stands at.
    let mut current = etag.clone();
    for (case, http_port, https_port) in [
        ("the documented default ports", 80, 443),
        ("the lowest unprivileged ports", 1_024, 1_025),
        ("the highest ports", 65_535, 65_534),
    ] {
        let config = Config {
            http_port,
            https_port,
            ..row.to.clone()
        };
        let admitted = update_vpc_origin(&router, &id, &config.update_xml(), &current).await;
        assert_eq!(
            admitted.status, 202,
            "case {case}: expected HTTP 202, got {} with {}",
            admitted.status, admitted.raw
        );
        current = admitted.header("etag").to_string();
        assert_untouched(&router, case, &id, &current, &config).await;
    }
}

/// RULE 6: a name identifies ONE VPC origin of the account, so a name another stored VPC
/// origin holds cannot be moved onto this one, while a VPC origin keeping its own name
/// conflicts with nothing.
#[tokio::test]
async fn a_name_another_vpc_origin_holds_cannot_be_moved_onto_this_one() {
    let router = emulator();
    let held = alb("orders-alb");
    let own = alb("checkout-alb");

    let (holder_id, holder_etag) = created(&router, "the VPC origin holding the name", &held).await;
    let (id, etag) = created(&router, "the VPC origin being updated", &own).await;

    let taken = Config {
        name: held.name.clone(),
        ..own.clone()
    };
    let refused = update_vpc_origin(&router, &id, &taken.update_xml(), &etag).await;
    assert_refusal(
        &refused,
        "a name another VPC origin holds",
        409,
        "EntityAlreadyExists",
        ALREADY_EXISTS_MESSAGE,
    );
    assert_untouched(
        &router,
        "a name another VPC origin holds",
        &id,
        &etag,
        &own,
    )
    .await;

    // Keeping the name it already holds is no conflict with itself: the rest of the
    // configuration changes under the same name.
    let kept = Config {
        http_port: 8080,
        https_port: 8443,
        origin_protocol_policy: "https-only",
        ..own.clone()
    };
    let admitted = update_vpc_origin(&router, &id, &kept.update_xml(), &etag).await;
    assert_eq!(
        admitted.status, 202,
        "case keeping its own name: expected HTTP 202, got {} with {}",
        admitted.status, admitted.raw
    );
    let kept_etag = admitted.header("etag").to_string();
    assert_untouched(&router, "keeping its own name", &id, &kept_etag, &kept).await;

    // The conflict is what the store HOLDS: once the VPC origin holding the name is renamed,
    // the name is free and the other one may take it.
    let renamed = Config {
        name: "orders-alb-v2".to_string(),
        ..held.clone()
    };
    let rename = update_vpc_origin(&router, &holder_id, &renamed.update_xml(), &holder_etag).await;
    assert_eq!(
        rename.status, 202,
        "case renaming the holder: expected HTTP 202, got {} with {}",
        rename.status, rename.raw
    );
    let freed = Config {
        name: held.name.clone(),
        ..kept.clone()
    };
    let taken_now = update_vpc_origin(&router, &id, &freed.update_xml(), &kept_etag).await;
    assert_eq!(
        taken_now.status, 202,
        "case a freed name: expected HTTP 202, got {} with {}",
        taken_now.status, taken_now.raw
    );
    assert_untouched(
        &router,
        "a freed name",
        &id,
        taken_now.header("etag"),
        &freed,
    )
    .await;
}
