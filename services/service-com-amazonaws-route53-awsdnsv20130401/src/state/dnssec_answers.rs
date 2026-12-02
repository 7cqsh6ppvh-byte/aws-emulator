// SPDX-License-Identifier: CC0-1.0

//! The DNSSEC a hosted zone publishes ON THE WIRE: the key set its apex answers a
//! `DNSKEY` query with, the signature over that set, and the EDNS(0) reading that
//! says whether the resolver asked for signatures at all.
//!
//! The control plane holds a zone's DNSSEC as records — the key-signing keys
//! `CreateKeySigningKey` adds and the signing switch `EnableHostedZoneDNSSEC`
//! turns on, which `GetDNSSEC` reports — but a resolver reads it from the zone's
//! own name servers, as the `DNSKEY` RRset at the apex and the `RRSIG` records
//! over it. This module is that reading: one DNSKEY record per key the zone
//! publishes, computed from the key material the control plane already holds, and
//! one RRSIG per key-signing key in use, computed over the canonical form of that
//! very RRset (RFC 4034 § 3.1.8.1).
//!
//! What the zone publishes follows from its own state and nothing else:
//!
//! * a zone that is not signing publishes NO key at all, which is the empty
//!   `DNSKEY` RRset a resolver reads as "this zone has no key-signing key"
//!   (`DNSSECStatus$ServeSignature`'s `NOT_SIGNING`);
//! * a signing zone publishes each key-signing key that is `ACTIVE` ("the KSK is
//!   being used for signing", `KeySigningKey$Status`), with the flags
//!   [`signing_key::KEY_SIGNING_KEY_FLAG`] a KSK is reported under, beside the
//!   zone-signing key the zone signs its record sets with
//!   ([`ZONE_SIGNING_KEY_FLAG`]);
//! * the signature is made with the PRIVATE half of the customer managed key the
//!   KSK names, which stays in Key Management Service
//!   ([`signing_key::dnssec_signature`]) — so an RRSIG this zone publishes is a
//!   signature that key really made, and a zone whose key is no longer usable
//!   publishes none.
//!
//! The DO bit is what a resolver asks for those signatures with — "the DO bit of
//! the query's OPT record" (RFC 4035 § 3.2.1) — and the `simple-dns` reader folds
//! an OPT record into the header without that bit, so it is read off the query's
//! own octets here ([`edns_request`]) and echoed in the OPT record the reply
//! carries ([`opt_answer`]).

use ::std::borrow::Cow;
use ::std::time::{Duration, SystemTime, UNIX_EPOCH};

use ::simple_dns::rdata::{RData, DNSKEY, OPT, RRSIG};
use ::simple_dns::{Name, ResourceRecord, CLASS};

use super::{dns_wire_name, signing_key, StoredZone, SIGNING_KEY_STATUS_ACTIVE};

/// The type code of a `DNSKEY` record (RFC 4034 § 2), which is both the question
/// a resolver asks the key set with and the type an RRSIG over that set covers.
pub const DNSKEY_TYPE_CODE: u16 = 48;

/// The type code of an `OPT` pseudo-record, the EDNS(0) record a query carries
/// its DO bit in (RFC 6891 § 6.1.1).
const OPT_TYPE_CODE: u16 = 41;

/// The `flags` of the ZONE-SIGNING key a signing zone publishes beside its
/// key-signing keys: the Zone Key bit alone (RFC 4034 § 2.1.1), where a KSK sets
/// the Secure Entry Point bit as well and is therefore published under
/// [`signing_key::KEY_SIGNING_KEY_FLAG`] (RFC 3757).
pub const ZONE_SIGNING_KEY_FLAG: u16 = 256;

/// The DO bit inside an OPT record's TTL field: "the DO bit of the query's OPT
/// record" a resolver sets to say it "understands DNSSEC" (RFC 3225 § 3,
/// RFC 4035 § 3.2.1), which is bit 15 of the extended flags half of that field.
const DNSSEC_OK: u32 = 0x0000_8000;

/// The UDP payload size the OPT record of a reply advertises: "UDP packet size
/// supported by the responder" (RFC 6891 § 6.2.3's `requestor's UDP payload
/// size` field, which a responder fills with its own). 4096 octets is what a
/// name server serving signed answers advertises, since a signed answer is
/// larger than the 512 octets plain DNS is bounded by.
const ADVERTISED_UDP_PAYLOAD: u16 = 4096;

