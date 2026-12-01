// SPDX-License-Identifier: CC0-1.0

//! The ingestion endpoint a pipeline PUBLISHES, and the addressing that endpoint is served
//! at.
//!
//! `Pipeline$IngestEndpointUrls` is "The ingestion endpoints for the pipeline, which you can
//! send data to": not a label a caller reads back, but an address a client then POSTS its
//! records to. A client reads that value as a HOST — it prepends the scheme itself, appends
//! the Data Prepper source path its own configuration declares, and signs the POST with the
//! value as the `Host` it addressed — so the published value has to be a BARE HOST naming the
//! pipeline, with no scheme and no path of its own, and the emulator has to answer the
//! pipeline's own source paths at the ROOT of it. A value carrying a path segment is unusable
//! to every such client, however reachable it is for one that merely concatenates.
//!
//! So a pipeline publishes the host [`ingest_endpoint_host`] mints for it —
//! `<pipeline-name>-<id>.<region>.osis.<zone>`, the shape the real service publishes — in the
//! zone THIS emulator may announce a name of its own in
//! (`service_common::data_plane_addressing::announced_zone_of_authority`: the name the request
//! reached it at, and the loopback zone, which a resolver answers with the interface the
//! emulator is bound on, for a request that reached an address). The port the emulator is
//! served on follows the host when it is served on one, so a client that resolves the name
//! dials the endpoint this emulator answers at. A name in a zone AWS serves is never
//! published: it resolves nowhere near this process, or at genuine AWS infrastructure.
//!
//! The list is resolved ONCE, by the create that mints the pipeline, and stored: the member is
//! an address a client keeps, so every later reporter answers the one address rather than
//! re-deriving a different one per request.
//!
//! Two addressings reach the surface served there ([`crate::service::ingest_plane`]), and both
//! answer out of the same records:
//!
//! * HOST-style, which is the one published: the pipeline's own host, carrying the source path
//!   the pipeline's configuration declares at the root of it
//!   (`POST https://<published host>/events`), resolved by [`addresses_endpoint`];
//! * PATH-style on the emulator's own endpoint, the addressing of this tree's shared reading
//!   (`service_common::data_plane_addressing`, "a client on the machine this emulator runs on
//!   … reaches the emulator's own endpoint and carries in the PATH what it cannot carry in the
//!   host"): the pipeline named behind the reserved namespace segment
//!   (`/_aws/osis/<pipeline-name>`), resolved by [`addressed_pipeline`]. It is not published —
//!   the published value is the host above — and it is served so an in-process client that
//!   resolves no name at all still reaches the plane.

use ::service_common::data_plane_addressing::{
    addressed_port, announced_zone_of_authority, dns_label, first_segment, host_only,
    reached_emulator_endpoint, served_endpoint_authority, EMULATOR_PATH_NAMESPACE, LOOPBACK_ZONE,
};

use super::ARN_SERVICE;

/// The segment that names THIS service's ingest plane behind
/// [`EMULATOR_PATH_NAMESPACE`]: the service's own name, so a path under the reserved
/// namespace that names another plane is that plane's and never this one's.
pub const DATA_PLANE_SEGMENT: &str = ARN_SERVICE;

/// How many labels an ingestion endpoint host carries before its zone:
/// `<pipeline-name>-<id>`, the Region, and this service's own name.
const LABELS_BEFORE_ZONE: usize = 3;

/// The ingestion endpoints a pipeline publishes: ONE bare host naming the pipeline (see the
/// module docs), carrying the port this emulator is served on when it is served on one.
///
/// One endpoint per pipeline, which is what the real service publishes for a pipeline with a
/// public (non-VPC) source.
pub fn ingest_endpoint_urls(
    parts: &::http::request::Parts,
    served_base: &str,
    region: &str,
    pipeline_name: &str,
    pipeline_arn: &str,
) -> Vec<String> {
    let authority = emulator_authority(parts, served_base);
    // The zone this emulator may announce a name of its own in, read off the address the
    // request reached it at — never a zone AWS serves.
    let zone = authority
        .as_deref()
        .map_or_else(|| LOOPBACK_ZONE.to_string(), announced_zone_of_authority);
    let host = ingest_endpoint_host(region, pipeline_name, pipeline_arn, &zone);
    // The port the client reaches this emulator at, so the published host is dialable as
    // given; a host alone for an emulator served on no port, which has no port to name.
    vec![match addressed_port(authority.as_deref()) {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }]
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

/// The ingestion endpoint HOST a pipeline publishes, shaped
/// `<pipeline-name>-<id>.<region>.osis.<zone>` — the form the real service publishes, with
/// the zone AWS serves its own endpoints in replaced by `zone`, the zone this emulator may
/// announce a name of its own in.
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

/// Whether `authority` addresses the published endpoint `published`: the same host, whatever
/// port either names.
///
/// The HOST is what identifies the pipeline — it is the pipeline's own name that is in it —
/// and the port is only where this emulator is reached, which a front end re-addressing the
/// request may have changed. So a client that dials the published value as given, and one
/// that reaches this emulator's endpoint on another of its ports carrying the published host,
/// both reach the pipeline that published it.
#[must_use]
pub fn addresses_endpoint(published: &str, authority: &str) -> bool {
    let published = host_only(published).trim_end_matches('.');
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
/// The addressing is the unpublished one the module docs describe: `/_aws/osis/<pipeline-name>`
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

    /// RULE: a pipeline publishes ONE bare host naming the pipeline — no scheme and no path —
    /// in the zone this emulator may announce a name of its own in, carrying the port it is
    /// served on when it is served on one.
    #[test]
    fn a_pipeline_publishes_a_bare_host_that_names_it() {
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
                published: format!("{loopback_host}:9297"),
            },
            Row {
                case: "a client on a loopback name, this emulator served on no port",
                host: "localhost:41657",
                served_base: ::smithy_server_runtime::UNSERVED_URL_BASE,
                published: format!("{loopback_host}:41657"),
            },
            Row {
                case: "a client that resolves AWS's own hosts, this emulator served",
                host: "osis.us-west-2.amazonaws.com",
                served_base: served,
                published: format!("{loopback_host}:39355"),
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
            let urls = ingest_endpoint_urls(&addressed(host), served_base, region, name, &arn);
            assert_eq!(
                urls,
                vec![published.clone()],
                "case {case:?}: expected the one published endpoint {published:?}, got {urls:?}"
            );
            let only = &urls[0];
            assert!(
                !only.contains('/') && !only.contains("://"),
                "case {case:?}: the published endpoint is a bare host, got {only:?}"
            );
            assert!(
                ingest_address_shaped(only),
                "case {case:?}: the published endpoint is shaped like an ingestion endpoint, \
                 got {only:?}"
            );
            assert!(
                !::service_common::data_plane_addressing::addresses_an_aws_endpoint(host_only(
                    only
                )),
                "case {case:?}: a zone AWS serves is never published, got {only:?}"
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
