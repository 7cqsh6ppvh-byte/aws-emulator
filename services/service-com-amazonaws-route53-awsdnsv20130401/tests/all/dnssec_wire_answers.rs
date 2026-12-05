// SPDX-License-Identifier: CC0-1.0

//! The DNSSEC a hosted zone publishes on the AUTHORITATIVE WIRE: what the name servers a
//! public zone is delegated to answer an apex `DNSKEY` query with.
//!
//! RULE: a zone's key set is published by the zone's own name servers, out of the DNSSEC state
//! the control plane holds for it, and nowhere else:
//!
//! * while the zone is NOT signing — no key-signing key, a key-signing key but signing not yet
//!   enabled, or signing enabled and then disabled again — the apex answers the question
//!   AUTHORITATIVELY and NEGATIVELY: `NOERROR` with the AA bit set, an empty answer section and
//!   the zone's own apex `SOA` in the authority section, which is the NODATA answer RFC 2308
//!   § 2.2 defines;
//! * once `GetDNSSEC` reports `SIGNING`, the same question is answered with the key set: one
//!   `DNSKEY` per key-signing key in use, carrying the flags, protocol, algorithm and public key
//!   that key reports, and one for the zone-signing key the zone signs the rest of itself with;
//! * the `RRSIG` records over that set are what a resolver asks for with the EDNS(0) DO bit, so
//!   they are answered only for a query that set it, and the reply's own OPT record echoes the
//!   bit; a query without it is answered with the key records alone. Each signature is a real
//!   ECDSAP256SHA256 signature over the canonical form of the very set the answer carries, made
//!   by the customer managed key its key-signing key names — so the last table verifies it the
//!   way a validating resolver does, with the public key `GetDNSSEC` reports.
//!
//! The rows span what the rule generalises over: the zone's signing state (never signed, keyed
//! but unsigned, signing, disabled again), the NAME asked about (the apex, a name of the zone
//! holding another type, a name it holds nothing at, a name under no zone of this account), the
//! EDNS(0) form of the query (no OPT record, an OPT record without the DO bit, one with it), how
//! many key-signing keys are in use (one, two) and which of the four published name servers is
//! asked.
//!
//! The assembly is Route 53 beside KMS on one engine, as the sibling key-signing-key suite
//! builds it: the public half a key publishes and the private half that signs with it are both
//! facts of the KMS store.

use std::sync::Arc;

use service_common::authoritative_dns::{AuthoritativeDnsPlane, Querier, DNS_PORT};
use simple_dns::rdata::RData;
use simple_dns::{Name, Packet, PacketFlag, Question, QCLASS, QTYPE, RCODE, TYPE};
use smithy_server_runtime::MultiServiceRouter;

use crate::dnssec_status::{disable_dnssec, enable_dnssec, get_dnssec};
use crate::hosted_zone_records::{
    call, change_batch_body, change_element, create_zone_ok, RecordRow,
};
use crate::key_signing_keys::{
    create_ksk_ok, create_signing_kms_key, emulator_with_store, member, REPORTED_KEY,
};

/// The status a key-signing key in use for signing is created in
/// (`KeySigningKey$Status`: "ACTIVE: The KSK is being used for signing").
const KEY_ACTIVE: &str = "ACTIVE";

/// The `ServeSignature` of a zone Route 53 is signing (`DNSSECStatus$ServeSignature`).
const SIGNING: &str = "SIGNING";

/// The id of every query this suite frames; each exchange is built and read back before the
/// next is framed, so it matches no other.
const QUERY_ID: u16 = 0x4d2a;

/// The type code of an `SOA` record (RFC 1035 § 3.2.2): what a negative answer carries in its
/// authority section.
const SOA_TYPE_CODE: u16 = 6;

/// The type code of an `OPT` pseudo-record (RFC 6891 § 6.1.1).
const OPT_TYPE_CODE: u16 = 41;

/// The DO bit inside an OPT record's extended flags (RFC 3225 § 3).
const DNSSEC_OK: u32 = 0x0000_8000;

/// The UDP payload size the queries below advertise, which stands in an OPT record's class
/// field (RFC 6891 § 6.1.2).
const CLIENT_UDP_PAYLOAD: u16 = 1232;

