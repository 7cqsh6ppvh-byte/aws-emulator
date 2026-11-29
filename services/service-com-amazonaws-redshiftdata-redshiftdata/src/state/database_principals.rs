// SPDX-License-Identifier: CC0-1.0

//! The PRINCIPALS one data-warehouse database holds — its groups, who belongs to
//! them, and the privileges granted to each — and the statements that change
//! them.
//!
//! A Redshift database authorizes work through GROUPS: a client creates one
//! (`CREATE GROUP`), puts users in it (`ALTER GROUP … ADD USER`), grants the
//! group what it may do (`GRANT USAGE ON SCHEMA … TO GROUP`, `GRANT SELECT ON
//! … TO GROUP`) and drops it again (`DROP GROUP`). None of that is work for a
//! SQL engine: a group is not a relation, and the engine behind this service has
//! no grammar for the statements at all — so they are READ here and applied to
//! this catalogue, exactly as a statement about the catalogue of SCHEMAS is
//! ([`super::redshift_sql::Translated::CreateSchema`]).
//!
//! The reading is the DIALECT's, never a text scan: the `GRANT` and `REVOKE`
//! forms are read off the parsed statement, and the three group statements —
//! which the parser models no more than it models `LOCK` — off the token stream
//! the dialect's own tokenizer produced ([`read_tokens`]), so a keyword inside a
//! string literal or a comment starts no statement.
//!
//! What the catalogue is FOR: the privileges it records are what decides whether
//! a session may reach a schema's relations ([`Principals::may_use_schema`],
//! [`Principals::may_read_relation`]) — the question a credential scoped to a
//! database group (`GetClusterCredentials$DbGroups`) exists to answer. A group
//! that is not in this catalogue is one no statement can grant anything to, and
//! says so.
//!
//! Source for every grammar and every sentence below: the Amazon Redshift *SQL
//! reference* entries for `CREATE GROUP`, `ALTER GROUP`, `DROP GROUP`, `GRANT`
//! and `REVOKE`, and — for the wording of a refusal, which Amazon Redshift takes
//! from the PostgreSQL server it is derived from — PostgreSQL's own sentences for
//! a role, a schema or a privilege a statement names.

use std::collections::{BTreeMap, BTreeSet};

use ::service_common::sql_wire_planes::sql_engine::EngineErrorKind;
use sqlparser::ast::{GrantObjects, Grantee, GranteesType, ObjectName, ObjectNamePart, Privileges};
use sqlparser::ast::{Action, Statement};
use sqlparser::tokenizer::Token;

use super::redshift_sql::{is_keyword, qualified_name};

/// How many groups ONE database's catalogue holds.
///
/// Neither the SQL reference nor the model states a number, so this is the
/// emulator's own bound on a catalogue a client grows one statement at a time —
/// the same reasoning as the bound on a database's schemas — and it is far above
/// any workflow an emulator serves. A `CREATE GROUP` past it is refused rather
/// than reported as created.
pub const MAX_GROUPS: usize = 256;

/// How many members ONE group holds, bounded for the same reason.
pub const MAX_MEMBERS_PER_GROUP: usize = 256;

/// How many PRINCIPALS one database records grants for, bounded for the same
/// reason.
pub const MAX_GRANTEES: usize = 512;

/// How many objects ONE principal holds grants on, bounded for the same reason.
pub const MAX_GRANTED_OBJECTS: usize = 512;

/// The privilege that "grants the ability to access objects in the schema", as
/// the `GRANT` reference words it — the gate a statement naming a relation of a
/// schema passes before the relation's own privileges are read at all.
pub const USAGE: &str = "USAGE";

/// The privilege that "grants the ability to run SELECT statements".
pub const SELECT: &str = "SELECT";

/// `ALL [ PRIVILEGES ]`, which "grants all available privileges at once to the
/// specified user or user group": a principal holding it holds every privilege
/// of the object it was granted on.
pub const ALL: &str = "ALL";

/// Who a privilege was granted to: `GROUP <name>`, a user, or `PUBLIC` —
/// "PUBLIC represents a group that always includes all users".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Principal {
    /// `GROUP <name>`.
    Group(String),
    /// A user named on its own.
    User(String),
    /// `PUBLIC`: every user of the database.
    Public,
}

impl Principal {
    /// The key this principal is held under: the kind and the name folded for
    /// comparison, so `GROUP analysts` and a user called `analysts` are two
    /// principals.
    fn key(&self) -> String {
        match self {
            Self::Group(name) => format!("group {}", folded(name)),
            Self::User(name) => format!("user {}", folded(name)),
            Self::Public => "public".to_string(),
        }
    }
}

