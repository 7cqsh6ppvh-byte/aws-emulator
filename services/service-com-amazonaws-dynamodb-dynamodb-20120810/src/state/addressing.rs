// SPDX-License-Identifier: CC0-1.0

//! How a `TableName`, a table ARN and a `ResourceArn` are read and held to their form.
//!
//! One file for the ADDRESSING half of this service's requests: the two spellings a member
//! that names a table accepts ("You can also provide the Amazon Resource Name (ARN) of the
//! table in this parameter" — `CreateTable$TableName`), the form a bare NAME must take, the
//! fields a table ARN must carry and the Region it must address, and the clause each of
//! those refusals states. It is about the IDENTIFIER a request carries rather than about
//! what the store holds, so it lives beside [`super`]; `super` re-exports it, so every
//! caller still names it `crate::state::…`.

use super::*;

/// The requirement phrase for a value that is spelled as an ARN and CANNOT BE READ AS ONE:
/// a field missing or empty, or a field count that is not an ARN's.
///
/// A member that takes either a name or an ARN (`TableArn`, which the data-plane
/// `TableName` members target) states the ARN FORM rather than the name's pattern when
/// the value it refused was an attempt at an ARN: the pattern a bare table name must
/// satisfy says nothing about which ARN field was wrong.
///
/// The clause states the ARN template AND the form a RESOURCE NAME must take, which is the
/// table name's own ([`MIN_TABLE_NAME_LENGTH`], [`MAX_TABLE_NAME_LENGTH`],
/// [`TABLE_NAME_PATTERN`]): no resource name could be read out of such a value at all, so
/// what the clause states is the whole form the value should have taken.
///
/// A value that IS a well-formed ARN of a table, whose own TABLE NAME breaks that form, is a
/// different clause: the rule (or rules) that name broke, stated over the table name of the
/// ARN and without the template ([`arn_table_name_requirement`]) — the value took an ARN's
/// shape, so the shape is not what a caller has to correct.
pub fn arn_form_requirement() -> String {
    format!(
        "Valid ARN format is \
         'arn:<awsPartition>:<vendor>:<region>:<subscriber>:resourceType/resourceName', where \
         Resource name must have length less than or equal to {MAX_TABLE_NAME_LENGTH}, \
         Resource name must have length greater than or equal to {MIN_TABLE_NAME_LENGTH}, \
         Resource name must satisfy regular expression pattern: {}",
        unanchored(TABLE_NAME_PATTERN)
    )
}

/// The requirement phrase for a well-formed table ARN whose own TABLE NAME breaks the form a
/// table name must take: the rule (or rules) that name broke, each stated over the TABLE NAME
/// OF THE ARN.
///
/// The value WAS read as a table's ARN, so what a caller has to correct is the name inside it
/// rather than the shape of an ARN: the clause names the rules that name broke and states no
/// template, which is what a value no ARN could be read from earns instead
/// ([`arn_form_requirement`]).
///
/// EVERY rule the name breaks is stated, in the order a name is read ([`table_name_rules`]),
/// exactly as the clauses of a BARE name's refusal are ([`table_name_form_clauses`]): one
/// name can break two of them at once, and a refusal that stated one would send the caller
/// back for the other.
///
/// A rule whose phrase is not worded over the subject this clause replaces keeps that phrase
/// WHOLE ([`TableNameRule::requirement_body`]), so a phrase reworded later reads as its own
/// author wrote it rather than with two subjects in it.
fn arn_table_name_requirement(name: &str) -> String {
    table_name_rules(name)
        .into_iter()
        .map(|rule| match rule.requirement_body() {
            Some(body) => format!("{ARN_TABLE_NAME} {body}"),
            None => rule.requirement(),
        })
        .collect::<Vec<String>>()
        .join(", ")
}

/// The subject that clause states each rule over: the TABLE NAME an ARN of this member's one
/// resource kind carries.
const ARN_TABLE_NAME: &str = "Table name of ARN";

/// The form a table name must take: 3..=255 characters of
/// `[a-zA-Z0-9_.-]` (the `CreateTable$TableName` doc's own length and pattern —
/// the data-plane members target `TableArn`, which widens the modelled bound to
/// 1..=1024 so an ARN fits, while the name inside it keeps these).
pub(super) const MIN_TABLE_NAME_LENGTH: usize = 3;
pub(super) const MAX_TABLE_NAME_LENGTH: usize = 255;
pub(super) const TABLE_NAME_PATTERN: &str = "^[a-zA-Z0-9_.-]+$";