/// The flags a key-signing key is published under: the Zone Key and Secure Entry Point bits
/// (`KeySigningKey$Flag`: "for key-signing key (KSK), this value is always 257").
const KSK_FLAGS: u16 = 257;

/// The flags a zone-signing key is published under: the Zone Key bit alone (RFC 4034 § 2.1.1).
const ZSK_FLAGS: u16 = 256;

/// The DNSKEY protocol octet, which "MUST have value 3" (RFC 4034 § 2.1.2).
const DNSKEY_PROTOCOL: u8 = 3;

/// The signing algorithm a P-256 key signs a zone with (`KeySigningKey$SigningAlgorithmType`,
/// RFC 6605 § 5's ECDSAP256SHA256).
const ALGORITHM_ECDSAP256SHA256: u8 = 13;

/// The type code a DNSKEY record carries, which is also the type an RRSIG over the key set
/// covers (RFC 4034 § 2).
const DNSKEY_TYPE_CODE: u16 = 48;

/// How many octets the key material of a P-256 key takes: two 32-octet coordinates
/// (RFC 6605 § 4).
const COORDINATE_PAIR_OCTETS: usize = 64;

/// The leading octet of an uncompressed elliptic-curve point (SEC 1 § 2.3.3), which is the form
/// the verifier below takes a public key in.
const UNCOMPRESSED_POINT_TAG: u8 = 0x04;

/// A record set of the zone, so a table can ask about a name the zone holds another type at.
const PUBLISHED_ADDRESS: RecordRow = RecordRow {
    name: "api.signed.example.com",
    rr_type: "A",
    ttl: 60,
    values: &["192.0.2.30"],
};

/// The register the service recorded its authoritative DNS in when it was mounted.
///
/// `pub(crate)` so the sibling suite over the answer a FAILOVER group gives drives the same
/// wire harness rather than growing a second copy of it.
pub(crate) fn name_servers(engine: &Arc<engine::InMemoryEngine>) -> AuthoritativeDnsPlane {
    AuthoritativeDnsPlane::of(&**engine).expect("the engine vends the register")
}

/// Create the zone `name` and answer its bare id beside the hosts it was delegated to, read
/// back through `GetHostedZone` — the delegation a client following it resolves.
///
/// `pub(crate)` for the same reason [`name_servers`] is.
pub(crate) async fn delegated_zone(
    router: &MultiServiceRouter,
    name: &str,
    reference: &str,
) -> (String, Vec<String>) {
    let zone_id = create_zone_ok(router, name, reference).await;
    let read = call(
        router,
        "GET",
        &format!("/2013-04-01/hostedzone/{zone_id}"),
        "",
    )
    .await;
    assert_eq!(
        read.status, 200,
        "reading {name} back: expected 200, got {} with body {}",
        read.status, read.body
    );
    let hosts: Vec<String> = read
        .all("DelegationSet/NameServers/NameServer")
        .into_iter()
        .map(str::to_string)
        .collect();
    assert!(
        hosts.len() >= 4,
        "the zone must be delegated to its four name servers, got {hosts:?}"
    );
    (zone_id, hosts)
}

/// Write one record set into the zone, so a name of it holds a type that is not `DNSKEY`.
async fn publish(router: &MultiServiceRouter, zone_id: &str, row: &RecordRow) {
    let reply = call(
        router,
        "POST",
        &format!("/2013-04-01/hostedzone/{zone_id}/rrset"),
        &change_batch_body(&change_element("CREATE", row), None),
    )
    .await;
    assert_eq!(
        reply.status, 200,
        "publishing {row:?}: expected 200, got {} with body {}",
        reply.status, reply.body
    );
}

/// How a query carries EDNS(0), which is what asks for signatures.
///
/// `pub(crate)` for the same reason [`name_servers`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edns {
    /// No OPT record at all: a plain DNS query.
    None,
    /// An OPT record with the DO bit clear.
    Plain,
    /// An OPT record with the DO bit set, which is a resolver asking for DNSSEC records
    /// (RFC 4035 § 3.2.1).
    DnssecOk,
}