/// What a `GRANT` or a `REVOKE` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantObject {
    /// `ON SCHEMA <name>`.
    Schema(String),
    /// `ON [TABLE] <name>`, with the name's parts as the statement wrote them.
    Relation(Vec<String>),
    /// `ON ALL TABLES IN SCHEMA <name>`.
    AllRelationsInSchema(String),
    /// Any other object the grammar admits — a database, a function, a
    /// procedure, a language — recorded under the name the statement wrote, so
    /// nothing a client granted is lost.
    Other(String),
}

impl GrantObject {
    /// The key this object is held under.
    fn key(&self) -> String {
        match self {
            Self::Schema(name) => format!("schema {}", folded(name)),
            Self::Relation(parts) => format!("relation {}", folded(&parts.join("."))),
            Self::AllRelationsInSchema(name) => format!("all relations in schema {}", folded(name)),
            Self::Other(name) => format!("object {}", folded(name)),
        }
    }
}

/// One statement about this catalogue, as the client wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrincipalStatement {
    /// `CREATE GROUP <name> [ [ WITH ] USER <username> [, …] ]`.
    CreateGroup {
        /// The group to create.
        name: String,
        /// The users the statement puts in it, which may be none.
        members: Vec<String>,
    },
    /// `DROP GROUP <name> [, …]`.
    DropGroup {
        /// The groups to drop, in the order the statement names them.
        names: Vec<String>,
    },
    /// `ALTER GROUP <name> ADD USER <username> [, …]`.
    AddUsers {
        /// The group the users join.
        group: String,
        /// The users joining it.
        users: Vec<String>,
    },
    /// `ALTER GROUP <name> DROP USER <username> [, …]`.
    DropUsers {
        /// The group the users leave.
        group: String,
        /// The users leaving it.
        users: Vec<String>,
    },
    /// `ALTER GROUP <name> RENAME TO <new name>`.
    RenameGroup {
        /// The group to rename.
        group: String,
        /// Its new name.
        renamed: String,
    },
    /// `GRANT <privileges> ON <objects> TO <principals>`.
    Grant {
        /// The privileges granted, each as the statement named it.
        privileges: Vec<String>,
        /// The objects they are granted on.
        objects: Vec<GrantObject>,
        /// Who they are granted to.
        principals: Vec<Principal>,
    },
    /// `REVOKE <privileges> ON <objects> FROM <principals>`.
    Revoke {
        /// The privileges revoked.
        privileges: Vec<String>,
        /// The objects they are revoked on.
        objects: Vec<GrantObject>,
        /// Who they are revoked from.
        principals: Vec<Principal>,
    },
}

impl PrincipalStatement {
    /// The verb this statement is reported under, which is its own.
    #[must_use]
    pub fn verb(&self) -> &'static str {
        match self {
            Self::CreateGroup { .. } => "CREATE GROUP",
            Self::DropGroup { .. } => "DROP GROUP",
            Self::AddUsers { .. } | Self::DropUsers { .. } | Self::RenameGroup { .. } => {
                "ALTER GROUP"
            }
            Self::Grant { .. } => "GRANT",
            Self::Revoke { .. } => "REVOKE",
        }
    }

    /// The relations this statement NAMES, as written, for the plane that
    /// resolves them against its own engine before the grant is recorded.
    #[must_use]
    pub fn named_relations(&self) -> Vec<Vec<String>> {
        let objects = match self {
            Self::Grant { objects, .. } | Self::Revoke { objects, .. } => objects,
            _ => return Vec::new(),
        };
        objects
            .iter()
            .filter_map(|object| match object {
                GrantObject::Relation(parts) => Some(parts.clone()),
                _ => None,
            })
            .collect()
    }
}

/// Why one statement about this catalogue was refused: the class the condition
/// belongs to, and the sentence the warehouse words it with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrincipalRefusal {
    /// The class, which is what each wire reports the refusal's own condition
    /// code from.
    pub kind: EngineErrorKind,
    /// The sentence, as the warehouse words it — without the `ERROR: ` prefix a
    /// client's own renderer writes.
    pub message: String,
}

impl PrincipalRefusal {
    /// A refusal of `kind`, worded `message`.
    fn new(kind: EngineErrorKind, message: String) -> Self {
        Self { kind, message }
    }
}

/// What the DATABASE the statement runs on holds, as far as a statement about
/// principals has to know: its schemas, and its users.
pub trait DatabaseCatalog {
    /// Whether the database holds a schema of this name.
    fn holds_schema(&self, name: &str) -> bool;

