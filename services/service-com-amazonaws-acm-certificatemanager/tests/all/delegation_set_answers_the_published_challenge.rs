// SPDX-License-Identifier: CC0-1.0

//! The DELEGATION a certificate's DNS validation is proven through: that the name servers
//! the challenge's own hosted zone publishes are reachable, and that one of them answers
//! for the records the account published in that zone — driven over both services' real
//! wires (ACM's `POST /` awsJson1_1 and Route 53's restXml `/2013-04-01/…`) on one shared
//! engine.
//!
//! RULE under test: every host a public hosted zone publishes in its
//! `DelegationSet$NameServers` resolves to an address a name server of this emulator
//! answers DNS at, and that server answers a query for a name of the zone AUTHORITATIVELY
//! out of the zone's own record sets — whatever wrote them, so the CNAME ACM handed out
//! for a covered name and the CAA set that authorizes a certification authority for it read
//! back as published — while a name of the zone holding no record set at all is answered
//! as a name that does not exist. A name no delegation set of the account publishes
//! resolves nowhere.
//!
//! This is the half of DNS validation NO control-plane call answers: a client that follows
//! the delegation resolves one of the published hosts and reads the record off the wire,
//! which is also how a certification authority reads the authorization the domain
//! published. The register the components carrying such a query ask
//! (`service_common::authoritative_dns`) is that seam, and it is what these suites ask
//! through.
//!
//! The table spans what the rule generalises over: where the covered name sits against the
//! zone apex (a label under it, the apex itself, a wildcard beside the name it wildcards,
//! two names several labels deep), how many names one certificate covers, how many
//! distinct challenges that comes to, WHICH of the four published name servers is asked,
//! and the outcomes one query has (the published CNAME, the published CAA set, a name of
//! the zone holding nothing, a name of the zone holding another type).
//!
//! Nothing here is canned: each answer is read off the record sets
//! `ChangeResourceRecordSets` wrote, so the last suite deletes one and the same question
//! comes back as the absence it now is. Nothing sleeps either — the issuance the store
//! owes is materialised by moving the instant the service itself stored into the past.

use service_common::authoritative_dns::{AuthoritativeDnsPlane, Querier, DNS_PORT};
use simple_dns::rdata::RData;
use simple_dns::{Name, Packet, PacketFlag, Question, QCLASS, QTYPE, RCODE, TYPE};
use smithy_server_runtime::MultiServiceRouter;

use crate::certificate_lifecycle::describe;
use crate::certificate_validation_state_machine::make_validation_due_now;
use crate::dns_validation_published_record::{
    assert_issuance_owed, assert_issued, create_delegated_public_zone, distinct_records, dns_call,
    request_dns_validated, router_with_dns, submit_change, Record,
};

/// The apex of the zone every row creates, under a registrable name the account holds the
/// registration for ([`create_delegated_public_zone`]).
const APEX: &str = "alpha.dns-delegation.net";

/// The id of every query these suites frame: one exchange is built and read back before
/// the next is framed, so it matches no other.
const QUERY_ID: u16 = 0x3b71;

/// How many name servers a public hosted zone is delegated to ("Route 53 assigns four name
/// servers to your hosted zone", `RegisterDomain`'s own documentation of the delegation).
const DELEGATED_NAME_SERVERS: usize = 4;

/// The TTL the CAA record set each row publishes carries. Immaterial to the rule — the
/// record set's own TTL is what travels, whatever it is — but a record set has one.
const CAA_TTL: i64 = 300;

/// The domains a CAA record set must authorize for a certificate ACM issues, each as a
/// `0 issue "<domain>"` value: ACM's DNS-validation documentation states that a domain
/// using CAA records has to authorize `amazon.com`, `amazontrust.com`, `awstrust.com` and
/// `amazonaws.com` (<https://docs.aws.amazon.com/acm/latest/userguide/setup-caa.html>). The
/// list is the test's own expectation — the model says nothing about CAA
/// (`smithy_query(query="shape", shape="com.amazonaws.acm#DomainValidation")`) — and what
/// the rule turns on is that every value published reads back, whichever they are.
const AUTHORIZED_CERTIFICATION_AUTHORITIES: &[&str] =
    &["amazon.com", "amazontrust.com", "awstrust.com", "amazonaws.com"];