/// How AWS's refusals name the table-name member: the `tableName` path its own
/// request validator reports this constraint against, with the rejected name
/// echoed.
///
/// NOT the wire spelling `src/service.rs` restores for a violation of a bound
/// the MODEL declares, and deliberately so: the public model does not carry this
/// bound at all (the data-plane members target `TableArn`, length 1..=1024), so
/// this is a check the service itself makes, and the recorded AWS refusals for
/// it state the validator's own form — `Value 'ab' at 'tableName' failed to
/// satisfy constraint: Member must have length greater than or equal to 3` for
/// a two-character name on `GetItem`. The same clause is stated for every
/// operation that resolves a table name, and the echoed value is the name the
/// caller sent, never a figure of this emulator's.
pub const TABLE_NAME_MEMBER_PATH: &str = "tableName";

/// How a refusal names the member a point-in-time restore addresses its SOURCE TABLE BY ARN:
/// the `sourceTableArn` path the request validator reports a constraint on that member
/// against, with the rejected value echoed.
///
/// A member that carries an ARN ALONE — "The DynamoDB table that will be restored. This
/// value is an Amazon Resource Name (ARN)" (`RestoreTableToPointInTime$SourceTableArn`) — is
/// not the table-NAMING member, so a clause about the value it carried names this member and
/// not [`TABLE_NAME_MEMBER_PATH`]: the value never arrived in `TableName`, which that
/// operation's input does not even declare.
pub const SOURCE_TABLE_ARN_MEMBER_PATH: &str = "sourceTableArn";

/// The resource type a table's ARN names: `arn:<partition>:dynamodb:<region>:<account>:
/// table/<name>`, the form [`table_arn`] mints and the only one the `TableName` member
/// accepts.
pub(super) const TABLE_RESOURCE_TYPE: &str = "table";

/// The refusal an ARN of this service that names a resource of ANOTHER KIND earns, stated
/// as the SENTENCE naming the ARN: the offending ARN, as the request spelled it.
///
/// The TYPE field of the ARN is what is wrong with the value, and a fact about an ARN's own
/// field is stated over that ARN rather than as a constraint of the member that carried it
/// — exactly as the fact about its REGION field is ([`invalid_arn_region`]). Both are read
/// out of the same ARN by the same resolution, so both are stated in the same frame, and an
/// operation that states one form states the other in it too ([`ArnRefusalForm`]).
pub(super) fn invalid_resource_type(arn: &str) -> RequestError {
    refused(format!("{INVALID_RESOURCE_TYPE_REQUIREMENT} in '{arn}'"))
}

/// The same fact as that member's own CONSTRAINT: the member path, the ARN the request sent
/// and the requirement its resource-type field broke ([`invalid_member`]).
///
/// The echo is held to the longest value the MEMBER itself admits
/// ([`MAX_ECHOED_TABLE_NAME`]), like every other clause about this member.
fn resource_type_outside_this_service(member: &str, arn: &str) -> RequestError {
    let echoed = ::service_common::validation::quoted_echo_up_to(arn, MAX_ECHOED_TABLE_NAME);
    invalid_member(member, Some(&echoed), INVALID_RESOURCE_TYPE_REQUIREMENT)
}

/// The requirement phrase an ARN naming a resource of another kind fails: fixed text,
/// stating the FIELD of the ARN that is wrong rather than any form the value should have
/// taken — the resource type is wrong whatever the rest of the ARN says.
pub(super) const INVALID_RESOURCE_TYPE_REQUIREMENT: &str = "Invalid resource type";

/// The `TableName` member accepts a bare table name or the table's ARN ("You can
/// also provide the Amazon Resource Name (ARN) of the table in this parameter" —
/// the `CreateTable$TableName` doc). Resolve either to the bare name, refusing a
/// name outside the documented 3..=255 `[a-zA-Z0-9_.-]+` form.
///
/// A name outside that form is refused the way DynamoDB's request validator words a
/// constraint violation ([`invalid_member`]), because that is what this check is: the
/// member, the value and the constraint it broke.
pub fn resolve_table_name(table_name: &str) -> Result<String, RequestError> {
    resolve_table_name_of(TABLE_NAME_MEMBER_PATH, table_name)
}