    /// Whether the database holds a USER of this name, or `None` where this
    /// plane keeps no catalogue of users at all — a membership is then recorded
    /// as the statement asked, because nothing here could honestly refuse it.
    fn holds_user(&self, name: &str) -> Option<bool>;
}

/// One group of this database: the name as it was created, and its members.
#[derive(Debug, Clone, Default)]
struct Group {
    /// The name as the statement that created it spelled it, which is what a
    /// message about the group names.
    name: String,
    /// Its members, each folded for comparison.
    members: BTreeSet<String>,
}

/// The groups one database holds and the privileges granted to each principal.
///
/// Ordered, so a walk of either is in name order whatever order the statements
/// came in.
#[derive(Debug, Clone, Default)]
pub struct Principals {
    /// The groups, by folded name.
    groups: BTreeMap<String, Group>,
    /// The privileges each principal holds, by the principal's key and then the
    /// object's: the privilege names as the statements that granted them wrote
    /// them, folded upper-case.
    granted: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
}

impl Principals {
    /// A catalogue holding no group and no grant, which is what a database holds
    /// when it is created.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether this database holds a group of this name.
    #[must_use]
    pub fn holds_group(&self, name: &str) -> bool {
        self.groups.contains_key(&folded(name))
    }

    /// The groups `user` is a member of, by the name each was created under.
    #[must_use]
    pub fn groups_of(&self, user: &str) -> BTreeSet<String> {
        let member = folded(user);
        self.groups
            .values()
            .filter(|group| group.members.contains(&member))
            .map(|group| group.name.clone())
            .collect()
    }

    /// Whether a session running as the user `users` names — every spelling that
    /// one database user is known by — and a member of `groups`, may reach the
    /// objects of the schema `schema`.
    ///
    /// "USAGE … grants the ability to access objects in the schema", so a
    /// session holds it when it was granted — to the user itself, to one of its
    /// groups, or to `PUBLIC` — either that privilege or `ALL`.
    #[must_use]
    pub fn may_use_schema(
        &self,
        schema: &str,
        users: &[String],
        groups: &BTreeSet<String>,
    ) -> bool {
        self.holds(USAGE, &GrantObject::Schema(schema.to_string()), users, groups)
    }

    /// Whether that session may SELECT from the relation `parts` names, which is
    /// in the schema `schema`.
    ///
    /// A grant on the relation itself and one on `ALL TABLES IN SCHEMA` both
    /// carry it, because the second is the first for every relation the schema
    /// holds.
    #[must_use]
    pub fn may_read_relation(
        &self,
        schema: &str,
        parts: &[String],
        users: &[String],
        groups: &BTreeSet<String>,
    ) -> bool {
        self.holds(
            SELECT,
            &GrantObject::Relation(parts.to_vec()),
            users,
            groups,
        ) || self.holds(
            SELECT,
            &GrantObject::AllRelationsInSchema(schema.to_string()),
            users,
            groups,
        )
    }

    /// Whether `privilege` on `object` is held by the user, by one of `groups`,
    /// or by `PUBLIC`.
    fn holds(
        &self,
        privilege: &str,
        object: &GrantObject,
        users: &[String],
        groups: &BTreeSet<String>,
    ) -> bool {
        let object = object.key();
        let wanted = folded_privilege(privilege);
        let mut principals = vec![Principal::Public];
        principals.extend(users.iter().map(|user| Principal::User(user.clone())));
        principals.extend(groups.iter().map(|group| Principal::Group(group.clone())));
        principals.iter().any(|principal| {
            self.granted
                .get(&principal.key())
                .and_then(|objects| objects.get(&object))
                .is_some_and(|held| {
                    held.contains(&wanted) || held.contains(&folded_privilege(ALL))
                })
        })
    }

    /// Forget every privilege granted ON the schema `schema` — the schema
    /// itself, its relations, and all of them at once.
    ///
    /// What a `DROP SCHEMA` leaves behind: the objects the privileges were
    /// granted on are gone, so a schema created under the same name later
    /// starts with no grant on it rather than with the dropped schema's.
    pub fn forget_schema(&mut self, schema: &str) {
        let schema = folded(schema);
        let itself = format!("schema {schema}");
        let all_relations = format!("all relations in schema {schema}");
        let one_relation = format!("relation {schema}.");
        for objects in self.granted.values_mut() {
            objects.retain(|object, _| {
                object != &itself
                    && object != &all_relations
                    && !object.starts_with(&one_relation)
            });
        }
        self.granted.retain(|_, objects| !objects.is_empty());
    }

