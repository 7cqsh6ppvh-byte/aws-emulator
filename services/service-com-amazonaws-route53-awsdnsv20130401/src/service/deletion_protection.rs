// SPDX-License-Identifier: CC0-1.0

//! The deletion-protection posture a SINGLE-ZONE read reports beside the zone it read.
//!
//! `GetHostedZone` answers a `<GetHostedZoneResponse>` document that carries, beside the
//! `HostedZone` element and the delegation set, whether DELETION PROTECTION is turned on
//! for the zone — so a client that is about to tear a zone down learns from the read
//! whether the teardown would be refused. That element is a property of the single-zone
//! read's document rather than a member of any shape this model declares
//! (`smithy_query(query="operation",operation="GetHostedZone")` lists `HostedZone`,
//! `DelegationSet` and `VPCs`), so the protocol serializer — which renders an output from
//! its shape's members — cannot put it there. It is added to the finished document
//! instead, exactly as the `RequestId` of an error envelope is (see [`super::envelope`],
//! whose module docs carry that rule); the two are the same seam, applied to the one
//! document each belongs to.
//!
//! The VALUE is the stored zone's own
//! ([`crate::state::StoredZone::deletion_protection_enabled`]), read back through the
//! same store the rest of the response was projected from, so the read reports the
//! zone's posture rather than a constant. The request this answers is recognised by the
//! modelled `@http` route of `GetHostedZone` — never by looking at the response text —
//! and the zone is the one that route's own label names.

use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};

use super::envelope::with_body;

/// The element the posture is reported in, and the document root it is reported inside.
const DELETION_PROTECTION_ELEMENT: &str = "HostedZoneDeletionProtectionEnabled";

/// The close of the single-zone read's document root, which the element is added before —
/// so it is the last child of the response, after every member the serializer rendered.
const RESPONSE_CLOSE: &str = "</GetHostedZoneResponse>";

/// The `@httpLabel` of `GetHostedZone`'s modelled URI, whose segment names the zone read.
const ZONE_ID_LABEL: &str = "{Id}";

/// The bare id of the zone `req` reads, or `None` when `req` is not a single-zone read.
///
/// The route and the position of the id in it are the MODEL's
/// (`GET /2013-04-01/hostedzone/{Id}`), matched the way a service matches a modelled route
/// ([`service_common::addresses_modeled_http_route`]), and the segment is decoded as the
/// codec that reads the request decodes a path label. The caller may address the zone by
/// the bare id or by the `/hostedzone/`-prefixed `Id` a `HostedZone` handed it back, so the
/// value is normalised the way the handler normalises it.
fn zone_read_by(req: &RtRequest) -> Option<String> {
    let schema = crate::ops::types::GET_HOSTED_ZONE_INPUT_SCHEMA;
    if !service_common::addresses_modeled_http_route(req, schema) {
        return None;
    }
    let pattern = schema.http()?.uri();
    let position = pattern
        .split('?')
        .next()
        .unwrap_or(pattern)
        .trim_matches('/')
        .split('/')
        .position(|segment| segment == ZONE_ID_LABEL)?;
    let segment = service_common::nth_path_segment(service_common::uri_path(req.uri()), position)?;
    let decoded = service_common::percent_decode_path_label(segment);
    Some(crate::state::normalize_zone_id(&decoded).to_string())
}

/// The body `resp` should carry so a single-zone read reports the zone's deletion-protection
/// posture, or `None` when it is not such a read, when the read did not succeed, when the
/// document already carries the element, or when the store no longer holds the zone.
fn insertion<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    req: &RtRequest,
    resp: &RtResponse,
) -> Option<String> {
    // Only a SUCCESSFUL read reports a zone at all: a refusal's document is the error
    // envelope, which carries no zone to report a posture for.
    if resp.status().as_u16() != 200 {
        return None;
    }
    let id = zone_read_by(req)?;
    let body = std::str::from_utf8(resp.body().bytes()?).ok()?;
    if body.contains(&format!("<{DELETION_PROTECTION_ELEMENT}>")) {
        return None;
    }
    let close_at = body.rfind(RESPONSE_CLOSE)?;
    let state = crate::state::service_state(&**engine)?;
    let enabled = {
        let store = state.lock();
        store.zones.get(&id)?.deletion_protection_enabled
    };
    let mut rewritten = String::with_capacity(body.len() + 64);
    rewritten.push_str(&body[..close_at]);
    rewritten.push_str(&format!(
        "<{DELETION_PROTECTION_ELEMENT}>{enabled}</{DELETION_PROTECTION_ELEMENT}>"
    ));
    rewritten.push_str(&body[close_at..]);
    Some(rewritten)
}

/// `resp` with the single-zone read's document reporting the zone's deletion-protection
/// posture.
///
/// Every other response this service answers is handed back byte for byte, so this is
/// applied to EVERY response without having to know which one is the single-zone read.
pub fn reported<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
    req: &RtRequest,
    resp: RtResponse,
) -> RtResponse {
    match insertion(engine, req, &resp) {
        Some(body) => with_body(resp, body),
        None => resp,
    }
}
