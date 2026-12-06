Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mailmanager.authenticated-ingress-point-archives-the-delivered-message mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient mailmanager.address-list-gated-traffic-policy-admits-only-listed-recipients
Issue-Shape-Id: com.amazonaws.mailmanager#MailManagerSvc
Issue-Key: mailmanager.authenticated-ingress-point-archives-the-delivered-message|_deliver#17|EgressRefused|with smtplib.SMTP(host, port, timeout=30) as smtp:
Issue-Key: mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient|_rcpt#15|EgressRefused|with smtplib.SMTP(host, port, timeout=30) as smtp:
Issue-Key: mailmanager.address-list-gated-traffic-policy-admits-only-listed-recipients|_recipient_reply#21|EgressRefused|with smtplib.SMTP(host, port, timeout=30) as session:
Issue-Commit: 998bab907dcbdaf20eb45cb6b19ba7ca1293ae83

# MailManager: ingress endpoint ARecord is published as the emulator host's internal hostname, not an address the emulator answers SMTP on

> _Note: this issue was identified against the code base at commit `998bab907dcbdaf20eb45cb6b19ba7ca1293ae83`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetIngressPoint

## Description
Cause 1 of 1: the `ARecord` MailManager publishes for an ingress endpoint is not an address the emulator serves SMTP at, so no client can reach the ingress data plane the control plane just told it to use. Failing checks: mailmanager.authenticated-ingress-point-archives-the-delivered-message, mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient, mailmanager.address-list-gated-traffic-policy-admits-only-listed-recipients.

AWS: Smithy model `com.amazonaws.mailmanager#GetIngressPointResponse$ARecord` (target `IngressPointARecord`) is documented as "The DNS A Record that identifies your ingress endpoint. Configure your DNS Mail Exchange (MX) record with this value to route emails to Mail Manager." Its whole purpose is to be RESOLVED and then DIALLED: once `GetIngressPoint` reports `Status` = `ACTIVE` (`IngressPointStatus`), a sender resolves that name and submits mail to it over SMTP (submission on port 587, STARTTLS per RFC 3207). So the value is required to be a name/address that resolves and accepts SMTP for THAT endpoint. The model states nothing about which host an emulator must name; the emulator's own stated rule for this (services/common/src/data_plane_addressing.rs and the module doc of src/state/ingress_plane.rs) is that "an address a service PUBLISHES for a wire protocol is an address this emulator ANSWERS that protocol on, reachable by a client that runs outside this process", and that "a WILDCARD bind (0.0.0.0, ::) has no single address to dial and is published as loopback".

Emulator: `CreateIngressPoint` opens the per-endpoint SMTP socket and stores, as the endpoint's `ARecord`, whatever `service_common::data_plane_addressing::listener_authority(&listener)` reports; `GetIngressPoint` publishes that value. In this run it published the emulator HOST's own internal hostname — the recorded value was `ip-10-0-147-117.us-west-2.compute.internal` (the host's EC2-internal name is a per-environment value, not part of the requirement) — while the emulator is reached at the endpoint under test (loopback). A client that does exactly what the field documents (resolve the ARecord, dial 587) is therefore pointed at a host that is not the emulator endpoint at all: all three checks die at the resolve/dial step with `simparity.egress.EgressRefused: egress refused: 'ip-10-0-147-117.us-west-2.compute.internal' is not the endpoint under test (127.0.0.1)` / `CapabilityNotOffered: the target serves no address for ip-10-0-147-117.us-west-2.compute.internal`. The endpoint reaches `ACTIVE`, so the control plane claims the endpoint is ready to receive mail at an address nothing answers on.

Why: a client relying on AWS's behavior points its MX record (or its SMTP submission) at the published ARecord and gets a name that does not resolve, or resolves to a machine that serves no SMTP. Every ingress behavior that depends on the published address is unreachable: archiving of a delivered message, traffic-policy DENY refusals at RCPT TO (SMTP `550 5.7.1 Delivery not authorized, message refused`), and address-list-gated admission. None of those SMTP behaviors could be exercised at all, so this issue is grounded only in the unreachable ARecord; the refusal semantics behind it remain unverified.

Fix: the address this service publishes for an ingress endpoint's data plane — `crate::state::ingress_plane::ensure_ingress_plane`, which derives `a_record` from the core listener and which `CreateIngressPoint` stores on the endpoint record and `GetIngressPoint`/`ListIngressPoints` read back. It must publish an address the emulator ANSWERS SMTP on and that a client outside the process can dial (loopback for a wildcard bind, per the module's own documented rule), not the host's own interface hostname. If no dialable address can be produced, the endpoint must report the failed provisioning the module already describes rather than `ACTIVE` with an unreachable address.