/// The EDNS version a reply states, which is version 0 — the only one defined
/// (RFC 6891 § 6.1.3).
const EDNS_VERSION: u8 = 0;

/// The TTL the key set is published for, which is also the `original_ttl` the
/// signature over it covers (RFC 4034 § 3.1.3).
///
/// This emulator's own choice, one hour, and the one place it is chosen: the
/// value has to be the same in the published records and inside the signature,
/// or the signature covers a TTL the answer does not carry.
pub const DNSKEY_ANSWER_TTL: u32 = 3600;

/// How far before the present a signature's inception is set, so a resolver
/// whose clock runs a little ahead of this emulator's still finds the signature
/// already valid (RFC 4034 § 3.1.5's `Signature Inception`). This emulator's own
/// choice.
const SIGNATURE_BACKDATE: Duration = Duration::from_secs(60 * 60);

/// How long a signature stays valid from the moment it is made (RFC 4034
/// § 3.1.4's `Signature Expiration`). This emulator's own choice; a zone's
/// signatures are computed per answer, so what it bounds is how long a resolver
/// may cache one.
const SIGNATURE_VALIDITY: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How many octets a DNS message header takes (RFC 1035 § 4.1.1).
const HEADER_OCTETS: usize = 12;

/// How many octets follow a question's name: its type and its class
/// (RFC 1035 § 4.1.2).
const QUESTION_TAIL_OCTETS: usize = 4;

/// How many octets follow a record's name before its data: type, class, TTL and
/// the data's own length (RFC 1035 § 4.1.3).
const RECORD_TAIL_OCTETS: usize = 10;

/// The two high bits that mark a name LABEL as a pointer into the message rather
/// than as octets of its own (RFC 1035 § 4.1.4).
const COMPRESSION_MASK: u8 = 0b1100_0000;

/// How many labels of one name are walked over before the walk gives up: a name
/// is at most 255 octets, so no well-formed one carries more labels than this,
/// and a message that points a label at itself costs this many steps rather than
/// spinning.
const MAX_NAME_LABELS: usize = 128;

/// What one query's EDNS(0) OPT record says.
#[derive(Debug, Clone, Copy, Default)]
pub struct EdnsRequest {
    /// Whether the query carried an OPT record at all: "if an OPT record is
    /// present in a received request, responders MUST include an OPT record in
    /// their respective responses" (RFC 6891 § 6.1.1).
    pub present: bool,
    /// Whether that record set the DO bit, which is the resolver asking for the
    /// signatures of a signed zone ([`DNSSEC_OK`]).
    pub dnssec_ok: bool,
}

/// What the query `message` says about EDNS(0), read off its own octets.
///
/// The `simple-dns` reader lifts an OPT record out of the additional section and
/// keeps only its version and payload size, so the DO bit is not readable
/// through it; this walk reaches that one field by stepping over the sections
/// ahead of it. A message whose sections do not add up carries no readable OPT
/// record, which is the same answer as a message that carries none.
#[must_use]
pub fn edns_request(message: &[u8]) -> EdnsRequest {
    opt_in_message(message).unwrap_or_default()
}

/// The OPT record of `message`, or `None` for a message that carries none or
/// cannot be walked.
fn opt_in_message(message: &[u8]) -> Option<EdnsRequest> {
    let header = message.get(..HEADER_OCTETS)?;
    let count = |at: usize| usize::from(u16::from_be_bytes([header[at], header[at + 1]]));
    let questions = count(4);
    let records_ahead = count(6) + count(8);
    let additional = count(10);
    let mut at = HEADER_OCTETS;
    for _ in 0..questions {
        at = skip_name(message, at)?.checked_add(QUESTION_TAIL_OCTETS)?;
    }
    for _ in 0..records_ahead {
        at = skip_record(message, at)?;
    }
    for _ in 0..additional {
        let after_name = skip_name(message, at)?;
        let kind = u16::from_be_bytes([
            *message.get(after_name)?,
            *message.get(after_name.checked_add(1)?)?,
        ]);
        if kind == OPT_TYPE_CODE {
            // The extended RCODE and flags of an OPT record stand where every
            // other record carries its TTL (RFC 6891 § 6.1.3).
            let flags = message.get(after_name.checked_add(4)?..after_name.checked_add(8)?)?;
            let flags = u32::from_be_bytes([flags[0], flags[1], flags[2], flags[3]]);
            return Some(EdnsRequest {
                present: true,
                dnssec_ok: flags & DNSSEC_OK != 0,
            });
        }
        at = skip_record(message, at)?;
    }
    None
}