/// A name server host of the published form that no delegation set of the account can hold:
/// the names Route 53 publishes sit under a registrable name of its own, so a host under a
/// suffix the registries reserve for documentation is one no zone here is delegated to.
const UNPUBLISHED_NAME_SERVER: &str = "ns-0.awsdns-99.invalid";

/// One row: how the certificate's names sit against the zone apex.
#[derive(Debug, Clone, Copy)]
enum Covered {
    /// One label under the apex.
    Label,
    /// The apex itself.
    Apex,
    /// A wildcard over the apex beside the apex itself, which prove control of the SAME
    /// name and are therefore handed one shared challenge.
    WildcardAndApex,
    /// Two names several labels under the apex, each proving control of its own name.
    TwoDeepNames,
}

impl Covered {
    /// The certificate's `DomainName` and its subject alternative names.
    fn names(self) -> (String, Vec<String>) {
        match self {
            Self::Label => (format!("www.{APEX}"), Vec::new()),
            Self::Apex => (APEX.to_string(), Vec::new()),
            Self::WildcardAndApex => (format!("*.{APEX}"), vec![APEX.to_string()]),
            Self::TwoDeepNames => (
                format!("a.b.{APEX}"),
                vec![format!("c.d.{APEX}"), format!("www.{APEX}")],
            ),
        }
    }
}

/// The rows the table spans.
const ROWS: &[Covered] = &[
    Covered::Label,
    Covered::Apex,
    Covered::WildcardAndApex,
    Covered::TwoDeepNames,
];

/// The name a covered name proves control of, which is the name a CAA set authorizing the
/// certification authority for it is published at: the covered name with a leading wildcard
/// label removed.
fn proven_name(covered: &str) -> String {
    crate::dns_validation_record_sharing::proven_name(covered)
}

/// One DNS name as DNS compares one: case-insensitive, and with the trailing dot of a fully
/// qualified name immaterial.
fn canonical(name: &str) -> String {
    name.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// The hosts a Route 53 reply publishes in its delegation set, in the order it lists them.
fn published_name_servers(body: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    let mut rest = body;
    while let Some(start) = rest.find("<NameServer>") {
        let after = &rest[start + "<NameServer>".len()..];
        let end = after
            .find("</NameServer>")
            .unwrap_or_else(|| panic!("a published name server must be closed, got {body}"));
        hosts.push(after[..end].to_string());
        rest = &after[end..];
    }
    hosts
}

/// Read the zone's delegation set back through `GetHostedZone`, the way a client that was
/// handed the zone id does, and answer the hosts it publishes.
async fn delegation_set_of(case: &str, router: &MultiServiceRouter, zone_id: &str) -> Vec<String> {
    let (status, body) = dns_call(
        router,
        "GET",
        &format!("/2013-04-01/hostedzone/{zone_id}"),
        "",
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: reading the hosted zone {zone_id} must answer 200, got {status} {body}"
    );
    let hosts = published_name_servers(&body);
    assert_eq!(
        hosts.len(),
        DELEGATED_NAME_SERVERS,
        "case {case}: expected {DELEGATED_NAME_SERVERS} published name servers, got \
         {hosts:?} from {body}"
    );
    hosts
}

/// Publish the CAA record set that authorizes the Amazon certification authorities for
/// `name`, as a client that uses CAA records does.
async fn publish_authorizations(case: &str, router: &MultiServiceRouter, zone_id: &str, name: &str) {
    let records: String = authorization_values()
        .iter()
        .map(|value| format!("<ResourceRecord><Value>{value}</Value></ResourceRecord>"))
        .collect();
    let body = format!(
        "<ChangeResourceRecordSetsRequest xmlns=\"https://route53.amazonaws.com/doc/2013-04-01/\">\
         <ChangeBatch><Changes><Change><Action>CREATE</Action><ResourceRecordSet>\
         <Name>{name}</Name><Type>CAA</Type><TTL>{CAA_TTL}</TTL>\
         <ResourceRecords>{records}</ResourceRecords>\
         </ResourceRecordSet></Change></Changes></ChangeBatch>\
         </ChangeResourceRecordSetsRequest>"
    );
    let (status, reply) = dns_call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: publishing the CAA set at {name} must be accepted, got {status} {reply}"
    );
}

