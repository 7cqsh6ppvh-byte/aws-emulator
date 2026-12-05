Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 94eda5052338412a406f6da75acf1fc85c080cbb

# ImportCertificateAuthorityCertificate ignores the documented root/subordinate self-signing requirements, so a ROOT CA is activated with a foreign-signed certificate and a SUBORDINATE CA with a self-signed one

_Filed: 2026-12-04T09:34:14Z_
_Operation: ImportCertificateAuthorityCertificate | Class: validation_

> _Note: this issue was identified against the code base at commit `94eda5052338412a406f6da75acf1fc85c080cbb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The operation's own Smithy documentation lists the requirements that apply when a CA certificate is imported, two of which are about WHO signed the presented certificate: only a self-signed certificate may be imported as a root CA, and a self-signed certificate may not be imported as a subordinate CA. The handler never looks at the CA's `CertificateAuthorityType` at all: the only checks it makes are (a) the published PEM shape, (b) that the certificate decodes, (c) that its subject and SubjectPublicKeyInfo match the CSR the CA published, and (d) that it chains up to the `CertificateChain` presented beside it — and an absent/empty chain chains up trivially. So both refusals the model documents are missing:

* a ROOT CA that presents a certificate issued for its CSR by SOME OTHER authority is accepted and moved to ACTIVE;
* a SUBORDINATE CA that presents a SELF-SIGNED certificate over its own CSR with no chain is accepted and moved to ACTIVE, i.e. a subordinate becomes a trust anchor.

This is not only a missing refusal — it corrupts a rule a sibling operation in this same crate relies on. `RevokeCertificate` refuses a serial through `CertificateAuthorityRecord::is_own_self_signed_serial`, whose doc comment states the invariant the import path is supposed to have guaranteed ("A root CA's certificate is signed by the CA itself ... a subordinate CA's certificate is signed by its parent, which revokes it, so only a root holds such a certificate at all"). Because the import path never enforces it, that predicate is wrong both ways: for a ROOT CA holding a foreign-signed certificate it reports the serial as the CA's own self-signed certificate and `RevokeCertificate` refuses to revoke a certificate that is not self-signed, and for a SUBORDINATE CA holding a genuinely self-signed certificate it reports `false`.

Two further requirements from the same documented list are likewise unenforced (same operation, same class): the chain must not include the private CA certificate being imported, and a certificate or chain marking a disallowed extension critical must be rejected.

## Evidence

Smithy model (smithy_query query="doc" shape="com.amazonaws.acmpca#ImportCertificateAuthorityCertificate"):
  "The following additional requirements apply when you import a CA certificate."
  "Only a self-signed certificate can be imported as a root CA."
  "A self-signed certificate cannot be imported as a subordinate CA."
  "Your certificate chain must not include the private CA certificate that you are importing."
  "Amazon Web Services Private CA rejects the following extensions when they are marked critical in an imported CA certificate or chain. Authority information access / CRL distribution points / Freshest CRL / Policy constraints" ... "will also reject any other extension marked as critical not contained on the preceding list of allowed extensions."

Handler — the whole set of checks before the certificate is installed, services/service-com-amazonaws-acmpca-acmprivateca/src/ops/import_certificate_authority_certificate.rs:335-349:
```
            if let Some(mismatch) = record.certificate_mismatch(&presented) {
                return Err(certificate_mismatch(mismatch));
            }
...
            if let Some(mismatch) = chain_mismatch {
                return Err(certificate_mismatch(mismatch));
            }

            record.ca_certificate_pem = Some(certificate);
            record.ca_certificate_chain_pem = chain;
            record.status = crate::state::STATUS_ACTIVE.to_string();
```
`certificate_mismatch` compares only subject and public key (src/state/imported_certificate.rs:124-140: "if !same_distinguished_name(... ) { return Some(CertificateMismatch::Subject); } if !same_public_key(...) { return Some(CertificateMismatch::PublicKey); } None"), and an empty chain is accepted unconditionally (src/state/certificate_chain.rs:39-48: "A chain carrying no certificate is no path to judge, so a certificate presented without one chains up trivially").

`ca_type` is read nowhere on the import path — `grep -n 'ca_type|CA_TYPE_ROOT' src` matches only src/state.rs:240,1227,1465,1540,1581, src/state/managed_issuance.rs:44,130 and src/ops/create_certificate_authority.rs:348.

The sibling rule that is broken, services/service-com-amazonaws-acmpca-acmprivateca/src/state.rs:1575-1589:
```
    /// A root CA's certificate is signed by the CA itself, so revoking it would have the
    /// CA attest its own revocation; a subordinate CA's certificate is signed by its
    /// parent, which revokes it, so only a root holds such a certificate at all.
    pub fn is_own_self_signed_serial(&self, serial: &str) -> bool {
        if self.ca_type != CA_TYPE_ROOT {
            return false;
        }
```
and its caller src/ops/revoke_certificate.rs:251-255, which answers `InvalidRequestException` ("You cannot revoke a root CA self-signed certificate") for that serial.

Existing test that pins the accepting behaviour (it would need to say SUBORDINATE, or expect a refusal): tests/all/ca_certificate_chain_import.rs:363-368 lists the accepted row "the one-certificate chain that signed it" with `Some(&signer)` as the issuer, over CAs created by `root_ca_request` (tests/all/ca_certificate_chain_import.rs:176-178), and tests/all/ca_certificate_chain_import.rs:400-414 asserts that import answers 200 and the CA reaches "ACTIVE".

## Steps to Reproduce

1. CreateCertificateAuthority with CertificateAuthorityType=ROOT; wait for PENDING_CERTIFICATE; GetCertificateAuthorityCsr.
2. Sign that CSR with a DIFFERENT (external) authority and call ImportCertificateAuthorityCertificate with the resulting certificate and that authority's certificate as CertificateChain.
3. Observe HTTP 200 and DescribeCertificateAuthority reporting Status=ACTIVE, although the model says "Only a self-signed certificate can be imported as a root CA."
4. Call RevokeCertificate on that root CA with the serial of the imported (foreign-signed) certificate: it is refused as a root CA self-signed certificate (src/ops/revoke_certificate.rs:251), which the certificate is not.
5. CreateCertificateAuthority with CertificateAuthorityType=SUBORDINATE; wait for PENDING_CERTIFICATE; GetCertificateAuthorityCsr; self-sign that CSR; call ImportCertificateAuthorityCertificate with no CertificateChain.
6. Observe HTTP 200 and Status=ACTIVE, although the model says "A self-signed certificate cannot be imported as a subordinate CA."