/// Where the name starting at `at` in `message` ends.
fn skip_name(message: &[u8], mut at: usize) -> Option<usize> {
    for _ in 0..MAX_NAME_LABELS {
        let length = *message.get(at)?;
        // A pointer is the whole of the rest of the name, in two octets.
        if length & COMPRESSION_MASK == COMPRESSION_MASK {
            return at.checked_add(2);
        }
        at = at.checked_add(1)?.checked_add(usize::from(length))?;
        if length == 0 {
            return Some(at);
        }
    }
    None
}

/// Where the resource record starting at `at` in `message` ends.
fn skip_record(message: &[u8], at: usize) -> Option<usize> {
    let after_name = skip_name(message, at)?;
    let length = message.get(after_name.checked_add(8)?..after_name.checked_add(10)?)?;
    let data = usize::from(u16::from_be_bytes([length[0], length[1]]));
    after_name
        .checked_add(RECORD_TAIL_OCTETS)?
        .checked_add(data)
}

/// The OPT record a reply to a query carrying `request` answers with, and `None`
/// for a query that carried no OPT record of its own (RFC 6891 § 6.1.1).
///
/// It echoes the DO bit the query set, which is how a resolver reads that the
/// server understood its DNSSEC request (RFC 3225 § 3), and advertises this
/// server's own payload size ([`ADVERTISED_UDP_PAYLOAD`]).
#[must_use]
pub fn opt_answer(request: EdnsRequest) -> Option<ResourceRecord<'static>> {
    if !request.present {
        return None;
    }
    let flags = if request.dnssec_ok { DNSSEC_OK } else { 0 };
    Some(ResourceRecord::new(
        // An OPT record's owner name is the root (RFC 6891 § 6.1.2).
        Name::new(".").ok()?.into_owned(),
        CLASS::IN,
        flags,
        RData::OPT(OPT {
            opt_codes: Vec::new(),
            udp_packet_size: ADVERTISED_UDP_PAYLOAD,
            version: EDNS_VERSION,
        }),
    ))
}

/// One key of the set a signing zone publishes at its apex.
#[derive(Debug, Clone)]
pub struct PublishedKey {
    /// The DNSKEY flags this key is published under: a key-signing key's
    /// ([`signing_key::KEY_SIGNING_KEY_FLAG`]) or the zone-signing key's
    /// ([`ZONE_SIGNING_KEY_FLAG`]).
    pub flags: u16,
    /// The key material itself: the two coordinates of the public point, which
    /// is what a DNSKEY carries for this algorithm (RFC 6605 § 4).
    pub material: Vec<u8>,
}

impl PublishedKey {
    /// The RDATA of this key's DNSKEY record: flags, protocol, algorithm, key
    /// (RFC 4034 § 2.1).
    fn rdata(&self) -> Vec<u8> {
        let mut rdata = Vec::with_capacity(4 + self.material.len());
        rdata.extend_from_slice(&self.flags.to_be_bytes());
        rdata.push(signing_key::DNSKEY_PROTOCOL);
        rdata.push(signing_key::SIGNING_ALGORITHM_TYPE);
        rdata.extend_from_slice(&self.material);
        rdata
    }

    /// The answer record this key is carried in, owned by `apex`.
    fn to_record(&self, apex: &str) -> Option<ResourceRecord<'static>> {
        Some(ResourceRecord::new(
            Name::new(apex).ok()?.into_owned(),
            CLASS::IN,
            DNSKEY_ANSWER_TTL,
            RData::DNSKEY(DNSKEY {
                flags: self.flags,
                protocol: signing_key::DNSKEY_PROTOCOL,
                algorithm: signing_key::SIGNING_ALGORITHM_TYPE,
                public_key: Cow::Owned(self.material.clone()),
            }),
        ))
    }
}