/// The values that CAA record set carries, in the order it publishes them.
fn authorization_values() -> Vec<String> {
    AUTHORIZED_CERTIFICATION_AUTHORITIES
        .iter()
        .map(|authority| format!("0 issue \"{authority}\""))
        .collect()
}

/// The data octets one CAA value travels as: the flags octet, the tag as a character string
/// and the value's own octets (RFC 8659 §4.1.1) — laid out here rather than read back
/// through the same reading that wrote them.
fn authorization_octets(flags: u8, tag: &str, value: &str) -> Vec<u8> {
    let mut octets = vec![flags, u8::try_from(tag.len()).expect("a short tag")];
    octets.extend_from_slice(tag.as_bytes());
    octets.extend_from_slice(value.as_bytes());
    octets
}

/// One question, as a client frames it on the wire.
fn query(name: &str, kind: QTYPE) -> Vec<u8> {
    let mut packet = Packet::new_query(QUERY_ID);
    packet.questions.push(Question::new(
        Name::new(name).expect("a well-formed name"),
        kind,
        QCLASS::CLASS(simple_dns::CLASS::IN),
        false,
    ));
    packet.build_bytes_vec().expect("the query encodes")
}

/// What one exchange with a name server came to.
#[derive(Debug)]
struct Answered {
    code: RCODE,
    authoritative: bool,
    /// Each answer record as `(owner name, TTL)`.
    records: Vec<(String, u32)>,
    /// The domain name inside each answer record whose data carries one.
    names: Vec<String>,
    /// The reply's own octets, which the DATA of a record is asserted against.
    bytes: Vec<u8>,
}

/// Ask the name server published under `host` about `name` of `kind`, exactly as a client
/// following the zone's delegation does: resolve the published host, then exchange one DNS
/// message with the server at the address it resolves to.
fn asked(plane: &AuthoritativeDnsPlane, case: &str, host: &str, name: &str, kind: QTYPE) -> Answered {
    let addresses = plane.name_server_addresses(host);
    assert!(
        !addresses.is_empty(),
        "case {case}: the published name server {host:?} must resolve to an address, got \
         {addresses:?}"
    );
    let address = addresses[0];
    assert!(
        plane.answers_at(address, DNS_PORT),
        "case {case}: {host:?} must answer DNS at {address} on port {DNS_PORT}"
    );
    let reply = plane
        .reply(address, DNS_PORT, &query(name, kind), &Querier::nowhere())
        .unwrap_or_else(|| {
            panic!("case {case}: the server at {address} must answer the query for {name:?}")
        });
    let parsed = Packet::parse(&reply)
        .unwrap_or_else(|error| panic!("case {case}: the reply must parse: {error}"));
    assert_eq!(
        parsed.id(),
        QUERY_ID,
        "case {case}: the reply must carry the query's own id, got {parsed:?}"
    );
    Answered {
        code: parsed.rcode(),
        authoritative: parsed.has_flags(PacketFlag::AUTHORITATIVE_ANSWER),
        records: parsed
            .answers
            .iter()
            .map(|record| (canonical(&record.name.to_string()), record.ttl))
            .collect(),
        names: parsed
            .answers
            .iter()
            .filter_map(|record| match &record.rdata {
                RData::CNAME(alias) => Some(canonical(&alias.0.to_string())),
                _other => None,
            })
            .collect(),
        bytes: reply,
    }
}

