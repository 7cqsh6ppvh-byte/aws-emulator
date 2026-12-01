// SPDX-License-Identifier: CC0-1.0

//! What one `aws ec2` command line asks for, as the workspace reads it.
//!
//! # The rule this module implements
//!
//! A program this emulator performs for a caller — an instance's own user-data program — reaches
//! a service of the account through the AWS CLI, and the command group that reaches Amazon EC2
//! is `aws ec2`. The command every self-reporting boot program is written round is
//! `aws ec2 create-tags`, which "adds or overwrites only the specified tags for the specified
//! Amazon EC2 resource or resources" (the `CreateTags` reference): a program that has computed
//! something about its own machine records it by tagging that machine, and a client then reads
//! the result through `DescribeInstances` or `DescribeTags`.
//!
//! So the READING of such a line lives here, beside the other command groups this workspace
//! reads ([`crate::aws_s3_cli`], [`crate::aws_sns_cli`], [`crate::aws_cloudwatch_cli`],
//! [`crate::aws_ssm_cli`], [`crate::aws_sts_cli`], [`crate::aws_xray_cli`]) and over the one
//! reading of the CLI's own named parameters ([`crate::aws_cli_options::CommandLine`]) — two
//! services that perform such a line must not read it differently. What each service keeps is
//! its own: WHO the call is made as, and where the resources it names live.
//!
//! A line this module cannot read as that command — another group, another command, a parameter
//! the command does not take, a tag written in a form the CLI does not take — is answered
//! `None`, which the caller's session reports as a command it could not run rather than as a
//! call: a line the CLI would refuse must not become a call with a member of this emulator's
//! choosing.

use crate::aws_cli_options::{CommandLine, GLOBAL_PARAMETERS};

/// The CLI's command GROUP this reading answers for: `aws ec2`.
pub const EC2_COMMAND_GROUP: &str = "ec2";

/// The command of that group this reading performs, as the CLI spells it.
pub const CREATE_TAGS_COMMAND: &str = "create-tags";

/// The parameter naming the resources the tags go on: "`--resources` (list) The IDs of the
/// resources, separated by spaces" (the `create-tags` reference).
const RESOURCES_PARAMETER: &str = "resources";

/// The parameter naming the tags themselves: "`--tags` (list) The tags. The `value` parameter
/// is required, but if you don't want the tag to have a value, specify the parameter with no
/// value" (the same reference).
const TAGS_PARAMETER: &str = "tags";

/// The keys one tag of the `--tags` shorthand carries: "Shorthand Syntax: `Key=string,Value=string`"
/// (the same reference). Read case-insensitively, as the shorthand's own keys are documented in
/// both spellings across the reference.
const TAG_KEY: &str = "key";
const TAG_VALUE: &str = "value";

/// What one `aws ec2 create-tags` line asks for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RequestedTags {
    /// The ids `--resources` named, in the order it named them.
    pub resources: Vec<String>,
    /// The tags `--tags` named, as `(key, value)` in the order it named them. A tag written
    /// with no value at all carries the empty value, which is the value `CreateTags` stores for
    /// one.
    pub tags: Vec<(String, String)>,
    /// The Region `--region` addressed the call to, and `None` for a line naming none — which
    /// is the Region the program's own environment is in.
    pub region: Option<String>,
}

/// What the words of one command line ask for, or `None` for a line that is not an
/// `aws ec2 create-tags` call ([`RequestedTags`]).
///
/// `words` are the words AFTER the program name, so the first two are the group and the
/// command. Every parameter of the call is named, both list parameters are read as lists, and
/// the options that decide nothing about the call are admitted beside them
/// ([`crate::aws_cli_options`]).
#[must_use]
pub fn requested_tags(words: &[String]) -> Option<RequestedTags> {
    let [group, command, rest @ ..] = words else {
        return None;
    };
    if group != EC2_COMMAND_GROUP || command != CREATE_TAGS_COMMAND {
        return None;
    }
    let switches = crate::aws_cli_options::switches_of(&[]);
    let line = CommandLine::read(
        rest.iter().map(String::as_str),
        &switches,
        &[RESOURCES_PARAMETER, TAGS_PARAMETER],
    )?;
    let mut taken: Vec<&str> = vec![RESOURCES_PARAMETER, TAGS_PARAMETER];
    taken.extend(GLOBAL_PARAMETERS);
    taken.extend(&switches);
    if !line.names_only(&taken) {
        return None;
    }
    let resources: Vec<String> = line.many(RESOURCES_PARAMETER)?.to_vec();
    let mut tags: Vec<(String, String)> = Vec::new();
    for written in line.many(TAGS_PARAMETER)? {
        tags.push(shorthand_tag(written)?);
    }
    Some(RequestedTags {
        resources,
        tags,
        region: line.region(),
    })
}