/// The same resolution for a `TableName` carried by ONE ELEMENT of a request, whose
/// refusal names the member by the path that element's member sits at (`member`)
/// rather than by the request-level `tableName`.
///
/// A request-validator clause names the FULL path of the member it refused, so a
/// caller can find which element of a batched or transactional request was rejected:
/// the list the element came in, its position in that list, the action it states and
/// the leaf member ([`TABLE_NAME_MEMBER_PATH`]). The constraint and the echoed value
/// are the same whichever member carried the name, which is why there is one
/// resolution and only the path differs.
pub fn resolve_table_name_of(member: &str, table_name: &str) -> Result<String, RequestError> {
    resolve_table_name_framed(member, table_name, ArnRefusalForm::Sentence)
}

/// That resolution with the FRAME an ARN-field refusal is stated in made explicit, so the
/// operation that resolves the name chooses it ([`ArnRefusalForm`]).
fn resolve_table_name_framed(
    member: &str,
    table_name: &str,
    form: ArnRefusalForm,
) -> Result<String, RequestError> {
    // A value spelled as an ARN is refused in one of THREE ways, and which one depends
    // on what is wrong with it:
    //
    //   * a string that is NOT a well-formed table ARN — a required field missing or
    //     empty, or a resource name outside the form a table name takes — is refused by
    //     the ARN FORM, because that is what is wrong with it: the value was parsed as
    //     an ARN and the ARN is what it failed as;
    //   * an ARN OF THIS SERVICE whose resource type is not a table's names a resource
    //     of another kind, and the refusal says so over the ARN that was sent, in the
    //     frame this operation states an ARN field's refusals in ([`ArnRefusalForm`]);
    //   * any other well-formed ARN that does not name a table of this service is no way
    //     of naming a table, so it is refused as the table NAME it would have to be,
    //     by the pattern a table name must satisfy.
    let malformed_arn = || invalid_member(member, Some(table_name), &arn_form_requirement());
    let not_a_table_arn = || {
        invalid_member(
            member,
            Some(table_name),
            &pattern_requirement(TABLE_NAME_PATTERN),
        )
    };
    let name = match table_name.strip_prefix(ARN_PREFIX) {
        Some(rest) => {
            let fields: Vec<&str> = rest.splitn(5, ':').collect();
            let [partition, service, region, account, resource] = fields.as_slice() else {
                return Err(malformed_arn());
            };
            if partition.is_empty()
                || service.is_empty()
                || region.is_empty()
                || account.is_empty()
                || resource.is_empty()
            {
                return Err(malformed_arn());
            }
            if *service != "dynamodb" {
                return Err(not_a_table_arn());
            }
            // The resource TYPE this ARN names. An ARN of this service that names a
            // resource of another kind (a backup, or a mis-cased `Table`) is refused by
            // THAT, because the type is what is wrong with it.
            let (resource_type, path) = match resource.split_once('/') {
                Some((resource_type, path)) => (resource_type, path),
                None => (*resource, ""),
            };
            if resource_type != TABLE_RESOURCE_TYPE {
                return Err(form.resource_type_refusal(member, table_name));
            }
            // The resource NAME of a table's ARN is the table name, so it is held to
            // the table name's own form — and a well-formed table ARN whose name breaks
            // it is refused by the rule (or rules) THAT NAME broke, stated over the table
            // name of the ARN and over the whole ARN that was sent
            // ([`arn_table_name_requirement`]): what is unacceptable is the name inside
            // the ARN, not the characters of a bare name the caller never sent, and not
            // the shape of an ARN, which the value took. A resource name that is a PATH
            // (`<table>/index/<i>`, `<table>/stream/<label>`) addresses something deeper
            // than the table and breaks the form on the separator, as does an ARN with no
            // resource name at all.
            if table_name_violation(path).is_some() {
                return Err(invalid_member(
                    member,
                    Some(table_name),
                    &arn_table_name_requirement(path),
                ));
            }
            path
        }
        None => table_name,
    };
    // A BARE name is refused by the rules of the form it broke, naming the member and
    // echoing the name itself: there is no ARN to blame. One submitted value can break two of
    // those rules at once (a name both too short and outside the pattern), and WHICH of them
    // the refusal states follows the plane the request is on, exactly as an ARN-field refusal
    // does ([`ArnRefusalForm`]): a DATA-plane request addresses the items of the table its
    // name selects, so what it is told is why the value selects no table — the first rule it
    // broke — while a request that NAMES the table it creates or describes is told every rule
    // the name it chose breaks, so one round trip states the whole form.
    let stated = table_name_form_clauses(member, name);
    let stated: Vec<String> = match form {
        ArnRefusalForm::MemberClause => stated.into_iter().take(1).collect(),
        ArnRefusalForm::Sentence => stated,
    };
    match validation_message(stated) {
        Some(refusal) => Err(RequestError::Validation(refusal)),
        None => Ok(name.to_string()),
    }
}

