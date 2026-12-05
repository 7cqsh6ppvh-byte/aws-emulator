// SPDX-License-Identifier: CC0-1.0

//! What a PRIVATE integration's `IntegrationUri` has to NAME: the endpoint the VPC link
//! reaches, which is a resource of the account rather than an address.
//!
//! `Integration$IntegrationUri` documents it per connection: "for a private integration,
//! specify the ARN of an Application Load Balancer listener, a Network Load Balancer listener,
//! or AWS Cloud Map service" — the three endpoints API Gateway can deliver through a VPC link
//! to. A value of any other FORM names nothing such a delivery could reach: a load balancer's
//! own ARN addresses no listener, so no port and no rules go with it, and a URL addresses a
//! host the link does not resolve. So it is refused where it is written rather than stored on
//! an api that then looks deployable, which is what every other rule an integration RECORD has
//! to satisfy does ([`super::validate_integration`], the one gate the create, the update and an
//! import all pass through).
//!
//! The same member states who those endpoints have to belong to: "for private integrations,
//! all resources must be owned by the same AWS account". An ARN of the right form naming
//! another account's resource is therefore no valid endpoint of this integration either — the
//! link reaches this account's network, and that resource is not in it.
//!
//! The one sentence API Gateway refuses it with is FIXED text ([`PRIVATE_URI_MESSAGE`]): it
//! names neither the value sent nor the api, so every such refusal reads identically.
//!
//! A connection that is not private is no part of this rule: an integration over the public
//! internet names "a fully qualified URL" of its own, whose shape the type's own reading holds
//! it to ([`super::validate_integration_uri`]).

/// The sentence API Gateway refuses a private integration's `IntegrationUri` that names
/// neither an ELB listener nor an AWS Cloud Map service with.
///
/// FIXED text, with no part of the request interpolated: the member, the two kinds of ARN the
/// documented rule admits, and nothing else.
pub const PRIVATE_URI_MESSAGE: &str = "For VpcLink VPC_LINK, integration uri should be a valid \
                                       ELB listener ARN or a valid Cloud Map service ARN.";

/// The ARN vendor of either Elastic Load Balancing API, which is what a listener's ARN carries
/// (`smithy_query(query="service_info")` on that model: `arnNamespace: elasticloadbalancing`).
const LOAD_BALANCING_VENDOR: &str = "elasticloadbalancing";

/// The resource TYPE an Elastic Load Balancing listener's ARN names, from the form that
/// service mints (`listener/app/<name>/<load-balancer-id>/<listener-id>` for an Application
/// Load Balancer's and `listener/net/…` for a Network Load Balancer's). A load balancer's own
/// ARN carries `loadbalancer` there instead, which is what makes it a different resource.
const LISTENER_RESOURCE: &str = "listener";

/// The ARN vendor of AWS Cloud Map, whose own model names that service `servicediscovery`
/// (`arnNamespace`), and the resource type a SERVICE of it is addressed by (`service/srv-…`).
const CLOUD_MAP_VENDOR: &str = "servicediscovery";
const CLOUD_MAP_SERVICE_RESOURCE: &str = "service";

/// `Ok(())`, or why this private integration's `IntegrationUri` names no endpoint a VPC link
/// can deliver to — the message for the operation's `BadRequestException`.
///
/// Only a PRIVATE connection is held to it ([`super::VPC_LINK_CONNECTION_TYPE`]); an
/// integration carrying no URI at all is the absent-member refusal its own caller states, so
/// there is nothing to read here.
pub fn validate_private_integration_uri(
    connection_type: &str,
    integration_uri: Option<&str>,
) -> Result<(), String> {
    if connection_type != super::VPC_LINK_CONNECTION_TYPE {
        return Ok(());
    }
    let Some(uri) = integration_uri.map(str::trim).filter(|uri| !uri.is_empty()) else {
        return Ok(());
    };
    match names_a_private_endpoint(uri) {
        true => Ok(()),
        false => Err(PRIVATE_URI_MESSAGE.to_string()),
    }
}

/// Whether `uri` names one of the three endpoints the documented rule admits: an ELB
/// listener — of either family, since both are `listener/<family>/…` of the same vendor — or
/// an AWS Cloud Map service, OF THIS ACCOUNT ("for private integrations, all resources must be
/// owned by the same AWS account").
///
/// Read through [`::service_common::arn::parse`], this tree's one caller-supplied-ARN parse, so
/// the fields are read exactly as every other service reads them; text that is no ARN at all
/// names neither.
fn names_a_private_endpoint(uri: &str) -> bool {
    let Some(parsed) = ::service_common::arn::parse(uri) else {
        return false;
    };
    if parsed.account != ::engine::emulator_account_id() {
        return false;
    }
    let resource = parsed.resource_type();
    (parsed.vendor == LOAD_BALANCING_VENDOR && resource == LISTENER_RESOURCE)
        || (parsed.vendor == CLOUD_MAP_VENDOR && resource == CLOUD_MAP_SERVICE_RESOURCE)
}