/// One query, framed the way a resolver frames it — with the OPT record, when the row carries
/// one, written as its own octets so what travels is the form a resolver sends rather than
/// anything the emulator composed.
fn query(name: &str, kind: QTYPE, edns: Edns) -> Vec<u8> {
    let mut packet = Packet::new_query(QUERY_ID);
    packet.questions.push(Question::new(
        Name::new(name).expect("a test name"),
        kind,
        QCLASS::CLASS(simple_dns::CLASS::IN),
        false,
    ));
    let mut bytes = packet.build_bytes_vec().expect("the query encodes");
    let flags = match edns {
        Edns::None => return bytes,
        Edns::Plain => 0,
        Edns::DnssecOk => DNSSEC_OK,
    };
    // The OPT record: the root owner name, the OPT type, the payload size where a class
    // stands, the extended flags where a TTL stands, and no options.
    bytes.push(0);
    bytes.extend_from_slice(&OPT_TYPE_CODE.to_be_bytes());
    bytes.extend_from_slice(&CLIENT_UDP_PAYLOAD.to_be_bytes());
    bytes.extend_from_slice(&flags.to_be_bytes());
    bytes.extend_from_slice(&0u16.to_be_bytes());
    // One additional record now stands in the message (RFC 1035 § 4.1.1's ARCOUNT).
    bytes[11] = 1;
    bytes
}

/// What one exchange with a name server came to.
///
/// `pub(crate)` for the same reason [`name_servers`] is.
#[derive(Debug)]
pub(crate) struct Answered {
    pub(crate) code: RCODE,
    pub(crate) authoritative: bool,
    /// The answer section, as the records themselves.
    pub(crate) answers: Vec<simple_dns::ResourceRecord<'static>>,
    /// The owner name and type code of every record of the authority section.
    pub(crate) authority: Vec<(String, u16)>,
    /// Whether the reply's own OPT record echoed the DO bit, and `None` for a reply carrying
    /// no OPT record at all.
    pub(crate) echoed_do: Option<bool>,
}

impl Answered {
    /// The IPv4 addresses the answer section carries, in the order it carries them.
    pub(crate) fn addresses(&self) -> Vec<String> {
        self.answers
            .iter()
            .filter_map(|record| match &record.rdata {
                RData::A(address) => Some(std::net::Ipv4Addr::from(address.address).to_string()),
                _other => None,
            })
            .collect()
    }
    /// The `(flags, public key)` of every DNSKEY record the answer carries.
    fn dnskeys(&self) -> Vec<(u16, Vec<u8>)> {
        self.answers
            .iter()
            .filter_map(|record| match &record.rdata {
                RData::DNSKEY(key) => Some((key.flags, key.public_key.to_vec())),
                _other => None,
            })
            .collect()
    }

    /// Every RRSIG record the answer carries.
    fn signatures(&self) -> Vec<&simple_dns::rdata::RRSIG<'static>> {
        self.answers
            .iter()
            .filter_map(|record| match &record.rdata {
                RData::RRSIG(signature) => Some(signature),
                _other => None,
            })
            .collect()
    }

    /// The TTL every answer record carries, which a signature covers as its original TTL.
    fn ttls(&self) -> Vec<u32> {
        self.answers.iter().map(|record| record.ttl).collect()
    }
}

/// Whether the reply `bytes` ends in an OPT record, and whether that record set the DO bit.
///
/// Read off the octets here rather than through the crate under test: the `simple-dns` reader
/// folds an OPT record into the header and drops the bit, and what this suite is about is the
/// bit a resolver reads on the wire. An OPT record carrying no options is the eleven octets at
/// the end of the message: the root owner name, the type, the payload size, the extended flags
/// and an empty data field.
fn echoed_do(bytes: &[u8]) -> Option<bool> {
    let tail = bytes.get(bytes.len().checked_sub(11)?..)?;
    if tail[0] != 0 || u16::from_be_bytes([tail[1], tail[2]]) != OPT_TYPE_CODE {
        return None;
    }
    let flags = u32::from_be_bytes([tail[5], tail[6], tail[7], tail[8]]);
    Some(flags & DNSSEC_OK != 0)
}