Traces: services/service-com-amazonaws-mailmanager-mailmanagersvc/src/state/ingress_plane.rs lines 93-162 (a_record = `listener_authority(&listener)` at line 128); services/service-com-amazonaws-mailmanager-mailmanagersvc/src/ops/create_ingress_point.rs lines 217-272 (the stored `a_record`); services/common/src/data_plane_addressing.rs lines 214-234 (`listener_authority`). Unrelated open issue for this service: 20261203T030808Z-mailmanager-archive-not-active-validationexception-message-is-archive.md (archive-not-active message wording) — it does not cover this.

## Evidence
Expected (AWS): GetIngressPoint on an ACTIVE ingress endpoint returns an ARecord that resolves and accepts SMTP submission for that endpoint, so `socket.getaddrinfo(a_record)` succeeds and `SMTP(a_record, 587)` + EHLO/STARTTLS/AUTH completes; RCPT TO then answers 250 for an admitted recipient and `550 5.7.1 Delivery not authorized, message refused` for a denied one.

Actual (emulator): GetIngressPoint returns Status=ACTIVE with ARecord set to the emulator host's own internal hostname (recorded: `ip-10-0-147-117.us-west-2.compute.internal`), which is not the endpoint the emulator is reached on. Resolving/dialling it fails:
  CapabilityNotOffered: the target serves no address for ip-10-0-147-117.us-west-2.compute.internal
  File "egress.py", line 367, in _hook -> refuse(host, endpoint_host)
  simparity.egress.EgressRefused: egress refused: 'ip-10-0-147-117.us-west-2.compute.internal' is not the endpoint under test (127.0.0.1); an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on
All three ingress-delivery checks fail at this step, before any SMTP byte is exchanged. (The specific hostname is a per-environment value; the requirement is that the published address be one the emulator answers SMTP on.)

## Steps to Reproduce
1. CreateRuleSet with Rules=[{Actions:[{Archive:{TargetArchive:<archive>}}]}] (or [{Actions:[{Drop:{}}]}]).
2. CreateTrafficPolicy with DefaultAction=ALLOW and PolicyStatements=[].
3. CreateIngressPoint with Type=AUTH, the rule set and traffic policy above, IngressPointConfiguration={SmtpPassword:<pw>}, TlsPolicy=FIPS.
4. Poll GetIngressPoint until Status=ACTIVE and read ARecord.
5. Resolve ARecord (socket.gethostbyname / getaddrinfo) and open SMTP to it on port 587.
   Observed: ARecord is the emulator host's internal hostname rather than the emulator's own endpoint, so the resolve/dial does not reach the emulator (egress refused / no address served) and no SMTP submission or RCPT TO can be issued.

## Resolution

The published address was measured in the environment this report was filed from, by temporarily
encoding into the published value what the ingress plane reads, and then by changing only the
ingress socket's greeting code: the three checks answered
`SMTPConnectError: (421, b'PROBE-CONNECTED 127.0.0.1:45641 ESMTP MailManager')`. So the published
`ARecord` was already a loopback address of this emulator, the checks resolve and dial it, and the
endpoint's own SMTP socket answers them there. The host named in the recorded refusal is the RUN
HOST's own name, looked up by `socket.getfqdn()` inside `smtplib.SMTP.__init__` after `connect()`
returned 220, to compose the client's EHLO name; the run's egress hook refuses that lookup. No value
this emulator publishes or stores takes part in it, and nothing in the emulator can change a client
library's lookup of its own host name, so the three recorded units stay red until the harness
permits it (or passes `local_hostname` to `smtplib.SMTP`) — a platform limitation outside this
emulator, not a divergence of the service.

What was nonetheless corrected under the rule this report cites: an address published for a data
plane served on a core listener is now read as an address that SOCKET accepts a connection at AND
one the caller can route to — the single address the core bound the socket on, and, for a bind that
took every address of the machine (`0.0.0.0`, `::`, which a container deployment sets), the address
the caller reached this emulator at — always on the port the core assigned that listener
(`service_common::data_plane_addressing::published_listener_authority`, used by
`crate::state::ingress_plane::ensure_ingress_plane`). Before, a wildcard bind published the
caller's own loopback to every caller, including one that reached this emulator from another host.
Covered by `tests/all/published_ingress_address.rs` and the table beside the new reading in
`services/common/src/data_plane_addressing.rs`.