/// The VPC links the account HOLDS, by id: every link whose deletion has not been accepted.
///
/// A link the account asked to delete is going away — it reports the status of a deletion from
/// that moment ([`super::VpcLink::status`]) and nothing brings it back — so it is no link a new
/// private integration can be wired to, however long the clock still reports it.
///
/// Read out of the store BEFORE an api record is borrowed out of it, so a writer can resolve
/// the reference without holding two borrows of one store; bounded by the account's own link
/// quota ([`super::MAX_VPC_LINKS`]), so the copy is a handful of ids.
pub fn held_vpc_links(store: &super::ComAmazonawsApigatewayv2Apigatewayv2State) -> Vec<String> {
    store
        .vpc_links
        .iter()
        .filter(|(_, link)| link.deprovisioned_at.is_none())
        .map(|(id, _)| id.clone())
        .collect()
}

/// The sentence API Gateway refuses a private integration whose `ConnectionId` names no VPC
/// link of the account with.
///
/// The FIXED text is "Vpc link " … " was not found in account "; the two VARIABLE parts are the
/// id the REQUEST sent and the account the lookup was made in, which is this emulator's own.
/// The casing is the service's in THIS sentence, as it is in its sibling
/// ([`super::VPC_LINK_RESOURCE`]).
pub fn vpc_link_not_found_message(connection_id: &str) -> String {
    format!(
        "Vpc link {connection_id} was not found in account {}",
        ::engine::emulator_account_id()
    )
}

