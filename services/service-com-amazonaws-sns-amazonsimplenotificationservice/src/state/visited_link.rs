// SPDX-License-Identifier: CC0-1.0

//! The LINKS this service hands a subscriber, and the request following one is read as.
//!
//! Two documents SNS delivers to an endpoint carry a URL for its owner to FOLLOW rather than
//! an action for a client to call: "To confirm the subscription, visit the SubscribeURL
//! included in this message" (the sentence a `SubscriptionConfirmation` states), and the
//! `UnsubscribeURL` a delivered notification carries, which a final cancellation's own
//! `SubscribeURL` undoes. Each is an AWS Query API call written as a URL — the action and
//! its parameters in the QUERY STRING of a `GET` — because that is what a link can be:
//! "you can send query requests by HTTP GET as well as by POST" is the whole reason those
//! members are URLs at all.
//!
//! The framework resolves an awsQuery request's operation from the `Action` field of its
//! form-encoded BODY, which a `GET` has none of, so a visit to such a link names no
//! operation and would be answered as a request for nothing. This module is the one reading
//! of that visit: which of this service's links a request follows
//! ([`visits_a_link`]), and the request it is the same call as
//! ([`as_form_request`]) — the POST of the same action and the same parameters, which the
//! service then serves through exactly the path every other call of this API takes.
//!
//! Only the two actions this service hands OUT as links are read this way
//! ([`LINKED_ACTIONS`]): a link is served because this service minted it, so nothing else
//! becomes reachable by `GET`. And the call a visit performs is addressed where the link was
//! written — the endpoint of the region the resource it names belongs to
//! ([`addressed_region`], [`addressed_at_the_endpoint_of`]) — because this emulator serves
//! every region at one address while AWS writes the region into the link itself.
//!
//! WHAT the visit presents decides who is calling and nothing else: a query request travels
//! "by HTTP GET as well as by POST" whether or not it is signed, so a visit carrying a
//! credential is the same call as one carrying none — the one an
//! `AuthenticateOnUnsubscribe` subscription's own link requires, since only its owner may end
//! it "and an Amazon Web Services signature is required" (`Unsubscribe`). Both are therefore
//! READ as visits ([`visits_a_link`]), and which of them a request is
//! ([`visits_a_link_with_no_credential`]) selects only the mounting that serves it: the one
//! served unsigned, or the one whose signature the framework verifies first
//! (`crate::service`).

/// The actions this service hands a subscriber as a URL to follow: the one a
/// `SubscribeURL` presents (`crate::ops::publish::endpoint_delivery`) and the one an
/// `UnsubscribeURL` presents (`crate::ops::publish`).
pub const LINKED_ACTIONS: &[&str] = &["ConfirmSubscription", "Unsubscribe"];

/// The member every AWS Query API request names its operation in.
const ACTION_FIELD: &str = "Action";

/// The method a link is followed with, which is the only method read here: a client CALLING
/// this API posts, and a request that posts carries its action in the body already.
const VISIT_METHOD: &str = "GET";

/// The media type an AWS Query API request carries its form-encoded parameters in.
const FORM_MEDIA_TYPE: &str = ::service_common::query_wire_form::QUERY_CONTENT_TYPE;

/// Whether a request of `method` to `uri` FOLLOWS one of this service's links: a `GET` of
/// the root path whose query names one of [`LINKED_ACTIONS`].
///
/// Read from the address alone, so a request that follows no link of this service — every
/// call of this API, and every other service's traffic, which this runs for on the way to
/// `can_handle`'s answer — is answered before anything else is done for it.
#[must_use]
pub fn visits_a_link(method: &str, uri: &str) -> bool {
    linked_action(method, uri).is_some()
}

