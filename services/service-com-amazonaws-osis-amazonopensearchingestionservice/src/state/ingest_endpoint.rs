// SPDX-License-Identifier: CC0-1.0

//! The ingestion endpoint a pipeline PUBLISHES, and the addressings that endpoint is served
//! at.
//!
//! `Pipeline$IngestEndpointUrls` is "The ingestion endpoints for the pipeline, which you can
//! send data to": not a label a caller reads back, but an address a client then POSTS its
//! records to, with the path its own Data Prepper `http` source declares appended. A published
//! address is only worth anything if the client can REACH it, so the value has to name a host
//! and port THIS EMULATOR ANSWERS ON: a client of this emulator resolves no name but the
//! endpoint it is already talking to, and a name in any other zone resolves nowhere near this
//! process — or, in a zone AWS serves, at genuine AWS infrastructure.
//!
//! So a pipeline publishes the EMULATOR's own endpoint — the one the request that created it
//! reached, else the port this process is served on
//! (`service_common::data_plane_addressing::reached_emulator_endpoint` /
//! `served_endpoint_authority`) — with the pipeline named behind the reserved segment this
//! tree addresses a data plane under (`https://<emulator endpoint>/_aws/osis/<pipeline-name>`,
//! [`published_endpoint`]). Appending the source path the pipeline's configuration declares
//! then addresses that source (`/_aws/osis/<pipeline-name>/events`), which is exactly what a
//! client that reads the member and sends data there composes.
//!
//! The list is resolved ONCE, by the create that mints the pipeline, and stored: the member is
//! an address a client keeps, so every later reporter answers the one address rather than
//! re-deriving a different one per request.
//!
//! Two addressings reach the surface served there ([`crate::service::ingest_plane`]), and both
//! answer out of the same records:
//!
//! * PATH-style, which is the one PUBLISHED: the addressing of this tree's shared reading
//!   (`service_common::data_plane_addressing`, "a client on the machine this emulator runs on
//!   … reaches the emulator's own endpoint and carries in the PATH what it cannot carry in the
//!   host"), resolved by [`addressed_pipeline`];
//! * HOST-style: the pipeline-named host the real service publishes an ingestion endpoint at,
//!   [`ingest_endpoint_host`], carrying the pipeline's source paths at the ROOT of it, resolved
//!   by [`addresses_endpoint`]. Nothing in this emulator makes a NAME resolve, so that host is
//!   not what a client is handed; it is served for a client that resolves it here by other
//!   means (a hosts-file entry, a proxy), and it is published only where there is no own
//!   address to publish at all — a request that addressed one of AWS's own hosts on an emulator
//!   served on no port — since it is then the one address naming the pipeline this emulator
//!   answers.

use ::service_common::data_plane_addressing::{
    announced_zone_of_authority, dns_label, first_segment, host_only, reached_emulator_endpoint,
    served_endpoint_authority, EMULATOR_PATH_NAMESPACE, LOOPBACK_ZONE,
};

use super::ARN_SERVICE;

/// The segment that names THIS service's ingest plane behind
/// [`EMULATOR_PATH_NAMESPACE`]: the service's own name, so a path under the reserved
/// namespace that names another plane is that plane's and never this one's.
pub const DATA_PLANE_SEGMENT: &str = ARN_SERVICE;

/// How many labels an ingestion endpoint host carries before its zone:
/// `<pipeline-name>-<id>`, the Region, and this service's own name.
const LABELS_BEFORE_ZONE: usize = 3;

/// The scheme a published ingestion endpoint carries. This emulator serves its whole
/// surface over TLS, and the records a client sends to an ingestion endpoint go over TLS.
const PUBLISHED_SCHEME: &str = "https";

/// One pipeline's ingestion endpoint: the address it PUBLISHES, and the pipeline-named host
/// this emulator also answers that endpoint at (see the module docs).
#[derive(Debug, Clone)]
pub struct IngestEndpoint {
    /// `Pipeline$IngestEndpointUrls`: ONE address a client sends data to, which is what the
    /// real service publishes for a pipeline with a public (non-VPC) source.
    pub published: Vec<String>,
    /// The host the same endpoint is served at host-style, which is not published unless it
    /// is the only address naming the pipeline this emulator can give.
    pub host: String,
}