/// `Ok(())`, or why this private integration's `ConnectionId` names no VPC link the account
/// can carry the call over — the message for the operation's `BadRequestException`.
///
/// `Integration$ConnectionId` is "the ID of the VPC link for a private integration", so the
/// value NAMES a resource of this service: a private integration over an id the account holds
/// no link under could never deliver anything, and neither could one over a link whose deletion
/// has already been accepted. The reference is therefore resolved where it is written rather
/// than stored on an api that then looks deployable — the same reading every other reference
/// this service holds an integration to gets.
///
/// Only a PRIVATE connection is held to it: an integration over the public internet names no
/// link at all, and one that names none is the absent-member refusal
/// [`super::validate_integration`] states.
pub fn validate_private_connection(
    held_links: &[String],
    connection_type: &str,
    connection_id: Option<&str>,
) -> Result<(), String> {
    if connection_type != super::VPC_LINK_CONNECTION_TYPE {
        return Ok(());
    }
    let Some(connection_id) = connection_id
        .map(str::trim)
        .filter(|link| !link.is_empty())
    else {
        return Ok(());
    };
    match held_links.iter().any(|held| held == connection_id) {
        true => Ok(()),
        false => Err(vpc_link_not_found_message(connection_id)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a private integration's URI names an ELB listener or a Cloud Map service, and
    /// every other value is refused with the one sentence; an integration over the public
    /// internet is not held to the rule at all.
    ///
    /// The rows span what the rule generalises over: the two load-balancer families a listener
    /// ARN is minted for, a Cloud Map service, the ARNs of the neighbouring resources (the load
    /// balancer itself, a target group, a Cloud Map namespace), the addresses a public
    /// integration carries, and the degenerate values a member can still hold.
    #[test]
    fn only_a_listener_or_a_cloud_map_service_is_a_private_endpoint() {
        let account = ::engine::emulator_account_id();
        let app_listener = format!(
            "arn:aws:elasticloadbalancing:us-west-2:{account}:listener/app/web/\
             0123456789abcdef/0123456789abcdef"
        );
        let net_listener = format!(
            "arn:aws:elasticloadbalancing:eu-west-1:{account}:listener/net/edge/\
             abcdef0123456789/abcdef0123456789"
        );
        let cloud_map = format!("arn:aws:servicediscovery:us-west-2:{account}:service/srv-abc123");
        let load_balancer = format!(
            "arn:aws:elasticloadbalancing:us-west-2:{account}:loadbalancer/app/web/\
             0123456789abcdef"
        );
        let target_group = format!(
            "arn:aws:elasticloadbalancing:us-west-2:{account}:targetgroup/web/0123456789abcdef"
        );
        let namespace = format!("arn:aws:servicediscovery:us-west-2:{account}:namespace/ns-abc123");
        let rows: &[(&str, &str, bool)] = &[
            ("an Application Load Balancer listener", &app_listener, true),
            ("a Network Load Balancer listener", &net_listener, true),
            ("a Cloud Map service", &cloud_map, true),
            ("the load balancer itself", &load_balancer, false),
            ("a target group of it", &target_group, false),
            ("a Cloud Map namespace", &namespace, false),
            ("a fully qualified URL", "https://example.com/backend", false),
            ("a lambda function", "arn:aws:lambda:us-west-2:000000000000:function:f", false),
            ("text that is no ARN", "listener/app/web", false),
            ("nothing at all", "", false),
            (
                "a listener of another account",
                "arn:aws:elasticloadbalancing:us-west-2:111122223333:listener/app/web/\
                 0123456789abcdef/0123456789abcdef",
                false,
            ),
            (
                "a Cloud Map service of another account",
                "arn:aws:servicediscovery:us-west-2:111122223333:service/srv-abc123",
                false,
            ),
        ];
        for (case, uri, admitted) in rows {
            let answered = names_a_private_endpoint(uri);
            assert_eq!(
                &answered, admitted,
                "case {case:?}: expected {uri:?} to be admitted={admitted}, got {answered}"
            );
        }
    }

    /// RULE: the gate applies to a `VPC_LINK` connection and to no other, and it refuses with
    /// the one fixed sentence.
    #[test]
    fn the_gate_holds_only_a_private_connection_to_the_rule() {
        let listener = "arn:aws:elasticloadbalancing:us-west-2:000000000000:listener/app/web/\
                        0123456789abcdef/0123456789abcdef";
        let rows: &[(&str, &str, Option<&str>, Option<&str>)] = &[
            ("a private connection to a listener", "VPC_LINK", Some(listener), None),
            (
                "a private connection to a load balancer",
                "VPC_LINK",
                Some("arn:aws:elasticloadbalancing:us-west-2:000000000000:loadbalancer/app/web/a"),
                Some(PRIVATE_URI_MESSAGE),
            ),
            (
                "a private connection to a URL",
                "VPC_LINK",
                Some("https://example.com/backend"),
                Some(PRIVATE_URI_MESSAGE),
            ),
            ("a private connection naming no uri", "VPC_LINK", None, None),
            ("the public internet to a URL", "INTERNET", Some("https://example.com"), None),
            ("no connection type at all", "", Some("https://example.com"), None),
        ];
        for (case, connection_type, uri, expected) in rows {
            let answered = validate_private_integration_uri(connection_type, *uri);
            let reported = answered.as_ref().err().map(String::as_str);
            assert_eq!(
                reported, *expected,
                "case {case:?}: expected {expected:?}, got {reported:?}"
            );
        }
    }

    /// RULE: a private connection's `ConnectionId` has to name a VPC link the account HOLDS,
    /// and the refusal carries the id the request sent and the account it was looked up in.
    ///
    /// The rows span what the rule generalises over: a held link, an id the account holds no
    /// link under, the empty id (which the absent-member refusal covers), and a private
    /// connection against an account holding no link at all — beside the connection types the
    /// rule does not apply to.
    #[test]
    fn a_private_connection_resolves_the_link_it_names() {
        /// One row: the links the account holds, the connection the integration declares, and
        /// the refusal that connection earns.
        struct Row<'a> {
            case: &'a str,
            held: &'a [String],
            connection_type: &'a str,
            connection_id: Option<&'a str>,
            expected: Option<String>,
        }
        let held: Vec<String> = vec!["abc1234".to_string(), "zz99999".to_string()];
        let rows = [
            Row {
                case: "a held link",
                held: &held,
                connection_type: "VPC_LINK",
                connection_id: Some("abc1234"),
                expected: None,
            },
            Row {
                case: "another held link",
                held: &held,
                connection_type: "VPC_LINK",
                connection_id: Some("zz99999"),
                expected: None,
            },
            Row {
                case: "an id the account holds no link under",
                held: &held,
                connection_type: "VPC_LINK",
                connection_id: Some("nosuch"),
                expected: Some(vpc_link_not_found_message("nosuch")),
            },
            Row {
                case: "an account holding no link at all",
                held: &[],
                connection_type: "VPC_LINK",
                connection_id: Some("abc1234"),
                expected: Some(vpc_link_not_found_message("abc1234")),
            },
            Row {
                case: "no link named at all",
                held: &held,
                connection_type: "VPC_LINK",
                connection_id: None,
                expected: None,
            },
            Row {
                case: "the empty id",
                held: &held,
                connection_type: "VPC_LINK",
                connection_id: Some(""),
                expected: None,
            },
            Row {
                case: "the public internet naming an unknown link",
                held: &held,
                connection_type: "INTERNET",
                connection_id: Some("nosuch"),
                expected: None,
            },
        ];
        for row in &rows {
            let case = row.case;
            let answered =
                validate_private_connection(row.held, row.connection_type, row.connection_id);
            let reported = answered.as_ref().err().cloned();
            assert_eq!(
                reported, row.expected,
                "case {case:?}: expected {:?}, got {reported:?}",
                row.expected
            );
        }
    }
}