/// The key set `zone` publishes at its apex right now, in the order the answer
/// carries it: the key-signing keys in use, then the zone-signing key.
///
/// EMPTY for a zone that is not signing: "DNSSEC signing and
/// authenticating-denial-of-existence is not enabled for the hosted zone"
/// (`DNSSECStatus$ServeSignature`'s `NOT_SIGNING`) is a zone whose apex holds no
/// DNSKEY record, which is what a resolver reads as an unsigned zone. A signing
/// zone publishes the keys it signs with, so a KSK that is not `ACTIVE` is not
/// among them, and neither is one whose key material this store cannot read.
#[must_use]
pub fn published_key_set(zone: &StoredZone) -> Vec<PublishedKey> {
    if !zone.dnssec_signing_enabled {
        return Vec::new();
    }
    let mut keys: Vec<PublishedKey> = zone
        .key_signing_keys
        .values()
        .filter(|ksk| ksk.status.as_deref() == Some(SIGNING_KEY_STATUS_ACTIVE))
        .filter_map(|ksk| {
            Some(PublishedKey {
                flags: signing_key::KEY_SIGNING_KEY_FLAG,
                material: ::aws_smithy_types::base64::decode(ksk.public_key.as_deref()?).ok()?,
            })
        })
        .collect();
    if let Some(zsk) = zone.zone_signing_key.as_ref() {
        keys.push(PublishedKey {
            flags: ZONE_SIGNING_KEY_FLAG,
            material: zsk.material.clone(),
        });
    }
    keys
}

/// The DNSKEY records a `DNSKEY` query at the apex of `zone` is answered with:
/// one per key the zone publishes ([`published_key_set`]).
#[must_use]
pub fn dnskey_records(zone: &StoredZone) -> Vec<ResourceRecord<'static>> {
    published_key_set(zone)
        .iter()
        .filter_map(|key| key.to_record(&zone.name))
        .collect()
}

/// A signature over a zone's DNSKEY RRset that is still waiting for the private
/// half of the key to make it.
///
/// The bytes a signature covers are computed from the zone alone, and the key
/// that signs them lives in another service's store, so the two steps are
/// separate: this carries everything the RRSIG record needs beside the signature
/// itself, and [`PendingSignature::into_record`] closes it once the key has
/// signed ([`signing_key::dnssec_signature`]).
#[derive(Debug, Clone)]
pub struct PendingSignature {
    /// The customer managed key whose private half signs this set
    /// (`KeySigningKey$KmsArn`).
    kms_arn: String,
    /// The zone's apex: the owner of the RRset, and the `signer_name` of the
    /// RRSIG (RFC 4034 § 3.1.7).
    apex: String,
    /// The key tag of the DNSKEY this signature is validated with
    /// (`KeySigningKey$KeyTag`, RFC 4034 § 3.1.6).
    key_tag: u16,
    /// The number of labels in the RRset's owner name (RFC 4034 § 3.1.3).
    labels: u8,
    /// See [`SIGNATURE_BACKDATE`].
    inception: u32,
    /// See [`SIGNATURE_VALIDITY`].
    expiration: u32,
    /// The octets the signature is computed over (RFC 4034 § 3.1.8.1).
    signed: Vec<u8>,
}

impl PendingSignature {
    /// The customer managed key that signs this set.
    #[must_use]
    pub fn kms_arn(&self) -> &str {
        &self.kms_arn
    }

    /// The octets to sign.
    #[must_use]
    pub fn signed_material(&self) -> &[u8] {
        &self.signed
    }

    /// The RRSIG record this signature is carried in, once `signature` has been
    /// made over [`PendingSignature::signed_material`].
    #[must_use]
    pub fn into_record(self, signature: Vec<u8>) -> Option<ResourceRecord<'static>> {
        let owner = Name::new(&self.apex).ok()?.into_owned();
        let signer = Name::new(&self.apex).ok()?.into_owned();
        Some(ResourceRecord::new(
            owner,
            CLASS::IN,
            DNSKEY_ANSWER_TTL,
            RData::RRSIG(RRSIG {
                type_covered: DNSKEY_TYPE_CODE,
                algorithm: signing_key::SIGNING_ALGORITHM_TYPE,
                labels: self.labels,
                original_ttl: DNSKEY_ANSWER_TTL,
                signature_expiration: self.expiration,
                signature_inception: self.inception,
                key_tag: self.key_tag,
                signer_name: signer,
                signature: Cow::Owned(signature),
            }),
        ))
    }
}

