Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mailmanager.authenticated-ingress-point-archives-the-delivered-message mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient mailmanager.address-list-gated-traffic-policy-admits-only-listed-recipients
Issue-Shape-Id: com.amazonaws.mailmanager#MailManagerSvc
Issue-Key: mailmanager.authenticated-ingress-point-archives-the-delivered-message|_wait_active#11|KeyError|return r["ARecord"]
Issue-Key: mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient|_wait_active#10|KeyError|return r["ARecord"]
Issue-Key: mailmanager.address-list-gated-traffic-policy-admits-only-listed-recipients|_active_a_record#19|KeyError|return point["ARecord"]
Issue-Commit: a4a6eb10b292ba0da3998f7b5c1e1ff6b3067718

# MailManager: GetIngressPoint reports an ingress endpoint ACTIVE but omits ARecord and serves no SMTP ingress, so no ingress-delivery check can reach the endpoint

> _Note: this issue was identified against the code base at commit `a4a6eb10b292ba0da3998f7b5c1e1ff6b3067718`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetIngressPoint

## Description
Cause 1 of 1: an ingress endpoint that CreateIngressPoint accepted and GetIngressPoint reports with Status=ACTIVE carries no ARecord member, and nothing answers SMTP for it. Failing checks: mailmanager.authenticated-ingress-point-archives-the-delivered-message, mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient, mailmanager.address-list-gated-traffic-policy-admits-only-listed-recipients.

AWS: Smithy (services/service-com-amazonaws-mailmanager-mailmanagersvc/smithy-model/com-amazonaws-mailmanager-mailmanagersvc.json) models GetIngressPointResponse.ARecord : IngressPointARecord, documented as "The DNS A Record that identifies your ingress endpoint. Configure your DNS Mail Exchange (MX) record with this value to route emails to Mail Manager." The member is optional in the model, but AWS populates it for every ingress endpoint that has finished provisioning: Status leaves PROVISIONING/UPDATING for ACTIVE only once the endpoint has an address, and ACTIVE is the state in which AWS expects a caller to take ARecord and point an MX record at it. Behind that name AWS accepts SMTP submission on port 587 (STARTTLS + AUTH, username = the IngressPointId, password = the IngressPointConfiguration.SmtpPassword supplied at create for a Type=AUTH endpoint), evaluates the attached TrafficPolicy at RCPT TO, and runs the attached RuleSet (e.g. an Archive action) on an accepted message. Recorded behavior for the policy refusal: SMTP 550 with the text "5.7.1 Delivery not authorized, message refused" — "5.7.1 Delivery not authorized, message refused" is fixed text with no variable parts; an allowed recipient gets 250.

Emulator: GetIngressPoint returns Status=ACTIVE with ARecord absent entirely from the JSON body. The handler hardcodes the omission — services/service-com-amazonaws-mailmanager-mailmanagersvc/src/ops/get_ingress_point.rs line 217 sets `a_record: None`, and the file's own note (lines 39-45) states "this emulator provisions no inbound SMTP listener for an ingress endpoint". So the control plane advertises a fully provisioned, ACTIVE AUTH ingress endpoint while publishing no address for it and running no listener behind it. All three ingress-delivery checks die at the same point, with `KeyError: 'ARecord'` when they read the GetIngressPoint response after Status==ACTIVE; none of them ever gets as far as opening a socket, so the traffic-policy and archive behavior downstream of it is untested, not passing.

Why: a client that follows the documented flow — poll GetIngressPoint to ACTIVE, take ARecord, publish/resolve it, submit mail — cannot proceed at all: the key it is told to read is missing, so it raises instead of connecting. Any application or test that exercises Mail Manager ingress (MX setup, SMTP submission, traffic-policy allow/deny at RCPT TO, rule-set Archive, then ArchiveSearch for the delivered message) is blocked against this emulator even though every control-plane call it made succeeded. The ACTIVE status is also actively misleading: it asserts the endpoint is ready to receive mail when nothing is listening.

