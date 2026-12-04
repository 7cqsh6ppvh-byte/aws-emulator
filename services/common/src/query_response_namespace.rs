// SPDX-License-Identifier: CC0-1.0

//! WHERE an AWS Query (`awsQuery`, `ec2Query`) response declares the service's XML
//! namespace: on the response element, once, and nowhere else in the document.
//!
//! A Query response is one document in one namespace — the `@xmlNamespace` the service's
//! model declares — and AWS declares it as the default namespace of the response element
//! alone:
//!
//! ```xml
//! <DescribeThingsResponse xmlns="https://example.com/doc/2024-01-01/">
//!   <DescribeThingsResult><Things><member><Name>one</Name></member></Things></DescribeThingsResult>
//! </DescribeThingsResponse>
//! ```
//!
//! The framework builds that answer in two halves: the response element and the `…Result`
//! wrapper are written as the envelope, carrying the declaration, and the output's members
//! are serialized into the body by an XML writer that declares the namespace on the FIRST
//! element it opens itself. For a scalar member that element is a leaf, but for a member
//! whose first element is a STRUCTURE — an element of a list of structures, say — the
//! writer repeats the declaration on it:
//!
//! ```xml
//! <Things><member xmlns="https://example.com/doc/2024-01-01/"><Name>one</Name></member>…
//! ```
//!
//! That repeated declaration is a difference a client sees: a reader that walks a response
//! as a tree of elements and their ATTRIBUTES reports an attribute on that one element that
//! AWS never sends, and no two elements of one list are then described alike. The
//! declaration is redundant for a namespace-aware parser — it declares the namespace the
//! element is already in — so nothing about the document's meaning is changed by removing
//! it, which is what [`with_one_namespace_declaration`] does, and
//! [`QueryOneNamespaceDeclaration`] is the protocol a front door serves to get it: the
//! protocol it already serves, with the response's namespace declared where AWS declares it.
//!
//! This is a fact of the PROTOCOL rather than of any operation or any one service — every
//! response of every Query front door is built the same way — so the rule lives here, in the
//! crate the services share, and a front door takes it by serving
//! [`QueryOneNamespaceDeclaration`] from `Service::override_protocol`.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::serde::{SerializableStruct, ShapeDeserializer};
use aws_smithy_schema::{Schema, ShapeId};
use aws_smithy_schema_server::{ProtocolError, QueryServerProtocol, ServerProtocol};
use aws_smithy_types::body::SdkBody;

/// The attribute that declares a default XML namespace, as a writer spells it before the
/// value: `<element xmlns="…">`.
const DECLARATION_PREFIX: &str = " xmlns=\"";

/// `body` with every declaration of `namespace` after the FIRST one removed, or `None` when
/// the document declares it at most once and so needs nothing.
///
/// The first declaration is the response element's, which is where AWS declares it; each
/// later one is a repetition of that same declaration on an element already in the
/// namespace, which removing cannot change the meaning of. A declaration of ANOTHER
/// namespace is left alone: it declares something this rule says nothing about.
pub fn without_repeated_namespace_declarations(body: &str, namespace: &str) -> Option<String> {
    let declaration = format!("{DECLARATION_PREFIX}{namespace}\"");
    let first = body.find(&declaration)?;
    let kept = first + declaration.len();
    if !body[kept..].contains(&declaration) {
        return None;
    }
    let mut rewritten = String::with_capacity(body.len());
    rewritten.push_str(&body[..kept]);
    for between in body[kept..].split(declaration.as_str()) {
        rewritten.push_str(between);
    }
    Some(rewritten)
}

/// `resp` with the service's XML namespace declared where AWS declares it: on the response
/// element, once.
///
/// Status, headers and every other byte of the body are left exactly as the renderer wrote
/// them, and a response that declares the namespace at most once — every error envelope, and
/// every success whose first serialized element is a leaf — is returned untouched. Idempotent:
/// running it twice over one response is running it once.
pub fn with_one_namespace_declaration(mut resp: RtResponse, namespace: &str) -> RtResponse {
    let rewritten = {
        // A Query response is built in memory by its renderer, so the bytes are readable
        // here; a streamed body carries no Query envelope and is left alone.
        let Some(bytes) = resp.body().bytes() else {
            return resp;
        };
        let Ok(text) = std::str::from_utf8(bytes) else {
            return resp;
        };
        without_repeated_namespace_declarations(text, namespace)
    };
    if let Some(rewritten) = rewritten {
        // Only a renderer that advertised a length needs it corrected; the framework's Query
        // renderer sets `content-type` alone and leaves framing to the transport.
        if resp.headers().get("content-length").is_some() {
            let length = rewritten.len().to_string();
            let _ = resp.headers_mut().try_insert("content-length", length);
        }
        *resp.body_mut() = SdkBody::from(rewritten);
    }
    resp
}