    /// Do what `statement` asks of this catalogue, or report why the warehouse
    /// refuses it.
    pub fn apply(
        &mut self,
        statement: &PrincipalStatement,
        catalog: &dyn DatabaseCatalog,
    ) -> Result<(), PrincipalRefusal> {
        match statement {
            PrincipalStatement::CreateGroup { name, members } => {
                self.create_group(name, members, catalog)
            }
            PrincipalStatement::DropGroup { names } => self.drop_groups(names),
            PrincipalStatement::AddUsers { group, users } => {
                self.change_members(group, users, catalog, true)
            }
            PrincipalStatement::DropUsers { group, users } => {
                self.change_members(group, users, catalog, false)
            }
            PrincipalStatement::RenameGroup { group, renamed } => self.rename_group(group, renamed),
            PrincipalStatement::Grant {
                privileges,
                objects,
                principals,
            } => self.change_grants(privileges, objects, principals, catalog, true),
            PrincipalStatement::Revoke {
                privileges,
                objects,
                principals,
            } => self.change_grants(privileges, objects, principals, catalog, false),
        }
    }

    /// `CREATE GROUP`: the database holds the group from here on, with the
    /// members the statement named.
    fn create_group(
        &mut self,
        name: &str,
        members: &[String],
        catalog: &dyn DatabaseCatalog,
    ) -> Result<(), PrincipalRefusal> {
        if self.holds_group(name) {
            return Err(PrincipalRefusal::new(
                EngineErrorKind::DuplicateObject,
                format!("group \"{name}\" already exists"),
            ));
        }
        if self.groups.len() >= MAX_GROUPS {
            return Err(bound_reached(format!(
                "a database holds at most {MAX_GROUPS} groups"
            )));
        }
        let members = resolved_users(members, catalog)?;
        if members.len() > MAX_MEMBERS_PER_GROUP {
            return Err(bound_reached(format!(
                "a group holds at most {MAX_MEMBERS_PER_GROUP} members"
            )));
        }
        self.groups.insert(
            folded(name),
            Group {
                name: name.to_string(),
                members,
            },
        );
        Ok(())
    }

    /// `DROP GROUP`: the group is gone, and so are the privileges it held —
    /// nothing may be granted to a principal the database no longer has.
    ///
    /// The whole statement, or none of it: a statement naming a group the
    /// database does not hold drops nothing at all, which is what the warehouse
    /// does with a statement it refuses.
    fn drop_groups(&mut self, names: &[String]) -> Result<(), PrincipalRefusal> {
        if let Some(missing) = names.iter().find(|name| !self.holds_group(name)) {
            return Err(no_such_group(missing));
        }
        for name in names {
            self.groups.remove(&folded(name));
            self.granted
                .remove(&Principal::Group(name.to_string()).key());
        }
        Ok(())
    }

    /// `ALTER GROUP … ADD USER` / `DROP USER`: who belongs to the group.
    ///
    /// A user the statement adds that is already a member, and one it drops that
    /// is not one, change nothing: PostgreSQL — whose `ALTER GROUP` this is —
    /// answers each with a notice rather than refusing the statement.
    fn change_members(
        &mut self,
        group: &str,
        users: &[String],
        catalog: &dyn DatabaseCatalog,
        joining: bool,
    ) -> Result<(), PrincipalRefusal> {
        if !self.holds_group(group) {
            return Err(no_such_group(group));
        }
        let named = resolved_users(users, catalog)?;
        let Some(held) = self.groups.get_mut(&folded(group)) else {
            return Err(no_such_group(group));
        };
        if joining && held.members.len().saturating_add(named.len()) > MAX_MEMBERS_PER_GROUP {
            return Err(bound_reached(format!(
                "a group holds at most {MAX_MEMBERS_PER_GROUP} members"
            )));
        }
        for user in named {
            if joining {
                held.members.insert(user);
            } else {
                held.members.remove(&user);
            }
        }
        Ok(())
    }

    /// `ALTER GROUP … RENAME TO`: the group keeps its members and its
    /// privileges, under the new name.
    fn rename_group(&mut self, group: &str, renamed: &str) -> Result<(), PrincipalRefusal> {
        if !self.holds_group(group) {
            return Err(no_such_group(group));
        }
        if self.holds_group(renamed) {
            return Err(PrincipalRefusal::new(
                EngineErrorKind::DuplicateObject,
                format!("group \"{renamed}\" already exists"),
            ));
        }
        let Some(mut held) = self.groups.remove(&folded(group)) else {
            return Err(no_such_group(group));
        };
        held.name = renamed.to_string();
        self.groups.insert(folded(renamed), held);
        if let Some(privileges) = self
            .granted
            .remove(&Principal::Group(group.to_string()).key())
        {
            self.granted
                .insert(Principal::Group(renamed.to_string()).key(), privileges);
        }
        Ok(())
    }

