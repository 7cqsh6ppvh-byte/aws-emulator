// SPDX-License-Identifier: CC0-1.0

//! Which bootstrap-server entries of a SELF-MANAGED Apache Kafka cluster Lambda will take.
//!
//! `SelfManagedEventSource$Endpoints` is "the list of bootstrap servers for your Kafka
//! brokers in the following format: `"KAFKA_BOOTSTRAP_SERVERS":
//! ["abc.xyz.com:xxxx","abc2.xyz.com:xxxx"]`", and each entry is one broker ADDRESS: a host
//! name followed by a port, which is what a poller would connect to.
//!
//! The model's own bounds on such an entry (`Endpoint`: `@length` 1..300 and the
//! `host:port` `@pattern`, from
//! `smithy_query(query="shape", shape="Endpoint")`) admit values no host name could ever
//! have, because the ceiling the string shape carries is wider than the one the DOMAIN NAME
//! SYSTEM puts on a name: a name is at most 253 characters written out and each of its
//! labels at most 63 (RFC 1035 §2.3.4, as 255 octets of wire form and 63 octets per label).
//! An entry whose host part breaks either of those addresses no host that could be resolved,
//! so Lambda refuses the whole `Endpoints` value as malformed instead of storing a cluster
//! nothing could connect to — which no boundary check can do, since both halves of the
//! refusal lie strictly inside what the model admits.
//!
//! The port is left to the model's own expression: the refusal here is about the HOST being
//! a name at all.

use super::*;

/// The sentence a `SelfManagedEventSource` carrying a bootstrap server whose host is no host
/// name is refused with, under the modelled `InvalidParameterValueException` (HTTP 400).
///
/// Fixed text: the refusal is about the `Endpoints` value as a whole and carries no part of
/// the request.
pub const MALFORMED_SELF_MANAGED_ENDPOINTS_MESSAGE: &str =
    "Malformed self managed event source endpoints provided";

/// The longest a domain name can be written out: 253 characters, the 255 octets of its wire
/// form less the length byte of the first label and the root's terminating zero
/// (RFC 1035 §2.3.4).
const MAX_HOST_NAME_CHARACTERS: usize = 253;

/// The longest one label of a domain name can be: 63 characters (RFC 1035 §2.3.4).
const MAX_HOST_LABEL_CHARACTERS: usize = 63;

/// The refusal a `SelfManagedEventSource` earns when any bootstrap server it names has a
/// host part that is no host name, or `None` when every entry addresses a broker Lambda
/// could connect to.
///
/// Judged over every entry under every `EndPointType` the value carries, because each one is
/// an address a poller would open: one malformed entry makes the whole `Endpoints` value the
/// refusal names unusable. A request naming no self-managed cluster at all, or one carrying
/// no endpoints, has no address to judge and is left to the rules that own those cases.
#[must_use]
pub fn self_managed_endpoints_refusal(
    self_managed_event_source: Option<&SelfManagedEventSource>,
) -> Option<&'static str> {
    let endpoints = self_managed_event_source?.endpoints.as_ref()?;
    endpoints
        .values()
        .flatten()
        .any(|endpoint| !addresses_a_host(endpoint))
        .then_some(MALFORMED_SELF_MANAGED_ENDPOINTS_MESSAGE)
}