Fix: the GetIngressPoint handler and the ingress-endpoint state it reads (services/service-com-amazonaws-mailmanager-mailmanagersvc/src/ops/get_ingress_point.rs, crate::state ingress_points record), which must carry an ARecord host name assigned when the endpoint is provisioned and report it on every read where the derived status is ACTIVE; CreateIngressPoint/UpdateIngressPoint must populate it, and the announced name must be an address the emulator actually serves — i.e. the data-plane side (an SMTP listener for the endpoint that performs STARTTLS+AUTH against IngressPointId/SmtpPassword, evaluates the attached traffic policy at RCPT TO, and executes the attached rule set) belongs with it. An endpoint whose status is ACTIVE must not be reported without an address; if no listener can be provisioned, the status must not claim ACTIVE.

Traces: mailmanager.authenticated-ingress-point-archives-the-delivered-message (GetIngressPoint -> KeyError: 'ARecord' at _wait_active), mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient (same, at _wait_active), mailmanager.address-list-gated-traffic-policy-admits-only-listed-recipients (same, at _active_a_record).

## Evidence
Expected (AWS): GetIngressPoint on an ingress endpoint whose Status is ACTIVE returns ARecord, the DNS A record of the ingress endpoint, which resolves and accepts SMTP submission on 587 (STARTTLS, AUTH with IngressPointId / the create-time SmtpPassword). A traffic-policy DENY match at RCPT TO answers SMTP 550 "5.7.1 Delivery not authorized, message refused" (fixed text, no variable parts); a recipient the policy allows answers 250. A message accepted through a rule set with an Archive action becomes findable via StartArchiveSearch/GetArchiveSearchResults and GetArchiveMessageContent.

Actual (emulator): GetIngressPoint returns Status="ACTIVE" with no ARecord member in the response body. Three checks fail identically:

  mailmanager.authenticated-ingress-point-archives-the-delivered-message
    File "check_mailmanager_authenticated_ingress_point_archives_the_delivered_message.py", line 197, in run
      a_record, smtp_port = ctx.endpoint_host(_wait_active(mm, ingress_point_id), _SMTP_PORT)
    line 71, in _wait_active -> return r["ARecord"]
    KeyError: 'ARecord'

  mailmanager.traffic-policy-deny-rejects-rcpt-to-a-matching-recipient
    line 155, in run -> ctx.endpoint_host(_wait_active(mm, ingress_point_id), _SMTP_PORT)
    line 69, in _wait_active -> return r["ARecord"]
    KeyError: 'ARecord'

  mailmanager.address-list-gated-traffic-policy-admits-only-listed-recipients
    line 179, in run -> ctx.endpoint_host(_active_a_record(ctx, mm, ingress_point_id), _SUBMISSION_PORT)
    line 83, in _active_a_record -> return point["ARecord"]
    KeyError: 'ARecord'

Source of the divergence: services/service-com-amazonaws-mailmanager-mailmanagersvc/src/ops/get_ingress_point.rs:217 `a_record: None,` with the explanatory note at lines 39-45 ("`ARecord` ... is reported as absent: ... this emulator provisions no inbound SMTP listener for an ingress endpoint"). Smithy confirms the member exists on the response: GetIngressPointResponse.ARecord -> IngressPointARecord.

## Steps to Reproduce
1. create_archive(ArchiveName=<name>) -> ArchiveId.
2. create_rule_set(RuleSetName=<name>, Rules=[{"Actions":[{"Archive":{"TargetArchive":<ArchiveId>}}]}]) -> RuleSetId.
3. create_traffic_policy(TrafficPolicyName=<name>, PolicyStatements=[], DefaultAction="ALLOW") -> TrafficPolicyId.
4. create_ingress_point(IngressPointName=<name>, Type="AUTH", RuleSetId=<RuleSetId>, TrafficPolicyId=<TrafficPolicyId>, IngressPointConfiguration={"SmtpPassword": <password>}, TlsPolicy="FIPS") -> IngressPointId.
5. Poll get_ingress_point(IngressPointId=<IngressPointId>) until Status is no longer PROVISIONING/UPDATING. Observe Status == "ACTIVE".
6. Read response["ARecord"] -> KeyError: the member is absent from the ACTIVE endpoint's response. On AWS it is present and names a host that accepts SMTP on 587.
7. (Blocked by step 6 on the emulator) Connect to that host on 587, EHLO/STARTTLS/EHLO, AUTH with username=<IngressPointId> password=<password>, MAIL FROM/RCPT TO. With a DENY statement matching the recipient, AWS answers 550 "5.7.1 Delivery not authorized, message refused"; a non-matching recipient answers 250. A delivered message is then findable with start_archive_search/get_archive_search_results on the archive from step 1.