/// Ask the name server published under `host` about `name` of `kind`, exactly as a client
/// following the zone's delegation does.
///
/// `pub(crate)` for the same reason [`name_servers`] is.
pub(crate) fn asked(
    plane: &AuthoritativeDnsPlane,
    case: &str,
    host: &str,
    name: &str,
    kind: QTYPE,
    edns: Edns,
) -> Answered {
    let addresses = plane.name_server_addresses(host);
    let address = *addresses.first().unwrap_or_else(|| {
        panic!("case {case:?}: the published name server {host:?} must resolve to an address")
    });
    let reply = plane
        .reply(address, DNS_PORT, &query(name, kind, edns), &Querier::nowhere())
        .unwrap_or_else(|| {
            panic!("case {case:?}: the server at {address} must answer the query for {name:?}")
        });
    let parsed = Packet::parse(&reply)
        .unwrap_or_else(|error| panic!("case {case:?}: the reply must parse: {error}"));
    assert_eq!(
        parsed.id(),
        QUERY_ID,
        "case {case:?}: the reply must carry the query's own id, got {parsed:?}"
    );
    Answered {
        code: parsed.rcode(),
        authoritative: parsed.has_flags(PacketFlag::AUTHORITATIVE_ANSWER),
        answers: parsed
            .answers
            .iter()
            .map(|record| record.clone().into_owned())
            .collect(),
        authority: parsed
            .name_servers
            .iter()
            .map(|record| {
                (
                    record.name.to_string().trim_end_matches('.').to_string(),
                    u16::from(record.rdata.type_code()),
                )
            })
            .collect(),
        echoed_do: echoed_do(&reply),
    }
}

/// A name in the canonical wire form a signature is computed over: each label's length and its
/// lower-cased octets, ended by the root label (RFC 4034 § 6.2).
///
/// Written here rather than reached from the crate under test, so what the signature is checked
/// against is composed independently of what composed it.
fn wire_name(name: &str) -> Vec<u8> {
    let mut wire = Vec::new();
    for label in name.trim_end_matches('.').split('.') {
        wire.push(u8::try_from(label.len()).expect("a label of a test name is short"));
        wire.extend_from_slice(label.to_ascii_lowercase().as_bytes());
    }
    wire.push(0);
    wire
}

/// The octets an RRSIG over the DNSKEY set `keys` covers, as RFC 4034 § 3.1.8.1 defines them:
/// the signature's own RDATA up to the signature, then each record of the set in canonical form
/// and in ascending order of its data (§ 6.2, § 6.3).
fn signed_material(
    signature: &simple_dns::rdata::RRSIG<'_>,
    apex: &str,
    keys: &[(u16, Vec<u8>)],
) -> Vec<u8> {
    let owner = wire_name(apex);
    let mut message = Vec::new();
    message.extend_from_slice(&signature.type_covered.to_be_bytes());
    message.push(signature.algorithm);
    message.push(signature.labels);
    message.extend_from_slice(&signature.original_ttl.to_be_bytes());
    message.extend_from_slice(&signature.signature_expiration.to_be_bytes());
    message.extend_from_slice(&signature.signature_inception.to_be_bytes());
    message.extend_from_slice(&signature.key_tag.to_be_bytes());
    message.extend_from_slice(&wire_name(&signature.signer_name.to_string()));
    let mut rdatas: Vec<Vec<u8>> = keys
        .iter()
        .map(|(flags, material)| {
            let mut rdata = flags.to_be_bytes().to_vec();
            rdata.push(DNSKEY_PROTOCOL);
            rdata.push(ALGORITHM_ECDSAP256SHA256);
            rdata.extend_from_slice(material);
            rdata
        })
        .collect();
    rdatas.sort_unstable();
    for rdata in &rdatas {
        message.extend_from_slice(&owner);
        message.extend_from_slice(&DNSKEY_TYPE_CODE.to_be_bytes());
        // CLASS IN (RFC 1035 § 3.2.4).
        message.extend_from_slice(&1u16.to_be_bytes());
        message.extend_from_slice(&signature.original_ttl.to_be_bytes());
        message.extend_from_slice(
            &u16::try_from(rdata.len())
                .expect("a DNSKEY's data is short")
                .to_be_bytes(),
        );
        message.extend_from_slice(rdata);
    }
    message
}