    /// `GRANT` / `REVOKE`: which privileges each principal holds on each object.
    ///
    /// Every principal the statement names has to be one the database holds, and
    /// so does every schema it names: a privilege recorded for a group that does
    /// not exist would be a grant nothing could ever read.
    fn change_grants(
        &mut self,
        privileges: &[String],
        objects: &[GrantObject],
        principals: &[Principal],
        catalog: &dyn DatabaseCatalog,
        granting: bool,
    ) -> Result<(), PrincipalRefusal> {
        for principal in principals {
            match principal {
                Principal::Group(name) if !self.holds_group(name) => {
                    return Err(no_such_group(name))
                }
                Principal::User(name) if catalog.holds_user(name) == Some(false) => {
                    return Err(no_such_user(name))
                }
                _ => {}
            }
        }
        for object in objects {
            let named = match object {
                GrantObject::Schema(name) | GrantObject::AllRelationsInSchema(name) => name,
                _ => continue,
            };
            if !catalog.holds_schema(named) {
                return Err(PrincipalRefusal::new(
                    EngineErrorKind::UndefinedObject,
                    format!("schema \"{named}\" does not exist"),
                ));
            }
        }
        let wanted: BTreeSet<String> = privileges
            .iter()
            .map(|privilege| folded_privilege(privilege))
            .collect();
        for principal in principals {
            let key = principal.key();
            if granting && !self.granted.contains_key(&key) && self.granted.len() >= MAX_GRANTEES {
                return Err(bound_reached(format!(
                    "a database records grants for at most {MAX_GRANTEES} principals"
                )));
            }
            let held = self.granted.entry(key).or_default();
            for object in objects {
                let object = object.key();
                if granting && !held.contains_key(&object) && held.len() >= MAX_GRANTED_OBJECTS {
                    return Err(bound_reached(format!(
                        "a principal holds grants on at most {MAX_GRANTED_OBJECTS} objects"
                    )));
                }
                if granting {
                    held.entry(object).or_default().extend(wanted.iter().cloned());
                } else if let Some(privileges) = held.get_mut(&object) {
                    // `ALL` revokes every privilege of that object, which is
                    // what it granted.
                    if wanted.contains(&folded_privilege(ALL)) {
                        privileges.clear();
                    } else {
                        privileges.retain(|held| !wanted.contains(held));
                    }
                }
            }
            // A principal left holding nothing on any object is not a principal
            // this catalogue has anything to say about.
            held.retain(|_, privileges| !privileges.is_empty());
            self.granted.retain(|_, objects| !objects.is_empty());
        }
        Ok(())
    }
}

/// The users `named` stands for, folded for comparison, refusing the first one
/// the database does not hold.
fn resolved_users(
    named: &[String],
    catalog: &dyn DatabaseCatalog,
) -> Result<BTreeSet<String>, PrincipalRefusal> {
    let mut users = BTreeSet::new();
    for user in named {
        if catalog.holds_user(user) == Some(false) {
            return Err(no_such_user(user));
        }
        users.insert(folded(user));
    }
    Ok(users)
}

/// PostgreSQL's sentence for a group the database does not hold, which is what
/// Amazon Redshift answers a statement naming one with.
fn no_such_group(name: &str) -> PrincipalRefusal {
    PrincipalRefusal::new(
        EngineErrorKind::UndefinedPrincipal,
        format!("group \"{name}\" does not exist"),
    )
}

/// PostgreSQL's sentence for a user the database does not hold.
fn no_such_user(name: &str) -> PrincipalRefusal {
    PrincipalRefusal::new(
        EngineErrorKind::UndefinedPrincipal,
        format!("user \"{name}\" does not exist"),
    )
}

/// A bound of this emulator's own, said as such: it is not a limit Amazon
/// Redshift publishes, so the sentence says whose it is.
fn bound_reached(what: String) -> PrincipalRefusal {
    PrincipalRefusal::new(
        EngineErrorKind::LimitExceeded,
        format!("Emulator limit, not a defect in this statement: {what}."),
    )
}

