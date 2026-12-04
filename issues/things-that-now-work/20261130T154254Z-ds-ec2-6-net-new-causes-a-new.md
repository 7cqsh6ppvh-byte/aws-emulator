Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ds__ec2.create-microsoft-ad-round-trips-name-short-name-description-edition-and-vpc ds__ec2.add-tags-to-resource-on-a-creating-directory-rejected-client-exception ds__ec2.enable-ldaps-on-a-creating-directory-rejected-directory-unavailable ds__ec2.register-certificate-non-pem-body-rejected-invalid-certificate-before-stage-check ds__ec2.register-certificate-valid-pem-on-a-creating-directory-rejected-directory-unavailable ds__ec2.reset-user-password-on-a-creating-directory-rejected-directory-unavailable
Issue-Key: ds__ec2.create-microsoft-ad-round-trips-name-short-name-description-edition-and-vpc|run#16|AssertionError|assert d["Stage"] == "Creating", f"a fresh directory left Requested for {d['Stage']!r}"
Issue-Key: ds__ec2.add-tags-to-resource-on-a-creating-directory-rejected-client-exception|run#5|AssertionError|assert d["Stage"] == "Creating", f"precondition: the directory should be Creating, is {d['Stage']!r}"
Issue-Key: ds__ec2.enable-ldaps-on-a-creating-directory-rejected-directory-unavailable|run#5|AssertionError|assert d["Stage"] == "Creating", f"precondition: the directory should be Creating, is {d['Stage']!r}"
Issue-Key: ds__ec2.register-certificate-non-pem-body-rejected-invalid-certificate-before-stage-check|run#5|AssertionError|assert d["Stage"] == "Creating", f"precondition: the directory should be Creating, is {d['Stage']!r}"
Issue-Key: ds__ec2.register-certificate-valid-pem-on-a-creating-directory-rejected-directory-unavailable|run#7|AssertionError|assert d["Stage"] == "Creating", f"precondition: the directory should be Creating, is {d['Stage']!r}"
Issue-Key: ds__ec2.reset-user-password-on-a-creating-directory-rejected-directory-unavailable|run#5|AssertionError|assert d["Stage"] == "Creating", f"precondition: the directory should be Creating, is {d['Stage']!r}"
Issue-Commit: af0796f20e8e114741717903a59d17f4de9fea84

# ds__ec2: 6 net-new causes — a new Managed Microsoft AD is Active immediately (never Creating), so the Creating-stage refusals of AddTagsToResource, EnableLDAPS, RegisterCertificate and ResetUserPassword are unreachable

> _Note: this issue was identified against the code base at commit `af0796f20e8e114741717903a59d17f4de9fea84`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateMicrosoftAD

## Description
Six net-new behavioral root causes on the Directory Service / EC2 boundary. The directory lifecycle has no Creating dwell, and the four stage-gated write refusals that AWS produces while a directory is Creating are not implemented at all. A fixer must close ALL SIX before submitting.

Related open issues that do NOT own these checks: 20261102T102235Z-ds-ec2-seven-net-new-root-causes-createmicrosoftad.md (its cause 7 describes instant-Active, but only for ds__ec2.update-number-of-domain-controllers-...; it carries none of the six check ids below) and 20261024T015148Z-ds-directory-service-a-new-microsoft-ad-is-instantly.md (instant-Active for other checks). Neither covers the causes here.

Cause 1 of 6 — a freshly created Managed Microsoft AD never passes through DirectoryStage "Creating"; it is already "Active" on the first read after CreateMicrosoftAD.
AWS: Smithy: CreateMicrosoftAD(Name @required, Password @required, VpcSettings @required, Edition) returns DirectoryId; DescribeDirectories projects DirectoryDescription.Stage as the DirectoryStage enum, whose values are Requested | Creating | Created | Active | Inoperable | Impaired | Restoring | RestoreFailed | Deleting | Deleted | Failed | Updating. Recorded behavior: a new directory is briefly "Requested" and then dwells in "Creating" for a long provisioning window (the checks budget minutes for it, and poll only past the seconds-long "Requested" stage) before it becomes "Active".
Emulator: the first DescribeDirectories read after CreateMicrosoftAD already reports Stage 'Active' — the "Creating" stage is never observable. The replay message is "precondition: the directory should be Creating, is 'Active'" / "a fresh directory left Requested for 'Active'".
Why: every client that polls for readiness sees a directory as usable the instant it is requested, and every stage-gated refusal in the whole service becomes unreachable — a client whose provisioning code is written to wait before configuring LDAPS, certificates, users or tags is never told to wait, and is never exercised against the refusals AWS actually sends.
Fix: the directory lifecycle in the ds state machine — a created directory must enter Requested, advance to Creating, and only advance to Active on the clock; the stage must be read from that state by the DescribeDirectories projection.
Traces: ds__ec2.create-microsoft-ad-round-trips-name-short-name-description-edition-and-vpc (fails on the final Stage assertion only; the Name/ShortName/Description/Type/Edition/Size/VpcSettings/AvailabilityZones/DesiredNumberOfDomainControllers assertions ahead of it all pass now). Cause 1 also blocks causes 2-6 from being observable at all.