/// Whether `signature` is a signature of `message` by the P-256 key whose DNSKEY material is
/// `material` — the check a validating resolver makes, with the maintained library.
fn signature_verifies(material: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let mut point = vec![UNCOMPRESSED_POINT_TAG];
    point.extend_from_slice(material);
    aws_lc_rs::signature::UnparsedPublicKey::new(
        &aws_lc_rs::signature::ECDSA_P256_SHA256_FIXED,
        point,
    )
    .verify(message, signature)
    .is_ok()
}

/// The `(PublicKey material, KeyTag)` of every key `GetDNSSEC` reports for `zone_id`, beside the
/// `ServeSignature` it reports.
async fn reported_keys(
    router: &MultiServiceRouter,
    case: &str,
    zone_id: &str,
) -> (String, Vec<(Vec<u8>, u16)>) {
    let reply = get_dnssec(router, zone_id).await;
    assert_eq!(
        reply.status, 200,
        "case {case:?}: expected 200 from GetDNSSEC, got {} with body {}",
        reply.status, reply.body
    );
    let serve_signature = member(case, &reply, "Status/ServeSignature").to_string();
    let keys = reply.all(&format!("{REPORTED_KEY}/PublicKey"));
    let tags = reply.all(&format!("{REPORTED_KEY}/KeyTag"));
    assert_eq!(
        keys.len(),
        tags.len(),
        "case {case:?}: every reported key carries a PublicKey and a KeyTag; body {}",
        reply.body
    );
    let reported = keys
        .into_iter()
        .zip(tags)
        .map(|(key, tag)| {
            let material = aws_smithy_types::base64::decode(key)
                .unwrap_or_else(|error| panic!("case {case:?}: PublicKey is base64: {error}"));
            let tag: u16 = tag
                .parse()
                .unwrap_or_else(|_| panic!("case {case:?}: KeyTag is a number, got {tag:?}"));
            (material, tag)
        })
        .collect();
    (serve_signature, reported)
}

/// Put `zone_id` into signing state over one new customer managed key, and answer that key's
/// ARN.
async fn start_signing(
    router: &MultiServiceRouter,
    case: &str,
    zone_id: &str,
    key_name: &str,
) -> String {
    let kms_arn = create_signing_kms_key(router, case).await;
    create_ksk_ok(router, case, zone_id, key_name, KEY_ACTIVE, &kms_arn).await;
    let enabled = enable_dnssec(router, zone_id).await;
    assert_eq!(
        enabled.status, 200,
        "case {case:?}: expected 200 from EnableHostedZoneDNSSEC, got {} with body {}",
        enabled.status, enabled.body
    );
    kms_arn
}