/// The signatures over the DNSKEY RRset of `zone` a resolver that set the DO bit
/// is answered with: one per key-signing key in use, each over the canonical form
/// of the set the answer carries.
///
/// EMPTY for a zone publishing no key set at all, and for one whose keys name no
/// customer managed key to sign with: a signature is something a key made, so a
/// zone with nothing to sign with publishes none rather than an RRSIG nothing
/// signed.
#[must_use]
pub fn pending_signatures(zone: &StoredZone) -> Vec<PendingSignature> {
    let keys = published_key_set(zone);
    if keys.is_empty() {
        return Vec::new();
    }
    let apex_wire = dns_wire_name(&zone.name);
    let labels = label_count(&apex_wire);
    let (inception, expiration) = signature_window();
    zone.key_signing_keys
        .values()
        .filter(|ksk| ksk.status.as_deref() == Some(SIGNING_KEY_STATUS_ACTIVE))
        .filter_map(|ksk| {
            let kms_arn = ksk.kms_arn.clone()?;
            let key_tag = u16::try_from(ksk.key_tag).ok()?;
            let mut signed = rrsig_rdata_prefix(labels, inception, expiration, key_tag, &apex_wire);
            signed.extend_from_slice(&canonical_rrset(&apex_wire, &keys));
            Some(PendingSignature {
                kms_arn,
                apex: zone.name.clone(),
                key_tag,
                labels,
                inception,
                expiration,
                signed,
            })
        })
        .collect()
}

/// The RRSIG RDATA a signature covers, up to but not including the signature
/// itself (RFC 4034 § 3.1.8.1's `RRSIG_RDATA`).
fn rrsig_rdata_prefix(
    labels: u8,
    inception: u32,
    expiration: u32,
    key_tag: u16,
    signer_wire: &[u8],
) -> Vec<u8> {
    let mut rdata = Vec::with_capacity(18 + signer_wire.len());
    rdata.extend_from_slice(&DNSKEY_TYPE_CODE.to_be_bytes());
    rdata.push(signing_key::SIGNING_ALGORITHM_TYPE);
    rdata.push(labels);
    rdata.extend_from_slice(&DNSKEY_ANSWER_TTL.to_be_bytes());
    rdata.extend_from_slice(&expiration.to_be_bytes());
    rdata.extend_from_slice(&inception.to_be_bytes());
    rdata.extend_from_slice(&key_tag.to_be_bytes());
    rdata.extend_from_slice(signer_wire);
    rdata
}

/// The canonical form of the DNSKEY RRset `keys` owned by `owner_wire`: each
/// record as owner name, type, class, original TTL, data length and data, in
/// ascending order of that data (RFC 4034 § 6.2, § 6.3).
fn canonical_rrset(owner_wire: &[u8], keys: &[PublishedKey]) -> Vec<u8> {
    let mut rdatas: Vec<Vec<u8>> = keys.iter().map(PublishedKey::rdata).collect();
    rdatas.sort_unstable();
    rdatas.dedup();
    let mut canonical = Vec::new();
    for rdata in &rdatas {
        canonical.extend_from_slice(owner_wire);
        canonical.extend_from_slice(&DNSKEY_TYPE_CODE.to_be_bytes());
        canonical.extend_from_slice(&(CLASS::IN as u16).to_be_bytes());
        canonical.extend_from_slice(&DNSKEY_ANSWER_TTL.to_be_bytes());
        // A DNSKEY's RDATA is far shorter than the field can hold.
        let length = u16::try_from(rdata.len()).unwrap_or(u16::MAX);
        canonical.extend_from_slice(&length.to_be_bytes());
        canonical.extend_from_slice(rdata);
    }
    canonical
}

/// The validity window a signature made now carries, as the seconds-since-epoch
/// pair the RRSIG fields are counted in ([`SIGNATURE_BACKDATE`],
/// [`SIGNATURE_VALIDITY`]).
fn signature_window() -> (u32, u32) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let inception = u32::try_from(now.saturating_sub(SIGNATURE_BACKDATE).as_secs())
        .unwrap_or(u32::MAX);
    let expiration = u32::try_from(now.saturating_add(SIGNATURE_VALIDITY).as_secs())
        .unwrap_or(u32::MAX);
    (inception, expiration)
}

