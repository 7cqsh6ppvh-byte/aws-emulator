// SPDX-License-Identifier: CC0-1.0

//! The WIRING of the second wire form onto this service's definition: that the definition
//! `EmulatedService` hands the router is the one that serves that form.
//!
//! WHICH form a request is served in, and in which codec and envelope, is stated once in
//! [`super::rpc_wire_form`] and is not restated here. What is pinned here is the wiring itself —
//! that `EmulatedService::new` really wraps the generated entry in that definition — because
//! nothing about any handler says so: every operation of this service was once answered by the
//! framework's unroutable-request renderer (HTTP 501 `NotImplemented`, "operation POST / is not
//! implemented in this emulator") for exactly that reason, with all 76 handlers implemented and
//! none of them reachable by a client. A refactor can drop a definition wrapper without
//! touching an operation, so the wrapper being THERE is its own assertion.

#[cfg(test)]
mod tests {
    use smithy_server_runtime::Service as _;
    use std::sync::Arc;

    /// The media type the awsJson RPC form announces, which is the envelope a response to a
    /// request naming that form is rendered in.
    const RPC_MEDIA_TYPE: &str = "application/x-amz-json-1.1";

    /// The media type the form this model binds announces.
    const MODELED_MEDIA_TYPE: &str = "application/json";

    /// One request on `path`, carrying `headers`.
    fn request(
        path: &str,
        headers: &[(&str, &str)],
    ) -> aws_smithy_runtime_api::http::Request<aws_smithy_types::body::SdkBody> {
        let mut req =
            aws_smithy_runtime_api::http::Request::new(aws_smithy_types::body::SdkBody::empty());
        req.set_uri(path.to_string()).expect("a valid uri");
        for (name, value) in headers {
            req.headers_mut()
                .append((*name).to_string(), (*value).to_string());
        }
        req
    }

    /// The media type `definition` answers an unroutable request under — the one observable
    /// difference between the two forms' envelopes that needs no operation to be resolved.
    fn answered_under(
        service: &crate::EmulatedService<::engine::InMemoryEngine>,
        path: &str,
        headers: &[(&str, &str)],
    ) -> String {
        let response = service
            .definition()
            .routing_error_response(&request(path, headers));
        response
            .headers()
            .get("content-type")
            .unwrap_or_default()
            .to_string()
    }

    /// The definition the router is handed serves a request that names the awsJson RPC form in
    /// that form, and every other request in the one the model binds.
    #[test]
    fn the_definition_the_router_is_handed_serves_both_wire_forms() {
        let service = crate::EmulatedService::new(Arc::new(::engine::InMemoryEngine::new()));
        for (case, path, headers, expected) in [
            (
                "a request naming the RPC form by its target header",
                "/",
                &[("x-amz-target", "AmazonAthena.ListWorkGroups")][..],
                RPC_MEDIA_TYPE,
            ),
            (
                "a request naming the RPC form by its media type",
                "/",
                &[("content-type", "application/x-amz-json-1.1")][..],
                RPC_MEDIA_TYPE,
            ),
            (
                "a request on a route the model binds",
                "/no-such-route",
                &[][..],
                MODELED_MEDIA_TYPE,
            ),
        ] {
            let actual = answered_under(&service, path, headers);
            assert!(
                actual.starts_with(expected),
                "case {case:?}: expected the answer under {expected}, got {actual:?}"
            );
        }
    }
}
