// SPDX-License-Identifier: CC0-1.0

//! Each rule `ChangeResourceRecordSets` refuses a record set over is reported
//! as ITS OWN refusal.
//!
//! One name and type are served either by a single simple record set, which
//! carries no `SetIdentifier`, or by a group of record sets with "a routing
//! policy other than simple" (`SetIdentifier`'s own documentation), each told
//! from its siblings by that identifier. Several different rules can refuse a
//! change at one such name and type, and each is a different thing for the
//! caller to put right, so each answers with its own error code and its own
//! message:
//!
//! * a SIMPLE record set written where a group already answers cannot be
//!   created at all, because other record sets hold that name and type;
//! * a record set WITH a routing policy written where one simple record set
//!   already answers conflicts with what is there;
//! * a change naming a record set the zone already holds is a duplicate of
//!   that one record set, named by its identifier;
//! * a routing policy written with no `SetIdentifier` is a fault in the
//!   REQUEST, not in what the zone holds, so it answers `InvalidInput`.
//!
//! Which routing policy a record set has is itself held to rules, pinned by the
//! tables below them:
//!
//! * a record set is answered by EXACTLY ONE routing policy, and `SetIdentifier`
//!   is what tells one member of that policy's group from its siblings, so the
//!   identifier and a single policy member stand or fall together
//!   (`InvalidInput`);
//! * a geolocation record set routes from a location the service PUBLISHES, so
//!   a combination of location members that names none, and a code the catalog
//!   holds no location for, are the same refusal;
//! * a routing policy admits only the record sets it can answer with: a
//!   multivalue answer record set is no alias record set, and a record set's
//!   type has to be one the policy publishes;
//! * a geoproximity location names exactly one place (`InvalidInput`), and one
//!   routing group holds at most one record set per place
//!   (`InvalidChangeBatch`).
//!
//! Both suites drive the service through the real router with the harness
//! `hosted_zone_records` owns, and write their changes with the builder
//! `record_set_validation` owns, so what is asserted is the HTTP/restXml
//! behaviour a Route 53 client sees.

use crate::hosted_zone_records::{create_zone_ok, router, Reply};
use crate::record_name_canonical_form::count_named;
use crate::record_set_validation::{change, list, message, submit, Rrset};
use smithy_server_runtime::MultiServiceRouter;

/// The zone both tables below work inside.
const ZONE: &str = "example.com";

/// The two guidance sentences the geoproximity duplicate-location refusal
/// carries after the sentence naming the record set already at the place: fixed
/// text, so the expectation spells it once for both tables that assert it.
const GEO_PROXIMITY_GUIDANCE: &str =
    "Make sure that you use each GeoProximity location with distinct coordinates (regardless of \
     the same or different bias) only once. Note that some LocalZoneGroups and Regions have \
     almost the same coordinates and can't be used together in the same rule.";

/// The ONE canonical form of a name, which a refusal and a listing report it
/// in whatever spelling the change was written with: fully qualified by the
/// root dot, and "a name's letters come back folded to lower case however they
/// were sent" (`Name`'s own documentation).
fn canonical_name(name: &str) -> String {
    format!("{}.", name.trim_end_matches('.').to_lowercase())
}

/// Assert one refused batch: the status, the error code, the whole message, and
/// that the refusal is reported as the one problem it is.
fn assert_refusal(case: &str, reply: &Reply, code: &str, expected: &str) {
    assert_eq!(
        reply.status, 400,
        "case {case:?}: expected 400, got {} with body {}",
        reply.status, reply.body
    );
    assert_eq!(
        reply.error_code(),
        code,
        "case {case:?}: expected {code}, got {}",
        reply.body
    );
    let actual = message(reply);
    assert_eq!(
        actual, expected,
        "case {case:?}: expected the refusal {expected:?}, got {actual:?}"
    );
}

// ---------------------------------------------------------------------------
// 1. A simple record set written where a routing group already answers
// ---------------------------------------------------------------------------

/// One name and type already held by a routing group, and the simple record set
/// that may not join it.
struct GroupCase {
    label: &'static str,
    /// The name the group answers for, as the refused change spells it — which
    /// is not always the canonical form the refusal reports.
    name: &'static str,
    rr_type: &'static str,
    /// A record data value that suits `rr_type`, since a value is parsed
    /// against the syntax of the type it was submitted for.
    value: &'static str,
    /// The routing-policy element(s) each seeded sibling carries.
    routing: &'static str,
    /// The routing-policy element(s) the control change's sibling carries, where
    /// the policy's OWN cardinality keeps it from repeating what the seeded
    /// siblings carry: a failover group holds one record set per role — "for one
    /// resource record set, you specify PRIMARY as the value for Failover; for
    /// the other resource record set, you specify SECONDARY"
    /// (`ResourceRecordSet$Failover`) — so the sibling joining such a group
    /// takes the other role. `None` where every sibling of the group carries
    /// `routing` alike.
    joining_routing: Option<&'static str>,
    /// One identifier per seeded sibling, so the list's length is the group's
    /// size.
    identifiers: &'static [&'static str],
}