/// RULE: while a zone is not signing, an apex `DNSKEY` query is answered authoritatively and
/// negatively — `NOERROR` with the AA bit set, no answer record and the zone's own apex `SOA` in
/// the authority section — whatever the query asked for with EDNS(0) and whichever of the
/// published name servers is asked.
///
/// The rows span the states that are not signing: a zone that has no key-signing key, one that
/// has an `ACTIVE` key but has not been told to sign, and one that signed and was disabled
/// again.
#[tokio::test]
async fn a_zone_that_is_not_signing_answers_the_apex_dnskey_query_with_no_data() {
    let (router, engine) = emulator_with_store();
    let zone = "signed.example.com";
    let (zone_id, hosts) = delegated_zone(&router, zone, "dnssec-wire-unsigned").await;
    let plane = name_servers(&engine);

    // (case, how the query carries EDNS(0))
    let forms: &[(&str, Edns)] = &[
        ("a query with no OPT record", Edns::None),
        ("a query whose OPT record clears the DO bit", Edns::Plain),
        ("a query asking for DNSSEC records", Edns::DnssecOk),
    ];
    // The states that are NOT signing, each reached through the API and asked in turn.
    for state in [
        "no key-signing key at all",
        "an ACTIVE key, not yet signing",
        "signing enabled and disabled again",
    ] {
        match state {
            "an ACTIVE key, not yet signing" => {
                let kms_arn = create_signing_kms_key(&router, state).await;
                create_ksk_ok(&router, state, &zone_id, "keyed", KEY_ACTIVE, &kms_arn).await;
            }
            "signing enabled and disabled again" => {
                let enabled = enable_dnssec(&router, &zone_id).await;
                assert_eq!(
                    enabled.status, 200,
                    "case {state:?}: enabling signing must be served, got {} with body {}",
                    enabled.status, enabled.body
                );
                let disabled = disable_dnssec(&router, &zone_id).await;
                assert_eq!(
                    disabled.status, 200,
                    "case {state:?}: disabling signing must be served, got {} with body {}",
                    disabled.status, disabled.body
                );
            }
            _first => {}
        }
        // The state is read back through the API rather than assumed.
        let (serve_signature, _keys) = reported_keys(&router, state, &zone_id).await;
        assert_ne!(
            serve_signature, SIGNING,
            "case {state:?}: the zone must not report itself signing, got {serve_signature:?}"
        );
        for (form, edns) in forms {
            for host in &hosts {
                let case = format!("{state}, {form}, asked of {host}");
                let answered = asked(&plane, &case, host, zone, QTYPE::TYPE(TYPE::DNSKEY), *edns);
                assert_eq!(
                    answered.code,
                    RCODE::NoError,
                    "case {case:?}: expected NOERROR, got {answered:?}"
                );
                assert!(
                    answered.authoritative,
                    "case {case:?}: the zone's own name server answers with authority, got \
                     {answered:?}"
                );
                assert!(
                    answered.answers.is_empty(),
                    "case {case:?}: a zone that is not signing publishes no key, got {answered:?}"
                );
                let soa: Vec<&String> = answered
                    .authority
                    .iter()
                    .filter(|(_name, kind)| *kind == SOA_TYPE_CODE)
                    .map(|(name, _kind)| name)
                    .collect();
                assert_eq!(
                    soa,
                    vec![&zone.to_string()],
                    "case {case:?}: the negative answer carries the zone's own SOA, got \
                     {answered:?}"
                );
            }
        }
    }
}

/// RULE: a `DNSKEY` question at a name that is not the zone's apex is answered the way any other
/// type the name does not carry is — the name's own existence decides — and a name under no
/// public zone of this account is refused.
#[tokio::test]
async fn a_dnskey_question_away_from_the_apex_is_answered_by_the_name_itself() {
    let (router, engine) = emulator_with_store();
    let zone = "signed.example.com";
    let (zone_id, hosts) = delegated_zone(&router, zone, "dnssec-wire-names").await;
    publish(&router, &zone_id, &PUBLISHED_ADDRESS).await;
    start_signing(&router, "a signing zone", &zone_id, "apexkey").await;
    let plane = name_servers(&engine);

    // (case, the name asked about, the response code, whether the zone's SOA stands in the
    // authority section)
    let rows: &[(&str, &str, RCODE, bool)] = &[
        (
            "a name of the zone holding another type",
            PUBLISHED_ADDRESS.name,
            RCODE::NoError,
            true,
        ),
        (
            "a name the zone holds nothing at",
            "ghost.signed.example.com",
            RCODE::NameError,
            true,
        ),
        (
            "a name under no public zone of this account",
            "www.example.net",
            RCODE::Refused,
            false,
        ),
    ];
    for (case, name, code, carries_soa) in rows {
        let answered = asked(
            &plane,
            case,
            &hosts[0],
            name,
            QTYPE::TYPE(TYPE::DNSKEY),
            Edns::DnssecOk,
        );
        assert_eq!(
            answered.code, *code,
            "case {case:?}: expected {code:?}, got {answered:?}"
        );
        assert!(
            answered.answers.is_empty(),
            "case {case:?}: the key set stands at the apex alone, got {answered:?}"
        );
        let soa = answered
            .authority
            .iter()
            .any(|(_name, kind)| *kind == SOA_TYPE_CODE);
        assert_eq!(
            soa, *carries_soa,
            "case {case:?}: expected the zone's SOA in the authority section: {carries_soa}, got \
             {answered:?}"
        );
    }
}

