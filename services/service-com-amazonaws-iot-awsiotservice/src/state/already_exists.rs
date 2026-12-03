// SPDX-License-Identifier: CC0-1.0

//! How this service REFUSES a create whose name is already taken, and what the refusal
//! reports besides its sentence.
//!
//! AWS IoT has no single already-exists sentence, exactly as it has no single not-found
//! one ([`super::not_found`]): each resource FAMILY states the collision in its own fixed
//! text, whose only variable part is the IDENTIFIER of the resource that already holds the
//! name — for most families the one the REQUEST carried, and for the Device Defender
//! families the existing record's ARN — never any other value of one call.
//!
//! * The POLICY family, whose create is refused "by name", words it
//!   `<Family> cannot be created - name already exists (name=<name>)`
//!   ([`name_already_exists`]).
//! * The DEVICE DEFENDER named resources — a mitigation action, a scheduled audit —
//!   report the resource that already holds the name by its ARN:
//!   `Resource already exists for account with different attributes, <arn>`
//!   ([`resource_already_exists`]). This is the one family whose variable part is read
//!   from the STORE rather than from the request, because what it reports is the full
//!   identity (partition, region, account, resource path) of the record that exists.
//! * The ROLE ALIAS family states the collision with the family's own two-word noun and
//!   scopes it to the account: `Role alias <name> already exists for this account`
//!   ([`existing_role_alias_message`]).
//! * The JOBS and COMMANDS planes word it `<Family> <id> already exists.`, with a
//!   terminating period ([`plane_already_exists`]).
//! * The THING family names the dimension that conflicts and the account the collision is
//!   scoped to: `Thing <name> already exists in account with different attributes`.
//! * The THING GROUP and THING TYPE families name theirs as `properties`, scoped to the
//!   `current account`, with the family noun in TWO capitalised words; the BILLING GROUP
//!   family states its collision the same way
//!   ([`existing_billing_group_message`]).
//! * The TOPIC RULE family single-quotes the name and scopes the collision to the
//!   account: `Topic Rule '<name>' already exists for account`.
//! * The CERTIFICATE PROVIDER family BRACKETS the name and scopes the collision to the
//!   account: `Certificate provider [<name>] already exists for this account`
//!   ([`existing_certificate_provider_message`]).
//! * The CERTIFICATE families state the collision in their OWN plane's words, the way
//!   every refusal of those two planes does: a CA certificate the CA registry already
//!   holds names the member that identifies the existing record
//!   ([`existing_ca_certificate_message`]), while a DEVICE certificate the account has
//!   already provisioned or registered is stated with a sentence carrying no variable part
//!   at all ([`EXISTING_REGISTERED_CERTIFICATE_MESSAGE`]), the existing record being
//!   reported through the exception's `resourceId`/`resourceArn` members instead.
//! * The SOFTWARE PACKAGE family does not report an existing resource at all: it reports
//!   a duplicate REQUEST, as a conditional-check failure
//!   ([`existing_package_message`]).
//! * The AUDIT SUPPRESSION family has no name, id or ARN to report: its identity is the
//!   PAIR of an audit check and a resource identifier, so its sentence states BOTH halves
//!   of the pair the request carried — the check by name and the identifier as its JSON
//!   object — while a repeat of a `clientRequestToken` is stated by the member that carried
//!   it ([`existing_audit_suppression_message`],
//!   [`existing_audit_suppression_token_message`]).
//! * The AUTHORIZER family's sentence lives beside that family's other rules
//!   ([`super::existing_authorizer_message`]).
//!
//! Which MEMBERS the 409 body carries is the family's too, and is decided by the handler:
//! the families whose refusal reports the record that already exists — a policy, a role
//! alias, an authorizer — fill `resourceId`/`resourceArn`, while the registry, jobs,
//! commands, packages and rules families send the message alone. Both members are
//! optional on `ResourceAlreadyExistsException` and `resourceId` is on
//! `ConflictException` (`smithy_query(query="shape",shape="ResourceAlreadyExistsException")`),
//! so a body that fills one AWS leaves absent is a shape a strict client does not expect.
//!
//! Every operation that creates a resource of a family refuses a taken name with that
//! family's sentence, so two creates of one family cannot word one collision two ways —
//! which is why these sentences live here rather than in each handler.

use crate::ops::types::ResourceIdentifier;

/// The sentence a family that refuses a create BY NAME states a taken name with: the
/// family noun, the fixed clause, and the name the request asked for in `name=<...>`.
///
/// The noun is the family's own spelling of itself (`Policy`), and nothing of the stored
/// record is part of the sentence.
fn name_already_exists(family: &str, name: &str) -> String {
    format!("{family} cannot be created - name already exists (name={name})")
}