/// Every clause a bare table NAME that breaks its form earns: one per rule it broke, in the
/// order [`table_name_violations`] states them, each naming `member` and echoing the name.
///
/// Public because the refusal the validating WALK raises on such a member is restated
/// through it (`crate::service`): the member admits an ARN as well as a name, so the bound
/// the model declares on it is wider than the form a NAME takes, and the clauses a caller
/// reads are this form's either way.
///
/// The echo is held to the longest value the MEMBER itself admits
/// ([`MAX_ECHOED_TABLE_NAME`]), so a value the member could hold is quoted in full while a
/// value no request could ever be served with cannot size the response by the request.
pub fn table_name_form_clauses(member: &str, name: &str) -> Vec<String> {
    let echoed = echoed_table_name(name);
    table_name_violations(name)
        .into_iter()
        .map(|requirement| constraint_clause(member, Some(&echoed), &requirement))
        .collect()
}

/// `name` as a clause about a table-naming member quotes it: held to the longest value the
/// member itself admits ([`MAX_ECHOED_TABLE_NAME`]).
///
/// Public because a refusal raised AHEAD of the handler quotes the same member the same way
/// (`crate::service::request_constraints`), so the two cannot quote one value differently.
pub fn echoed_table_name(name: &str) -> String {
    ::service_common::validation::quoted_echo_up_to(name, MAX_ECHOED_TABLE_NAME).into_owned()
}

/// ONE rule of the form a bare table NAME must take, as the BOUND it is rather than as the
/// sentence it earns.
///
/// The clauses this service words for such a name are built from these
/// ([`table_name_form_clauses`]); a caller that reports a violation STRUCTURALLY — the layer
/// that answers for the bounds the framework's validating walk never got to — builds its
/// report from the same rules, so one form is stated in both places
/// (`crate::service::request_constraints`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableNameRule {
    /// Shorter than the form's minimum, which the rule carries.
    TooShort(usize),
    /// Longer than the form's maximum.
    TooLong(usize),
    /// Spelled with a character the form's expression does not admit, which the rule
    /// carries as the model spells such an expression (anchored).
    OutsidePattern(&'static str),
}

impl TableNameRule {
    /// The requirement phrase this rule states, in the one wording this service words it
    /// with.
    pub fn requirement(self) -> String {
        match self {
            Self::TooShort(min) => min_length_requirement(min),
            Self::TooLong(max) => max_length_requirement(max),
            Self::OutsidePattern(pattern) => pattern_requirement(pattern),
        }
    }

    /// The same phrase with the SUBJECT it is worded over left off, for the one clause that
    /// states these rules over another subject ([`arn_table_name_requirement`] states them
    /// over the TABLE NAME of an ARN).
    ///
    /// Taken off the phrase itself rather than written out again, so each rule is spelled in
    /// exactly one place ([`REQUIREMENT_SUBJECT`]). `None` where the phrase is NOT worded over
    /// that subject, so a phrase reworded later cannot silently be restated with two subjects
    /// in it — `arn_table_name_requirement` keeps the phrase whole instead
    /// (`every_rules_subject_is_the_one_that_is_replaced` reads the three rules back).
    fn requirement_body(self) -> Option<String> {
        self.requirement()
            .strip_prefix(REQUIREMENT_SUBJECT)
            .map(str::to_string)
    }
}

/// The subject every requirement phrase of this service is worded over — `Member must have
/// length …`, which [`min_length_requirement`] and its siblings spell — so a clause stating
/// one of those rules over ANOTHER subject replaces this word rather than spelling the rule
/// a second time.
const REQUIREMENT_SUBJECT: &str = "Member ";

