Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mailmanager.authenticated-ingress-point-archives-the-delivered-message mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient mailmanager.address-list-gated-traffic-policy-admits-only-listed-recipients
Issue-Shape-Id: com.amazonaws.mailmanager#MailManagerSvc
Issue-Key: mailmanager.authenticated-ingress-point-archives-the-delivered-message|_deliver#17|EgressRefused|with smtplib.SMTP(host, port, timeout=30) as smtp:
Issue-Key: mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient|_rcpt#15|EgressRefused|with smtplib.SMTP(host, port, timeout=30) as smtp:
Issue-Key: mailmanager.address-list-gated-traffic-policy-admits-only-listed-recipients|_recipient_reply#21|EgressRefused|with smtplib.SMTP(host, port, timeout=30) as session:
Issue-Commit: 4a569a34c5711cf350d15d01968058a29f7c77aa

# MailManager: ingress-point ARecord is published as a host the caller cannot reach (machine-internal hostname instead of the endpoint the control-plane call arrived on)

> _Note: this issue was identified against the code base at commit `4a569a34c5711cf350d15d01968058a29f7c77aa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetIngressPoint

## Description
Cause 1 of 1: the `ARecord` an ingress endpoint publishes is not an address the caller that provisioned it can resolve or dial, so every SMTP delivery against a Mail Manager ingress endpoint is unreachable. Failing checks: mailmanager.authenticated-ingress-point-archives-the-delivered-message, mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient, mailmanager.address-list-gated-traffic-policy-admits-only-listed-recipients.

AWS: Smithy model `com.amazonaws.mailmanager#GetIngressPoint` -> `GetIngressPointResponse$ARecord` (target `IngressPointARecord`), documented as "The DNS A Record that identifies your ingress endpoint. Configure your DNS Mail Exchange (MX) record with this value to route emails to Mail Manager." The value's whole contract is that a client takes it once `Status` is `ACTIVE`, resolves it and dials SMTP at it: on AWS the published name resolves, from the caller's own vantage point, to the address the ingress endpoint accepts connections at. `CreateIngressPoint` is the call that provisions that endpoint and `GetIngressPoint` is the readback (both modelled; recorded behavior for the resolvability itself, since the model states only the field's meaning).

Emulator: `GetIngressPoint` returns `ARecord` = `ip-10-0-100-56.us-west-2.compute.internal` (plus the plane's own port) — a machine-internal hostname of the host the emulator process happens to run on — while the client is reaching the emulator at a completely different address (the endpoint under test, `127.0.0.1` in the replay). The suite's SMTP step therefore cannot even resolve/dial the announced host: the harness's egress guard reports `CapabilityNotOffered: the target serves no address for ip-10-0-100-56.us-west-2.compute.internal` / `EgressRefused: 'ip-10-0-100-56.us-west-2.compute.internal' is not the endpoint under test (127.0.0.1)`. The emulator announces an address other than the one it is reached on. Per the general rule the code itself states (`services/service-com-amazonaws-mailmanager-mailmanagersvc/src/state/ingress_plane.rs`: "an address a service PUBLISHES for a wire protocol is an address this emulator ANSWERS that protocol on, reachable by a client that runs outside this process"), the published host must be the address the provisioning caller reached this emulator at, on the plane listener's own port; the emulator instead publishes a host taken from neither the client's dialled endpoint nor a dialable bind address of the listener.

Why: a client that does exactly what AWS documents — read `ARecord` once the endpoint is `ACTIVE`, point its MX/SMTP client at it, submit mail — cannot connect at all. Nothing downstream of ingress can be exercised: rule-set routing into an archive, traffic-policy ALLOW/DENY on `RCPT TO`, and address-list membership gating are all unreachable, even though their control-plane surface answers correctly. A name that does not resolve for the caller is indistinguishable from a provisioning failure, yet the endpoint reports `ACTIVE`.

Fix: the ingress plane's address publication — `crate::state::ingress_plane::ensure_ingress_plane` in `services/service-com-amazonaws-mailmanager-mailmanagersvc/src/state/ingress_plane.rs` and the shared reading it calls, `published_listener_authority` / `published_authority_of` in `services/common/src/data_plane_addressing.rs`. The published host must be either the single address the core actually bound the plane listener on (when that bind names one address) or the address the provisioning request reached this emulator at (when the bind took every address of the machine); a machine-internal hostname that is neither must never be published, and the stored `IngressPointRecord.a_record` that `GetIngressPoint` reports back is derived from the same value. The port must remain the plane listener's own.

Traces: the three failing checks listed above; each one fails at the first attempt to resolve/dial the `ARecord` returned by `GetIngressPoint` after the endpoint reaches `ACTIVE` — i.e. before any SMTP assertion is reached, so the 250/550 refusal expectations in those checks are not yet in evidence either way.

## Evidence
Expected (AWS): `GetIngressPoint` on an `ACTIVE` ingress endpoint returns an `ARecord` that the calling client can resolve and open an SMTP connection to — on an emulator, the address the caller reaches the emulator at (the endpoint under test), with the ingress plane listener's port.

Actual (emulator): `ARecord` = `ip-10-0-100-56.us-west-2.compute.internal` while the client reaches the emulator at `127.0.0.1`. The harness refuses/fails the connection:

```
CapabilityNotOffered: the target serves no address for ip-10-0-100-56.us-west-2.compute.internal
File "egress.py", line 367, in _hook
  refuse(host, endpoint_host)
simparity.egress.EgressRefused: egress refused: 'ip-10-0-100-56.us-west-2.compute.internal' is not the endpoint under test (127.0.0.1); an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on
```

Identical failure in all three ingress-delivery checks. Note the host string above is this run's machine name — the requirement is not that specific name but that the published host be an address the caller can dial; any machine-internal/unreachable host is the defect.

## Steps to Reproduce
1. Point an SDK client at the emulator endpoint (e.g. http://127.0.0.1:<port>) for service `mailmanager`.
2. CreateRuleSet with a single rule (e.g. Actions=[{Drop:{}}] or Actions=[{Archive:{TargetArchive:<archive-id>}}]).
3. CreateTrafficPolicy (DefaultAction=ALLOW, PolicyStatements=[]).
4. CreateIngressPoint(Type="AUTH", RuleSetId=..., TrafficPolicyId=..., IngressPointConfiguration={SmtpPassword: "<pw>"}).
5. Poll GetIngressPoint until Status == "ACTIVE" and read ARecord.
6. Observe ARecord names a host that is not the endpoint the client reached the emulator at; resolving/dialing it from the client fails (egress refused / name not served). Expected: ARecord is dialable by this caller and an SMTP session on it completes EHLO/STARTTLS/AUTH.