/// RULE: a signing zone answers the apex `DNSKEY` query with the key set it publishes — one key
/// per key-signing key in use, carrying what `GetDNSSEC` reports for it, beside the zone-signing
/// key — and with an `RRSIG` over that very set for a resolver that set the DO bit, echoing the
/// bit in the reply's OPT record. A query that did not set it is answered with the key records
/// alone.
///
/// The rows span the three EDNS(0) forms a query takes and all four published name servers, and
/// the signature is verified against the public key the API reports, over the canonical form of
/// the set the answer carried — the check a validating resolver makes.
#[tokio::test]
async fn a_signing_zone_publishes_its_key_set_and_signs_it() {
    let (router, engine) = emulator_with_store();
    let zone = "signed.example.com";
    let (zone_id, hosts) = delegated_zone(&router, zone, "dnssec-wire-signing").await;
    start_signing(&router, "one key in use", &zone_id, "primarykey").await;
    let plane = name_servers(&engine);

    let (serve_signature, reported) = reported_keys(&router, "one key in use", &zone_id).await;
    assert_eq!(
        serve_signature, SIGNING,
        "the zone must report itself signing, got {serve_signature:?}"
    );
    assert_eq!(
        reported.len(),
        1,
        "the zone holds the one key-signing key it was given, got {reported:?}"
    );

    // (case, how the query carries EDNS(0), whether signatures are asked for, what the OPT
    // record of the reply must say)
    let forms: &[(&str, Edns, bool, Option<bool>)] = &[
        ("no OPT record", Edns::None, false, None),
        (
            "an OPT record with the DO bit clear",
            Edns::Plain,
            false,
            Some(false),
        ),
        (
            "an OPT record asking for DNSSEC records",
            Edns::DnssecOk,
            true,
            Some(true),
        ),
    ];
    for (form, edns, signed, opt) in forms {
        for host in &hosts {
            let case = format!("{form}, asked of {host}");
            let answered = asked(&plane, &case, host, zone, QTYPE::TYPE(TYPE::DNSKEY), *edns);
            assert_eq!(
                answered.code,
                RCODE::NoError,
                "case {case:?}: expected NOERROR, got {answered:?}"
            );
            assert!(
                answered.authoritative,
                "case {case:?}: the answer comes with the zone's authority, got {answered:?}"
            );
            assert_eq!(
                answered.echoed_do, *opt,
                "case {case:?}: expected the reply's OPT record to say {opt:?}, got {answered:?}"
            );
            let keys = answered.dnskeys();
            let flags: Vec<u16> = keys.iter().map(|(flags, _material)| *flags).collect();
            assert_eq!(
                flags,
                vec![KSK_FLAGS, ZSK_FLAGS],
                "case {case:?}: the set is the key-signing key and the zone-signing key, got \
                 {answered:?}"
            );
            for (flags, material) in &keys {
                assert_eq!(
                    material.len(),
                    COORDINATE_PAIR_OCTETS,
                    "case {case:?}: the key published under {flags} carries a P-256 point, got \
                     {} octets",
                    material.len()
                );
            }
            assert_eq!(
                keys[0].1, reported[0].0,
                "case {case:?}: the published key-signing key is the key the API reports, got \
                 {answered:?}"
            );
            assert_ne!(
                keys[0].1, keys[1].1,
                "case {case:?}: the zone-signing key is a key of its own, got {answered:?}"
            );
            let records: Vec<(u16, u8, u8)> = answered
                .answers
                .iter()
                .filter_map(|record| match &record.rdata {
                    RData::DNSKEY(key) => Some((key.flags, key.protocol, key.algorithm)),
                    _other => None,
                })
                .collect();
            for (flags, protocol, algorithm) in &records {
                assert_eq!(
                    (*protocol, *algorithm),
                    (DNSKEY_PROTOCOL, ALGORITHM_ECDSAP256SHA256),
                    "case {case:?}: the key published under {flags} carries the protocol and \
                     algorithm of a signing zone, got {records:?}"
                );
            }
            let signatures = answered.signatures();
            if !*signed {
                assert!(
                    signatures.is_empty(),
                    "case {case:?}: a query that did not ask for signatures is answered with the \
                     keys alone, got {answered:?}"
                );
                continue;
            }
            assert_eq!(
                signatures.len(),
                reported.len(),
                "case {case:?}: one signature per key-signing key in use, got {answered:?}"
            );
            for signature in &signatures {
                assert_eq!(
                    (
                        signature.type_covered,
                        signature.algorithm,
                        signature.key_tag,
                        signature.signer_name.to_string().trim_end_matches('.').to_string(),
                    ),
                    (
                        DNSKEY_TYPE_CODE,
                        ALGORITHM_ECDSAP256SHA256,
                        reported[0].1,
                        zone.to_string(),
                    ),
                    "case {case:?}: the signature covers the key set, is signed by the apex and \
                     names the key tag the API reports, got {answered:?}"
                );
                assert!(
                    signature.signature_inception < signature.signature_expiration,
                    "case {case:?}: the signature's validity window opens before it closes, got \
                     {signature:?}"
                );
                assert!(
                    answered
                        .ttls()
                        .iter()
                        .all(|ttl| *ttl == signature.original_ttl),
                    "case {case:?}: the signature covers the TTL the answer carries, got \
                     {answered:?}"
                );
                let message = signed_material(signature, zone, &keys);
                assert!(
                    signature_verifies(&reported[0].0, &message, &signature.signature),
                    "case {case:?}: the signature must verify under the public key the API \
                     reports, got {signature:?}"
                );
            }
        }
    }
}