/// Every rule of that form `name` breaks, in the order a refusal states them
/// ([`table_name_violations`] words the same rules).
pub(super) fn table_name_rules(name: &str) -> Vec<TableNameRule> {
    let length = name.chars().count();
    let mut broken = Vec::new();
    if length < MIN_TABLE_NAME_LENGTH {
        broken.push(TableNameRule::TooShort(MIN_TABLE_NAME_LENGTH));
    }
    if length > MAX_TABLE_NAME_LENGTH {
        broken.push(TableNameRule::TooLong(MAX_TABLE_NAME_LENGTH));
    }
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-')
    {
        broken.push(TableNameRule::OutsidePattern(TABLE_NAME_PATTERN));
    }
    broken
}

/// The longest table name one clause quotes: the maximum the member that carries it
/// declares (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#TableArn")` gives
/// `@length` 1..1024, because the member admits a table's ARN as well as its name). A
/// longer value is outside that bound in every request, so no clause has to quote one
/// whole.
pub(super) const MAX_ECHOED_TABLE_NAME: usize = MAX_TABLE_ARN_LENGTH;

/// The longest value a table-naming MEMBER declares: `@length` 1..1024 on the shape it
/// targets (the same `TableArn` above), because the member admits a table's ARN as well as
/// its name. A value past it is outside the MEMBER's own bound, which is the bound the
/// validating walk reports for it.
pub(super) const MAX_TABLE_ARN_LENGTH: usize = 1024;

/// The form a table NAME must take ([`MIN_TABLE_NAME_LENGTH`]..=[`MAX_TABLE_NAME_LENGTH`]
/// characters of [`TABLE_NAME_PATTERN`]), as the requirement phrase for EVERY rule the
/// value broke, and empty for a name that takes it.
///
/// The one place the three rules are stated, so a name the request sent as itself and a
/// name carried inside an ARN's resource field are held to exactly the same form — only
/// the clause that reports a violation differs ([`arn_form_requirement`] states all
/// three at once, which is how AWS words an ARN-shaped value's refusal).
///
/// The rules are stated in the order a name is read: its LENGTH, then the characters it is
/// spelt with, which is the order the clauses of one refusal follow. A name can break
/// several at once — a value is held to every rule rather than refused by the first — and
/// the EMPTY name breaks the pattern as well as the minimum, because the expression admits
/// one or more characters and so is satisfied by no empty value.
pub(super) fn table_name_violations(name: &str) -> Vec<String> {
    table_name_rules(name)
        .into_iter()
        .map(TableNameRule::requirement)
        .collect()
}

/// Whether a value takes the table-name form at all, for the callers that only ask that.
pub(super) fn table_name_violation(name: &str) -> Option<String> {
    table_name_violations(name).into_iter().next()
}

/// Every rule of that form the value a table-naming member CARRIED breaks, for a reader that
/// has the submitted text rather than a resolved name — and NONE for a value spelled as an
/// ARN, which is read by its own fields rather than held to the form a bare name takes
/// ([`resolve_table_name_framed`]).
///
/// The bound the MODEL declares on such a member is wider than this form, because the member
/// admits a table's ARN as well as its name (`smithy_query(query="shape",
/// shape="com.amazonaws.dynamodb#TableArn")` gives `@length` 1..1024), so a request whose name
/// is refused ahead of the handler is refused by THIS form — the same clauses the handler
/// would have worded for the same value ([`table_name_form_clauses`]), the form's own ceiling
/// included: a value the member ADMITS and that is not spelled as an ARN is a NAME, so the 255
/// characters a name may carry is a rule of it whether or not a handler ever reads it, and a
/// request refused before one does states that rule beside the clauses of the other members it
/// broke rather than one violation fewer.
pub fn submitted_table_name_rules(submitted: &str) -> Vec<TableNameRule> {
    if submitted.starts_with(ARN_PREFIX) {
        return Vec::new();
    }
    // A value past the MEMBER's own declared ceiling is outside the bound that member
    // declares, which is the bound the validating walk reports for it, so the form's
    // narrower ceiling states nothing beside it: one value, one ceiling, and it is the one
    // the value is first outside of.
    let past_the_members_ceiling = submitted.chars().count() > MAX_TABLE_ARN_LENGTH;
    table_name_rules(submitted)
        .into_iter()
        .filter(|rule| !(past_the_members_ceiling && matches!(rule, TableNameRule::TooLong(_))))
        .collect()
}