/// The tag one entry of the `--tags` list states, in the shorthand the CLI documents
/// (`Key=string,Value=string`) — `None` for an entry written in no form this reading takes,
/// which makes the whole line one the CLI would refuse.
///
/// A tag whose `Value` is absent carries the empty value, which is what "if you don't want the
/// tag to have a value, specify the parameter with no value" leaves on the resource.
fn shorthand_tag(written: &str) -> Option<(String, String)> {
    let mut key: Option<String> = None;
    let mut value = String::new();
    for field in written.split(',') {
        let (name, stated) = field.split_once('=')?;
        let name = name.trim().to_ascii_lowercase();
        if name == TAG_KEY {
            key = Some(stated.to_string());
        } else if name == TAG_VALUE {
            value = stated.to_string();
        } else {
            return None;
        }
    }
    Some((key?, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words of one line, as a session hands them over.
    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    /// RULE: a line is an `aws ec2 create-tags` call exactly when it names that group and that
    /// command with the two parameters the command takes, in either spelling of a value and in
    /// the shorthand the CLI documents for a tag.
    #[test]
    fn a_line_is_the_tag_call_it_writes() {
        // (the case, the line after `aws`, what it asks for)
        let rows: &[(&str, &str, Option<RequestedTags>)] = &[
            (
                "one resource and one tag",
                "ec2 create-tags --resources i-0123456789abcdef0 --tags Key=probe,Value=done",
                Some(RequestedTags {
                    resources: vec!["i-0123456789abcdef0".to_string()],
                    tags: vec![("probe".to_string(), "done".to_string())],
                    region: None,
                }),
            ),
            (
                "several resources and several tags, with a Region",
                "ec2 create-tags --resources i-1 i-2 --tags Key=a,Value=1 Key=b,Value=2 \
                 --region eu-west-1",
                Some(RequestedTags {
                    resources: vec!["i-1".to_string(), "i-2".to_string()],
                    tags: vec![
                        ("a".to_string(), "1".to_string()),
                        ("b".to_string(), "2".to_string()),
                    ],
                    region: Some("eu-west-1".to_string()),
                }),
            ),
            (
                "a value attached with an equals sign",
                "ec2 create-tags --resources=i-3 --tags=Key=only,Value=one",
                Some(RequestedTags {
                    resources: vec!["i-3".to_string()],
                    tags: vec![("only".to_string(), "one".to_string())],
                    region: None,
                }),
            ),
            (
                "a tag with no value at all",
                "ec2 create-tags --resources i-4 --tags Key=marked",
                Some(RequestedTags {
                    resources: vec!["i-4".to_string()],
                    tags: vec![("marked".to_string(), String::new())],
                    region: None,
                }),
            ),
            (
                "the keys written in the other case",
                "ec2 create-tags --resources i-5 --tags key=lower,value=case",
                Some(RequestedTags {
                    resources: vec!["i-5".to_string()],
                    tags: vec![("lower".to_string(), "case".to_string())],
                    region: None,
                }),
            ),
            (
                "another command of the same group",
                "ec2 describe-instances --instance-ids i-6",
                None,
            ),
            (
                "another group's command of the same name",
                "ecs create-tags --resources i-7 --tags Key=a,Value=1",
                None,
            ),
            (
                "a parameter the command does not take",
                "ec2 create-tags --resources i-8 --tags Key=a,Value=1 --dry-run-forever yes",
                None,
            ),
            (
                "a tag in no form the shorthand takes",
                "ec2 create-tags --resources i-9 --tags justatag",
                None,
            ),
            ("no tags at all", "ec2 create-tags --resources i-10", None),
            ("no resources at all", "ec2 create-tags --tags Key=a,Value=1", None),
        ];
        for (case, line, expected) in rows {
            let read = requested_tags(&words(line));
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }
}
