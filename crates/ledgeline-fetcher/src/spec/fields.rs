//! The scalar fields of an operation's response, as dotted paths. These
//! feed the `columns` command and keep the CSV header stable when a page
//! happens to lack a field.

use itertools::Itertools;
use serde_json::Value;

use super::{Operation, Spec};
use crate::config::JsonPath;
use crate::error::{Error, Result};

/// Object nesting below a record that is listed field by field; anything
/// deeper is reported as one path (its JSON). Keeps recursive and huge
/// schemas from exploding into thousands of columns.
pub const MAX_FIELD_DEPTH: usize = 6;

/// Combinator and `$ref` nesting beyond this is treated as a cycle.
const MAX_REF_DEPTH: usize = 32;

impl Spec {
    /// Dotted scalar paths of the records in `op`'s success response.
    ///
    /// `records_path` (`items`, `$.data.rows`) is where the record list sits;
    /// `None` means the body itself (a list, or one object). Lists of
    /// scalars are one path; lists of objects give `files[].filename`.
    pub fn response_fields(
        &self,
        op: &Operation,
        records_path: Option<&JsonPath>,
    ) -> Result<Vec<String>> {
        let body = self.response_schema(op)?;
        let records = records_path
            .into_iter()
            .flat_map(|p| steps(&p.0))
            .try_fold(body, |schema, step| {
                self.property(schema, step, 0)
                    .map(|s| self.items(s, 0).unwrap_or(s))
                    .ok_or_else(|| {
                        Error::Spec(format!(
                            "{}: the response has no `{step}` (records path `{}`)",
                            op.id,
                            records_path.map_or("", |p| p.0.as_str())
                        ))
                    })
            })?;
        // The records sit in a list: describe one element. A list that may
        // be one of several (GitHub's stargazers: users, or users with a
        // star date) has the fields of every kind of element.
        let elements = self.all_items(records, 0);
        let records = if elements.is_empty() {
            vec![records]
        } else {
            elements
        };
        Ok(records
            .into_iter()
            .flat_map(|record| self.fields(record, 0, &[]))
            .filter(|f| !f.is_empty())
            .unique()
            .collect())
    }

    /// The element schemas of a list, or of each list among its
    /// `oneOf`/`anyOf`/`allOf` members.
    fn all_items<'a>(&'a self, schema: &'a Value, depth: usize) -> Vec<&'a Value> {
        let Some(schema) = self.deref(schema).filter(|_| depth < MAX_REF_DEPTH) else {
            return Vec::new();
        };
        match schema.get("items") {
            Some(items) => vec![items],
            None => subschemas(schema)
                .flat_map(|s| self.all_items(s, depth + 1))
                .collect(),
        }
    }

    /// The JSON schema of the 200 (else first 2XX, else default) response.
    fn response_schema(&self, op: &Operation) -> Result<&Value> {
        let none = |what: &str| Error::Spec(format!("{}: {what}", op.id));
        let responses = self
            .operation_value(op)
            .and_then(|o| o.get("responses"))
            .and_then(Value::as_object)
            .ok_or_else(|| none("no responses in the spec"))?;
        let response = responses
            .get("200")
            .or_else(|| {
                responses
                    .iter()
                    .filter(|(code, _)| code.starts_with('2'))
                    .sorted_by_key(|(code, _)| code.as_str())
                    .map(|(_, r)| r)
                    .next()
            })
            .or_else(|| responses.get("default"))
            .and_then(|r| self.deref(r))
            .ok_or_else(|| none("no success response in the spec"))?;
        let content = response.get("content").and_then(Value::as_object);
        content
            .and_then(|c| {
                c.get("application/json").or_else(|| {
                    c.iter()
                        .find(|(media, _)| media.contains("json"))
                        .map(|(_, m)| m)
                })
            })
            .and_then(|m| m.get("schema"))
            .ok_or_else(|| none("the success response has no JSON schema"))
    }

    /// The schema of property `name`, looking through `$ref`s and
    /// combinators.
    fn property<'a>(&'a self, schema: &'a Value, name: &str, depth: usize) -> Option<&'a Value> {
        let schema = self.deref(schema)?;
        (depth < MAX_REF_DEPTH)
            .then(|| {
                schema
                    .get("properties")
                    .and_then(|p| p.get(name))
                    .or_else(|| subschemas(schema).find_map(|s| self.property(s, name, depth + 1)))
            })
            .flatten()
    }

    /// The element schema, if `schema` is a list.
    fn items<'a>(&'a self, schema: &'a Value, depth: usize) -> Option<&'a Value> {
        let schema = self.deref(schema)?;
        (depth < MAX_REF_DEPTH)
            .then(|| {
                schema
                    .get("items")
                    .or_else(|| subschemas(schema).find_map(|s| self.items(s, depth + 1)))
            })
            .flatten()
    }