/// Whether one bootstrap-server entry addresses a host that could be resolved: its host part
/// — everything before the port the entry ends with — is a domain name within the length the
/// name system allows it, as a whole and label by label.
///
/// Which characters a label may hold, and that a port follows at all, are the model's own
/// expression over the member; this is the part of well-formedness that expression cannot
/// state.
fn addresses_a_host(endpoint: &str) -> bool {
    // The port is the text after the LAST colon, so the host is everything before it: an
    // entry with no port at all is not an address the model admits either.
    let Some((host, _port)) = endpoint.rsplit_once(':') else {
        return false;
    };
    host.len() <= MAX_HOST_NAME_CHARACTERS
        && host
            .split('.')
            .all(|label| !label.is_empty() && label.len() <= MAX_HOST_LABEL_CHARACTERS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one `EndPointType` the model declares, read from the model's own value list
    /// rather than written out here (`smithy_query(query="shape", shape="EndPointType")`).
    fn bootstrap_servers_type() -> &'static str {
        crate::ops::types::END_POINT_TYPE_VALUES[0]
    }

    /// A `SelfManagedEventSource` naming `servers` as the cluster's brokers.
    fn self_managed(servers: &[String]) -> SelfManagedEventSource {
        SelfManagedEventSource {
            endpoints: Some(
                [(bootstrap_servers_type().to_string(), servers.to_vec())]
                    .into_iter()
                    .collect(),
            ),
        }
    }

    /// One bootstrap-server entry whose host is `length` characters long, built from labels
    /// the model's own expression admits (letters, dot-separated, none empty).
    fn entry_with_host_of(length: usize) -> String {
        let mut labels: Vec<String> = Vec::new();
        let mut remaining = length;
        while remaining > 0 {
            // One separator joins this label to the ones already built.
            let separator = usize::from(!labels.is_empty());
            let label = (remaining - separator).min(MAX_HOST_LABEL_CHARACTERS);
            labels.push("b".repeat(label));
            remaining -= label + separator;
        }
        format!("{}:9092", labels.join("."))
    }

    /// RULE: a bootstrap server is taken only when its host part is a name the domain name
    /// system admits — at most 253 characters, every label at most 63 — whatever the wider
    /// ceiling the model's string shape carries.
    ///
    /// The rows span what the rule generalises over: the length of the host (each published
    /// bound and one past it, up to the modelled ceiling), how that length is distributed
    /// over labels, and how many servers name the cluster.
    #[test]
    fn a_bootstrap_server_is_taken_only_when_its_host_is_a_name() {
        let label_at_the_bound = "b".repeat(MAX_HOST_LABEL_CHARACTERS);
        let label_past_the_bound = "b".repeat(MAX_HOST_LABEL_CHARACTERS + 1);
        // (case, the servers, whether the value is refused)
        let rows: Vec<(&str, Vec<String>, bool)> = vec![
            ("one short host", vec!["broker-1.example.com:9092".to_string()], false),
            ("a single-label host", vec!["broker:9092".to_string()], false),
            (
                "two short hosts",
                vec!["b1.example.com:9092".to_string(), "b2.example.com:9093".to_string()],
                false,
            ),
            (
                "a label at the 63-character bound",
                vec![format!("{label_at_the_bound}.example.com:9092")],
                false,
            ),
            (
                "a label one past the 63-character bound",
                vec![format!("{label_past_the_bound}.example.com:9092")],
                true,
            ),
            (
                "a host at the 253-character bound",
                vec![entry_with_host_of(MAX_HOST_NAME_CHARACTERS)],
                false,
            ),
            (
                "a host one past the 253-character bound",
                vec![entry_with_host_of(MAX_HOST_NAME_CHARACTERS + 1)],
                true,
            ),
            (
                "a host filling the modelled 300-character ceiling",
                // 300 characters all told: the host plus the `:9092` the entry ends with.
                vec![entry_with_host_of(295)],
                true,
            ),
            (
                "a short host beside one past the name bound",
                vec![
                    "broker-1.example.com:9092".to_string(),
                    entry_with_host_of(MAX_HOST_NAME_CHARACTERS + 1),
                ],
                true,
            ),
            ("an entry with no port at all", vec!["broker-1.example.com".to_string()], true),
        ];
        for (case, servers, refused) in &rows {
            let stated = self_managed_endpoints_refusal(Some(&self_managed(servers)));
            assert_eq!(
                stated.is_some(),
                *refused,
                "case {case:?}: expected refused = {refused}, got {stated:?} for {servers:?}"
            );
            if *refused {
                assert_eq!(
                    stated,
                    Some(MALFORMED_SELF_MANAGED_ENDPOINTS_MESSAGE),
                    "case {case:?}: expected the recorded sentence, got {stated:?}"
                );
            }
        }
    }

    /// A cluster of several brokers is refused when ANY of them is malformed, whichever
    /// position it arrives in, and a request naming no cluster or no endpoints has no
    /// address to judge.
    #[test]
    fn one_malformed_server_refuses_the_whole_value() {
        let long_label = "b".repeat(MAX_HOST_LABEL_CHARACTERS + 1);
        let malformed = format!("{long_label}.example.com:9092");
        let good = "broker-1.example.com:9092".to_string();

        for (case, servers) in [
            ("the malformed server first", vec![malformed.clone(), good.clone()]),
            ("the malformed server last", vec![good.clone(), malformed.clone()]),
        ] {
            let stated = self_managed_endpoints_refusal(Some(&self_managed(&servers)));
            assert_eq!(
                stated,
                Some(MALFORMED_SELF_MANAGED_ENDPOINTS_MESSAGE),
                "case {case:?}: expected the whole value to be refused, got {stated:?}"
            );
        }

        assert_eq!(
            self_managed_endpoints_refusal(None),
            None,
            "a request naming no self-managed cluster has no endpoint to judge"
        );
        assert_eq!(
            self_managed_endpoints_refusal(Some(&SelfManagedEventSource { endpoints: None })),
            None,
            "a cluster carrying no endpoints has no endpoint to judge"
        );
    }
}