/// A Query protocol whose responses declare the service's XML namespace on the response
/// element alone.
///
/// Wraps the protocol a front door would otherwise serve — the framework's own `awsQuery`
/// ([`QueryOneNamespaceDeclaration::aws_query`]), or one a service has already wrapped for
/// another rule of the same wire ([`QueryOneNamespaceDeclaration::around`]) — so routing,
/// every reading of a request, the response envelope and the error envelope stay that
/// protocol's unchanged and only where the namespace is declared differs.
#[derive(Debug)]
pub struct QueryOneNamespaceDeclaration<P> {
    inner: P,
    namespace: &'static str,
}

impl QueryOneNamespaceDeclaration<QueryServerProtocol> {
    /// The framework's own `awsQuery` protocol, with the namespace declared where AWS
    /// declares it. `xml_namespace` is the `@xmlNamespace` the service's model declares —
    /// the same one the generated entry builds its protocol with, since it is part of the
    /// envelope.
    pub fn aws_query(xml_namespace: &'static str) -> Self {
        Self::around(
            QueryServerProtocol::aws_query().with_namespace(xml_namespace),
            xml_namespace,
        )
    }
}

impl<P> QueryOneNamespaceDeclaration<P> {
    /// `inner`, with the namespace declared where AWS declares it.
    pub fn around(inner: P, xml_namespace: &'static str) -> Self {
        Self {
            inner,
            namespace: xml_namespace,
        }
    }
}

impl<P: ServerProtocol<Request = RtRequest, Response = RtResponse>> ServerProtocol
    for QueryOneNamespaceDeclaration<P>
{
    type Request = RtRequest;
    type Response = RtResponse;

    fn protocol_id(&self) -> &ShapeId {
        self.inner.protocol_id()
    }

    fn routing_key<'a>(&self, request: &'a RtRequest) -> Result<&'a str, ProtocolError> {
        self.inner.routing_key(request)
    }

    fn deserialize_input<'a>(
        &self,
        request: &'a RtRequest,
        input_schema: &Schema,
    ) -> Result<Box<dyn ShapeDeserializer + 'a>, ProtocolError> {
        self.inner.deserialize_input(request, input_schema)
    }

    /// The inner protocol's answer, with the namespace declared on the response element
    /// alone — the one thing this protocol changes.
    fn serialize_output(
        &self,
        output: &dyn SerializableStruct,
        output_schema: &Schema,
        operation_name: &str,
        success_status: u16,
    ) -> Result<RtResponse, ProtocolError> {
        let resp =
            self.inner
                .serialize_output(output, output_schema, operation_name, success_status)?;
        Ok(with_one_namespace_declaration(resp, self.namespace))
    }

    /// The inner protocol's error envelope, read by the same rule: its own root carries the
    /// declaration, so an envelope that repeats it nowhere is answered untouched.
    fn serialize_error(
        &self,
        error: &dyn SerializableStruct,
        error_schema: &Schema,
        error_code: &str,
        http_status: u16,
    ) -> Result<RtResponse, ProtocolError> {
        let resp = self
            .inner
            .serialize_error(error, error_schema, error_code, http_status)?;
        Ok(with_one_namespace_declaration(resp, self.namespace))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A namespace of the form a Query model declares.
    const NAMESPACE: &str = "https://example.com/doc/2024-01-01/";

    /// The declaration is kept where AWS puts it and removed everywhere else, whatever the
    /// document's shape.
    #[test]
    fn the_namespace_is_declared_once() {
        let kept = format!("{DECLARATION_PREFIX}{NAMESPACE}\"");
        for (case, body, expected) in [
            (
                "a response declaring it once",
                format!("<R{kept}><Result><N>one</N></Result></R>"),
                None,
            ),
            (
                "a list element repeating it",
                format!("<R{kept}><L><member{kept}><N>one</N></member><member><N>two</N></member></L></R>"),
                Some(format!(
                    "<R{kept}><L><member><N>one</N></member><member><N>two</N></member></L></R>"
                )),
            ),
            (
                "several elements repeating it",
                format!("<R{kept}><A{kept}><B{kept}/></A></R>"),
                Some(format!("<R{kept}><A><B/></A></R>")),
            ),
            (
                "a document declaring another namespace too",
                format!("<R{kept}><A xmlns=\"urn:other\"><B{kept}/></A></R>"),
                Some(format!("<R{kept}><A xmlns=\"urn:other\"><B/></A></R>")),
            ),
            (
                "a document declaring none of it",
                "<R><Result><N>one</N></Result></R>".to_string(),
                None,
            ),
        ] {
            let rewritten = without_repeated_namespace_declarations(&body, NAMESPACE);
            assert_eq!(
                rewritten, expected,
                "case {case:?}: expected {expected:?}, got {rewritten:?}"
            );
            // Whatever the document, reading the result again changes nothing: the rule is
            // idempotent, so two layers of one service cannot disagree about it.
            let once = rewritten.unwrap_or(body);
            assert_eq!(
                without_repeated_namespace_declarations(&once, NAMESPACE),
                None,
                "case {case:?}: the rule must be idempotent, got a second rewrite of {once:?}"
            );
        }
    }
}