/// The rows span what the rule generalises over: the routing policy that makes
/// the group (the members `ResourceRecordSet` declares for it —
/// `smithy_query(query="shape",shape="ResourceRecordSet")`: `Weight`, `Region`,
/// `GeoLocation`, `Failover`, `MultiValueAnswer`), the record type (from the
/// modelled `RRType` value set), the number of siblings already in the group,
/// and the spelling of the name the change was written with.
const GROUP_CASES: &[GroupCase] = &[
    GroupCase {
        label: "a weighted A group of two",
        name: "weighted.example.com",
        rr_type: "A",
        value: "192.0.2.10",
        routing: "<Weight>10</Weight>",
        joining_routing: None,
        identifiers: &["blue", "green"],
    },
    GroupCase {
        label: "a weighted A group of one",
        name: "lone-weight.example.com",
        rr_type: "A",
        value: "192.0.2.11",
        routing: "<Weight>0</Weight>",
        joining_routing: None,
        identifiers: &["only"],
    },
    GroupCase {
        label: "a weighted A group of three",
        name: "three-weights.example.com",
        rr_type: "A",
        value: "192.0.2.12",
        routing: "<Weight>255</Weight>",
        joining_routing: None,
        identifiers: &["blue", "green", "canary"],
    },
    GroupCase {
        label: "a latency AAAA group",
        name: "latency.example.com",
        rr_type: "AAAA",
        value: "2001:db8::1",
        routing: "<Region>us-west-2</Region>",
        joining_routing: None,
        identifiers: &["west", "east"],
    },
    GroupCase {
        label: "a failover CNAME group holding its PRIMARY",
        name: "failover.example.com",
        rr_type: "CNAME",
        value: "target.example.net.",
        routing: "<Failover>PRIMARY</Failover>",
        joining_routing: Some("<Failover>SECONDARY</Failover>"),
        identifiers: &["primary"],
    },
    GroupCase {
        label: "a geolocation TXT group",
        name: "geo.example.com",
        rr_type: "TXT",
        value: "\"owned\"",
        routing: "<GeoLocation><CountryCode>US</CountryCode></GeoLocation>",
        joining_routing: None,
        identifiers: &["us", "row"],
    },
    GroupCase {
        label: "a multivalue answer MX group, named without its trailing dot",
        name: "MULTI.example.com.",
        rr_type: "MX",
        value: "10 mail.example.net.",
        routing: "<MultiValueAnswer>true</MultiValueAnswer>",
        joining_routing: None,
        identifiers: &["one", "two"],
    },
];

#[tokio::test]
async fn a_simple_record_set_is_refused_where_a_routing_group_already_answers() {
    // The rule: a name and type are served either by one simple record set or
    // by a group of record sets with a routing policy other than simple, so a
    // simple record set written where a group already answers cannot be
    // created — refused with `InvalidChangeBatch`, stating that other record
    // sets hold that name and type, and naming neither a `SetIdentifier` (the
    // rule is about the name and type, not about one sibling) nor the zone.
    let router = router();
    let zone_id = create_zone_ok(&router, ZONE, "ref-simple-vs-group").await;

    for case in GROUP_CASES {
        let label = case.label;
        let group: String = case
            .identifiers
            .iter()
            .map(|identifier| {
                change(
                    "CREATE",
                    &Rrset::new(case.name, case.rr_type)
                        .set_identifier(identifier)
                        .routing(case.routing)
                        .ttl(60)
                        .values(&[case.value]),
                )
            })
            .collect();
        let seeded = submit(&router, &zone_id, &group).await;
        assert_eq!(
            seeded.status, 200,
            "case {label}: the group must be created, got {} with body {}",
            seeded.status, seeded.body
        );

        let canonical = canonical_name(case.name);
        let simple = Rrset::new(case.name, case.rr_type)
            .ttl(60)
            .values(&[case.value]);
        let expected = format!(
            "[RRSet with DNS name {canonical}, type {} cannot be created as other RRSets exist \
             with the same name and type.]",
            case.rr_type
        );
        for action in ["CREATE", "UPSERT"] {
            let case = format!("{label} ({action})");
            let refused = submit(&router, &zone_id, &change(action, &simple)).await;
            assert_refusal(&case, &refused, "InvalidChangeBatch", &expected);
            // The problem is reported ONCE: the bracketed flat message asserted
            // above is the whole report, with no `messages` entries beside it.
            let entries = refused.all("messages/member");
            assert!(
                entries.is_empty(),
                "case {case:?}: expected no `messages` entries, got {entries:?}"
            );
        }

        // A refused batch lands nothing: the group is exactly as it was, and
        // no record set without an identifier joined it.
        assert_eq!(
            count_named(&router, &zone_id, &canonical).await,
            case.identifiers.len(),
            "case {label}: the refusals must leave the group of {} as it was",
            case.identifiers.len()
        );

        // The control: another identifier IS free to join the group, so what
        // was refused is the mixing of the two kinds and not the name itself.
        let joining = Rrset::new(case.name, case.rr_type)
            .set_identifier("joining")
            .routing(case.joining_routing.unwrap_or(case.routing))
            .ttl(60)
            .values(&[case.value]);
        let accepted = submit(&router, &zone_id, &change("CREATE", &joining)).await;
        assert_eq!(
            accepted.status, 200,
            "case {label}: a further sibling must be accepted, got {} with body {}",
            accepted.status, accepted.body
        );
        assert_eq!(
            count_named(&router, &zone_id, &canonical).await,
            case.identifiers.len() + 1,
            "case {label}: the accepted sibling must be listed beside the group"
        );
    }
}

// ---------------------------------------------------------------------------
// 2. One name, several rules, several refusals
// ---------------------------------------------------------------------------

/// One change refused at a name the zone already answers for, and the refusal
/// it must answer with.
struct RuleCase {
    label: &'static str,
    /// The change, already rendered.
    batch: String,
    code: &'static str,
    expected: String,
}