Cause 2 of 6 — AddTagsToResource on a directory that is still Creating is accepted instead of refused ClientException.
AWS: Smithy: AddTagsToResource(ResourceId @required @pattern ^[d]-[0-9a-f]{10}$, Tags @required) models ClientException (client, HTTP 400). Recorded behavior: a tag write against a directory whose stage is not Active is refused HTTP 400 ClientException and changes no tag. Message template: the fixed text "The operation is not supported for directories in this state. Directory Status: " followed by the blocking stage taken from the directory's state (here "Creating"), then the envelope " : RequestId: " <request id>. The stage name and the request id are the only variable parts.
Emulator: the stage gate does not exist (and cannot fire, per cause 1), so the write is accepted.
Why: a caller mutating tags during provisioning gets a 200 and believes the tag landed on AWS too; its error handling for the in-flight directory is never exercised, and the post-refusal invariant (ListTagsForResource still shows only the create-time tag) is untested.
Fix: AddTagsToResource's handler — a stage check against the directory record before any tag is written, emitting ClientException with the message above.
Traces: ds__ec2.add-tags-to-resource-on-a-creating-directory-rejected-client-exception.

Cause 3 of 6 — EnableLDAPS on a directory that is still Creating is not refused DirectoryUnavailableException.
AWS: Smithy: EnableLDAPS(DirectoryId @required, Type @required LDAPSType) models DirectoryDoesNotExistException and DirectoryUnavailableException (both client, HTTP 400). Recorded behavior: the directory lookup SUCCEEDS and the stage refuses — HTTP 400 DirectoryUnavailableException. Message template: fixed text "Directory: '" + the DirectoryId from the request + "' is not available for LDAPS operation." then " : RequestId: " <request id>. The directory id and the request id are the only variable parts. The refused enable leaves DescribeLDAPSSettings' LDAPSSettingsInfo an empty list, before and after.
Emulator: unreachable because of cause 1, and no stage gate is implemented on EnableLDAPS.
Why: a client enabling LDAPS as part of its provisioning sequence gets no signal that the directory is not ready, so it proceeds as if LDAPS were being enabled while AWS would have rejected the call.
Fix: EnableLDAPS's handler — resolve the directory first (DirectoryDoesNotExistException), then gate on stage != Active with DirectoryUnavailableException and the message above, writing no LDAPS setting.
Traces: ds__ec2.enable-ldaps-on-a-creating-directory-rejected-directory-unavailable.

Cause 4 of 6 — RegisterCertificate does not validate the certificate body before the stage, so a non-PEM body on a Creating directory does not produce InvalidCertificateException.
AWS: Smithy: RegisterCertificate(DirectoryId @required, CertificateData @required @length 1..8192, Type CertificateType) models InvalidCertificateException, DirectoryUnavailableException and DirectoryDoesNotExistException (all client, HTTP 400). Recorded behavior: the body is parsed BEFORE the stage is consulted, so a body that is not a PEM certificate is refused HTTP 400 InvalidCertificateException even while the directory is Creating — this code wins over DirectoryUnavailableException. Message template: fixed text "Certificate is not valid. Could not register the certificate with the directory " + the DirectoryId from the request, then " : RequestId: " <request id>. ListCertificates stays empty afterwards.
Emulator: unreachable because of cause 1; the validation-before-stage ordering is not implemented.
Why: a client that sends a malformed certificate is told the wrong thing (or nothing) about WHY it was rejected, so it retries later instead of fixing the body — the two refusals are distinguished by AWS precisely so the caller can tell a bad input from a bad moment.
Fix: RegisterCertificate's validation — parse/validate CertificateData first and raise InvalidCertificateException, only then apply the stage gate.
Traces: ds__ec2.register-certificate-non-pem-body-rejected-invalid-certificate-before-stage-check.

