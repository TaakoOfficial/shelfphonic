//! The rules of a smart collection and the SQL they stand for. Names are kept as written
//! and matched ignoring case and punctuation, so a rescan or a new book by the same person
//! is picked up without anyone touching the rules.

use serde::{Deserialize, Serialize};
use shelfphonic_media::text;
use utoipa::ToSchema;

use super::{Builder, EditionKind};
use crate::auth::Viewer;
use crate::db::now_ms;
use crate::error::{AppError, Result};
use crate::listening::{DAY_MS, day_number};

const MAX_CONDITIONS: usize = 20;
const MAX_GROUPS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Author,
    Narrator,
    Series,
    Genre,
    /// `audiobook` or `ebook`.
    Format,
    /// As written in the book's details, such as `en`.
    Language,
    /// Year published.
    Year,
    /// When the book was added to the library.
    Added,
    /// Your own place in it: `not_started`, `in_progress` or `finished`.
    Progress,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Is,
    IsNot,
    /// For a year, or a date as `YYYY-MM-DD`.
    Before,
    After,
    /// Added in the last so many days.
    WithinDays,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Condition {
    pub field: Field,
    pub op: Op,
    pub value: String,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum MatchMode {
    /// Every condition.
    #[default]
    All,
    /// At least one.
    Any,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Group {
    #[serde(rename = "match")]
    pub matching: MatchMode,
    pub conditions: Vec<Condition>,
}

/// Conditions, and groups of conditions that each count as one.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    #[serde(rename = "match")]
    pub matching: MatchMode,
    #[serde(default)]
    pub conditions: Vec<Condition>,
    #[serde(default)]
    pub groups: Vec<Group>,
}

/// A condition's value, checked and ready to compare.
enum Value {
    Text(String),
    Kind(EditionKind),
    Number(i64),
    /// Start of a UTC day, in milliseconds.
    Day(i64),
}

fn invalid(message: &'static str) -> AppError {
    AppError::invalid("invalid_rules", message)
}

impl Condition {
    fn value(&self) -> Result<Value> {
        let value = self.value.trim();
        if value.is_empty() || value.chars().count() > 200 {
            return Err(invalid("Every condition needs a value of up to 200 characters."));
        }
        let number = |from: i64, to: i64, message| {
            value
                .parse()
                .ok()
                .filter(|n| (from..=to).contains(n))
                .map(Value::Number)
                .ok_or_else(|| invalid(message))
        };
        let is = matches!(self.op, Op::Is | Op::IsNot);
        match (self.field, self.op) {
            (Field::Author | Field::Narrator | Field::Series | Field::Genre, _) if is => {
                Ok(Value::Text(text::name_key(value)))
            }
            (Field::Language, _) if is => Ok(Value::Text(value.to_lowercase())),
            (Field::Format, _) if is => match value {
                "audiobook" => Ok(Value::Kind(EditionKind::Audiobook)),
                "ebook" => Ok(Value::Kind(EditionKind::Ebook)),
                _ => Err(invalid("A format is “audiobook” or “ebook”.")),
            },
            (Field::Progress, _) if is => match value {
                "not_started" | "in_progress" | "finished" => Ok(Value::Text(value.to_owned())),
                _ => Err(invalid("Progress is “not_started”, “in_progress” or “finished”.")),
            },
            (Field::Year, Op::Is | Op::IsNot | Op::Before | Op::After) => {
                number(0, 9999, "A year is a number, such as 1969.")
            }
            (Field::Added, Op::WithinDays) => number(1, 36_500, "Give a number of days, from 1."),
            (Field::Added, Op::Before | Op::After) => day_number(value)
                .map(|day| Value::Day(day * DAY_MS))
                .ok_or_else(|| invalid("A date is written YYYY-MM-DD.")),
            _ => Err(invalid("That comparison doesn't work with that detail.")),
        }
    }
}

impl Rules {
    pub fn check(&self) -> Result<()> {
        let count = self.conditions.len() + self.groups.iter().map(|g| g.conditions.len()).sum::<usize>();
        if count == 0 {
            return Err(invalid("Add at least one condition."));
        }
        if count > MAX_CONDITIONS || self.groups.len() > MAX_GROUPS {
            return Err(invalid("Use at most 20 conditions and 5 groups."));
        }
        if self.groups.iter().any(|g| g.conditions.is_empty()) {
            return Err(invalid("Every group needs a condition."));
        }
        for condition in self.conditions.iter().chain(self.groups.iter().flat_map(|g| &g.conditions)) {
            condition.value()?;
        }
        Ok(())
    }
}

fn joiner(matching: MatchMode) -> &'static str {
    match matching {
        MatchMode::All => " AND ",
        MatchMode::Any => " OR ",
    }
}