#[tokio::test]
async fn the_rules_refusing_a_record_set_are_each_reported_distinctly() {
    // The rule: the refusals a record set can draw at one name and type are
    // distinct rules with distinct remedies — delete the group, pick another
    // identifier, supply the missing member — so each answers with its own
    // code and its own message rather than one shared wording. The rows are
    // the rules that can refuse a change at a name and type a zone already
    // answers for: a simple record set beside a group, a group member beside a
    // simple record set, a duplicate of a record set already there, and a
    // routing policy with no identifier at all.
    let router = router();
    let zone_id = create_zone_ok(&router, ZONE, "ref-refusal-rules").await;

    // A weighted group at one name, and a simple record set at another.
    let grouped = format!("grouped.{ZONE}");
    let plain = format!("plain.{ZONE}");
    let sibling = |identifier: &str, weight: u32| {
        Rrset::new(&grouped, "A")
            .set_identifier(identifier)
            .routing(&format!("<Weight>{weight}</Weight>"))
            .ttl(60)
            .values(&["192.0.2.40"])
    };
    let simple_at_plain = Rrset::new(&plain, "A").ttl(60).values(&["192.0.2.41"]);
    let seed = format!(
        "{}{}",
        change("CREATE", &sibling("blue", 10)),
        change("CREATE", &simple_at_plain),
    );
    let seeded = submit(&router, &zone_id, &seed).await;
    assert_eq!(
        seeded.status, 200,
        "the seed batch must be applied, got {} with body {}",
        seeded.status, seeded.body
    );

    let simple_at_grouped = Rrset::new(&grouped, "A").ttl(60).values(&["192.0.2.42"]);
    let weighted_at_plain = Rrset::new(&plain, "A")
        .set_identifier("joining")
        .routing("<Weight>20</Weight>")
        .ttl(60)
        .values(&["192.0.2.43"]);
    let unidentified_at_plain = Rrset::new(&plain, "A")
        .routing("<Weight>30</Weight>")
        .ttl(60)
        .values(&["192.0.2.44"]);

    let cases = vec![
        RuleCase {
            label: "a simple record set where a weighted group answers",
            batch: change("CREATE", &simple_at_grouped),
            code: "InvalidChangeBatch",
            expected: format!(
                "[RRSet with DNS name {}, type A cannot be created as other RRSets exist with \
                 the same name and type.]",
                simple_at_grouped.canonical()
            ),
        },
        RuleCase {
            label: "a weighted record set where a simple record set answers",
            batch: change("CREATE", &weighted_at_plain),
            code: "InvalidChangeBatch",
            expected: format!(
                "[RRSet of type A with DNS name {} is not permitted as it conflicts with other \
                 records with the same DNS name and type in zone {ZONE}.]",
                weighted_at_plain.canonical()
            ),
        },
        RuleCase {
            label: "a duplicate of the sibling the group already holds",
            batch: change("CREATE", &sibling("blue", 10)),
            code: "InvalidChangeBatch",
            expected: format!(
                "[Tried to create resource record set [name='{}', type='A', \
                 set-identifier='blue'] but it already exists]",
                sibling("blue", 10).canonical()
            ),
        },
        RuleCase {
            label: "a weighted record set carrying no identifier",
            batch: change("CREATE", &unidentified_at_plain),
            code: "InvalidInput",
            expected: format!(
                "Invalid request: Missing field 'SetIdentifier' in Change with [Action=CREATE, \
                 Name={}, Type=A, SetIdentifier=null]",
                unidentified_at_plain.canonical()
            ),
        },
    ];

    let mut seen: Vec<(&str, String)> = Vec::new();
    for case in &cases {
        let refused = submit(&router, &zone_id, &case.batch).await;
        assert_refusal(case.label, &refused, case.code, &case.expected);
        seen.push((case.label, message(&refused)));
    }

    // No two of these rules answer with the same message: a client can tell
    // which one it broke.
    for (index, (label, refusal)) in seen.iter().enumerate() {
        for (other_label, other) in &seen[index + 1..] {
            assert_ne!(
                refusal, other,
                "cases {label:?} and {other_label:?} are different rules, but both answered \
                 {refusal:?}"
            );
        }
    }

    // None of the refusals touched the zone: the group kept its one sibling
    // and the simple record set is still the only record set at its name.
    assert_eq!(
        count_named(&router, &zone_id, &simple_at_grouped.canonical()).await,
        1,
        "the refused batches must leave the group as it was"
    );
    assert_eq!(
        count_named(&router, &zone_id, &simple_at_plain.canonical()).await,
        1,
        "the refused batches must leave the simple record set as it was"
    );

    // The control: a second identifier joins the group and round-trips through
    // the listing, so only the mixed states above were refused.
    let accepted = submit(&router, &zone_id, &change("CREATE", &sibling("green", 20))).await;
    assert_eq!(
        accepted.status, 200,
        "a second sibling must be accepted, got {} with body {}",
        accepted.status, accepted.body
    );
    let after = list(&router, &zone_id).await;
    assert_eq!(
        after.all("ResourceRecordSet/SetIdentifier"),
        vec!["blue", "green"],
        "the group must list both of its siblings, got {}",
        after.body
    );
}

// ---------------------------------------------------------------------------
// Shared assertions for the routing-policy tables below
// ---------------------------------------------------------------------------

/// Assert a change was applied, and that the record set it wrote is listed.
async fn assert_applied(
    router: &MultiServiceRouter,
    zone_id: &str,
    case: &str,
    reply: &Reply,
    name: &str,
) {
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected the change to be applied, got {} with body {}",
        reply.status, reply.body
    );
    assert_eq!(
        count_named(router, zone_id, name).await,
        1,
        "case {case:?}: the applied record set must be listed under {name}"
    );
}

/// Assert a refused batch landed nothing at `name`.
async fn assert_nothing_landed(
    router: &MultiServiceRouter,
    zone_id: &str,
    case: &str,
    name: &str,
) {
    let landed = count_named(router, zone_id, name).await;
    assert_eq!(
        landed, 0,
        "case {case:?}: a refused batch must land nothing, but {landed} record set(s) are listed \
         under {name}"
    );
}

// ---------------------------------------------------------------------------
// 3. A record set names exactly one routing policy
// ---------------------------------------------------------------------------

/// The members a refusal of a change's routing policy names: fixed text, every
/// member `ResourceRecordSet` declares for a routing policy, listed in one order
/// whatever the change carried.
const POLICY_MEMBERS: &str = "[Weight, Region, Failover, GeoLocation, MultiValueAnswer, \
                              GeoProximityLocation, CidrRoutingConfig, or AZAffinity]";