/// A name folded for comparison: an unquoted identifier of this dialect is
/// case-insensitive, and a group or user name carries no case of its own in any
/// comparison the catalogue makes.
fn folded(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// A privilege name folded for comparison, which is upper case because that is
/// how the reference writes one.
fn folded_privilege(privilege: &str) -> String {
    privilege.to_ascii_uppercase()
}

/// `CREATE GROUP`, `ALTER GROUP` and `DROP GROUP`, read from the token stream.
///
/// The parser models none of the three — exactly as it models no `LOCK` — so
/// there is no parsed form of them to read. `None` for every other statement,
/// and for one of these three whose form this grammar does not admit: the engine
/// is then what reports on it, rather than this module guessing what it meant.
#[must_use]
pub fn read_tokens(tokens: &[Token]) -> Option<PrincipalStatement> {
    let first = tokens.first()?;
    if is_keyword(first, "create") && is_keyword(tokens.get(1)?, "group") {
        return create_group(&tokens[2..]);
    }
    if is_keyword(first, "drop") && is_keyword(tokens.get(1)?, "group") {
        let (names, rest) = name_list(&tokens[2..])?;
        return rest
            .is_empty()
            .then_some(PrincipalStatement::DropGroup { names });
    }
    if is_keyword(first, "alter") && is_keyword(tokens.get(1)?, "group") {
        return alter_group(&tokens[2..]);
    }
    None
}

/// `CREATE GROUP <name> [ [ WITH ] USER <username> [, …] ]`.
fn create_group(tokens: &[Token]) -> Option<PrincipalStatement> {
    let (name, mut rest) = single_name(tokens)?;
    let mut members = Vec::new();
    if rest.first().is_some_and(|token| is_keyword(token, "with")) {
        rest = &rest[1..];
    }
    if rest.first().is_some_and(|token| is_keyword(token, "user")) {
        let (named, tail) = name_list(&rest[1..])?;
        members = named;
        rest = tail;
    }
    rest.is_empty()
        .then_some(PrincipalStatement::CreateGroup { name, members })
}

/// `ALTER GROUP <name> { ADD USER <username> [, …] | DROP USER <username> [, …]
/// | RENAME TO <new name> }`.
fn alter_group(tokens: &[Token]) -> Option<PrincipalStatement> {
    let (group, rest) = single_name(tokens)?;
    let verb = rest.first()?;
    if is_keyword(verb, "rename") && is_keyword(rest.get(1)?, "to") {
        let (renamed, tail) = single_name(&rest[2..])?;
        return tail
            .is_empty()
            .then_some(PrincipalStatement::RenameGroup { group, renamed });
    }
    let joining = if is_keyword(verb, "add") {
        true
    } else if is_keyword(verb, "drop") {
        false
    } else {
        return None;
    };
    if !is_keyword(rest.get(1)?, "user") {
        return None;
    }
    let (users, tail) = name_list(&rest[2..])?;
    if !tail.is_empty() {
        return None;
    }
    Some(if joining {
        PrincipalStatement::AddUsers { group, users }
    } else {
        PrincipalStatement::DropUsers { group, users }
    })
}

/// Read one bare name — a group or a user is named by itself — and report what
/// follows it.
fn single_name(tokens: &[Token]) -> Option<(String, &[Token])> {
    let (parts, rest) = qualified_name(tokens)?;
    let [name] = parts.as_slice() else {
        return None;
    };
    Some((name.clone(), rest))
}

/// Read a comma-separated list of bare names, and report what follows it.
fn name_list(tokens: &[Token]) -> Option<(Vec<String>, &[Token])> {
    let mut names = Vec::new();
    let mut rest = tokens;
    loop {
        let (name, tail) = single_name(rest)?;
        names.push(name);
        rest = tail;
        match rest.first() {
            Some(Token::Comma) => rest = &rest[1..],
            _ => return Some((names, rest)),
        }
    }
}

/// `GRANT` and `REVOKE`, read from the PARSED statement. `None` for every other
/// statement, and for a form that names no object at all (`GRANT <role> TO
/// <user>`), which is a statement about roles rather than about these grants.
#[must_use]
pub fn read_statement(statement: &Statement) -> Option<PrincipalStatement> {
    let (privileges, objects, grantees, granting) = match statement {
        Statement::Grant {
            privileges,
            objects,
            grantees,
            ..
        } => (privileges, objects.as_ref()?, grantees, true),
        Statement::Revoke {
            privileges,
            objects,
            grantees,
            ..
        } => (privileges, objects.as_ref()?, grantees, false),
        _ => return None,
    };
    let privileges = named_privileges(privileges);
    let objects = named_objects(objects);
    let principals: Vec<Principal> = grantees.iter().filter_map(named_principal).collect();
    if privileges.is_empty() || objects.is_empty() || principals.is_empty() {
        return None;
    }
    Some(if granting {
        PrincipalStatement::Grant {
            privileges,
            objects,
            principals,
        }
    } else {
        PrincipalStatement::Revoke {
            privileges,
            objects,
            principals,
        }
    })
}

/// The privileges a `GRANT` or `REVOKE` names, each as the one word that names
/// it: `ALL [ PRIVILEGES ]` is that one privilege, and every other form is the
/// action's own keyword — the columns a `SELECT (…)` names belong to the
/// action's object and not to the privilege's name.
fn named_privileges(privileges: &Privileges) -> Vec<String> {
    match privileges {
        Privileges::All { .. } => vec![ALL.to_string()],
        Privileges::Actions(actions) => actions.iter().map(named_action).collect(),
    }
}

/// The keyword one action is named by, read off the action's own rendering so
/// every form the grammar admits is recorded under the name the reference gives
/// it.
fn named_action(action: &Action) -> String {
    let rendered = action.to_string();
    let named = rendered
        .split('(')
        .next()
        .unwrap_or(&rendered)
        .trim()
        .to_string();
    folded_privilege(&named)
}

/// The objects a `GRANT` or `REVOKE` names.
fn named_objects(objects: &GrantObjects) -> Vec<GrantObject> {
    match objects {
        GrantObjects::Schemas(names) => names
            .iter()
            .filter_map(|name| last_part(name).map(GrantObject::Schema))
            .collect(),
        GrantObjects::Tables(names) => names
            .iter()
            .map(|name| GrantObject::Relation(name_parts(name)))
            .filter(|object| !matches!(object, GrantObject::Relation(parts) if parts.is_empty()))
            .collect(),
        GrantObjects::AllTablesInSchema { schemas } => schemas
            .iter()
            .filter_map(|name| last_part(name).map(GrantObject::AllRelationsInSchema))
            .collect(),
        other => vec![GrantObject::Other(other.to_string())],
    }
}

/// Who a grantee names: `GROUP <name>`, `PUBLIC`, or a user — a name written
/// with no keyword before it is a user, which is the form the reference gives as
/// `TO username`.
fn named_principal(grantee: &Grantee) -> Option<Principal> {
    let named = grantee.name.as_ref().and_then(|name| match name {
        sqlparser::ast::GranteeName::ObjectName(object) => last_part(object),
        other => Some(other.to_string()),
    });
    match grantee.grantee_type {
        GranteesType::Public => Some(Principal::Public),
        GranteesType::Group => named.map(Principal::Group),
        _ => named.map(Principal::User),
    }
}

/// The parts of a parsed object name, as written.
fn name_parts(name: &ObjectName) -> Vec<String> {
    name.0
        .iter()
        .filter_map(ObjectNamePart::as_ident)
        .map(|ident| ident.value.clone())
        .collect()
}

/// The LAST part of a parsed object name, since a schema, a group or a user is
/// named by itself.
fn last_part(name: &ObjectName) -> Option<String> {
    name.0
        .last()
        .and_then(ObjectNamePart::as_ident)
        .map(|ident| ident.value.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlparser::dialect::RedshiftSqlDialect;
    use sqlparser::parser::Parser;
    use sqlparser::tokenizer::Tokenizer;

    /// The catalogue every case below starts from: one group of no members, and
    /// a database holding one schema and two users.
    struct Database;

    impl DatabaseCatalog for Database {
        fn holds_schema(&self, name: &str) -> bool {
            name.eq_ignore_ascii_case("reporting")
        }

        fn holds_user(&self, name: &str) -> Option<bool> {
            Some(["adminuser", "analyst"].iter().any(|held| held.eq_ignore_ascii_case(name)))
        }
    }

    /// One statement, read as this dialect reads it: from the tokens where the
    /// parser models nothing, and from the parse otherwise.
    fn read(sql: &str) -> Option<PrincipalStatement> {
        let dialect = RedshiftSqlDialect {};
        let tokens: Vec<Token> = Tokenizer::new(&dialect, sql)
            .tokenize()
            .ok()?
            .into_iter()
            .filter(|token| !matches!(token, Token::Whitespace(_)))
            .collect();
        if let Some(statement) = read_tokens(&tokens) {
            return Some(statement);
        }
        let parsed = Parser::parse_sql(&dialect, sql).ok()?;
        parsed.first().and_then(read_statement)
    }

    /// Apply one statement to `held`, reporting the refusal where there is one.
    fn apply(held: &mut Principals, sql: &str) -> Result<(), PrincipalRefusal> {
        let statement = read(sql).unwrap_or_else(|| panic!("case {sql:?}: must be read at all"));
        held.apply(&statement, &Database)
    }

    /// RULE: every statement of the group family is READ, and what it asks for
    /// is applied to the catalogue — which is what the next statement of the
    /// family then reads.
    #[test]
    fn the_group_family_is_read_and_applied() {
        let mut held = Principals::new();
        for sql in [
            "CREATE GROUP analysts",
            "CREATE GROUP loaders WITH USER analyst",
            "ALTER GROUP analysts ADD USER analyst, adminuser",
            "GRANT USAGE ON SCHEMA reporting TO GROUP analysts",
            "GRANT SELECT ON reporting.totals TO GROUP analysts",
            "REVOKE SELECT ON reporting.totals FROM GROUP analysts",
            "ALTER GROUP analysts DROP USER adminuser",
            "ALTER GROUP loaders RENAME TO bulk",
            "DROP GROUP bulk",
        ] {
            assert_eq!(
                apply(&mut held, sql),
                Ok(()),
                "case {sql:?}: the statement must be carried out"
            );
        }
        assert!(
            held.holds_group("ANALYSTS"),
            "case the catalogue: the group must be held whatever case it is named in"
        );
        assert!(
            !held.holds_group("loaders"),
            "case the catalogue: a renamed group is no longer under its old name"
        );
        assert_eq!(
            held.groups_of("analyst"),
            BTreeSet::from(["analysts".to_string()]),
            "case the catalogue: the member belongs to exactly the group it was added to"
        );
        let groups = held.groups_of("analyst");
        let analyst = ["analyst".to_string()];
        assert!(
            held.may_use_schema("reporting", &analyst, &groups),
            "case the privileges: the group's USAGE reaches its member"
        );
        assert!(
            !held.may_read_relation(
                "reporting",
                &["reporting".to_string(), "totals".to_string()],
                &analyst,
                &groups
            ),
            "case the privileges: the revoked SELECT is not held"
        );
        assert!(
            !held.may_use_schema("reporting", &["outsider".to_string()], &BTreeSet::new()),
            "case the privileges: a user in no group holds nothing"
        );
    }

    /// RULE: a statement naming a principal or a schema the database does not
    /// hold is refused in the warehouse's own words, and changes nothing.
    #[test]
    fn a_statement_naming_what_the_database_lacks_is_refused() {
        let mut held = Principals::new();
        assert_eq!(apply(&mut held, "CREATE GROUP analysts"), Ok(()));
        for (sql, expected) in [
            ("CREATE GROUP analysts", "group \"analysts\" already exists"),
            (
                "DROP GROUP analysts, nosuchgroup",
                "group \"nosuchgroup\" does not exist",
            ),
            ("DROP GROUP nosuch", "group \"nosuch\" does not exist"),
            (
                "ALTER GROUP nosuch ADD USER analyst",
                "group \"nosuch\" does not exist",
            ),
            (
                "ALTER GROUP analysts ADD USER nosuch",
                "user \"nosuch\" does not exist",
            ),
            (
                "GRANT USAGE ON SCHEMA reporting TO GROUP nosuch",
                "group \"nosuch\" does not exist",
            ),
            (
                "GRANT USAGE ON SCHEMA nosuch TO GROUP analysts",
                "schema \"nosuch\" does not exist",
            ),
            (
                "GRANT SELECT ON reporting.totals TO nosuch",
                "user \"nosuch\" does not exist",
            ),
        ] {
            let refused = apply(&mut held, sql);
            assert_eq!(
                refused.as_ref().err().map(|refusal| refusal.message.clone()),
                Some(expected.to_string()),
                "case {sql:?}: expected the refusal {expected:?}, got {refused:?}"
            );
        }
        assert!(
            held.groups_of("analyst").is_empty(),
            "case the catalogue: a refused statement changed nothing"
        );
        // Including the one that named a group beside the group it does hold:
        // a refused `DROP GROUP` drops nothing at all.
        assert!(
            held.holds_group("analysts"),
            "case the catalogue: the group a refused drop named is still held"
        );
    }

    /// RULE: a grant to PUBLIC is held by every user, and `ALL` carries every
    /// privilege of the object it was granted on.
    #[test]
    fn public_and_all_carry_what_they_say() {
        let mut held = Principals::new();
        assert_eq!(
            apply(&mut held, "GRANT ALL ON SCHEMA reporting TO PUBLIC"),
            Ok(())
        );
        let none = BTreeSet::new();
        let anybody = ["anybody".to_string()];
        assert!(
            held.may_use_schema("reporting", &anybody, &none),
            "case PUBLIC: every user holds what PUBLIC was granted"
        );
        assert_eq!(
            apply(&mut held, "REVOKE ALL ON SCHEMA reporting FROM PUBLIC"),
            Ok(())
        );
        assert!(
            !held.may_use_schema("reporting", &anybody, &none),
            "case PUBLIC: the revoked privilege is not held"
        );
    }
}