/// The sentence the DEVICE DEFENDER named resources state a taken name with: one fixed
/// clause for the whole family, whose single variable part is the ARN of the resource the
/// account ALREADY holds.
///
/// Nothing of the refused request is in it — not even the name it asked for, which the ARN
/// already carries — and no family noun, so the two Device Defender creates word one
/// collision one way. The ARN is the existing record's own
/// ([`super::mitigation_action_arn`], [`super::scheduled_audit_arn`]), which is why this
/// clause reports the conflicting resource's full identity: partition, region, account and
/// resource path.
fn resource_already_exists(existing_arn: &str) -> String {
    format!("Resource already exists for account with different attributes, {existing_arn}")
}

/// The sentence the JOBS and COMMANDS planes state a taken id with: the family noun, the
/// id the request carried, and the fixed clause ` already exists.` — terminated by a
/// period, unlike the registry families' sentences.
fn plane_already_exists(family: &str, id: &str) -> String {
    format!("{family} {id} already exists.")
}

/// How this service refuses a `CreatePolicy` under a name the account already holds a
/// policy under.
pub fn existing_policy_message(policy_name: &str) -> String {
    name_already_exists("Policy", policy_name)
}

/// How this service refuses a `CreateRoleAlias` under a name the account already holds an
/// alias under.
///
/// This family spells its noun as the two words every refusal about ONE role alias uses
/// ([`super::missing_role_alias_message`]) and scopes the collision to the account, since
/// an alias is an account-wide record rather than a regional one; the only variable part
/// is the name the request carried.
pub fn existing_role_alias_message(role_alias: &str) -> String {
    format!("Role alias {role_alias} already exists for this account")
}

/// How this service refuses a `CreateJob` under an id a job already holds — the id a job
/// "must be unique for your account".
pub fn existing_job_message(job_id: &str) -> String {
    plane_already_exists("Job", job_id)
}

/// How this service refuses a `CreateJobTemplate` under an id a job template already
/// holds: the jobs plane's clause, which every resource of that plane shares, with this
/// family's noun in TWO capitalised words.
pub fn existing_job_template_message(job_template_id: &str) -> String {
    plane_already_exists("Job Template", job_template_id)
}

/// How this service refuses a `CreateCommand` under an id a command already holds: the
/// jobs plane's clause, which the commands plane shares.
pub fn existing_command_message(command_id: &str) -> String {
    plane_already_exists("Command", command_id)
}

/// How this service refuses a `CreateThing` whose name is registered already with
/// DIFFERENT attributes — the dimension a thing's create conflicts on, since a repeat
/// create of the same attributes succeeds.
///
/// The sentence names that dimension and the ACCOUNT the collision is scoped to, so the
/// caller is told the name is taken account-wide rather than in one region.
pub fn existing_thing_message(thing_name: &str) -> String {
    format!("Thing {thing_name} already exists in account with different attributes")
}

/// How this service refuses a `CreateThingGroup` (or a `CreateDynamicThingGroup`) whose
/// name a group with different PROPERTIES holds.
///
/// This family's noun is TWO capitalised words and its account clause is the `current`
/// account's — a wording of its own, not the thing family's.
pub fn existing_thing_group_message(thing_group_name: &str) -> String {
    format!(
        "Thing Group {thing_group_name} already exists in current account with different \
         properties"
    )
}

/// How this service refuses a `CreateBillingGroup` whose name a group with different
/// PROPERTIES holds.
///
/// The dimension a billing group's create conflicts on is its PROPERTIES — the operation
/// documents "If this call is made multiple times using the same billing group name and
/// configuration, the call will succeed. If this call is made with the same billing group
/// name but different configuration a ResourceAlreadyExistsException is thrown" — which is
/// the thing-group family's dimension, so the collision is stated in that family's sentence
/// with this family's noun, exactly as the thing-type family's is
/// ([`existing_thing_type_message`]).
pub fn existing_billing_group_message(billing_group_name: &str) -> String {
    format!(
        "Billing Group {billing_group_name} already exists in current account with different \
         properties"
    )
}

/// How this service refuses a `CreateThingType` whose name a type with different
/// PROPERTIES holds: the thing-group family's sentence, with the thing-type noun.
pub fn existing_thing_type_message(thing_type_name: &str) -> String {
    format!(
        "Thing Type {thing_type_name} already exists in current account with different \
         properties"
    )
}

/// How this service refuses a `CreateTopicRule` under a rule name the account already
/// holds: the name SINGLE-QUOTED, and the collision scoped to the account.
pub fn existing_topic_rule_message(rule_name: &str) -> String {
    format!("Topic Rule '{rule_name}' already exists for account")
}

/// How this service refuses a `CreateCertificateProvider` under a name the account already
/// holds a certificate provider under.
///
/// This family BRACKETS the name the request carried — the way every certificate-provider
/// refusal states a name it reports back
/// ([`super::missing_certificate_provider_message`]) — and scopes the collision to the
/// account, since a provider is an account-wide record rather than a regional one.
pub fn existing_certificate_provider_message(certificate_provider_name: &str) -> String {
    format!("Certificate provider [{certificate_provider_name}] already exists for this account")
}