/// Adds the rules as one condition on works, named `w`, in the library `library`.
/// The rules must have passed [`Rules::check`].
pub(super) fn push(query: &mut Builder, viewer: &Viewer, library: &str, rules: &Rules) -> Result<()> {
    query.push(" AND (");
    let mut between = "";
    for condition in &rules.conditions {
        query.push(between);
        push_condition(query, viewer, library, condition)?;
        between = joiner(rules.matching);
    }
    for group in &rules.groups {
        query.push(between).push("(");
        let mut inside = "";
        for condition in &group.conditions {
            query.push(inside);
            push_condition(query, viewer, library, condition)?;
            inside = joiner(group.matching);
        }
        query.push(")");
        between = joiner(rules.matching);
    }
    query.push(")");
    Ok(())
}

fn push_condition(query: &mut Builder, viewer: &Viewer, library: &str, condition: &Condition) -> Result<()> {
    let not = if condition.op == Op::IsNot { " NOT" } else { "" };
    let among = |query: &mut Builder, sql: &'static str, key: String| {
        query.push("w.id").push(not).push(" IN (").push(sql).push_bind(key).push(")");
    };
    match (condition.field, condition.value()?) {
        (Field::Author, Value::Text(key)) => among(
            query,
            "SELECT a.work_id FROM people p JOIN work_authors a ON a.person_id = p.id WHERE p.name_key = ",
            key,
        ),
        (Field::Narrator, Value::Text(key)) => among(
            query,
            "SELECT e.work_id FROM people p JOIN edition_narrators n ON n.person_id = p.id
             JOIN editions e ON e.id = n.edition_id WHERE p.name_key = ",
            key,
        ),
        (Field::Genre, Value::Text(key)) => among(
            query,
            "SELECT x.work_id FROM genres g JOIN work_genres x ON x.genre_id = g.id WHERE g.name_key = ",
            key,
        ),
        (Field::Series, Value::Text(key)) => {
            query.push("w.id").push(not).push(
                " IN (SELECT x.work_id FROM series s JOIN work_series x ON x.series_id = s.id
                  WHERE s.library_id = ",
            );
            query.push_bind(library.to_owned()).push(" AND s.name_key = ").push_bind(key).push(")");
        }
        (Field::Language, Value::Text(language)) => {
            among(query, "SELECT work_id FROM editions WHERE lower(language) = ", language);
        }
        (Field::Format, Value::Kind(kind)) => {
            query
                .push("w.id")
                .push(not)
                .push(" IN (SELECT work_id FROM editions WHERE kind = ")
                .push_bind(kind)
                .push(")");
        }
        (Field::Progress, Value::Text(state)) => {
            // Your books with any place saved, or only the finished ones.
            let mine = |query: &mut Builder, among: &'static str, finished: bool| {
                query
                    .push("w.id")
                    .push(among)
                    .push(" (SELECT e.work_id FROM activity p JOIN editions e ON e.id = p.edition_id")
                    .push(" WHERE p.user_id = ")
                    .push_bind(viewer.user_id.clone())
                    .push(if finished { " AND p.finished)" } else { ")" });
            };
            query.push(if not.is_empty() { "(" } else { "NOT (" });
            match state.as_str() {
                "finished" => mine(query, " IN", true),
                "not_started" => mine(query, " NOT IN", false),
                _ => {
                    mine(query, " IN", false);
                    query.push(" AND ");
                    mine(query, " NOT IN", true);
                }
            }
            query.push(")");
        }
        (Field::Year, Value::Number(year)) => {
            let comparison = match condition.op {
                Op::Is => "w.published_year IS ",
                Op::IsNot => "w.published_year IS NOT ",
                Op::Before => "w.published_year < ",
                _ => "w.published_year > ",
            };
            query.push(comparison).push_bind(year);
        }
        (Field::Added, Value::Number(days)) => {
            query.push("w.created_at >= ").push_bind(now_ms() - days * DAY_MS);
        }
        (Field::Added, Value::Day(start)) => {
            let (comparison, at) = match condition.op {
                Op::Before => ("w.created_at < ", start),
                _ => ("w.created_at >= ", start + DAY_MS),
            };
            query.push(comparison).push_bind(at);
        }
        _ => return Err(invalid("That comparison doesn't work with that detail.")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(field: Field, op: Op, value: &str) -> Rules {
        let conditions = vec![Condition { field, op, value: value.to_owned() }];
        Rules { matching: MatchMode::All, conditions, groups: vec![] }
    }

    #[test]
    fn conditions_are_checked() {
        assert!(rules(Field::Author, Op::Is, "Ann").check().is_ok());
        assert!(rules(Field::Year, Op::Before, "1970").check().is_ok());
        assert!(rules(Field::Added, Op::After, "2026-01-31").check().is_ok());
        for (field, op, value) in [
            (Field::Author, Op::Before, "Ann"),
            (Field::Author, Op::Is, "   "),
            (Field::Year, Op::Is, "soon"),
            (Field::Added, Op::Is, "2026-01-01"),
            (Field::Added, Op::After, "2026-02-30"),
            (Field::Added, Op::WithinDays, "0"),
            (Field::Format, Op::Is, "vinyl"),
            (Field::Progress, Op::Is, "started"),
        ] {
            assert!(rules(field, op, value).check().is_err(), "{field:?} {op:?} {value}");
        }
        assert!(Rules { matching: MatchMode::Any, conditions: vec![], groups: vec![] }.check().is_err());
    }
}