/// Whether a request of `method` to `uri` follows one of this service's links AND presents
/// no credential of any kind, `authorization` being its `Authorization` header.
///
/// WHICH caller a visit is: the one such a link exists for — the endpoint's owner, which holds
/// no Amazon Web Services credential — or a client that signs what it sends, which presents one
/// (in the header, or in a presigned query, both read through
/// [`::service_common::sigv4_presentation::presents_a_credential`]). Both follow the same link
/// and perform the same call ([`visits_a_link`] states the rule); this reading is what decides
/// whether the request is served unsigned or has its signature verified first, and what the
/// call itself then reads to tell an endpoint owner's visit from its own account's
/// ([`super::deactivated_subscription::presents_no_credential`]).
#[must_use]
pub fn visits_a_link_with_no_credential(
    method: &str,
    uri: &str,
    authorization: Option<&str>,
) -> bool {
    if !visits_a_link(method, uri) {
        return false;
    }
    let query = uri.split_once('?').map(|(_path, query)| query);
    !::service_common::sigv4_presentation::presents_a_credential(authorization, query)
}

/// The action the link `uri` presents, when a request of `method` to it follows one of this
/// service's links, and `None` otherwise.
///
/// The action is read as the framework's own form reader BINDS it — the pair's name decoded
/// ([`::service_common::bound_query_parameter`], [`action_pairs`]) — so this reading and the
/// resolution of the served request's operation cannot disagree about which pair names it,
/// whichever spelling a caller wrote that name in.
///
/// The query has to bind the action ONCE: a request naming `Action` twice is no link this
/// service minted, and admitting it on one occurrence while the served request's operation is
/// resolved from another would be two readings of one request. So such a query follows no link
/// at all, and the action the visit is admitted on is the one the rebuilt request states
/// ([`as_form_request`]).
fn linked_action(method: &str, uri: &str) -> Option<&'static str> {
    if !method.eq_ignore_ascii_case(VISIT_METHOD) {
        return None;
    }
    let (path, query) = uri.split_once('?')?;
    // The root path, whichever address the link named: the authority is the endpoint, and an
    // AWS Query API call addresses the root of it.
    let path = path.split_once("://").map_or(path, |(_scheme, rest)| {
        rest.split_once('/').map_or("", |(_authority, rest)| rest)
    });
    if !path.trim_matches('/').is_empty() {
        return None;
    }
    if action_pairs(query) != 1 {
        return None;
    }
    let asked = ::service_common::bound_query_parameter(query, ACTION_FIELD)?;
    LINKED_ACTIONS
        .iter()
        .copied()
        .find(|action| **action == asked)
}

/// How many pairs of `query` BIND the action field, read with the framework's OWN form reader
/// ([`::aws_smithy_schema_server::parse_form_urlencoded`]) — the reader that resolves the
/// operation of the request this visit is served as, and the one
/// [`::service_common::bound_query_parameter`] matches a name the way of — so the count, the
/// admission and that resolution are one reading of the query.
fn action_pairs(query: &str) -> usize {
    ::aws_smithy_schema_server::parse_form_urlencoded(query.as_bytes())
        .into_iter()
        .filter(|(name, _value)| name == ACTION_FIELD)
        .count()
}

/// The request a visit to one of this service's links IS: the POST of the same action with
/// the same parameters, which is the form every other call of this API arrives in.
///
/// The parameters need no rewriting — a query string and an
/// `application/x-www-form-urlencoded` body are the same encoding of the same pairs, which
/// is why one call can be written either way — so the query becomes the body pair by pair,
/// and nothing of the link's own values is parsed here.
///
/// The ACTION is the exception: the rebuilt request states the action this visit was ADMITTED
/// on ([`linked_action`], one of [`LINKED_ACTIONS`]) rather than relaying the pair the caller
/// wrote, so the operation the framework then resolves from this body is the one the admission
/// was decided for and cannot be another. Nothing else this service serves rests on that
/// agreement being re-derived.
///
/// What is left OUT is SigV4's own presentation ([`SIGNING_PARAMETER_PREFIX`]): where a
/// credential travels is not part of the call, so the parameters that carry one are not
/// members of the request this rebuilds. No member of this API is spelled that way, so
/// nothing a link states is dropped with them.
///
/// `None` when the request follows no link of this service, and when the rebuilt request
/// could not be formed at all, so a visit that cannot be served is answered rather than
/// panicking on the request path.
#[must_use]
pub fn as_form_request(
    req: &::aws_smithy_runtime_api::http::Request,
) -> Option<::aws_smithy_runtime_api::http::Request> {
    let action = linked_action(req.method(), req.uri())?;
    let (_path, query) = req.uri().split_once('?')?;
    let body = form_body_of(action, query);
    let rebuilt = ::http::Request::builder()
        .method(::http::Method::POST)
        .uri("/")
        .header(::http::header::CONTENT_TYPE, FORM_MEDIA_TYPE)
        .body(::aws_smithy_types::body::SdkBody::from(body.into_bytes()))
        .ok()?;
    ::aws_smithy_runtime_api::http::Request::try_from(rebuilt).ok()
}