Cause 5 of 6 — RegisterCertificate with a well-formed CA certificate on a Creating directory is not refused DirectoryUnavailableException.
AWS: Smithy: same operation and modeled errors as cause 4. Recorded behavior: a valid self-signed CA PEM registered while the directory is Creating is refused HTTP 400 DirectoryUnavailableException. Message template: fixed text "Operation could not be performed because directory " + the DirectoryId from the request + " is unavailable." then " : RequestId: " <request id>. Note this is a DIFFERENT sentence from EnableLDAPS's DirectoryUnavailableException message in cause 3 — the per-operation wording is the requirement. ListCertificates is empty before and after the refusal.
Emulator: unreachable because of cause 1; no stage gate on RegisterCertificate.
Why: a client registering its LDAPS CA during provisioning gets a success (or a wrongly-coded failure) where AWS refuses, so the certificate it believes is registered does not exist.
Fix: RegisterCertificate's handler — the stage gate after body validation, emitting DirectoryUnavailableException with this operation's own message, and no certificate written.
Traces: ds__ec2.register-certificate-valid-pem-on-a-creating-directory-rejected-directory-unavailable.

Cause 6 of 6 — ResetUserPassword on a directory that is still Creating is not refused DirectoryUnavailableException.
AWS: Smithy: ResetUserPassword(DirectoryId @required, UserName @required @length 1..64, NewPassword @required @length 1..127 @sensitive) models DirectoryUnavailableException, EntityDoesNotExistException, UserDoesNotExistException and InvalidPasswordException (all client, HTTP 400). Recorded behavior: once the user API knows the directory, a reset on a non-Active directory is refused HTTP 400 DirectoryUnavailableException, and DescribeDirectories still serves the directory (so the refusal is the stage, not the lookup). Message template: fixed text "Could not reset user password as directory: " + the DirectoryId from the request + " is not in Active state." then " : RequestId: " <request id>.
Emulator: unreachable because of cause 1; no stage gate on ResetUserPassword.
Why: a client resetting the Admin password as the last step of provisioning believes the new password took effect while AWS refused it, leaving it with a credential that does not work.
Fix: ResetUserPassword's handler — gate on the directory's stage != Active with DirectoryUnavailableException and the message above, before touching any user record.
Traces: ds__ec2.reset-user-password-on-a-creating-directory-rejected-directory-unavailable.

## Evidence
Behavioral replay of suite simparity-behavioral-aws-v1 against this checkout (ds__ec2: 13/21 passed, 8 failed; two of the eight are already owned by 20261102T102235Z-ds-ec2-seven-net-new-root-causes-createmicrosoftad.md and are excluded here). Generated directory ids / VPC ids / subnet ids / request ids are per-run values and are not requirements; only the status, error code and the fixed text of each message are.

All six failures reduce to the directory lifecycle, and five of them are blocked at the same precondition:

1) ds__ec2.create-microsoft-ad-round-trips-name-short-name-description-edition-and-vpc — CreateMicrosoftAD(Name=sim2realds<uniq>.test, Password, Edition=Standard, ShortName=S2R<uniq>, Description="managed AD with LDAPS probe", VpcSettings on two subnets in different AZs), then DescribeDirectories.
   expected: Stage == 'Creating' ("a fresh directory left Requested for ...")
   actual:   AssertionError: a fresh directory left Requested for 'Active'
   Everything asserted before it (Name, ShortName, Description, Type=MicrosoftAD, Edition=Standard, Size=Small, VpcSettings.VpcId, VpcSettings.SubnetIds, VpcSettings.AvailabilityZones, DesiredNumberOfDomainControllers=2) passed.

2) ds__ec2.add-tags-to-resource-on-a-creating-directory-rejected-client-exception
   actual:   AssertionError: precondition: the directory should be Creating, is 'Active'
   never reached: AddTagsToResource(ResourceId=<directory id>, Tags=[{late: v}]) must answer HTTP 400 ClientException "The operation is not supported for directories in this state. Directory Status: Creating : RequestId: <rid>" (fixed text up to "Directory Status: "; the stage name is state, the rid per-run), and ListTagsForResource must still show only the create-time tag.

3) ds__ec2.enable-ldaps-on-a-creating-directory-rejected-directory-unavailable
   actual:   AssertionError: precondition: the directory should be Creating, is 'Active'
   never reached: DescribeLDAPSSettings == [] as a control, then EnableLDAPS(DirectoryId, Type=Client) must answer HTTP 400 DirectoryUnavailableException "Directory: '<directory id>' is not available for LDAPS operation. : RequestId: <rid>", and LDAPSSettingsInfo must still be [].