/// RULE: the published set follows the keys the zone holds, so a SECOND key-signing key put into
/// use is published beside the first and signs the set as well — one signature per key in use,
/// each verifying under its own public key.
#[tokio::test]
async fn a_second_key_signing_key_in_use_is_published_and_signs_the_set() {
    let (router, engine) = emulator_with_store();
    let zone = "signed.example.com";
    let (zone_id, hosts) = delegated_zone(&router, zone, "dnssec-wire-two-keys").await;
    start_signing(&router, "the first key", &zone_id, "firstkey").await;
    let second_arn = create_signing_kms_key(&router, "the second key").await;
    create_ksk_ok(
        &router,
        "the second key",
        &zone_id,
        "secondkey",
        KEY_ACTIVE,
        &second_arn,
    )
    .await;
    let plane = name_servers(&engine);

    let (serve_signature, reported) = reported_keys(&router, "two keys in use", &zone_id).await;
    assert_eq!(
        serve_signature, SIGNING,
        "the zone must still report itself signing, got {serve_signature:?}"
    );
    assert_eq!(
        reported.len(),
        2,
        "the zone now holds two key-signing keys, got {reported:?}"
    );

    let case = "two keys in use";
    let answered = asked(
        &plane,
        case,
        &hosts[0],
        zone,
        QTYPE::TYPE(TYPE::DNSKEY),
        Edns::DnssecOk,
    );
    let keys = answered.dnskeys();
    assert_eq!(
        keys.iter().map(|(flags, _)| *flags).collect::<Vec<u16>>(),
        vec![KSK_FLAGS, KSK_FLAGS, ZSK_FLAGS],
        "case {case:?}: both keys in use are published beside the zone-signing key, got \
         {answered:?}"
    );
    let signatures = answered.signatures();
    assert_eq!(
        signatures.len(),
        2,
        "case {case:?}: each key in use signs the set, got {answered:?}"
    );
    for (material, key_tag) in &reported {
        let signature = signatures
            .iter()
            .find(|signature| signature.key_tag == *key_tag)
            .unwrap_or_else(|| {
                panic!("case {case:?}: the set must carry a signature by key tag {key_tag}: {answered:?}")
            });
        let message = signed_material(signature, zone, &keys);
        assert!(
            signature_verifies(material, &message, &signature.signature),
            "case {case:?}: the signature by key tag {key_tag} must verify under that key's own \
             public key, got {signature:?}"
        );
    }
}
