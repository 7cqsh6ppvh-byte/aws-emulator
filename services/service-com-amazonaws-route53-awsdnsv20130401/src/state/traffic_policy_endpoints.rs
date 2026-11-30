// SPDX-License-Identifier: CC0-1.0

//! The record data the record sets a TRAFFIC POLICY INSTANCE materialises answer with: the
//! endpoints the policy document's own graph routes a query to.
//!
//! `CreateTrafficPolicyInstance`'s own documentation: "Creates resource record sets in a
//! specified hosted zone based on the settings in a specified traffic policy version", and
//! `TrafficPolicy$Document` is "the definition of a traffic policy in JSON format", whose
//! format the model points at (the Traffic Policy Document Format reference). The document
//! declares the `Endpoints` the policy can route to, the `Rules` that route between them, and
//! ONE entry point — `StartEndpoint`, naming an endpoint, or `StartRule`, naming a rule — the
//! same structure the create path validates a submitted document against
//! ([`crate::state::traffic_policy_record_type`]).
//!
//! So the record data of the record sets an instance generates is not a value this emulator
//! chooses: it is READ OFF that document, by walking the graph from its entry point to the
//! endpoints it routes to and taking each endpoint's own value — an address for an endpoint
//! that names one, and the resource's domain name for an endpoint that names an Amazon Web
//! Services resource, which is what `RecordDataEntry` documents an alias to such a resource as
//! answering with ("an IP address or a domain name for the … resource"). The walk happens
//! where the record sets are WRITTEN (the instance create and update), so every reader of the
//! zone — `ListResourceRecordSets`, `TestDNSAnswer` and the zone's own name servers — sees one
//! record set with one set of values.

use ::serde_json::{Map, Value};

use crate::ops::types::{ResourceRecord, ResourceRecordSet};

/// The document member naming the endpoint a document's graph STARTS at.
const START_ENDPOINT: &str = "StartEndpoint";

/// The document member naming the rule a document's graph STARTS at.
const START_RULE: &str = "StartRule";

/// The document member holding the endpoints a policy can route to, keyed by endpoint name.
const ENDPOINTS: &str = "Endpoints";

/// The document member holding the rules that route between those endpoints, keyed by rule
/// name.
const RULES: &str = "Rules";

/// The member of one endpoint holding what a query routed to it is answered with.
const ENDPOINT_VALUE: &str = "Value";

/// How one target of a rule names the ENDPOINT it routes to.
const ENDPOINT_REFERENCE: &str = "EndpointReference";

/// How one target of a rule names ANOTHER RULE it routes to, which is what makes a document's
/// rules a graph rather than a flat list.
const RULE_REFERENCE: &str = "RuleReference";

/// The member of a rule naming which kind of routing it does.
const RULE_TYPE: &str = "RuleType";

/// The one `RuleType` that routes one query to SEVERAL of its targets at once.
///
/// `MultiValueAnswer`'s own documentation: "Route 53 responds to DNS queries with up to eight
/// healthy records" — several values in one answer. Every other kind of routing chooses ONE of
/// the targets it lists, so the record set a rule of that kind generates answers with one
/// target's value.
const RULE_TYPE_MULTIVALUE: &str = "multivalue";

/// The most values the record set generated for one instance carries.
///
/// The same bound a multivalue answer is served under
/// ([`crate::ops::test_dns_answer::MAX_MULTIVALUE_ANSWERS`]), which is the only routing that
/// answers from more than one target at all.
const MAX_ANSWER_VALUES: usize = crate::ops::test_dns_answer::MAX_MULTIVALUE_ANSWERS;

/// How many rules one walk passes through.
///
/// A rule may route to another rule, so the walk follows a CHAIN of them; the chain is bounded
/// and a rule the walk has already been through is not entered again, so no document — however
/// its rules reference each other — can make one create spin.
const MAX_RULE_HOPS: usize = 32;

/// How deep inside ONE rule a target is looked for.
///
/// A rule holds its targets in members of its own (a failover rule's primary and secondary, a
/// weighted rule's items, a geolocation rule's locations), each naming an endpoint or another
/// rule, so the targets are read off the rule's own JSON rather than off a list of member
/// names this emulator would have to keep in step with the format. The depth is bounded so the
/// reading of one rule is bounded whatever the document nests inside it.
const MAX_TARGET_DEPTH: usize = 8;

/// How many targets of ONE rule are read.
///
/// A rule's target list is wholly caller-chosen (a weighted rule may list many), so the walk
/// over one rule is bounded rather than left to grow with the document.
const MAX_TARGETS_PER_RULE: usize = 64;