/// The REGION the call a visit performs addresses: the region of the resource the link's own
/// parameters name.
///
/// A link is an AWS Query API call written as a URL, and the region such a call addresses is
/// written in its ADDRESS: AWS mints these links on the endpoint of the resource's own region,
/// `sns.<region>.amazonaws.com`, so the owner that follows one reaches that region's endpoint
/// and the call acts on a resource of it. This emulator serves every region at ONE address
/// ([`super::notification_signature::announced_authority`]), which names no region, and a
/// visit presents no credential scope to read one from either — it is followed by an
/// endpoint's owner holding no credential — so what the link states about its region is the
/// ARN it carries: the subscription an `Unsubscribe` names, the topic a `ConfirmSubscription`
/// names. Without this, every link of a resource outside the account default region would be
/// refused as naming another region's resource ([`super::foreign_region_refusal`]) — a link
/// this service minted itself and that AWS answers.
///
/// Read off the ARN-typed members of this API ([`super::account_resolution::ARN_MEMBERS`]),
/// so the reading does not depend on which of the linked actions the visit names, through the
/// one reader of a query-bound member (`service_common::bound_query_parameter`).
///
/// `None` when the request follows no link of this service, and for a link whose parameters
/// name no ARN at all — whose call is then addressed wherever the request itself was.
#[must_use]
pub fn addressed_region(req: &::aws_smithy_runtime_api::http::Request) -> Option<String> {
    linked_action(req.method(), req.uri())?;
    let (_path, query) = req.uri().split_once('?')?;
    super::account_resolution::ARN_MEMBERS
        .iter()
        .filter_map(|member| ::service_common::bound_query_parameter(query, member))
        .find_map(|value| super::arn_region(&value).map(str::to_string))
}

/// The same request PARTS, ADDRESSED to this service's own endpoint in `region` — the address
/// the link a visit followed carries at AWS ([`addressed_region`] states the rule).
///
/// The visit itself reached this emulator's own endpoint, which names no region, so the call
/// it performs is served as one addressed to the regional endpoint it was written on: every
/// layer that reads which region a request addresses ([`super::request_region`]) then reads
/// the region of the resource the link names, and reads it the same way for the whole call.
/// Everything else of the request travels unchanged, the authenticated caller its extensions
/// carry included — the address is the only thing a link states that this emulator's single
/// endpoint cannot.
///
/// The address the visit ARRIVED on travels with it, stated where a re-addressed request
/// carries the address its client dialled
/// ([`::service_common::data_plane_addressing::FORWARDED_HOST_HEADER`]): re-addressing the call
/// replaces the `Host` the visitor wrote, and that statement is then the only thing left of the
/// address this emulator was really reached at — which is the address every URL member of a
/// document THIS call delivers must name
/// ([`super::notification_signature::announced_authority`]), the final cancellation an
/// unauthenticated unsubscribe sends an endpoint above all. A statement already carried is left
/// as it is, because the head of that field is the client's own address and a hop appends to it
/// rather than overwriting it.
#[must_use]
pub fn addressed_at_the_endpoint_of(
    parts: &::http::request::Parts,
    region: &str,
) -> ::http::request::Parts {
    let mut addressed = parts.clone();
    let reached = ::service_common::data_plane_addressing::reached_emulator_endpoint_of_parts(
        parts,
    );
    if let Some(dialled) = reached.filter(|_| {
        !addressed
            .headers
            .contains_key(::service_common::data_plane_addressing::FORWARDED_HOST_HEADER)
    }) {
        if let Ok(stated) = ::http::HeaderValue::from_str(&dialled) {
            addressed.headers.insert(
                ::service_common::data_plane_addressing::FORWARDED_HOST_HEADER,
                stated,
            );
        }
    }
    if let Ok(host) = ::http::HeaderValue::from_str(&super::topic_encryption::regional_endpoint(
        super::authorization::ARN_NAMESPACE,
        region,
    )) {
        addressed.headers.insert(::http::header::HOST, host);
    }
    addressed
}

