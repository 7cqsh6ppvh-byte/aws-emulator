// SPDX-License-Identifier: CC0-1.0

//! The MQTT TOPIC a request names in its path, which is HIERARCHICAL: the label spans the
//! whole remaining path rather than one segment of it.
//!
//! # The rule
//!
//! An MQTT topic name is a `/`-separated hierarchy of levels, and the routes of this plane
//! that address a message by its topic carry that whole name as the LAST element of their
//! path — `POST /topics/{topic}` and `GET /retainedMessage/{topic}`
//! (`smithy_query(query="operation", operation="Publish,GetRetainedMessage")`: `topic` is a
//! `@required` `@httpLabel` targeting `Topic`, and it is the last thing in each URI). So a
//! request to one of those routes names its topic in everything after the collection
//! segment, however many levels the name has, and a publication to a multi-level topic is
//! served by the same operation a single-level one is.
//!
//! The level separators may arrive either way: escaped, as an SDK writes a `@httpLabel`
//! that is not greedy in the model, or literal, as every other client writes a topic into
//! a URL. Both name the same topic, so both reach the same operation and the handler is
//! handed the same topic name.
//!
//! # Why a seam in front of the walk
//!
//! The model spells each of those labels `{topic}` rather than `{topic+}`, and the
//! framework's route matcher reads a non-greedy label as exactly one path segment
//! (`vendor/smithy-schema-server/src/rest_xml.rs`), so a path carrying literal separators
//! matches no route at all and names no operation. The one seam that runs ahead of the
//! framework's deserialize -> validate -> handle walk is the operation
//! [`crate::service::EmulatedService::override_operation`] hands back, which is handed the
//! request: the topic is collapsed into the one segment the label stands at there
//! ([`collapsed_topic_label`]), by escaping its separators exactly as a client that escapes
//! them writes them, so routing, the constraint walk, the authorization decision and the
//! handler all read the topic the caller named.
//!
//! Nothing else about the request changes: the method, the query, the headers, the body and
//! every byte of the topic other than its separators are carried over as the client wrote
//! them, and `ctx` still reports the request as it arrived.

use ::aws_smithy_runtime_api::http::Request as RtRequest;

/// The routes of this plane whose last path element is an MQTT topic name: the method, and
/// the path the collection segment ends with.
///
/// Source: `smithy_query(query="operation", operation="Publish,GetRetainedMessage")` —
/// `POST /topics/{topic}` and `GET /retainedMessage/{topic}`, the only two URIs of this
/// service that end in a `topic` label. Every other label of this plane names a thing or a
/// client, neither of which is hierarchical (`ThingName` and `ClientId` admit no `/` at
/// all), and the named-shadow listing's label is bounded by the same pattern.
const TOPIC_LABEL_ROUTES: &[(&str, &str)] =
    &[("POST", "/topics/"), ("GET", "/retainedMessage/")];

/// The escape a level separator travels in when a topic name is written into one path
/// segment, which is what the framework's label reader decodes it back from
/// (`vendor/smithy-schema-server/src/http_binding.rs`).
const ESCAPED_LEVEL_SEPARATOR: &str = "%2F";

/// `req` with the hierarchical topic it names collapsed into the one path segment the
/// `@httpLabel` stands at, or `None` where there is nothing to collapse.
///
/// `None` covers: a request to a route that names no topic, a topic written with no literal
/// level separator (already one segment, whichever way the client escaped it), and a
/// request this emulator cannot rebuild.
#[must_use]
pub fn collapsed_topic_label(req: &RtRequest) -> Option<RtRequest> {
    let collapsed = collapsed_target(req.method(), req.uri())?;
    let Some(mut served) = req.try_clone() else {
        // A body this request cannot replay cannot be carried into a rewritten one. Traced,
        // because it is the one path where this rule is not applied.
        ::tracing::warn!(
            "a hierarchical topic was left as the caller wrote it: the request cannot be \
             rebuilt"
        );
        return None;
    };
    match served.set_uri(collapsed) {
        Ok(()) => Some(served),
        Err(_) => {
            ::tracing::warn!(
                "a hierarchical topic was left as the caller wrote it: the rewritten URI does \
                 not parse"
            );
            None
        }
    }
}

/// The request target `method` and `target` name with the hierarchical MQTT topic collapsed
/// into the one path segment the `@httpLabel` stands at, or `None` where there is nothing to
/// collapse.
///
/// The target alone, so the one reading of a hierarchical topic serves both the request the
/// gate rewrites ([`collapsed_topic_label`]) and the route this plane CLAIMS such a request on
/// ([`super::device_routes`]): a request line is read one way here, and the two cannot drift.
///
/// `None` covers: a request to a route that names no topic, a topic written with no literal
/// level separator (already one segment, whichever way the client escaped it), and a target
/// whose path this reading cannot locate.
#[must_use]
pub fn collapsed_target(method: &str, uri: &str) -> Option<String> {
    let (target, query) = match uri.find('?') {
        Some(at) => uri.split_at(at),
        None => (uri, ""),
    };
    let (origin, path) = origin_and_path(target)?;
    let (_method, prefix) = TOPIC_LABEL_ROUTES
        .iter()
        .find(|(bound, prefix)| *bound == method && path.starts_with(prefix))?;
    let topic = &path[prefix.len()..];
    if !topic.contains('/') {
        return None;
    }
    // Only the separators change: every other byte of the name — including an escape the
    // client wrote itself — is carried over as it arrived, so the label reader decodes the
    // topic the caller named.
    let collapsed = topic.replace('/', ESCAPED_LEVEL_SEPARATOR);
    Some(format!("{origin}{prefix}{collapsed}{query}"))
}