/// The requirement phrase an ARN addressing a REGION other than the one the request arrived
/// at fails: fixed text, stating the FIELD of the ARN that is wrong rather than any form the
/// value should have taken — exactly as the phrase for an ARN naming a resource of another
/// kind does ([`INVALID_RESOURCE_TYPE_REQUIREMENT`]).
pub(super) const INVALID_ARN_REGION_REQUIREMENT: &str = "Invalid AWS region";

/// The clause AWS states for an ARN that addresses a REGION other than the one the
/// request arrived at, as the SENTENCE alone: the offending ARN, as the request spelled it.
///
/// An endpoint serves one region, so an ARN naming another names nothing this endpoint
/// can reach. This form of the refusal names the VALUE rather than the member it came in,
/// because the fact is about the ARN's own region field.
///
/// The same fact is observed to be stated the OTHER way as well — as that member's own
/// constraint clause ([`region_outside_this_endpoint`]) — and which form a refusal takes
/// follows the operation being served, exactly as the form of a clause about a declared
/// bound does (`crate::service`'s "Which form a constraint clause takes"). Nothing in the
/// model distinguishes the two, so the operation that states the clause asks for it.
pub(super) fn invalid_arn_region(table_name: &str) -> RequestError {
    refused(format!(
        "{INVALID_ARN_REGION_REQUIREMENT} in '{table_name}'"
    ))
}

/// The same fact as that member's own CONSTRAINT: the member path, the ARN the request sent
/// and the requirement its region field broke — the form a refusal of this service's
/// clauses about `tableName` normally takes ([`invalid_member`]).
///
/// The echo is held to the longest value the MEMBER itself admits
/// ([`MAX_ECHOED_TABLE_NAME`]), like every other clause about this member.
fn region_outside_this_endpoint(member: &str, table_name: &str) -> RequestError {
    let echoed = ::service_common::validation::quoted_echo_up_to(table_name, MAX_ECHOED_TABLE_NAME);
    invalid_member(member, Some(&echoed), INVALID_ARN_REGION_REQUIREMENT)
}

/// Which FORM an operation states a refusal about a FIELD of the ARN a table-naming member
/// carried in, read at the one place the resolution raises one ([`resolve_region_addressed`],
/// [`resolve_table_name_framed`]) so the forms cannot drift apart.
///
/// The frame belongs to the OPERATION rather than to the field: an operation that states one
/// ARN field's refusal as the sentence states every other field's that way too, so the
/// region and the resource type are reported in one frame per operation.
///
/// Which frame an operation states follows the PLANE it serves: an operation of the DATA
/// plane — one that reads or writes the ITEMS of the table its request-level `TableName`
/// addresses — states the member's own constraint clause, and a control-plane operation,
/// which acts on the table or on a resource of its own, states the diagnosis sentence over
/// the ARN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArnRefusalForm {
    /// The sentence alone, naming the ARN ([`invalid_arn_region`],
    /// [`invalid_resource_type`]).
    Sentence,
    /// That member's own constraint clause ([`region_outside_this_endpoint`],
    /// [`resource_type_outside_this_service`]).
    MemberClause,
}

impl ArnRefusalForm {
    /// The REGION refusal this form states for `table_name`, reported under `member`.
    fn region_refusal(self, member: &str, table_name: &str) -> RequestError {
        match self {
            Self::Sentence => invalid_arn_region(table_name),
            Self::MemberClause => region_outside_this_endpoint(member, table_name),
        }
    }

    /// The RESOURCE-TYPE refusal this form states for `table_name`, reported under `member`.
    fn resource_type_refusal(self, member: &str, table_name: &str) -> RequestError {
        match self {
            Self::Sentence => invalid_resource_type(table_name),
            Self::MemberClause => resource_type_outside_this_service(member, table_name),
        }
    }
}

/// A `TableName` resolved against the REGION the request's endpoint names: the same form
/// check [`resolve_table_name`] makes, plus the rule that an ARN spelling of the name
/// must address this endpoint's own region.
///
/// "You can also provide the Amazon Resource Name (ARN) of the table in this parameter"
/// (the `TableName` docs), and an ARN carries a region — while a DynamoDB endpoint
/// serves exactly one, which is the scope a table name is unique in. So an ARN naming
/// another region addresses a table this endpoint has no way of reaching, and the
/// request is refused rather than served from the same-named table of the region it
/// reached. A BARE name carries no region and is the endpoint's own, so it is unaffected.
///
/// The one statement of that rule; the public entry points below differ only in the member
/// the refusal is reported under and the FORM it is stated in.
fn resolve_region_addressed(
    member: &str,
    table_name: &str,
    region: &str,
    form: ArnRefusalForm,
) -> Result<String, RequestError> {
    let name = resolve_table_name_framed(member, table_name, form)?;
    if table_arn_region(table_name).is_some_and(|addressed| addressed != region) {
        return Err(form.region_refusal(member, table_name));
    }
    Ok(name)
}