/// The ingestion endpoint of the pipeline a create has just minted: the address this
/// emulator answers it on for the client that made that request, resolved once and stored.
pub fn ingest_endpoint(
    parts: &::http::request::Parts,
    served_base: &str,
    region: &str,
    pipeline_name: &str,
    pipeline_arn: &str,
) -> IngestEndpoint {
    let authority = emulator_authority(parts, served_base);
    // The zone this emulator may announce a name of its own in, read off the address the
    // request reached it at — never a zone AWS serves.
    let zone = authority
        .as_deref()
        .map_or_else(|| LOOPBACK_ZONE.to_string(), announced_zone_of_authority);
    let host = ingest_endpoint_host(region, pipeline_name, pipeline_arn, &zone);
    // The emulator's own endpoint with the pipeline named in the path, which is an address
    // the client that made this request reaches; the pipeline's own host for a caller there
    // is no own address to give at all, which is the one address naming the pipeline left.
    let published = authority.as_deref().map_or_else(
        || host.clone(),
        |authority| published_endpoint(authority, pipeline_name),
    );
    IngestEndpoint {
        published: vec![published],
        host,
    }
}

/// `https://<authority>/_aws/osis/<pipeline name>` — one pipeline's ingest base on an
/// address this emulator answers on, in the path-style addressing [`addressed_pipeline`]
/// resolves, so appending the source path the pipeline's configuration declares addresses
/// that source.
///
/// The pipeline's own NAME is the segment, so the plane resolves the very pipeline whose
/// record published the value: `PipelineName` is `^[a-z][a-z0-9\-]+$` (smithy_query: shape
/// PipelineName), which carries no authority or path delimiter, so a name cannot make the
/// published address name an authority or a path the caller chose.
pub fn published_endpoint(authority: &str, pipeline_name: &str) -> String {
    format!(
        "{PUBLISHED_SCHEME}://{authority}/{EMULATOR_PATH_NAMESPACE}/{DATA_PLANE_SEGMENT}/\
         {pipeline_name}"
    )
}

/// The address this emulator answers on for the client that made this request: the
/// emulator's own endpoint the request reached, else the port this process is served on, and
/// `None` for a request that addressed one of AWS's own hosts on an emulator served on no
/// port at all — which has no own address to publish.
pub fn emulator_authority(parts: &::http::request::Parts, served_base: &str) -> Option<String> {
    reached_emulator_endpoint(
        &parts.uri.to_string(),
        parts
            .headers
            .get(::http::header::HOST)
            .and_then(|value| value.to_str().ok()),
    )
    .or_else(|| served_endpoint_authority(served_base))
}

/// The ingestion endpoint HOST this emulator ALSO answers a pipeline's endpoint at, shaped
/// `<pipeline-name>-<id>.<region>.osis.<zone>` — the form the real service publishes an
/// ingestion endpoint at, with the zone AWS serves its own endpoints in replaced by `zone`,
/// the zone this emulator may announce a name of its own in.
///
/// It is served rather than published (see the module docs): a NAME resolves to this process
/// only where something outside this emulator makes it, so the value a client is HANDED is
/// the address this emulator answers on ([`published_endpoint`]), and this host stands in
/// `IngestEndpointUrls` only for a caller there is no own address to give.
///
/// The fixed text is this service's own name and the separating dots; the variable parts are
/// the pipeline's name, the id minted for it, the Region the pipeline lives in and that zone.
///
/// The pipeline's name is written as ONE DNS label
/// (`service_common::data_plane_addressing::dns_label`), so a name carrying a host or path
/// delimiter cannot make the published value name an authority the caller chose. The id
/// segment is content-derived (a digest of the pipeline's own ARN, so it is stable across
/// reads, differs between two pipelines, and never leaks a clock or a request id) and uses
/// the same alphabet AWS's does.
pub fn ingest_endpoint_host(
    region: &str,
    pipeline_name: &str,
    pipeline_arn: &str,
    zone: &str,
) -> String {
    format!(
        "{}-{}.{region}.{ARN_SERVICE}.{zone}",
        dns_label(pipeline_name),
        endpoint_id(pipeline_arn)
    )
}

/// The generated id label of a pipeline's ingestion endpoint host: a digest of the
/// pipeline's own ARN, in the alphabet AWS's own id is written in.
fn endpoint_id(pipeline_arn: &str) -> String {
    let digest = <::sha2::Sha256 as ::sha2::Digest>::digest(pipeline_arn.as_bytes());
    ::hex::encode(&digest[..5])
}

/// Whether `authority` addresses the endpoint host `served`: the same host, whatever port
/// either names.
///
/// The HOST is what identifies the pipeline — it is the pipeline's own name that is in it —
/// and the port is only where this emulator is reached, which a front end re-addressing the
/// request may have changed. So a client that dials the host as the pipeline's record holds
/// it, and one that reaches this emulator's endpoint on another of its ports carrying that
/// host, both reach the pipeline it belongs to.
#[must_use]
pub fn addresses_endpoint(served: &str, authority: &str) -> bool {
    let published = host_only(served).trim_end_matches('.');
    let addressed = host_only(authority).trim_end_matches('.');
    !published.is_empty() && published.eq_ignore_ascii_case(addressed)
}