/// `target` split into whatever precedes its path — the scheme and authority of a request
/// line written in absolute form, and nothing at all for the origin form — and the path
/// itself.
///
/// The PATH is read by the one shared reader of a request target
/// (`service_common::request_path`), the same one the authorization gate and this module's
/// sibling read a path with, so this cannot tell a path from them. All it adds is the prefix
/// that reader dropped, which is what a rewritten target has to be rebuilt with.
///
/// `None` where the path that reader reports is not a slice of the target itself — an
/// absolute-form target carrying no path at all, which addresses no route of this plane.
fn origin_and_path(target: &str) -> Option<(&str, &str)> {
    let path = ::service_common::request_path(target);
    let origin = target.strip_suffix(path)?;
    Some((origin, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::aws_smithy_types::body::SdkBody;

    /// A request for `uri`, as the router hands one to an operation.
    fn request(method: &str, uri: &str) -> RtRequest {
        let mut req = RtRequest::new(SdkBody::from("the published payload"));
        req.set_method(method).expect("a method the test states");
        req.set_uri(uri).expect("a target the test states");
        req
    }

    /// RULE: on a route whose last path element is a topic name, every level separator the
    /// caller wrote literally is collapsed into the one segment the label stands at, and
    /// every other request is served exactly as it arrived. The rows span the two routes
    /// that name a topic, the number of levels, a topic already escaped, a mixed form, the
    /// query the request carries, an absolute-form request line, the methods those URIs do
    /// not bind and the routes that name no topic.
    #[test]
    fn a_hierarchical_topic_is_collapsed_into_the_segment_its_label_stands_at() {
        // (case, method, the target, the target served)
        let rows: Vec<(&str, &str, &str, Option<&str>)> = vec![
            (
                "a two-level publish topic",
                "POST",
                "/topics/fleet/telemetry",
                Some("/topics/fleet%2Ftelemetry"),
            ),
            (
                "a four-level publish topic, with the query carried over",
                "POST",
                "/topics/a/b/c/d?qos=1&retain=true",
                Some("/topics/a%2Fb%2Fc%2Fd?qos=1&retain=true"),
            ),
            (
                "a single-level publish topic, which is already one segment",
                "POST",
                "/topics/telemetry?qos=0",
                None,
            ),
            (
                "a publish topic the client escaped itself",
                "POST",
                "/topics/fleet%2Ftelemetry",
                None,
            ),
            (
                "a publish topic escaped in part",
                "POST",
                "/topics/fleet%2Ftelemetry/device-1",
                Some("/topics/fleet%2Ftelemetry%2Fdevice-1"),
            ),
            (
                "a two-level retained-message topic",
                "GET",
                "/retainedMessage/fleet/status",
                Some("/retainedMessage/fleet%2Fstatus"),
            ),
            (
                "an absolute-form request line keeps its origin",
                "POST",
                "https://data.iot.example/topics/fleet/telemetry?qos=0",
                Some("https://data.iot.example/topics/fleet%2Ftelemetry?qos=0"),
            ),
            (
                "a method the publish URI does not bind",
                "PUT",
                "/topics/fleet/telemetry",
                None,
            ),
            (
                "a method the retained-message URI does not bind",
                "DELETE",
                "/retainedMessage/fleet/status",
                None,
            ),
            (
                "the retained-message listing, which names no topic",
                "GET",
                "/retainedMessage?maxResults=10",
                None,
            ),
            (
                "a shadow route, whose label is no topic",
                "POST",
                "/things/thing-1/shadow",
                None,
            ),
            ("an empty topic", "POST", "/topics/", None),
            (
                "an absolute-form request line carrying no path at all",
                "POST",
                "https://data.iot.example",
                None,
            ),
        ];

        for (case, method, uri, expected) in rows {
            let served = collapsed_topic_label(&request(method, uri));
            let served = served.map(|req| req.uri().to_string());
            assert_eq!(
                served.as_deref(),
                expected,
                "case {case:?}: expected the request served to be {expected:?}, got {served:?}"
            );
        }
    }

    /// The body a publication carries is what the broker takes, so it must survive the
    /// rewrite byte for byte.
    #[test]
    fn the_published_payload_is_carried_into_the_rewritten_request() {
        let served = collapsed_topic_label(&request("POST", "/topics/fleet/telemetry"))
            .expect("a hierarchical topic is collapsed");
        let body = served.body().bytes().map(<[u8]>::to_vec);
        assert_eq!(
            body.as_deref(),
            Some(b"the published payload".as_slice()),
            "expected the published payload carried over, got {body:?}"
        );
    }
}
