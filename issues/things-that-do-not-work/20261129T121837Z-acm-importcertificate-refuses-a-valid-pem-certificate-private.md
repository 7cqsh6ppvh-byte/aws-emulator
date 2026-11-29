Issue-Source: trace-sweep-divergence
Issue-Trace: acm-certificate-error-paths
Issue-Step: setup#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: acm-certificate-error-paths
Issue-Shape-Id: com.amazonaws.acm#CertificateManager
Issue-Key: acm|ImportCertificate|2xx->4xx|status
Issue-Commit: 7d82dbfde246c310b5fe4e0c6ed99f2c9bec19bf

# ACM ImportCertificate refuses a valid PEM certificate+private-key import with HTTP 400 instead of 200 CertificateArn

> _Note: this issue was identified against the code base at commit `7d82dbfde246c310b5fe4e0c6ed99f2c9bec19bf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ImportCertificate

## Description
One cause.

Cause 1 of 1: acm:ImportCertificate rejects an import request that AWS admits, so no certificate is ever created and everything downstream of the import is unreachable.

AWS: ImportCertificate takes a required PEM `Certificate` blob (@length 1..32768) and a required, sensitive PEM `PrivateKey` blob (@length 1..8192), plus optional `CertificateChain` (1..2097152) and `Tags` (1..50), and on success answers HTTP 200 with `ImportCertificateResponse$CertificateArn` (Smithy services/service-com-amazonaws-acm-certificatemanager/smithy-model/com-amazonaws-acm-certificatemanager.json: ImportCertificate -> ImportCertificateRequest/ImportCertificateResponse; modeled errors ConflictException, InvalidArnException, InvalidParameterException, InvalidTagException, LimitExceededException, ResourceNotFoundException, TagPolicyException, TooManyTagsException, ValidationException, all HTTP 400). The operation's documented guidelines are the only grounds for refusing well-formed material: the private key must match the certificate and be unencrypted and <=5 KB, certificate/key/chain must be PEM-encoded, the current time must be between the certificate's Not Before and Not After fields, the Issuer field must not be empty, and the OCSP authority URL must not exceed 1000 characters. The recorded response for this step is HTTP 200 — i.e. for the material this request carries AWS considers every one of those guidelines satisfied and mints an ARN.

Emulator: the same request is refused with HTTP 400. Replay detail, verbatim: "status: expected 200, got 400" (divergence_key service=acm|ImportCertificate|status=200->400|keys=status). Because the refusal is the fixture's first setup step, the imported certificate never exists and a later step of the same fixture is reported blocked (summary steps_blocked=1), so none of the ACM error paths that fixture exists to exercise are observed either. The replay captured the status only, so the emulator's error code and message are not in the replay record; every refusal this handler can produce is one of the modeled 400 shapes above, raised in services/service-com-amazonaws-acm-certificatemanager/src/ops/import_certificate.rs: `ValidationException` from `validation_exception()` for material it will not read or hold ("The certificate is not PEM-encoded or is not valid.", "The certificate field contains more than one certificate. ...", "The private key is not PEM-encoded or is not valid.", "Key provided does not match the certificate.", "ACM does not support this key type.", "The certificate is expired. ...", "The certificate is not valid yet. ...", "The certificate chain is not PEM-encoded or is not valid.", "Passed PEM is not a certificate chain.", "A certificate in the chain is expired. ...", "A certificate in the chain is not valid yet. ...") and `InvalidParameterException` from `invalid_parameter()` ("the certificate's Issuer field must not be empty", "the certificate must carry a subject common name or a DNS subject alternative name"). In every one of those sentences the whole message is fixed text with nothing taken from the request, so the required behavior for this step is not a message at all: it is the 200 response carrying `CertificateArn` (the ARN value itself is environment-generated and is not a requirement).

Hypothesis (not stated by the model or the recording): the acceptance gates in `imported_certificate()`/`certificate_chain()`/`check_private_key()` are stricter than AWS's. Two are prime suspects. (a) The window gate is evaluated against `SystemTime::now()` for the leaf AND — unlike anything AWS documents — for every member of `CertificateChain`, so an import whose chain carries a CA outside its own window at replay time is refused where AWS admits it; the chain is documented as material served back with the certificate, not a claim the import is checked against. (b) `public_key()` reports `None`, and the import is refused "ACM does not support this key type.", for any RSA modulus whose bit length is not exactly 1024/2048/3072/4096 and for any curve other than prime256v1/secp384r1/secp521r1 — a narrower admission rule than AWS applies to imported third-party material.

Why: a client cannot import third-party certificate material at all on this emulator. The import is the first step of every workflow that needs a server certificate ARN (ELBv2/CloudFront/API Gateway custom domains, EC2 Client VPN, Nitro-enclave certificate roles), and the ARN is the only thing the response carries, so the client gets a 400 where AWS returns an ARN and every subsequent call that needs that ARN cannot be made. A client that handles the modeled 400s as "my material is bad" will also mis-report valid material as invalid.

Fix: the acceptance/validation path of the ImportCertificate handler — services/service-com-amazonaws-acm-certificatemanager/src/ops/import_certificate.rs (`imported_certificate`, `certificate_chain`, `check_private_key`, `public_key`): admit the certificate, private key and chain forms AWS admits so a valid import returns 200 with a minted CertificateArn, and keep each modeled 400 for the guideline it actually names.

Traces: acm-certificate-error-paths#setup#1 (the only cluster member; the fixture's later step is reported blocked by this refusal).

Related open issues (neither covers this): 20261022T235108Z-ec2-the-whole-ec2-client-vpn-and-enclave-certificate.md recorded ImportCertificate as a 501 NotImplemented scaffold stub — the operation is now implemented and this is a different, net-new failure (400 refusal of valid material); 20261022T143245Z-acm-certificate-representation-dns-validation-and-error-message.md covers certificate representation and DNS-validation/message contracts, not import admission.

## Evidence
Replay of trace set simparity-wire-aws-v1 (80 fixtures, 407 steps, 403 passed, 3 mismatched, 1 blocked).

Cluster: fixture acm-certificate-error-paths, step setup#1, service acm, operation ImportCertificate, verdict mismatch, affected_count 1 (affected: acm-certificate-error-paths#setup#1), stub_path empty, owned_by empty.

Expected (recorded against AWS): HTTP 200, body ImportCertificateResponse carrying CertificateArn (an arn:...:acm:<region>:<account>:certificate/<id> matching Arn's modeled pattern; the id itself is per-environment and not a requirement).
Actual (emulator): HTTP 400. Replay detail verbatim: "status: expected 200, got 400". divergence_key: service=acm|ImportCertificate|status=200->400|keys=status. No response body was captured in the replay record, so the emulator's error code/message for this refusal is not quoted here; it is necessarily one of ImportCertificate's modeled 400 shapes (ValidationException or InvalidParameterException as raised in import_certificate.rs), each with wholly fixed message text.

Consequence in the same fixture: with no certificate imported, a later step of acm-certificate-error-paths could not run (summary steps_blocked=1).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture `acm-certificate-error-paths`, step `setup#1`.
2. Minimal repro: call acm:ImportCertificate with the fixture's Certificate (PEM leaf), PrivateKey (unencrypted PEM key for that leaf) and CertificateChain blobs, no CertificateArn.
3. Observe HTTP 400 with a modeled ACM client error instead of HTTP 200 with CertificateArn; then observe that the fixture's dependent step cannot run because no certificate ARN exists.
4. Vary the material to isolate the gate: import the same leaf+key with CertificateChain omitted, and import an RSA-2048 leaf whose window is open, to see whether the chain-member window check or the KeyAlgorithm admission list is what refuses.