/// Whether `authority` is SHAPED like an ingestion endpoint of this service: a host whose
/// third label is this service's own name, followed by a zone — the shape
/// [`ingest_endpoint_host`] mints.
///
/// The reading for an address that names NO pipeline this service holds: a request to such a
/// host reached an ingestion endpoint of this service's, and the honest answer is that
/// nothing is served at that one ([`crate::service::ingest_plane::serve_unclaimed`]), rather
/// than that the path named an operation this service does not implement.
#[must_use]
pub fn ingest_address_shaped(authority: &str) -> bool {
    let host = host_only(authority).trim_end_matches('.');
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() > LABELS_BEFORE_ZONE
        && labels
            .get(LABELS_BEFORE_ZONE - 1)
            .is_some_and(|label| label.eq_ignore_ascii_case(ARN_SERVICE))
}

/// The pipeline a PATH-style ingest address NAMES and the path WITHIN that pipeline's
/// endpoint — the path the pipeline's own Data Prepper source is read against — or `None`
/// when the path does not address this plane at all.
///
/// The addressing is the published one the module docs describe: `/_aws/osis/<pipeline-name>`
/// and then the source's own path, so `/_aws/osis/my-pipeline/ingest` addresses `/ingest` of
/// `my-pipeline`.
pub fn addressed_pipeline(path: &str) -> Option<(&str, &str)> {
    let (namespace, rest) = first_segment(path)?;
    if namespace != EMULATOR_PATH_NAMESPACE {
        return None;
    }
    let (plane, rest) = first_segment(rest)?;
    if plane != DATA_PLANE_SEGMENT {
        return None;
    }
    let (pipeline_name, source_path) = first_segment(rest)?;
    (!pipeline_name.is_empty()).then_some((pipeline_name, source_path))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The request parts of a call that addressed `host`.
    fn addressed(host: &str) -> ::http::request::Parts {
        ::http::Request::builder()
            .uri("/2022-01-01/osis/createPipeline")
            .header(::http::header::HOST, host)
            .body(())
            .expect("a well-formed request")
            .into_parts()
            .0
    }

    /// RULE: a pipeline publishes ONE address on the emulator's own endpoint — the one the
    /// request reached, else the port this process is served on — naming the pipeline behind
    /// the reserved data-plane path, and the pipeline's own host only where there is no such
    /// address to give at all.
    #[test]
    fn a_pipeline_publishes_an_address_this_emulator_answers_on() {
        /// One case: who called, where this emulator is served, and the endpoint published.
        struct Row {
            case: &'static str,
            host: &'static str,
            served_base: &'static str,
            published: String,
        }
        let name = "orders-pipeline";
        let region = "us-west-2";
        let arn = super::super::pipeline_arn(region, name);
        let served = "https://127.0.0.1:39355";
        let loopback_host = ingest_endpoint_host(region, name, &arn, LOOPBACK_ZONE);
        let rows: Vec<Row> = vec![
            Row {
                case: "a client on the emulator's own loopback endpoint",
                host: "127.0.0.1:9297",
                served_base: served,
                published: published_endpoint("127.0.0.1:9297", name),
            },
            Row {
                case: "a client on a loopback name, this emulator served on no port",
                host: "localhost:41657",
                served_base: ::smithy_server_runtime::UNSERVED_URL_BASE,
                published: published_endpoint("localhost:41657", name),
            },
            Row {
                case: "a client that resolves AWS's own hosts, this emulator served",
                host: "osis.us-west-2.amazonaws.com",
                served_base: served,
                published: published_endpoint("127.0.0.1:39355", name),
            },
            Row {
                case: "a client that resolves AWS's own hosts, served on no port at all",
                host: "osis.us-west-2.amazonaws.com",
                served_base: ::smithy_server_runtime::UNSERVED_URL_BASE,
                published: loopback_host.clone(),
            },
        ];
        for Row {
            case,
            host,
            served_base,
            published,
        } in &rows
        {
            let endpoint = ingest_endpoint(&addressed(host), served_base, region, name, &arn);
            assert_eq!(
                endpoint.published,
                vec![published.clone()],
                "case {case:?}: expected the one published endpoint {published:?}, got {:?}",
                endpoint.published
            );
            let only = &endpoint.published[0];
            // The published value names the pipeline — in the path on the emulator's own
            // endpoint, and in the host where that is all there is — so a client that reads
            // it back addresses this pipeline and no other.
            assert!(
                only.contains(name),
                "case {case:?}: the published endpoint names the pipeline, got {only:?}"
            );
            assert!(
                !::service_common::data_plane_addressing::addresses_an_aws_endpoint(
                    ::service_common::data_plane_addressing::url_authority(only)
                ),
                "case {case:?}: a zone AWS serves is never published, got {only:?}"
            );
            // The host-style address of the same endpoint is the pipeline's own host, which
            // the plane resolves whatever this emulator published.
            assert_eq!(
                endpoint.host, loopback_host,
                "case {case:?}: expected the pipeline's own host {loopback_host:?}, got {:?}",
                endpoint.host
            );
            assert!(
                ingest_address_shaped(&endpoint.host),
                "case {case:?}: that host is shaped like an ingestion endpoint, got {:?}",
                endpoint.host
            );
        }
    }

    /// RULE: the host a published endpoint names identifies the pipeline whatever port either
    /// side names, and a host that is not that one addresses it not at all.
    #[test]
    fn a_published_host_is_addressed_whatever_port_it_carries() {
        let region = "eu-west-2";
        let arn = super::super::pipeline_arn(region, "orders");
        let published = format!(
            "{}:9297",
            ingest_endpoint_host(region, "orders", &arn, LOOPBACK_ZONE)
        );
        let other = ingest_endpoint_host(region, "payments", &arn, LOOPBACK_ZONE);
        let rows: Vec<(&str, String, bool)> = vec![
            ("the published value itself", published.clone(), true),
            (
                "the same host on another port",
                format!("{}:41657", host_only(&published)),
                true,
            ),
            ("the same host with no port", host_only(&published).to_string(), true),
            (
                "the same host in another case",
                host_only(&published).to_ascii_uppercase(),
                true,
            ),
            (
                "the same host with the root dot written",
                format!("{}.:9297", host_only(&published)),
                true,
            ),
            ("another pipeline's host", other, false),
            ("the emulator's own endpoint", "127.0.0.1:9297".to_string(), false),
            ("no host at all", String::new(), false),
        ];
        for (case, authority, expected) in &rows {
            let addresses = addresses_endpoint(&published, authority);
            assert_eq!(
                addresses, *expected,
                "case {case:?}: expected {expected:?} for {authority:?}, got {addresses:?}"
            );
        }
    }

    /// RULE: a host is shaped like an ingestion endpoint of this service when its third label
    /// is this service's name and a zone follows it.
    #[test]
    fn an_ingestion_endpoint_shape_is_read_off_the_host() {
        let rows: &[(&str, &str, bool)] = &[
            (
                "a pipeline's published host",
                "orders-1a2b3c4d5e.us-west-2.osis.localhost:9297",
                true,
            ),
            (
                "the host AWS publishes",
                "orders-1a2b3c4d5e.us-west-2.osis.amazonaws.com",
                true,
            ),
            (
                "a multi-label zone of this emulator's own",
                "orders-1a2b3c4d5e.us-west-2.osis.emulator.internal",
                true,
            ),
            ("the service's own endpoint host", "osis.us-west-2.amazonaws.com", false),
            ("the emulator's own address", "127.0.0.1:9297", false),
            ("another service's resource host", "orders-1a2b.us-west-2.es.localhost", false),
            ("a host with no zone after the service label", "orders-1a2b.us-west-2.osis", false),
            ("no host at all", "", false),
        ];
        for (case, authority, expected) in rows {
            let shaped = ingest_address_shaped(authority);
            assert_eq!(
                shaped, *expected,
                "case {case:?}: expected {expected:?} for {authority:?}, got {shaped:?}"
            );
        }
    }

    /// RULE: a path-style ingest address resolves to the pipeline it names and the source
    /// path within its endpoint; anything else addresses this plane not at all.
    #[test]
    fn a_path_style_address_resolves_the_pipeline_and_the_source_path() {
        /// One case: the path addressed, and the pipeline and source path it resolves to.
        struct Row {
            case: &'static str,
            path: &'static str,
            resolved: Option<(&'static str, &'static str)>,
        }
        let rows: &[Row] = &[
            Row {
                case: "the published base itself",
                path: "/_aws/osis/orders",
                resolved: Some(("orders", "/")),
            },
            Row {
                case: "the configured source path below it",
                path: "/_aws/osis/orders/ingest",
                resolved: Some(("orders", "/ingest")),
            },
            Row {
                case: "a deeper source path",
                path: "/_aws/osis/orders/log/ingest",
                resolved: Some(("orders", "/log/ingest")),
            },
            Row {
                case: "another plane under the same namespace",
                path: "/_aws/aoss/orders/ingest",
                resolved: None,
            },
            Row {
                case: "a control-plane path",
                path: "/2022-01-01/osis/getPipeline/orders",
                resolved: None,
            },
            Row {
                case: "the namespace with no pipeline named",
                path: "/_aws/osis",
                resolved: None,
            },
            Row {
                case: "a path that is not absolute",
                path: "orders/ingest",
                resolved: None,
            },
        ];
        for Row {
            case,
            path,
            resolved: expected,
        } in rows
        {
            let resolved = addressed_pipeline(path);
            assert_eq!(
                resolved, *expected,
                "case {case:?}: expected {expected:?}, got {resolved:?}"
            );
        }
    }
}