/// What the policy rule makes of one record set's routing members.
#[derive(Debug)]
enum PolicyVerdict {
    /// Exactly one policy and the identifier that tells it from its siblings,
    /// or neither: the change is applied.
    Applied,
    /// Refused for naming that many routing policies beside its identifier.
    Found(&'static str),
    /// Refused for the identifier a routing policy needs.
    MissingIdentifier,
}

/// One record set's routing members, and the verdict they draw.
struct PolicyCase {
    label: &'static str,
    /// The routing-policy element(s) the record set carries, already rendered.
    routing: &'static str,
    /// The `SetIdentifier` the record set carries, when it carries one.
    identifier: Option<&'static str>,
    verdict: PolicyVerdict,
}

/// The rows span what the rule generalises over: how many routing policies the
/// change carries (none, one, two, three), WHICH members make up that count
/// (from `ResourceRecordSet`'s own member list,
/// `smithy_query(query="shape",shape="ResourceRecordSet")`: `Weight`, `Region`,
/// `GeoLocation`, `Failover`, `MultiValueAnswer`, `CidrRoutingConfig`,
/// `GeoProximityLocation`, `AZAffinity`), and whether it carries the identifier.
const POLICY_CASES: &[PolicyCase] = &[
    PolicyCase {
        label: "an identified record set with no routing policy at all",
        routing: "",
        identifier: Some("a"),
        verdict: PolicyVerdict::Found("none"),
    },
    PolicyCase {
        label: "a weighted record set that is also a multivalue answer",
        routing: "<Weight>10</Weight><MultiValueAnswer>true</MultiValueAnswer>",
        identifier: Some("a"),
        verdict: PolicyVerdict::Found("more than one"),
    },
    PolicyCase {
        label: "a latency record set that is also a geolocation record set",
        routing: "<Region>us-west-2</Region>\
                  <GeoLocation><CountryCode>US</CountryCode></GeoLocation>",
        identifier: Some("b"),
        verdict: PolicyVerdict::Found("more than one"),
    },
    PolicyCase {
        label: "a weighted, failover and geoproximity record set at once",
        routing: "<Weight>10</Weight><Failover>PRIMARY</Failover>\
                  <GeoProximityLocation><AWSRegion>us-west-2</AWSRegion>\
                  </GeoProximityLocation>",
        identifier: Some("c"),
        verdict: PolicyVerdict::Found("more than one"),
    },
    PolicyCase {
        label: "an IP-based record set that is also a geolocation record set",
        routing: "<GeoLocation><ContinentCode>EU</ContinentCode></GeoLocation>\
                  <CidrRoutingConfig>\
                  <CollectionId>0123abcd-4567-89ef-0123-456789abcdef</CollectionId>\
                  <LocationName>office</LocationName></CidrRoutingConfig>",
        identifier: Some("d"),
        verdict: PolicyVerdict::Found("more than one"),
    },
    PolicyCase {
        label: "two routing policies and no identifier",
        routing: "<Weight>10</Weight><MultiValueAnswer>true</MultiValueAnswer>",
        identifier: None,
        verdict: PolicyVerdict::Found("more than one"),
    },
    PolicyCase {
        label: "an AZ-affinity record set that is also weighted",
        routing: "<Weight>10</Weight>\
                  <AZAffinity><LocationType>Region</LocationType>\
                  <LocationId>us-west-2</LocationId></AZAffinity>",
        identifier: Some("e"),
        verdict: PolicyVerdict::Found("more than one"),
    },
    PolicyCase {
        label: "one routing policy and no identifier",
        routing: "<Weight>10</Weight>",
        identifier: None,
        verdict: PolicyVerdict::MissingIdentifier,
    },
    PolicyCase {
        label: "one routing policy and the identifier it needs",
        routing: "<Weight>10</Weight>",
        identifier: Some("blue"),
        verdict: PolicyVerdict::Applied,
    },
    PolicyCase {
        label: "an AZ-affinity record set and the identifier it needs",
        routing: "<AZAffinity><LocationType>Region</LocationType>\
                  <LocationId>us-west-2</LocationId></AZAffinity>",
        identifier: Some("green"),
        verdict: PolicyVerdict::Applied,
    },
    PolicyCase {
        label: "the simple record set, with neither",
        routing: "",
        identifier: None,
        verdict: PolicyVerdict::Applied,
    },
];

#[tokio::test]
async fn a_record_set_names_exactly_one_routing_policy() {
    // The rule: a record set is answered by exactly one routing policy, and
    // `SetIdentifier` is what "differentiates among multiple resource record
    // sets that have the same combination of name and type" for "resource
    // record sets that have a routing policy other than simple"
    // (`SetIdentifier`'s own documentation) — so the identifier and a single
    // policy member stand or fall together. A change that carries an identifier
    // with no policy, or several policies at once, is a REQUEST fault
    // (`InvalidInput`) naming the fixed list of policy members and how many of
    // them it carried; a change that carries one policy without the identifier
    // is refused for the missing member instead; and neither, or exactly one of
    // each, is applied.
    let router = router();
    let zone_id = create_zone_ok(&router, ZONE, "ref-policy-count").await;

    for (index, case) in POLICY_CASES.iter().enumerate() {
        for action in ["CREATE", "UPSERT"] {
            let label = format!("{} ({action})", case.label);
            // A name of its own per row AND action, so an applied row's record
            // set never stands in for the one a refused row must not land.
            let name = format!("p{index}-{}.{ZONE}", action.to_lowercase());
            let mut record = Rrset::new(&name, "A")
                .routing(case.routing)
                .ttl(60)
                .values(&["192.0.2.20"]);
            if let Some(identifier) = case.identifier {
                record = record.set_identifier(identifier);
            }
            let reply = submit(&router, &zone_id, &change(action, &record)).await;
            let descriptor = format!(
                "[Action={action}, Name={}, Type=A, SetIdentifier={}]",
                record.canonical(),
                case.identifier.unwrap_or("null")
            );
            match case.verdict {
                PolicyVerdict::Applied => {
                    assert_applied(&router, &zone_id, &label, &reply, &record.canonical()).await;
                }
                PolicyVerdict::Found(found) => {
                    assert_refusal(
                        &label,
                        &reply,
                        "InvalidInput",
                        &format!(
                            "Invalid request: Expected exactly one of {POLICY_MEMBERS}, but found \
                             {found} in Change with {descriptor}"
                        ),
                    );
                    assert_nothing_landed(&router, &zone_id, &label, &record.canonical()).await;
                }
                PolicyVerdict::MissingIdentifier => {
                    assert_refusal(
                        &label,
                        &reply,
                        "InvalidInput",
                        &format!(
                            "Invalid request: Missing field 'SetIdentifier' in Change with \
                             {descriptor}"
                        ),
                    );
                    assert_nothing_landed(&router, &zone_id, &label, &record.canonical()).await;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. A geolocation record set routes from a published location
// ---------------------------------------------------------------------------

/// One `<GeoLocation>` and the location the service makes of it.
struct LocationCase {
    label: &'static str,
    /// The members of the `<GeoLocation>`, already rendered.
    location: &'static str,
    /// `Some(spelling)` for the location a refusal quotes, `None` when the
    /// location is one the service publishes.
    asked_for: Option<&'static str>,
}

/// The rows span what the rule generalises over: which members name the
/// location (continent, country, country and subdivision — the three forms
/// `GetGeoLocation`'s own documentation asks for), the combinations that name
/// no location at all, a code the published catalog holds no location for at
/// each of those granularities, and the spelling of a code.
///
/// The accepted rows are read from the catalog the service publishes through
/// `ListGeoLocations` and resolves through `GetGeoLocation` — the continent
/// `EU`, the country `US`, its subdivision `NY`, and the `*` default location
/// `GeoLocation$CountryCode` documents.
const LOCATION_CASES: &[LocationCase] = &[
    LocationCase {
        label: "a continent and a country at once",
        location: "<ContinentCode>AF</ContinentCode><CountryCode>JP</CountryCode>",
        asked_for: Some(" continent = AFcountry = JP"),
    },
    LocationCase {
        label: "a continent and a subdivision at once",
        location: "<ContinentCode>EU</ContinentCode><SubdivisionCode>NY</SubdivisionCode>",
        asked_for: Some(" continent = EUsubdivision = NY"),
    },
    LocationCase {
        label: "a subdivision with no country",
        location: "<SubdivisionCode>WA</SubdivisionCode>",
        asked_for: Some("subdivision = WA"),
    },
    LocationCase {
        label: "a country the catalog publishes no location for",
        location: "<CountryCode>ZZ</CountryCode>",
        asked_for: Some("country = ZZ"),
    },
    LocationCase {
        label: "a continent the catalog publishes no location for",
        location: "<ContinentCode>XX</ContinentCode>",
        asked_for: Some(" continent = XX"),
    },
    LocationCase {
        label: "a subdivision the catalog publishes no location for",
        location: "<CountryCode>US</CountryCode><SubdivisionCode>ZZ</SubdivisionCode>",
        asked_for: Some("country = USsubdivision = ZZ"),
    },
    LocationCase {
        label: "a subdivision of a country the catalog publishes none for",
        location: "<CountryCode>DE</CountryCode><SubdivisionCode>BY</SubdivisionCode>",
        asked_for: Some("country = DEsubdivision = BY"),
    },
    LocationCase {
        label: "a published continent",
        location: "<ContinentCode>EU</ContinentCode>",
        asked_for: None,
    },
    LocationCase {
        label: "a published country",
        location: "<CountryCode>US</CountryCode>",
        asked_for: None,
    },
    LocationCase {
        label: "a published country, spelled in lower case",
        location: "<CountryCode>us</CountryCode>",
        asked_for: None,
    },
    LocationCase {
        label: "a published subdivision of its country",
        location: "<CountryCode>US</CountryCode><SubdivisionCode>NY</SubdivisionCode>",
        asked_for: None,
    },
    LocationCase {
        label: "the default location",
        location: "<CountryCode>*</CountryCode>",
        asked_for: None,
    },
];

#[tokio::test]
async fn a_geolocation_record_set_routes_from_a_published_location() {
    // The rule: a geolocation record set routes queries "based on the
    // geographic origin of the query", so the location it names has to be one
    // the service places a query in — one of the locations it publishes, named
    // by a continent, a country, or a subdivision inside its country. A
    // combination of members that names no location ("Specifying ContinentCode
    // with either CountryCode or SubdivisionCode"), and a code the published
    // catalog holds no location for, are the same refusal: the location was not
    // found, and the batch is refused (`InvalidChangeBatch`) quoting the
    // location as it was asked for.
    let router = router();
    let zone_id = create_zone_ok(&router, ZONE, "ref-geolocation").await;

    for (index, case) in LOCATION_CASES.iter().enumerate() {
        let record = Rrset::new(&format!("g{index}.{ZONE}"), "A")
            .set_identifier("one")
            .routing(&format!("<GeoLocation>{}</GeoLocation>", case.location))
            .ttl(60)
            .values(&["192.0.2.21"]);
        let reply = submit(&router, &zone_id, &change("CREATE", &record)).await;
        match case.asked_for {
            None => {
                assert_applied(&router, &zone_id, case.label, &reply, &record.canonical()).await;
            }
            Some(asked_for) => {
                assert_refusal(
                    case.label,
                    &reply,
                    "InvalidChangeBatch",
                    &format!("[Cannot find location: '{asked_for}'.  No changes made.]"),
                );
                assert_nothing_landed(&router, &zone_id, case.label, &record.canonical()).await;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 5. A routing policy admits only the record sets it can answer with
// ---------------------------------------------------------------------------

/// Why a routing policy does not admit a record set.
#[derive(Debug, PartialEq, Eq)]
enum Unsupported {
    /// A multivalue answer record set that is also an alias record set.
    Alias,
    /// A record type the policy publishes no support for.
    RecordType,
}

/// One record set under one routing policy, and whether that policy admits it.
struct SupportCase {
    label: &'static str,
    /// The routing-policy element(s), already rendered.
    routing: &'static str,
    rr_type: &'static str,
    /// Record data suiting `rr_type`, or empty for an alias record set.
    value: &'static str,
    /// Whether the record set routes to an alias target instead of its own
    /// record data.
    alias: bool,
    /// `None` when the policy admits the record set.
    refusal: Option<Unsupported>,
}

/// The rows span what the rule generalises over: the routing policy (multivalue
/// answer, and the weighted/latency/geolocation/failover family), the source of
/// the answer (own record data or an alias target), and the record TYPE — taken
/// from `ResourceRecordSet$Type`'s own documentation, which publishes one value
/// set per policy ("Valid values for multivalue answer resource record sets" and
/// "Values for weighted, latency, geolocation, and failover resource record
/// sets"), so the refused types are the ones missing from the policy's set and
/// the admitted ones are in it.
const SUPPORT_CASES: &[SupportCase] = &[
    SupportCase {
        label: "a multivalue answer alias record set",
        routing: "<MultiValueAnswer>true</MultiValueAnswer>",
        rr_type: "A",
        value: "",
        alias: true,
        refusal: Some(Unsupported::Alias),
    },
    SupportCase {
        label: "a multivalue answer CNAME record set",
        routing: "<MultiValueAnswer>true</MultiValueAnswer>",
        rr_type: "CNAME",
        value: "target.example.net.",
        alias: false,
        refusal: Some(Unsupported::RecordType),
    },
    SupportCase {
        label: "a multivalue answer NS record set",
        routing: "<MultiValueAnswer>true</MultiValueAnswer>",
        rr_type: "NS",
        value: "ns1.example.net.",
        alias: false,
        refusal: Some(Unsupported::RecordType),
    },
    SupportCase {
        label: "a multivalue answer DS record set",
        routing: "<MultiValueAnswer>true</MultiValueAnswer>",
        rr_type: "DS",
        value: "1 13 2 abcd",
        alias: false,
        refusal: Some(Unsupported::RecordType),
    },
    SupportCase {
        label: "a weighted NS record set",
        routing: "<Weight>10</Weight>",
        rr_type: "NS",
        value: "ns1.example.net.",
        alias: false,
        refusal: Some(Unsupported::RecordType),
    },
    SupportCase {
        label: "a failover DS record set",
        routing: "<Failover>PRIMARY</Failover>",
        rr_type: "DS",
        value: "1 13 2 abcd",
        alias: false,
        refusal: Some(Unsupported::RecordType),
    },
    SupportCase {
        label: "a geolocation NS record set",
        routing: "<GeoLocation><CountryCode>US</CountryCode></GeoLocation>",
        rr_type: "NS",
        value: "ns1.example.net.",
        alias: false,
        refusal: Some(Unsupported::RecordType),
    },
    SupportCase {
        label: "a multivalue answer A record set",
        routing: "<MultiValueAnswer>true</MultiValueAnswer>",
        rr_type: "A",
        value: "192.0.2.22",
        alias: false,
        refusal: None,
    },
    SupportCase {
        label: "a multivalue answer TXT record set",
        routing: "<MultiValueAnswer>true</MultiValueAnswer>",
        rr_type: "TXT",
        value: "\"owned\"",
        alias: false,
        refusal: None,
    },
    SupportCase {
        label: "a multivalue answer MX record set",
        routing: "<MultiValueAnswer>true</MultiValueAnswer>",
        rr_type: "MX",
        value: "10 mail.example.net.",
        alias: false,
        refusal: None,
    },
    SupportCase {
        label: "a failover CNAME record set",
        routing: "<Failover>PRIMARY</Failover>",
        rr_type: "CNAME",
        value: "target.example.net.",
        alias: false,
        refusal: None,
    },
    SupportCase {
        label: "a weighted alias record set",
        routing: "<Weight>10</Weight>",
        rr_type: "A",
        value: "",
        alias: true,
        refusal: None,
    },
];

#[tokio::test]
async fn a_routing_policy_admits_only_the_record_sets_it_can_answer_with() {
    // The rule: a routing policy answers with the record sets it supports, and
    // the service publishes which those are — "You can't create multivalue
    // answer alias records" (`MultiValueAnswer`'s own documentation), and one
    // value set of record types per policy (`Type`'s own documentation) — so a
    // record set a policy does not support is refused (`InvalidChangeBatch`),
    // while the same policy's supported record sets are applied. The alias rule
    // is about the COMBINATION, so its refusal names no record set; the type
    // rule is about one record set, so its refusal names it.
    let router = router();
    let zone_id = create_zone_ok(&router, ZONE, "ref-policy-support").await;

    for (index, case) in SUPPORT_CASES.iter().enumerate() {
        let name = format!("s{index}.{ZONE}");
        let mut record = Rrset::new(&name, case.rr_type)
            .set_identifier("one")
            .routing(case.routing);
        record = if case.alias {
            // An alias target inside this account's own zone, and a record set
            // of the alias's own type AT that target, since an alias routes to
            // a record set that is there: the rule under test is the policy's,
            // not where the target lies or whether it answers.
            let target = format!("target{index}.{ZONE}");
            let seeded = submit(
                &router,
                &zone_id,
                &change(
                    "CREATE",
                    &Rrset::new(&target, case.rr_type)
                        .ttl(60)
                        .values(&["192.0.2.25"]),
                ),
            )
            .await;
            assert_eq!(
                seeded.status, 200,
                "case {:?}: the alias target must be created, got {} with body {}",
                case.label, seeded.status, seeded.body
            );
            record.alias(&zone_id, &target)
        } else {
            record.ttl(60).values(&[case.value])
        };
        let reply = submit(&router, &zone_id, &change("CREATE", &record)).await;
        match case.refusal {
            None => {
                assert_applied(&router, &zone_id, case.label, &reply, &record.canonical()).await;
            }
            Some(Unsupported::Alias) => {
                assert_refusal(
                    case.label,
                    &reply,
                    "InvalidChangeBatch",
                    "[Multivalue answer rrset should not be an alias rrset. No changes made.]",
                );
                assert_nothing_landed(&router, &zone_id, case.label, &record.canonical()).await;
            }
            Some(Unsupported::RecordType) => {
                assert_refusal(
                    case.label,
                    &reply,
                    "InvalidChangeBatch",
                    &format!(
                        "[RRSet with DNS name {}, type {}, SetIdentifier one cannot be created \
                         because this type of RRSet is not supported.]",
                        record.canonical(),
                        case.rr_type
                    ),
                );
                assert_nothing_landed(&router, &zone_id, case.label, &record.canonical()).await;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 6. A geoproximity location names exactly one place
// ---------------------------------------------------------------------------

/// The members a refusal of a geoproximity location names: fixed text over the
/// three `GeoProximityLocation` admits one of, with the coordinates member
/// spelled out as the pair of coordinates that makes it up.
const PLACE_MEMBERS: &str = "[AWSRegion, LocalZoneGroup, or at least one of [Coordinates, or all \
                             of [Latitude, and Longitude]]]";

/// A `<Coordinates>` element over one point on the Earth.
fn at(latitude: &str, longitude: &str) -> String {
    format!(
        "<Coordinates><Latitude>{latitude}</Latitude><Longitude>{longitude}</Longitude>\
         </Coordinates>"
    )
}

/// One `<GeoProximityLocation>` and how many places it names.
struct PlaceCase {
    label: &'static str,
    /// The members of the `<GeoProximityLocation>`, already rendered.
    location: String,
    /// `Some(found)` for a refusal, `None` when exactly one place is named.
    found: Option<&'static str>,
}

#[tokio::test]
async fn a_geoproximity_location_names_exactly_one_place() {
    // The rule: "Only one of LocalZoneGroup, Coordinates, or Amazon Web
    // Services Region is allowed per request at a time"
    // (`GeoProximityLocation`'s own documentation), so a location that names
    // several places, or none at all, is a REQUEST fault (`InvalidInput`)
    // naming the three members and how many of them the change carried —
    // `Bias`, which only resizes the region around the place, is no place of
    // its own. The rows span the member that names the place and every
    // combination of two and of three of them.
    let cases = vec![
        PlaceCase {
            label: "a Region and coordinates at once",
            location: format!("<AWSRegion>us-west-2</AWSRegion>{}", at("45.0", "-120.5")),
            found: Some("more than one"),
        },
        PlaceCase {
            label: "a Region and a Local Zone group at once",
            location: "<AWSRegion>us-west-2</AWSRegion>\
                       <LocalZoneGroup>us-west-2-den-1</LocalZoneGroup>"
                .to_string(),
            found: Some("more than one"),
        },
        PlaceCase {
            label: "a Local Zone group and coordinates at once",
            location: format!(
                "<LocalZoneGroup>us-west-2-den-1</LocalZoneGroup>{}",
                at("45.0", "-120.5")
            ),
            found: Some("more than one"),
        },
        PlaceCase {
            label: "all three at once",
            location: format!(
                "<AWSRegion>us-west-2</AWSRegion>\
                 <LocalZoneGroup>us-west-2-den-1</LocalZoneGroup>{}",
                at("45.0", "-120.5")
            ),
            found: Some("more than one"),
        },
        PlaceCase {
            label: "a bias and no place at all",
            location: "<Bias>10</Bias>".to_string(),
            found: Some("none"),
        },
        PlaceCase {
            label: "a Region on its own",
            location: "<AWSRegion>us-west-2</AWSRegion>".to_string(),
            found: None,
        },
        PlaceCase {
            label: "a Region with a bias",
            location: "<AWSRegion>us-west-2</AWSRegion><Bias>-25</Bias>".to_string(),
            found: None,
        },
        PlaceCase {
            label: "a Local Zone group on its own",
            location: "<LocalZoneGroup>us-west-2-den-1</LocalZoneGroup>".to_string(),
            found: None,
        },
        PlaceCase {
            label: "coordinates on their own",
            location: at("45.0", "-120.5"),
            found: None,
        },
    ];

    let router = router();
    let zone_id = create_zone_ok(&router, ZONE, "ref-geoproximity-place").await;

    for (index, case) in cases.iter().enumerate() {
        for action in ["CREATE", "UPSERT"] {
            let label = format!("{} ({action})", case.label);
            let name = format!("x{index}-{}.{ZONE}", action.to_lowercase());
            let record = Rrset::new(&name, "A")
                .set_identifier("one")
                .routing(&format!(
                    "<GeoProximityLocation>{}</GeoProximityLocation>",
                    case.location
                ))
                .ttl(60)
                .values(&["192.0.2.23"]);
            let reply = submit(&router, &zone_id, &change(action, &record)).await;
            match case.found {
                None => {
                    assert_applied(&router, &zone_id, &label, &reply, &record.canonical()).await;
                }
                Some(found) => {
                    assert_refusal(
                        &label,
                        &reply,
                        "InvalidInput",
                        &format!(
                            "Invalid request: Expected exactly one of {PLACE_MEMBERS}, but found \
                             {found} in Change with [Action={action}, Name={}, Type=A, \
                             SetIdentifier=one]",
                            record.canonical()
                        ),
                    );
                    assert_nothing_landed(&router, &zone_id, &label, &record.canonical()).await;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 7. One routing group holds at most one record set per geoproximity place
// ---------------------------------------------------------------------------

/// One place a group already routes from, the sibling that would join it there,
/// and a place no sibling holds.
struct SiblingCase {
    label: &'static str,
    /// The `<GeoProximityLocation>` members of the sibling already in the group.
    seeded: String,
    /// The same place as `seeded`, as the joining record set spells it.
    joining: String,
    /// A place no sibling of the group routes from.
    free: String,
}

/// The `<GeoProximityLocation>` element for one place, with an optional bias.
fn location_element(place: &str, bias: Option<i32>) -> String {
    let bias = bias.map_or_else(String::new, |bias| format!("<Bias>{bias}</Bias>"));
    format!("<GeoProximityLocation>{place}{bias}</GeoProximityLocation>")
}

/// One geoproximity sibling of a group, by its identifier and its place.
fn geoproximity(name: &str, identifier: &str, location: &str) -> Rrset {
    Rrset::new(name, "A")
        .set_identifier(identifier)
        .routing(location)
        .ttl(60)
        .values(&["192.0.2.24"])
}

#[tokio::test]
async fn one_routing_group_holds_at_most_one_record_set_per_geoproximity_place() {
    // The rule: the members of one routing group route by proximity to the
    // place each of them names, so two of them naming the SAME place leave the
    // nearest-place choice undefined — a group holds at most one record set per
    // place, and a second record set at that place is refused
    // (`InvalidChangeBatch`) while a sibling at a place no other holds is
    // applied. The rows span the member that names the place (a Region, a Local
    // Zone group, coordinates), the bias beside it — which is no part of the
    // place — and the SPELLING of the place, since a place is where it is and
    // not the characters it was written with.
    let cases = [
        SiblingCase {
            label: "the same Region, with a bias on the joining record set",
            seeded: location_element("<AWSRegion>us-west-2</AWSRegion>", None),
            joining: location_element("<AWSRegion>us-west-2</AWSRegion>", Some(25)),
            free: location_element("<AWSRegion>eu-west-1</AWSRegion>", None),
        },
        SiblingCase {
            label: "the same Region, spelled in upper case",
            seeded: location_element("<AWSRegion>us-east-1</AWSRegion>", Some(-10)),
            joining: location_element("<AWSRegion>US-EAST-1</AWSRegion>", None),
            free: location_element("<AWSRegion>ap-south-1</AWSRegion>", None),
        },
        SiblingCase {
            label: "the same Local Zone group",
            seeded: location_element("<LocalZoneGroup>us-west-2-den-1</LocalZoneGroup>", None),
            joining: location_element(
                "<LocalZoneGroup>us-west-2-den-1</LocalZoneGroup>",
                Some(5),
            ),
            free: location_element("<LocalZoneGroup>us-east-1-bue-1</LocalZoneGroup>", None),
        },
        SiblingCase {
            label: "the same coordinates, with and without trailing decimals",
            seeded: location_element(&at("45", "-120"), None),
            joining: location_element(&at("45.00", "-120.0"), None),
            free: location_element(&at("10", "20"), None),
        },
    ];

    let router = router();
    let zone_id = create_zone_ok(&router, ZONE, "ref-geoproximity-siblings").await;

    for (index, case) in cases.iter().enumerate() {
        let label = case.label;
        let name = format!("n{index}.{ZONE}");
        let first = geoproximity(&name, "first", &case.seeded);
        let seeded = submit(&router, &zone_id, &change("CREATE", &first)).await;
        assert_eq!(
            seeded.status, 200,
            "case {label:?}: the first sibling must be created, got {} with body {}",
            seeded.status, seeded.body
        );

        let second = geoproximity(&name, "second", &case.joining);
        let refused = submit(&router, &zone_id, &change("CREATE", &second)).await;
        assert_refusal(
            label,
            &refused,
            "InvalidChangeBatch",
            &format!(
                "[RRSet with DNS name {}, type A, SetIdentifier first cannot be created because \
                 a GEO_PROXIMITY RRSet with the same name, type and routing to the same or \
                 overlapping coordinates already exists. {GEO_PROXIMITY_GUIDANCE}]",
                second.canonical()
            ),
        );
        assert_eq!(
            count_named(&router, &zone_id, &second.canonical()).await,
            1,
            "case {label:?}: the refused batch must leave the group with its one sibling"
        );

        // The control: a sibling at a place no other sibling holds joins the
        // group, so what was refused is the shared place and not the group.
        let third = geoproximity(&name, "third", &case.free);
        let accepted = submit(&router, &zone_id, &change("CREATE", &third)).await;
        assert_eq!(
            accepted.status, 200,
            "case {label:?}: a sibling at a free place must be accepted, got {} with body {}",
            accepted.status, accepted.body
        );
        assert_eq!(
            count_named(&router, &zone_id, &third.canonical()).await,
            2,
            "case {label:?}: the accepted sibling must be listed beside the first"
        );
    }

    // Two record sets sharing a place in ONE batch are the same collision, and
    // the batch lands nothing: a group with no member at that place is as much
    // a group as one that already has one.
    let case = "two siblings sharing a place in one batch";
    let together = format!("both.{ZONE}");
    let one = geoproximity(
        &together,
        "one",
        &location_element("<AWSRegion>ca-central-1</AWSRegion>", None),
    );
    let two = geoproximity(
        &together,
        "two",
        &location_element("<AWSRegion>ca-central-1</AWSRegion>", Some(40)),
    );
    let batch = format!(
        "{}{}",
        change("CREATE", &one),
        change("CREATE", &two),
    );
    let refused = submit(&router, &zone_id, &batch).await;
    assert_refusal(
        case,
        &refused,
        "InvalidChangeBatch",
        &format!(
            "[RRSet with DNS name {}, type A, SetIdentifier one cannot be created because a \
             GEO_PROXIMITY RRSet with the same name, type and routing to the same or overlapping \
             coordinates already exists. {GEO_PROXIMITY_GUIDANCE}]",
            two.canonical()
        ),
    );
    assert_nothing_landed(&router, &zone_id, case, &two.canonical()).await;
}