/// How many labels the name whose wire form is `wire` carries, not counting the
/// root label (RFC 4034 § 3.1.3's `Labels`).
fn label_count(wire: &[u8]) -> u8 {
    let mut labels: u8 = 0;
    let mut at = 0usize;
    while let Some(&length) = wire.get(at) {
        if length == 0 {
            break;
        }
        labels = labels.saturating_add(1);
        at += 1 + usize::from(length);
    }
    labels
}

/// The ZONE-SIGNING key a zone signs its own record sets with: the key pair
/// Route 53 holds for the zone itself, as opposed to the key-signing keys whose
/// private halves stay in Key Management Service.
///
/// "Route 53 uses the KSK to sign the DNSKEY record set and a zone-signing key
/// (ZSK) to sign the rest of the zone", so a signing zone publishes a ZSK of its
/// own beside its KSKs. It is minted when the zone starts signing
/// ([`ZoneSigningKey::mint`]) and kept from then on, so the key a zone publishes
/// does not change under a resolver that has cached it.
#[derive(Clone)]
pub struct ZoneSigningKey {
    /// The PKCS#8 private key, which never leaves this store: it is what signs,
    /// and nothing reports it.
    private_key_pkcs8: Vec<u8>,
    /// The DNSKEY key material of its public half: the coordinates of the public
    /// point (RFC 6605 § 4).
    pub material: Vec<u8>,
}

/// Written by hand rather than derived: the private half must not be formattable
/// — a derived `Debug` would carry it into any diagnostic that formats the zone
/// this key is held on. What is diagnosable here is that the zone HAS a key pair.
impl ::std::fmt::Debug for ZoneSigningKey {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("ZoneSigningKey")
            .field("material", &self.material)
            .finish_non_exhaustive()
    }
}

impl ZoneSigningKey {
    /// A newly generated zone-signing key pair, or `None` when the library
    /// refused to generate one.
    ///
    /// The pair is an ECDSA P-256 pair, the algorithm a Route 53 signing zone
    /// uses (`KeySigningKey$SigningAlgorithmType`'s number 13,
    /// ECDSAP256SHA256), generated by the maintained library rather than drawn
    /// here.
    #[must_use]
    pub fn mint() -> Option<Self> {
        use ::aws_lc_rs::encoding::AsDer as _;
        use ::aws_lc_rs::signature::KeyPair as _;

        let pair = ::aws_lc_rs::signature::EcdsaKeyPair::generate(
            &::aws_lc_rs::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
        )
        .ok()?;
        let material = signing_key::dnskey_key_material(pair.public_key().as_der().ok()?.as_ref())?;
        Some(Self {
            private_key_pkcs8: pair.to_pkcs8v1().ok()?.as_ref().to_vec(),
            material,
        })
    }