    /// Relative field paths of `schema`; `""` means the value itself is a
    /// scalar. `refs` holds the `$ref`s being expanded, to stop cycles.
    fn fields(&self, schema: &Value, depth: usize, refs: &[&str]) -> Vec<String> {
        if refs.len() > MAX_REF_DEPTH {
            return Vec::new();
        }
        let target = schema.get("$ref").and_then(Value::as_str);
        let via_ref = target
            // A cycle contributes nothing more than what's already listed.
            .filter(|r| !refs.contains(r))
            .and_then(|r| self.resolve_ref(r).map(|s| (r, s)))
            .map(|(r, s)| {
                let refs: Vec<&str> = refs.iter().copied().chain([r]).collect();
                self.fields(s, depth, &refs)
            })
            .unwrap_or_default();

        let properties = schema
            .get("properties")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .flat_map(|(name, sub)| {
                let below = if depth + 1 >= MAX_FIELD_DEPTH {
                    Vec::new()
                } else {
                    self.fields(sub, depth + 1, refs)
                };
                // Nothing below: a free-form object or the depth cap, so
                // the field is one value.
                if below.is_empty() {
                    vec![name.clone()]
                } else {
                    below.iter().map(|rel| join(name, rel)).collect()
                }
            });

        let elements = schema
            .get("items")
            .map(|items| {
                self.fields(items, depth, refs)
                    .into_iter()
                    .map(|rel| {
                        if rel.is_empty() {
                            rel
                        } else {
                            format!("[].{rel}")
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .map(|rel| {
                if rel.is_empty() {
                    vec![String::new()]
                } else {
                    rel
                }
            })
            .unwrap_or_default();

        let combined = subschemas(schema).flat_map(|s| self.fields(s, depth, refs));

        let structured: Vec<String> = via_ref
            .into_iter()
            .chain(properties)
            .chain(elements)
            .chain(combined)
            .unique()
            .collect();

        if structured.is_empty() && target.is_none() && is_scalar(schema) {
            vec![String::new()]
        } else {
            structured
        }
    }
}

/// `allOf` members merge and `oneOf`/`anyOf` members union, which for a
/// field list is the same thing.
fn subschemas(schema: &Value) -> impl Iterator<Item = &Value> {
    ["allOf", "oneOf", "anyOf"]
        .into_iter()
        .filter_map(|k| schema.get(k).and_then(Value::as_array))
        .flatten()
}

/// A schema with no structure of its own: a scalar unless it says it is an
/// object or list (free-form objects have no fields to list). `type` may be
/// a 3.1 list with `"null"`; `nullable` needs no handling.
fn is_scalar(schema: &Value) -> bool {
    let types: Vec<&str> = match schema.get("type") {
        Some(Value::String(t)) => vec![t.as_str()],
        Some(Value::Array(ts)) => ts.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let has_combinators = subschemas(schema).next().is_some();
    !has_combinators
        && !types.contains(&"object")
        && schema.get("additionalProperties").is_none()
        && schema.get("properties").is_none()
}

fn join(name: &str, rel: &str) -> String {
    if rel.is_empty() {
        name.to_string()
    } else if rel.starts_with('[') {
        format!("{name}{rel}")
    } else {
        format!("{name}.{rel}")
    }
}

/// Property names along a records path; indices (`[0]`) and the leading
/// `$` add nothing, since lists are stepped into anyway.
fn steps(path: &str) -> impl Iterator<Item = &str> {
    let path = path.strip_prefix('$').unwrap_or(path);
    path.split('.')
        .map(|s| s.split('[').next().unwrap_or(s))
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_paths() {
        assert_eq!(join("a", ""), "a");
        assert_eq!(join("a", "b.c"), "a.b.c");
        assert_eq!(join("files", "[].filename"), "files[].filename");
    }

    #[test]
    fn records_path_steps() {
        assert_eq!(
            steps("$.data.items[0]").collect::<Vec<_>>(),
            ["data", "items"]
        );
        assert_eq!(steps("items").collect::<Vec<_>>(), ["items"]);
        assert_eq!(steps("$").count(), 0);
    }

    #[test]
    fn scalar_detection() {
        use serde_json::json;
        assert!(is_scalar(&json!({"type": "string"})));
        assert!(is_scalar(&json!({"type": ["integer", "null"]})));
        assert!(is_scalar(&json!({})));
        assert!(!is_scalar(&json!({"type": "object"})));
        assert!(!is_scalar(&json!({"additionalProperties": true})));
    }
}
