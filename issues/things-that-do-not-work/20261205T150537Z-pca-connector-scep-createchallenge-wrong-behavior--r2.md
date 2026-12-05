Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 7d9aa8c1f921038cb111bb729e5d37e936f92995

# The challenge password CreateChallenge mints can never authenticate an enrolment: the SCEP plane refuses PKIOperation (and GetCACaps), a gap its own module doc admits

_Filed: 2026-12-05T15:05:37Z_
_Operation: CreateChallenge | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `7d9aa8c1f921038cb111bb729e5d37e936f92995`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateChallenge` mints and persists a challenge password correctly, and the SCEP data plane the connector's `Endpoint` advertises is implemented and claimed by this service — but it implements exactly ONE of the SCEP operations: `GetCACert`. Every other `operation` query value, `PKIOperation` included, is answered 400 with a fixed sentence.

`PKIOperation` is the only SCEP interaction a challenge password is used in: the password exists to authenticate a certificate request, and nothing on this plane ever accepts one. So the password `CreateChallenge` returns, and the one `GetChallengePassword` hands back, is a value no code path in this crate can consume: the realistic workflow "create connector -> mint challenge -> device enrols with that challenge -> certificate issued" stops at the third step with a 400, even though the crate already holds every input that step needs (the stored connector, its `CertificateAuthorityArn`, the per-challenge password, and a working in-process Private CA client in `service::private_ca::client` that it already drives for `GetCACert`).

This is not behaviour the crate never attempts: the plane is written, it is routed, it resolves the addressed connector out of persisted state, and its own module doc names the missing operations as gaps to be implemented ("Each is its own gap, to be implemented against its own recorded behaviour"). `GetCACaps` is in the same branch.

## Evidence

The crate admits the gap in the data plane's own module doc — `services/service-com-amazonaws-pcaconnectorscep-pcaconnectorscep/src/service/scep.rs:30-34`:
```
//! Any other `operation` is answered [`BAD_REQUEST_STATUS`]: this plane implements none of
//! SCEP's optional capabilities and issues no certificate through `PKIOperation`, and an
//! error is what a SCEP client reads as "this CA does not support that" — a `200` there
//! would stand for an enrolment nothing performed. Each is its own gap, to be implemented
//! against its own recorded behaviour.
```

The branch that implements that refusal — `src/service/scep.rs:198-210`:
```
        match operation_of(req.uri()) {
            Some(GET_CA_CERT) => {
                self.get_ca_cert(ctx, &addressed.region, &certificate_authority_arn)
                    .await
            }
            // Every other SCEP operation — `GetCACaps`, `PKIOperation` and anything else a
            // client names — is one this plane does not implement. A SCEP client reads the
            // error as the capability being absent, and nothing here issues a certificate.
            _ => refused(
                BAD_REQUEST_STATUS,
                "This SCEP endpoint serves only the GetCACert operation.",
            ),
        }
```
with `const BAD_REQUEST_STATUS: u16 = 400;` at `src/service/scep.rs:91`.

What the model says the password is FOR — `smithy_query(query="doc", shape="CreateChallenge")`:
"Creates a *challenge password* for the specified connector. The SCEP protocol uses a challenge password to authenticate a request before issuing a certificate from a certificate authority (CA). Your SCEP clients include the challenge password as part of their certificate request to Connector for SCEP."

The password really is stored and handed out, so the dead end is only the enrolment step — `src/ops/create_challenge.rs:328-339`:
```
        let record = crate::state::StoredChallenge {
            arn: arn.clone(),
            connector_arn: connector_arn.clone(),
            // "The SCEP challenge password, in UUID format" (the `Password` member's doc).
            password: crate::state::new_uuid(),
```

The helper the missing branch would need already exists and is already used by the implemented branch — `src/service/scep.rs:225-229`:
```
        let answer = super::private_ca::client(ctx, region)
            .get_certificate_authority_certificate()
            .certificate_authority_arn(certificate_authority_arn)
            .send()
            .await;
```

Test coverage: `tests/all/connector_scep_endpoint.rs` and `tests/all/connector_endpoint_host_routing.rs` exercise the plane, but only along the `GetCACert` / addressing axes; no suite enrols a device, and no suite asserts anything about `PKIOperation` beyond the blanket refusal.

## Steps to Reproduce

1. Create a private CA through Private CA's own front door and drive it to ACTIVE (tests/all/harness.rs::active_private_ca).
2. POST /connectors with that CertificateAuthorityArn, then let the clock settle the connector to ACTIVE; note the returned ConnectorArn and read Connector.Endpoint through GET /connectors/{ConnectorArn}.
3. POST /challenges with that ConnectorArn and note Challenge.Password — the SCEP challenge password the model says a client "include[s] ... as part of their certificate request to Connector for SCEP".
4. GET <Endpoint>?operation=GetCACert — observe 200 with the CA's DER certificate, proving the plane is implemented and resolves the connector out of state.
5. GET/POST <Endpoint>?operation=PKIOperation (and ?operation=GetCACaps) — observed: HTTP 400 text/plain "This SCEP endpoint serves only the GetCACert operation." (src/service/scep.rs:206-209), so the challenge password minted in step 3 can never authenticate a certificate request and no certificate is ever issued.