    /// The PKCS#8 private half, for the signature this key makes.
    #[must_use]
    pub fn private_key_pkcs8(&self) -> &[u8] {
        &self.private_key_pkcs8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One query's octets, as a client frames them: a header, one question, and
    /// the additional records given.
    fn query(additional: &[Vec<u8>]) -> Vec<u8> {
        let mut message = vec![0x12, 0x34, 0x01, 0x00];
        message.extend_from_slice(&1u16.to_be_bytes());
        message.extend_from_slice(&0u16.to_be_bytes());
        message.extend_from_slice(&0u16.to_be_bytes());
        message.extend_from_slice(
            &u16::try_from(additional.len())
                .expect("the rows carry one record each")
                .to_be_bytes(),
        );
        message.extend_from_slice(&dns_wire_name("example.com"));
        message.extend_from_slice(&DNSKEY_TYPE_CODE.to_be_bytes());
        message.extend_from_slice(&1u16.to_be_bytes());
        for record in additional {
            message.extend_from_slice(record);
        }
        message
    }

    /// One OPT record, as a resolver sends it: the root owner name, the OPT type,
    /// the payload size in the class field, `flags` where a TTL stands, and no
    /// options.
    fn opt_record(flags: u32) -> Vec<u8> {
        let mut record = vec![0u8];
        record.extend_from_slice(&OPT_TYPE_CODE.to_be_bytes());
        record.extend_from_slice(&1232u16.to_be_bytes());
        record.extend_from_slice(&flags.to_be_bytes());
        record.extend_from_slice(&0u16.to_be_bytes());
        record
    }

    /// RULE: a query's DO bit is read off its OPT record, and a query carrying
    /// no OPT record asks for no signatures.
    ///
    /// The rows span what the rule generalises over: no OPT record at all, one
    /// with no flags set, one with the DO bit set, one with another extended
    /// flag set beside it, an OPT record standing behind another additional
    /// record, and a truncated message.
    #[test]
    fn the_do_bit_is_read_off_the_queries_own_opt_record() {
        let mut other = vec![0u8];
        other.extend_from_slice(&DNSKEY_TYPE_CODE.to_be_bytes());
        other.extend_from_slice(&1u16.to_be_bytes());
        other.extend_from_slice(&0u32.to_be_bytes());
        other.extend_from_slice(&0u16.to_be_bytes());

        // (case, the query's octets, whether an OPT record was present, whether
        // it asked for signatures)
        let rows: Vec<(&str, Vec<u8>, bool, bool)> = vec![
            ("no OPT record at all", query(&[]), false, false),
            ("an OPT record with no flags", query(&[opt_record(0)]), true, false),
            (
                "an OPT record with the DO bit",
                query(&[opt_record(DNSSEC_OK)]),
                true,
                true,
            ),
            (
                "the DO bit beside another extended flag",
                query(&[opt_record(DNSSEC_OK | 0x0000_4000)]),
                true,
                true,
            ),
            (
                "an OPT record behind another additional record",
                query(&[other.clone(), opt_record(DNSSEC_OK)]),
                true,
                true,
            ),
            ("a truncated message", vec![0x12, 0x34], false, false),
        ];
        for (case, message, present, dnssec_ok) in rows {
            let read = edns_request(&message);
            assert_eq!(
                (read.present, read.dnssec_ok),
                (present, dnssec_ok),
                "case {case:?}: expected present {present} and DO {dnssec_ok}, got {read:?}"
            );
        }
    }

    /// RULE: the canonical form of a DNSKEY RRset carries its records in
    /// ascending order of their data, whatever order the set was built in
    /// (RFC 4034 § 6.3).
    #[test]
    fn the_canonical_rrset_is_ordered_by_its_record_data() {
        let apex = dns_wire_name("example.com");
        let ksk = PublishedKey {
            flags: signing_key::KEY_SIGNING_KEY_FLAG,
            material: vec![0xaa; 64],
        };
        let zsk = PublishedKey {
            flags: ZONE_SIGNING_KEY_FLAG,
            material: vec![0xaa; 64],
        };
        let one_way = canonical_rrset(&apex, &[ksk.clone(), zsk.clone()]);
        let other_way = canonical_rrset(&apex, &[zsk, ksk]);
        assert_eq!(
            one_way, other_way,
            "the canonical form does not depend on the order the set was built in"
        );
        // The zone-signing key's flags are the lower of the two, so its record
        // stands first in the canonical form.
        let first_flags = one_way
            .get(apex.len() + 10..apex.len() + 12)
            .expect("the canonical form carries the first record's data");
        assert_eq!(
            first_flags,
            ZONE_SIGNING_KEY_FLAG.to_be_bytes(),
            "the record with the lower data sorts first, got {one_way:?}"
        );
    }

    /// RULE: a zone-signing key is a P-256 key pair whose published material is
    /// the coordinates of its public point.
    #[test]
    fn a_minted_zone_signing_key_publishes_its_public_point() {
        let key = ZoneSigningKey::mint().expect("the library generates a P-256 pair");
        assert_eq!(
            key.material.len(),
            64,
            "a P-256 point is two 32-octet coordinates, got {} octets",
            key.material.len()
        );
        assert!(
            !key.private_key_pkcs8().is_empty(),
            "the pair carries the private half that signs with it"
        );
        let other = ZoneSigningKey::mint().expect("the library generates a second pair");
        assert_ne!(
            key.material, other.material,
            "two minted keys are two different key pairs"
        );
    }
}