/// That resolution for the request-level `TableName`, stating an ARN-FIELD refusal as the
/// sentence alone — the form the CONTROL plane states ([`ArnRefusalForm`]).
pub fn resolve_table_name_in(table_name: &str, region: &str) -> Result<String, RequestError> {
    resolve_table_name_in_member(TABLE_NAME_MEMBER_PATH, table_name, region)
}

/// The same resolution whose ARN-FIELD refusals are stated as the table-name member's own
/// CONSTRAINT CLAUSE rather than as the sentence alone — over the `tableName` path with the
/// ARN echoed.
///
/// Called by the operations of the DATA plane, which address the ITEMS of the table their
/// request-level `TableName` names; a control-plane operation keeps the field sentence
/// ([`resolve_table_name_in`]). Which form an operation states is recorded at its one call
/// site rather than in a list here, because the operation is what makes the choice — and it
/// is the same form for every field of the ARN ([`ArnRefusalForm`]).
pub fn resolve_table_name_in_clause(table_name: &str, region: &str) -> Result<String, RequestError> {
    resolve_region_addressed(
        TABLE_NAME_MEMBER_PATH,
        table_name,
        region,
        ArnRefusalForm::MemberClause,
    )
}

/// The same resolution for a `TableName` carried by ONE ELEMENT of a request, naming
/// the member by its full path ([`resolve_table_name_of`]).
pub fn resolve_table_name_in_member(
    member: &str,
    table_name: &str,
    region: &str,
) -> Result<String, RequestError> {
    resolve_region_addressed(member, table_name, region, ArnRefusalForm::Sentence)
}

/// That same per-element resolution with the ARN-FIELD refusals stated as the carrying
/// member's own CONSTRAINT CLAUSE rather than as the sentence alone — the form the DATA
/// plane states ([`ArnRefusalForm`]), over the full path of the member the name arrived in.
///
/// For the operations that read or write the ITEMS of tables their ELEMENTS address — the
/// transactional ones — which are of that plane exactly as the single-item operations
/// beside them are ([`resolve_table_name_in_clause`]): the plane decides the frame, and the
/// element decides only which path the clause names.
pub fn resolve_table_name_in_member_clause(
    member: &str,
    table_name: &str,
    region: &str,
) -> Result<String, RequestError> {
    resolve_region_addressed(member, table_name, region, ArnRefusalForm::MemberClause)
}

/// The REGION field of a value spelled as an ARN, or `None` when the value is not
/// spelled as one — a bare table name addresses no region of its own.
pub(super) fn table_arn_region(table_name: &str) -> Option<&str> {
    table_name
        .strip_prefix(ARN_PREFIX)?
        .split(':')
        .nth(2)
        .filter(|region| !region.is_empty())
}

#[cfg(test)]
mod tests {
    use super::{TableNameRule, REQUIREMENT_SUBJECT};

    #[test]
    fn every_rules_subject_is_the_one_that_is_replaced() {
        // The clause about the TABLE NAME of an ARN restates each of these rules over another
        // subject by replacing the one the shared phrases word them over, so the phrase has to
        // BE worded over that subject. Each rule is read back here, so a phrase reworded later
        // fails this rather than reaching a caller with two subjects in it or none.
        let rules = [
            TableNameRule::TooShort(3),
            TableNameRule::TooLong(255),
            TableNameRule::OutsidePattern("^[a-z]+$"),
        ];
        for rule in rules {
            let stated = rule.requirement();
            let body = rule.requirement_body();
            assert_eq!(
                body.as_deref().map(|body| format!("{REQUIREMENT_SUBJECT}{body}")),
                Some(stated.clone()),
                "case {rule:?}: expected the phrase to be the subject and the body it leaves, \
                 got {stated:?} and {body:?}"
            );
        }
    }
}