/// The prefix every parameter of SigV4's query presentation carries (`X-Amz-Credential`,
/// `X-Amz-Signature`, …), which is how those pairs are told from the call's own members.
///
/// Where a credential travels is not part of the call — a visit presenting one performs the
/// same call as one presenting none ([`visits_a_link`]) — so leaving these out is what keeps
/// the REBUILT request the call alone, whichever caller reaches this.
const SIGNING_PARAMETER_PREFIX: &str = "X-Amz-";

/// The form body a visit admitted on `action` states: that action, then the query's own pairs
/// in the order they were written, without the ones that carry SigV4's own presentation and
/// without any pair naming the action itself.
///
/// The action comes from [`LINKED_ACTIONS`] rather than from the query, so the operation the
/// framework resolves from this body is the one the visit was admitted on
/// ([`as_form_request`] states the rule).
fn form_body_of(action: &'static str, query: &str) -> String {
    let carried: Vec<&str> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter(|pair| {
            let written = pair.split_once('=').map_or(*pair, |(name, _value)| name);
            let names_the_action = ::aws_smithy_schema_server::parse_form_urlencoded(
                written.as_bytes(),
            )
            .first()
            .is_some_and(|(name, _value)| name == ACTION_FIELD);
            let presents_a_credential = written
                .get(..SIGNING_PARAMETER_PREFIX.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(SIGNING_PARAMETER_PREFIX));
            !names_the_action && !presents_a_credential
        })
        .collect();
    let mut body = format!("{ACTION_FIELD}={action}");
    for pair in carried {
        body.push('&');
        body.push_str(pair);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a request follows one of this service's links when it is a `GET` of the root
    /// path whose query BINDS, once, one of the actions this service hands out as a URL. The
    /// rows differ along the form of the address: both links, each spelling of the address a
    /// link may carry, another action, a query naming the action twice, another path, and the
    /// POST every client call arrives as.
    #[test]
    fn only_a_visit_to_one_of_this_services_links_is_read_as_one() {
        // (case, method, uri, whether it follows a link)
        let rows: &[(&str, &str, &str, bool)] = &[
            (
                "the SubscribeURL of a confirmation request",
                "GET",
                "https://sns.us-east-1.amazonaws.com/?Action=ConfirmSubscription&TopicArn=arn:aws:sns:us-east-1:000000000000:t&Token=abc",
                true,
            ),
            (
                "the UnsubscribeURL of a delivered notification",
                "GET",
                "https://sns.us-east-1.amazonaws.com/?Action=Unsubscribe&SubscriptionArn=arn:aws:sns:us-east-1:000000000000:t:0123",
                true,
            ),
            (
                "the same link followed at the emulator's own endpoint",
                "GET",
                "/?Action=Unsubscribe&SubscriptionArn=arn:aws:sns:us-east-1:000000000000:t:0123",
                true,
            ),
            (
                "an action this service hands out no link for",
                "GET",
                "https://sns.us-east-1.amazonaws.com/?Action=DeleteTopic&TopicArn=arn:aws:sns:us-east-1:000000000000:t",
                false,
            ),
            (
                // A query that binds the action TWICE names no link this service minted: the
                // value a reader admits it on would not have to be the one another reader
                // resolves the operation from.
                "a query naming a linked action beside another action",
                "GET",
                "/?Action=ConfirmSubscription&Action=DeleteTopic&TopicArn=arn:aws:sns:us-east-1:000000000000:t",
                false,
            ),
            (
                "the same with the other action first",
                "GET",
                "/?Action=DeleteTopic&Action=ConfirmSubscription&TopicArn=arn:aws:sns:us-east-1:000000000000:t",
                false,
            ),
            (
                "a query naming one linked action twice",
                "GET",
                "/?Action=Unsubscribe&Action=Unsubscribe&SubscriptionArn=arn:aws:sns:us-east-1:000000000000:t:1",
                false,
            ),
            (
                // The name as the framework's own form reader binds it: a visit spelling it
                // another way is the same call, and is admitted on the action it binds.
                "a query spelling the action's name percent-encoded",
                "GET",
                "/?%41ction=Unsubscribe&SubscriptionArn=arn:aws:sns:us-east-1:000000000000:t:1",
                true,
            ),
            (
                "a path that is no AWS Query API address",
                "GET",
                "/SimpleNotificationService-0123.pem?Action=ConfirmSubscription",
                false,
            ),
            (
                "a request carrying no query at all",
                "GET",
                "/",
                false,
            ),
            (
                "the POST every client call of this API arrives as",
                "POST",
                "/?Action=ConfirmSubscription",
                false,
            ),
        ];
        for (case, method, uri, expected) in rows {
            let read = visits_a_link(method, uri);
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?} for {uri:?}, got {read:?}"
            );
        }
    }

    /// RULE: the visit this service serves presents no credential or presents one — both follow
    /// a link it minted and perform the same call — and this reading is which of the two a
    /// request is. The rows differ along where a credential travels: nowhere, the
    /// `Authorization` header, and a presigned query.
    #[test]
    fn a_visit_is_read_as_anonymous_only_where_it_presents_no_credential() {
        let called = "/?Action=Unsubscribe&SubscriptionArn=arn:aws:sns:us-east-1:000000000000:t:1";
        // (case, the `Authorization` header, the uri, whether the visit presents no credential)
        let rows: &[(&str, Option<&str>, String, bool)] = &[
            (
                "the link as its endpoint's owner follows it",
                None,
                called.to_string(),
                true,
            ),
            (
                "the same address with a signature",
                Some("AWS4-HMAC-SHA256 Credential=AKID/20260101/us-east-1/sns/aws4_request"),
                called.to_string(),
                false,
            ),
            (
                "the same address presigned",
                None,
                format!(
                    "{called}&X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKID%2F20260101\
                     &X-Amz-Signature=0000"
                ),
                false,
            ),
        ];
        for (case, authorization, uri, expected) in rows {
            let read = visits_a_link_with_no_credential("GET", uri, *authorization);
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?} for {uri:?}, got {read:?}"
            );
        }
    }

    /// RULE: the request a visit IS carries the link's own parameters as the form body of a
    /// POST of the root path, so the call the link writes and the call a client posts are one
    /// request — with the ACTION stated from the set this service hands out as links rather
    /// than relayed, and SigV4's own presentation, which is not part of the call, left out. The
    /// rows differ along what the query carries: the link's members alone, the same link with a
    /// presigned credential's parameters beside them, and a link whose action is written after
    /// its other members.
    #[test]
    fn a_visit_is_the_post_of_the_same_call() {
        let called = "Action=ConfirmSubscription&TopicArn=arn:aws:sns:us-east-1:000000000000:t&\
                      Token=abc";
        // (case, the link's query, the form body the rebuilt POST carries)
        let rows: &[(&str, String, &str)] = &[
            (
                "the link as this service minted it",
                called.to_string(),
                called,
            ),
            (
                "the same link presented with a presigned credential",
                format!(
                    "{called}&X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKID%2F20260101\
                     &x-amz-signature=0000"
                ),
                called,
            ),
            (
                "a link whose action is written after its other members",
                "TopicArn=arn:aws:sns:us-east-1:000000000000:t&Token=abc&\
                 Action=ConfirmSubscription"
                    .to_string(),
                called,
            ),
        ];
        for (case, query, expected) in rows {
            let visit = ::http::Request::builder()
                .method(::http::Method::GET)
                .uri(format!("https://sns.us-east-1.amazonaws.com/?{query}"))
                .body(::aws_smithy_types::body::SdkBody::empty())
                .expect("a well-formed visit");
            let visit = ::aws_smithy_runtime_api::http::Request::try_from(visit)
                .expect("a runtime-API request");
            let rebuilt =
                as_form_request(&visit).expect("the visit is one of this service's links");
            let body = rebuilt
                .body()
                .bytes()
                .map(|bytes| String::from_utf8_lossy(bytes).to_string())
                .unwrap_or_default();
            assert_eq!(
                (rebuilt.method(), rebuilt.uri(), body.as_str()),
                ("POST", "/", *expected),
                "case {case:?}: expected the POST of the same call, got {rebuilt:?} with \
                 {body:?}"
            );
            assert_eq!(
                rebuilt
                    .headers()
                    .get(::http::header::CONTENT_TYPE.as_str()),
                Some(FORM_MEDIA_TYPE),
                "case {case:?}: the rebuilt request declares the form body it carries"
            );
        }
    }

    /// RULE: the region the call a visit performs addresses is the region of the resource the
    /// link's own parameters name, whichever of this service's links it is — never an account
    /// default, which the request itself states nothing about. The rows differ along the link
    /// (both actions), along the region the resource belongs to (the account default and two
    /// others), along the form the link's value arrives in (written as it is, and
    /// percent-encoded as a client may send it), and along links whose parameters name no
    /// resource of this service at all.
    #[test]
    fn a_visit_addresses_the_region_of_the_resource_its_link_names() {
        // (case, the link's query, the region the call it performs addresses)
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "the SubscribeURL of a confirmation request of the account default region",
                "Action=ConfirmSubscription&TopicArn=arn:aws:sns:us-east-1:000000000000:t&\
                 Token=abc",
                Some("us-east-1"),
            ),
            (
                "the SubscribeURL of a confirmation request of another region",
                "Action=ConfirmSubscription&TopicArn=arn:aws:sns:eu-central-1:000000000000:t&\
                 Token=abc",
                Some("eu-central-1"),
            ),
            (
                "the UnsubscribeURL of a notification of a third region",
                "Action=Unsubscribe&SubscriptionArn=arn:aws:sns:us-west-2:000000000000:t:0123",
                Some("us-west-2"),
            ),
            (
                "the same link with its ARN percent-encoded, as a client may send it",
                "Action=Unsubscribe&SubscriptionArn=arn%3Aaws%3Asns%3Aap-southeast-2%3A\
                 000000000000%3At%3A0123",
                Some("ap-southeast-2"),
            ),
            (
                "a link whose parameter is no ARN at all",
                "Action=Unsubscribe&SubscriptionArn=PendingConfirmation",
                None,
            ),
            (
                "a link naming no resource of this service",
                "Action=ConfirmSubscription&Token=abc",
                None,
            ),
        ];
        for (case, query, expected) in rows {
            let visit = ::http::Request::builder()
                .method(::http::Method::GET)
                .uri(format!("https://sns.us-east-1.amazonaws.com/?{query}"))
                .body(::aws_smithy_types::body::SdkBody::empty())
                .expect("a well-formed visit");
            let visit = ::aws_smithy_runtime_api::http::Request::try_from(visit)
                .expect("a runtime-API request");
            let read = addressed_region(&visit);
            assert_eq!(
                read.as_deref(),
                *expected,
                "case {case:?}: expected the call to address {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: the request a visit is served as is ADDRESSED to this service's own endpoint in
    /// the region the link was written on, and carries everything else of the request it was.
    /// The rows differ along the region addressed and along what the visit itself stated as
    /// its host — this emulator's own endpoint, with and without a port.
    #[test]
    fn a_visit_is_served_as_a_call_addressed_to_that_regions_endpoint() {
        // (case, the host the visit reached, the region the call addresses)
        let rows: &[(&str, &str, &str)] = &[
            ("the emulator's own endpoint", "127.0.0.1:38211", "us-west-2"),
            ("the same endpoint written with no port", "127.0.0.1", "eu-central-1"),
        ];
        for (case, reached, region) in rows {
            let visit = ::http::Request::builder()
                .method(::http::Method::GET)
                .uri("/?Action=Unsubscribe&SubscriptionArn=arn:aws:sns:us-west-2:000000000000:t:1")
                .header("host", *reached)
                .header("user-agent", "a client of its own")
                .body(())
                .expect("a well-formed visit");
            let (parts, ()) = visit.into_parts();
            let addressed = addressed_at_the_endpoint_of(&parts, region);
            assert_eq!(
                addressed
                    .headers
                    .get(::http::header::HOST)
                    .and_then(|value| value.to_str().ok()),
                Some(
                    super::super::topic_encryption::regional_endpoint(
                        super::super::authorization::ARN_NAMESPACE,
                        region,
                    )
                    .as_str()
                ),
                "case {case:?}: the call must be addressed to the endpoint of {region:?}"
            );
            assert_eq!(
                (
                    addressed.method.as_str(),
                    addressed.uri.to_string().as_str(),
                    addressed
                        .headers
                        .get("user-agent")
                        .and_then(|value| value.to_str().ok()),
                ),
                (
                    "GET",
                    "/?Action=Unsubscribe&SubscriptionArn=arn:aws:sns:us-west-2:000000000000:t:1",
                    Some("a client of its own"),
                ),
                "case {case:?}: everything else of the request travels unchanged"
            );
        }
    }

    /// RULE: the address the VISIT arrived on travels into the re-addressed call, stated where a
    /// re-addressed request carries the address its client dialled, because re-addressing
    /// replaces the `Host` the visitor wrote and that statement is then all that is left of the
    /// address this emulator was reached at. The rows differ along what the visit stated: this
    /// emulator's own endpoint with a port and without one, a visit that already came through a
    /// front end (whose own statement is left as it is, chain included), and one addressed to one
    /// of AWS's own hosts, which names no address of this process and so states nothing.
    #[test]
    fn a_visit_carries_the_address_it_arrived_on_into_the_re_addressed_call() {
        // (case, the host the visit reached, the address a front end already stated, the
        // statement the re-addressed call then carries)
        let rows: &[(&str, &str, Option<&str>, Option<&str>)] = &[
            (
                "the emulator's own endpoint on a port of its own",
                "127.0.0.1:38211",
                None,
                Some("127.0.0.1:38211"),
            ),
            (
                "the same endpoint written with no port",
                "127.0.0.1",
                None,
                Some("127.0.0.1"),
            ),
            (
                "a visit that already came through a front end",
                "127.0.0.1:9297",
                Some("127.0.0.1:46327"),
                Some("127.0.0.1:46327"),
            ),
            (
                "a visit forwarded through a chain of them",
                "127.0.0.1:9297",
                Some("localhost:38377, 127.0.0.1:9297"),
                Some("localhost:38377, 127.0.0.1:9297"),
            ),
            (
                "a visit addressed to one of AWS's own hosts",
                "sns.us-east-1.amazonaws.com",
                None,
                None,
            ),
        ];
        for (case, reached, forwarded, expected) in rows {
            let mut visit = ::http::Request::builder()
                .method(::http::Method::GET)
                .uri("/?Action=Unsubscribe&SubscriptionArn=arn:aws:sns:us-west-2:000000000000:t:1")
                .header("host", *reached);
            if let Some(stated) = forwarded {
                visit = visit.header(
                    ::service_common::data_plane_addressing::FORWARDED_HOST_HEADER,
                    *stated,
                );
            }
            let visit = visit.body(()).expect("a well-formed visit");
            let (parts, ()) = visit.into_parts();
            let addressed = addressed_at_the_endpoint_of(&parts, "us-west-2");
            let carried = addressed
                .headers
                .get(::service_common::data_plane_addressing::FORWARDED_HOST_HEADER)
                .and_then(|value| value.to_str().ok());
            assert_eq!(
                carried, *expected,
                "case {case:?}: expected the re-addressed call to state the client dialled \
                 {expected:?}, got {carried:?}"
            );
        }
    }
}