/// Whether `octets` stand somewhere in the reply, which is how the DATA of one answer
/// record is asserted: the octets that travelled.
fn carries(answered: &Answered, octets: &[u8]) -> bool {
    !octets.is_empty()
        && answered
            .bytes
            .windows(octets.len())
            .any(|window| window == octets)
}

/// Assert that `host` answers the published validation CNAME `record` for the zone.
fn assert_answers_the_challenge(plane: &AuthoritativeDnsPlane, case: &str, host: &str, record: &Record) {
    let answered = asked(plane, case, host, &record.name, QTYPE::TYPE(TYPE::CNAME));
    assert_eq!(
        answered.code,
        RCODE::NoError,
        "case {case}: expected NOERROR for the published challenge, got {answered:?}"
    );
    assert!(
        answered.authoritative,
        "case {case}: the zone's own name server answers with authority, got {answered:?}"
    );
    assert_eq!(
        answered.names,
        vec![canonical(&record.value)],
        "case {case}: expected the challenge's published target {:?}, got {answered:?}",
        record.value
    );
    for (owner, _ttl) in &answered.records {
        assert_eq!(
            *owner,
            canonical(&record.name),
            "case {case}: the record is answered under the name asked about, got {answered:?}"
        );
    }
}

/// RULE: every host the zone's delegation set publishes resolves to an address this
/// emulator answers DNS at, and each of them answers — authoritatively, out of the zone's
/// own record sets — the CNAME ACM handed out for every covered name and the CAA set that
/// authorizes the certification authority for it, while a name of the zone holding no
/// record set does not exist and one holding another type carries no record.
#[tokio::test]
async fn every_published_name_server_answers_the_certificates_challenge() {
    for shape in ROWS {
        let (domain, sans) = shape.names();
        let san_refs: Vec<&str> = sans.iter().map(String::as_str).collect();
        let case = format!("{domain} with {san_refs:?} ({shape:?})");

        // A fresh store per row, so one row's zone or certificate cannot explain another's.
        let (router, engine) = router_with_dns();
        let zone = create_delegated_public_zone(&router, APEX, &case).await;
        let (arn, handed_out) = request_dns_validated(&case, &router, &domain, &san_refs).await;
        let published = distinct_records(&handed_out);
        for record in &published {
            submit_change(&case, &router, &zone, "CREATE", record).await;
        }
        let authorized = proven_name(&domain);
        publish_authorizations(&case, &router, &zone, &authorized).await;

        let hosts = delegation_set_of(&case, &router, &zone).await;
        let plane = AuthoritativeDnsPlane::of(&*engine).expect("the engine vends the register");

        for host in &hosts {
            // The challenge of EVERY covered name, read through this published host.
            for record in &published {
                assert_answers_the_challenge(
                    &plane,
                    &format!("{case}: {} asked of {host}", record.name),
                    host,
                    record,
                );
            }

            // The authorization the domain published for the certification authorities.
            let authorization_case = format!("{case}: the CAA set at {authorized} asked of {host}");
            let answered = asked(
                &plane,
                &authorization_case,
                host,
                &authorized,
                QTYPE::TYPE(TYPE::CAA),
            );
            assert_eq!(
                answered.code,
                RCODE::NoError,
                "case {authorization_case}: expected NOERROR, got {answered:?}"
            );
            assert!(
                answered.authoritative,
                "case {authorization_case}: expected an authoritative answer, got {answered:?}"
            );
            assert_eq!(
                answered.records.len(),
                AUTHORIZED_CERTIFICATION_AUTHORITIES.len(),
                "case {authorization_case}: expected every authorization published, got \
                 {answered:?}"
            );
            for (owner, ttl) in &answered.records {
                assert_eq!(
                    *owner,
                    canonical(&authorized),
                    "case {authorization_case}: the set is answered under its own name, got \
                     {answered:?}"
                );
                assert_eq!(
                    u64::from(*ttl),
                    u64::try_from(CAA_TTL).expect("a positive TTL"),
                    "case {authorization_case}: the record set's own TTL travels, got {answered:?}"
                );
            }
            for authority in AUTHORIZED_CERTIFICATION_AUTHORITIES {
                let octets = authorization_octets(0, "issue", authority);
                assert!(
                    carries(&answered, &octets),
                    "case {authorization_case}: expected the authorization of {authority:?} to \
                     travel as {octets:?}, got {answered:?}"
                );
            }

            // A name of the zone the account published NOTHING at does not exist, and one
            // it published another type at carries no record of the type asked about.
            let sibling = format!("not-published.{APEX}");
            let sibling_case = format!("{case}: {sibling} asked of {host}");
            let absent = asked(
                &plane,
                &sibling_case,
                host,
                &sibling,
                QTYPE::TYPE(TYPE::CNAME),
            );
            assert_eq!(
                absent.code,
                RCODE::NameError,
                "case {sibling_case}: a name the zone holds nothing at does not exist, got \
                 {absent:?}"
            );
            assert!(
                absent.records.is_empty(),
                "case {sibling_case}: a name that does not exist carries no record, got {absent:?}"
            );
            let other_type_case = format!("{case}: {authorized} asked for CNAME of {host}");
            let other_type = asked(
                &plane,
                &other_type_case,
                host,
                &authorized,
                QTYPE::TYPE(TYPE::CNAME),
            );
            assert_eq!(
                other_type.code,
                RCODE::NoError,
                "case {other_type_case}: a name holding another type is no error, got \
                 {other_type:?}"
            );
            assert!(
                other_type.records.is_empty(),
                "case {other_type_case}: expected no record of the type asked about, got \
                 {other_type:?}"
            );
        }

        // A host no delegation set of the account publishes resolves nowhere, so what
        // resolves is the published delegation and not any name of that form.
        assert!(
            plane.name_server_addresses(UNPUBLISHED_NAME_SERVER).is_empty(),
            "case {case}: {UNPUBLISHED_NAME_SERVER} is published by no zone here, so it must \
             resolve nowhere"
        );

        // The records those servers answer are the certificate's own proof: once the
        // issuance the store owes falls due, the certificate is ISSUED.
        assert_issuance_owed(&case, &router, &engine, &arn).await;
        make_validation_due_now(&engine);
        let issued = describe(&router, &arn).await;
        assert_issued(&case, &issued);
    }
}