/// One target a rule routes to: an endpoint of the document, or another of its rules.
#[derive(Debug, Clone, Copy)]
enum Target<'a> {
    /// An `EndpointReference`: the name of one of the document's `Endpoints`.
    Endpoint(&'a str),
    /// A `RuleReference`: the name of another of the document's `Rules`.
    Rule(&'a str),
}

/// The record data a traffic policy instance built on `document` answers with.
///
/// Empty for a document that holds no usable graph — one that is not the JSON object the
/// format defines, or whose entry point names an endpoint or rule it does not declare. Such a
/// document is refused where it is submitted
/// ([`crate::state::traffic_policy_record_type`]), so this is the total reading of a
/// document rather than a second validation of one.
pub fn policy_record_values(document: &str) -> Vec<String> {
    let Ok(parsed) = ::serde_json::from_str::<Value>(document) else {
        return Vec::new();
    };
    let Some(root) = parsed.as_object() else {
        return Vec::new();
    };
    let mut values: Vec<String> = Vec::new();
    // Exactly one entry point, which is the constraint the document is validated against:
    // "Either StartRule or StartEndpoint must be declared, but not both".
    if let Some(endpoint) = root.get(START_ENDPOINT).and_then(Value::as_str) {
        push_endpoint_value(root, endpoint, &mut values);
        return values;
    }
    if let Some(rule) = root.get(START_RULE).and_then(Value::as_str) {
        let mut walked: Vec<&str> = Vec::new();
        answer_from_rule(root, rule, &mut walked, &mut values);
    }
    values
}

/// The record set a traffic policy instance materialises at its own name and type: the record
/// data `document`'s graph routes to, cached for the TTL the instance carries and owned by the
/// instance that generated it.
///
/// The ONE place both the instance create and the instance update build that record set, so
/// the group an update regenerates is the group the create wrote.
pub fn instance_record_set(
    name: &str,
    rr_type: &str,
    ttl: i64,
    instance_id: &str,
    document: &str,
) -> ResourceRecordSet {
    let values = policy_record_values(document);
    ResourceRecordSet {
        name: name.to_string(),
        r#type: rr_type.to_string(),
        // `TrafficPolicyInstance$TTL` is "the TTL that Amazon Route 53 assigned to all of the
        // resource record sets that it created in the specified hosted zone".
        ttl: Some(ttl),
        resource_records: (!values.is_empty()).then(|| {
            values
                .into_iter()
                .map(|value| ResourceRecord { value })
                .collect()
        }),
        // `ResourceRecordSet$TrafficPolicyInstanceId`: "When you create a traffic policy
        // instance, Amazon Route 53 automatically creates a resource record set.
        // TrafficPolicyInstanceId is the ID of the traffic policy instance that Route 53
        // created this resource record set for."
        traffic_policy_instance_id: Some(instance_id.to_string()),
        ..ResourceRecordSet::default()
    }
}

/// Add to `values` what the rule `rule_name` routes a query to.
///
/// A rule ROUTES: it chooses, among the targets it lists, the one a query is answered from —
/// which is one target for every kind of routing but a multivalue rule, where the answer
/// carries up to [`MAX_ANSWER_VALUES`] of them. Which one it chooses is the rule's own
/// business (a weight, the resolver's Region, where the query came from), and none of those is
/// something a create can observe, so the generated record set answers from the FIRST target
/// the rule lists — a failover rule's primary above all, which is the target that answers
/// while it is healthy and this emulator runs no health checks. A target that routes to
/// nothing (a reference the document does not declare) leaves the next one to answer, which is
/// the fallback a failover rule's secondary is there for.
fn answer_from_rule<'a>(
    root: &'a Map<String, Value>,
    rule_name: &'a str,
    walked: &mut Vec<&'a str>,
    values: &mut Vec<String>,
) {
    if walked.len() >= MAX_RULE_HOPS || walked.contains(&rule_name) {
        return;
    }
    walked.push(rule_name);
    let Some(rule) = root
        .get(RULES)
        .and_then(Value::as_object)
        .and_then(|rules| rules.get(rule_name))
    else {
        return;
    };
    let several = rule
        .get(RULE_TYPE)
        .and_then(Value::as_str)
        .is_some_and(|kind| kind.eq_ignore_ascii_case(RULE_TYPE_MULTIVALUE));
    let mut targets: Vec<Target<'a>> = Vec::new();
    collect_targets(rule, 0, &mut targets);
    for target in targets {
        let answered = values.len();
        match target {
            Target::Endpoint(endpoint) => push_endpoint_value(root, endpoint, values),
            Target::Rule(next) => answer_from_rule(root, next, walked, values),
        }
        // One target answers, unless the rule answers from several of them.
        if values.len() > answered && !several {
            return;
        }
        if values.len() >= MAX_ANSWER_VALUES {
            return;
        }
    }
}

/// Add the `Value` of the endpoint `name` to `values`, when the document declares that
/// endpoint and it holds a value at all.
fn push_endpoint_value(root: &Map<String, Value>, name: &str, values: &mut Vec<String>) {
    if values.len() >= MAX_ANSWER_VALUES {
        return;
    }
    let value = root
        .get(ENDPOINTS)
        .and_then(Value::as_object)
        .and_then(|endpoints| endpoints.get(name))
        .and_then(Value::as_object)
        .and_then(|endpoint| endpoint.get(ENDPOINT_VALUE))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(value) = value {
        values.push(value.to_string());
    }
}

/// The targets `inside` names, in the order the document lists them.
///
/// A target is a member naming an endpoint ([`ENDPOINT_REFERENCE`]) or a rule
/// ([`RULE_REFERENCE`]), and a rule holds its targets in members of its own, so the reading is
/// a walk of the rule's own JSON: bounded in depth ([`MAX_TARGET_DEPTH`]) and in how many
/// targets one rule yields ([`MAX_TARGETS_PER_RULE`]).
fn collect_targets<'a>(inside: &'a Value, depth: usize, targets: &mut Vec<Target<'a>>) {
    if depth > MAX_TARGET_DEPTH || targets.len() >= MAX_TARGETS_PER_RULE {
        return;
    }
    match inside {
        Value::Object(members) => {
            for (member, value) in members {
                if targets.len() >= MAX_TARGETS_PER_RULE {
                    return;
                }
                match (member.as_str(), value.as_str()) {
                    (ENDPOINT_REFERENCE, Some(name)) => targets.push(Target::Endpoint(name)),
                    (RULE_REFERENCE, Some(name)) => targets.push(Target::Rule(name)),
                    _ => collect_targets(value, depth + 1, targets),
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_targets(item, depth + 1, targets);
            }
        }
        _ => {}
    }
}