4) ds__ec2.register-certificate-non-pem-body-rejected-invalid-certificate-before-stage-check
   actual:   AssertionError: precondition: the directory should be Creating, is 'Active'
   never reached: RegisterCertificate(DirectoryId, CertificateData="not-a-pem-"*10, Type=ClientLDAPS) must answer HTTP 400 InvalidCertificateException "Certificate is not valid. Could not register the certificate with the directory <directory id> : RequestId: <rid>" — i.e. the body check runs BEFORE the stage check — and ListCertificates must stay [].

5) ds__ec2.register-certificate-valid-pem-on-a-creating-directory-rejected-directory-unavailable
   actual:   AssertionError: precondition: the directory should be Creating, is 'Active'
   never reached: RegisterCertificate(DirectoryId, CertificateData=<self-signed CA PEM>, Type=ClientLDAPS) must answer HTTP 400 DirectoryUnavailableException "Operation could not be performed because directory <directory id> is unavailable. : RequestId: <rid>", with ListCertificates [] before and after.

6) ds__ec2.reset-user-password-on-a-creating-directory-rejected-directory-unavailable
   actual:   AssertionError: precondition: the directory should be Creating, is 'Active'
   never reached: ResetUserPassword(DirectoryId, UserName=Admin, NewPassword=<strong>) must answer HTTP 400 DirectoryUnavailableException "Could not reset user password as directory: <directory id> is not in Active state. : RequestId: <rid>", while DescribeDirectories still serves the directory.

Model evidence (services/service-com-amazonaws-directoryservice-directoryservice-20150416/smithy-model/com-amazonaws-directoryservice-directoryservice-20150416.json): DirectoryStage enum = Requested | Creating | Created | Active | Inoperable | Impaired | Restoring | RestoreFailed | Deleting | Deleted | Failed | Updating. AddTagsToResource models ClientException (400); EnableLDAPS models DirectoryDoesNotExistException and DirectoryUnavailableException (400); RegisterCertificate models InvalidCertificateException, DirectoryUnavailableException and DirectoryDoesNotExistException (400) with CertificateData @length 1..8192; ResetUserPassword models DirectoryUnavailableException, EntityDoesNotExistException, UserDoesNotExistException (400).

## Steps to Reproduce
1. Clone this checkout and replay suite simparity-behavioral-aws-v1 against the booted emulator (these checks drive both ds and ec2).
2. Create a VPC with two subnets in different Availability Zones, then call CreateMicrosoftAD(Name=<label>.test, Password, Edition=Standard, VpcSettings={VpcId, SubnetIds:[a,b]}).
3. Cause 1: poll DescribeDirectories until Stage != 'Requested' and read Stage. It is 'Active' on the first read; AWS reports 'Creating' for a long provisioning window first.
4. Cause 2: while the directory is Creating, call AddTagsToResource(ResourceId=<directory id>, Tags=[{Key:late,Value:v}]) and observe it is accepted instead of HTTP 400 ClientException "The operation is not supported for directories in this state. Directory Status: Creating : RequestId: <rid>"; ListTagsForResource must still show only the create-time tag.
5. Cause 3: while Creating, call DescribeLDAPSSettings (expect []), then EnableLDAPS(DirectoryId, Type=Client) and observe no HTTP 400 DirectoryUnavailableException "Directory: '<directory id>' is not available for LDAPS operation. : RequestId: <rid>".
6. Cause 4: while Creating, call RegisterCertificate(DirectoryId, CertificateData="not-a-pem-"*10, Type=ClientLDAPS) and observe no HTTP 400 InvalidCertificateException "Certificate is not valid. Could not register the certificate with the directory <directory id> : RequestId: <rid>" — the body must be validated before the stage.
7. Cause 5: while Creating, call RegisterCertificate(DirectoryId, CertificateData=<self-signed CA PEM>, Type=ClientLDAPS) and observe no HTTP 400 DirectoryUnavailableException "Operation could not be performed because directory <directory id> is unavailable. : RequestId: <rid>"; ListCertificates must be [] throughout.
8. Cause 6: while Creating, call ResetUserPassword(DirectoryId, UserName=Admin, NewPassword=<strong password>) and observe no HTTP 400 DirectoryUnavailableException "Could not reset user password as directory: <directory id> is not in Active state. : RequestId: <rid>", while DescribeDirectories still serves the directory.