/// RULE: what a published name server answers is read off the zone's record sets AS THEY
/// ARE, so the challenge a client deletes is gone from the next answer — nothing of the
/// answer is held from an earlier query.
#[tokio::test]
async fn the_answered_challenge_follows_the_records_the_zone_holds_now() {
    let case = "the challenge published and then deleted";
    let (router, engine) = router_with_dns();
    let zone = create_delegated_public_zone(&router, APEX, case).await;
    let domain = format!("www.{APEX}");
    let (_arn, handed_out) = request_dns_validated(case, &router, &domain, &[]).await;
    let record = handed_out
        .first()
        .expect("the request is handed one validation record")
        .clone();
    let plane = AuthoritativeDnsPlane::of(&*engine).expect("the engine vends the register");
    let hosts = delegation_set_of(case, &router, &zone).await;
    let host = hosts.first().expect("the zone publishes a name server");

    let before = asked(&plane, case, host, &record.name, QTYPE::TYPE(TYPE::CNAME));
    assert_eq!(
        before.code,
        RCODE::NameError,
        "case {case}: the challenge is answered by nothing before it is published, got {before:?}"
    );

    submit_change(case, &router, &zone, "CREATE", &record).await;
    assert_answers_the_challenge(&plane, case, host, &record);

    submit_change(case, &router, &zone, "DELETE", &record).await;
    let after = asked(&plane, case, host, &record.name, QTYPE::TYPE(TYPE::CNAME));
    assert_eq!(
        after.code,
        RCODE::NameError,
        "case {case}: the deleted challenge is gone from the answer, got {after:?}"
    );
}