/// How this service refuses a `RegisterCACertificate` of CA certificate MATERIAL the
/// account's CA registry already holds a record for.
///
/// A certificate is not named by the caller: its identity is its own fingerprint
/// ([`super::certificate_id`]), so this plane states the collision by naming the MEMBER
/// that identifies the existing record, `certificateId`, parenthesised after the fixed
/// clause — the same way every CA-plane refusal names the certificate it is about.
///
/// The DEVICE certificate plane words its own collision differently
/// ([`EXISTING_REGISTERED_CERTIFICATE_MESSAGE`]), exactly as the two planes word their
/// state preconditions differently
/// ([`super::ca_certificates::active_ca_certificate_deletion_message`] against
/// [`super::active_certificate_deletion_message`]): the two registries are reached through
/// different URIs and are remediated by different operations.
pub fn existing_ca_certificate_message(certificate_id: &str) -> String {
    format!("Certificate already exists (certificateId: {certificate_id})")
}

/// How this service refuses a `RegisterCertificate` of DEVICE certificate MATERIAL the
/// account already holds a certificate for.
///
/// FIXED text with NO variable part: this plane states the CONDITION the material is in —
/// already provisioned or registered — rather than naming the record, and the record that
/// exists is reported through `ResourceAlreadyExistsException`'s `resourceId` and
/// `resourceArn` members, which the shape carries for exactly that
/// (`smithy_query(query="shape",shape="ResourceAlreadyExistsException")`). So no id of one
/// call is interpolated into the sentence, and a client matching on the text matches it
/// whatever material was refused.
pub const EXISTING_REGISTERED_CERTIFICATE_MESSAGE: &str =
    "The certificate is already provisioned or registered";

/// How this service refuses a `CreateMitigationAction` under a name the account already
/// holds a mitigation action under: the Device Defender family's clause, naming the
/// existing action's ARN.
pub fn existing_mitigation_action_message(action_arn: &str) -> String {
    resource_already_exists(action_arn)
}

/// How this service refuses a `CreateScheduledAudit` under a name the account already
/// holds a scheduled audit under.
///
/// A scheduled audit is a DEVICE DEFENDER named resource, so its collision is stated in
/// that family's clause ([`resource_already_exists`]) — the same one the other Device
/// Defender create refuses with ([`existing_mitigation_action_message`]) — naming the ARN
/// of the schedule the account already holds. The family's NOT-FOUND sentence is in the
/// audit subsystem's voice instead ([`super::missing_scheduled_audit_message`]), exactly
/// as the mitigation-action family's two sentences are.
pub fn existing_scheduled_audit_message(scheduled_audit_arn: &str) -> String {
    resource_already_exists(scheduled_audit_arn)
}

/// How this service refuses a `CreateAuditSuppression` for a pair the account already holds
/// an audit suppression for.
///
/// A suppression has no name, id or ARN of its own: its identity is the PAIR of the audit
/// check and the resource identifier ([`super::AuditSuppressionKey`]), so BOTH halves of the
/// pair the request carried are the sentence's variable parts — a caller that suppresses one
/// check over many resources is told WHICH resource collided. The check is a name, stated as
/// it arrived; the identifier is a structure, stated as the JSON object of the members the
/// request named ([`super::resource_identifier_json`]), which is how the wire carries it.
pub fn existing_audit_suppression_message(
    check_name: &str,
    resource_identifier: &ResourceIdentifier,
) -> String {
    format!(
        "Audit Suppression with checkName={check_name} and ResourceIdentifier={} already exists",
        super::resource_identifier_json(resource_identifier)
    )
}

/// How this service refuses a `CreateAuditSuppression` whose `clientRequestToken` an audit
/// suppression of the account already holds.
///
/// The model documents the token as unique across them — "each audit supression must have a
/// unique client request token. If you try to create a new audit suppression with the same
/// token as one that already exists, an exception occurs" — so a repeat token is its own
/// collision, stated in this family's clause ([`existing_audit_suppression_message`]) with
/// the member the request carried the token at as its variable part.
pub fn existing_audit_suppression_token_message(client_request_token: &str) -> String {
    format!(
        "Audit suppression with clientRequestToken={client_request_token} already exists for \
         this account"
    )
}

/// How this service refuses a `CreatePackage` under a name the catalog already holds.
///
/// This family reports a duplicate REQUEST rather than an existing resource — the create
/// carries an `@idempotencyToken`, so a second create under a taken name is read as a
/// repeat of the request that took it, and the refusal is phrased as the conditional
/// check that failed. A duplicate VERSION of a package is stated in the same form, with
/// the version appended ([`super::duplicate_package_version_message`]).
pub fn existing_package_message(package_name: &str) -> String {
    format!("Conditional check failure: Received duplicate request for package {package_name}")
}
