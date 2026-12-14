//! Operation lookup and request building.

use serde_json::Value;
use url::Url;

use super::Spec;
use crate::error::{Error, Result};

const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// One spec operation, with everything needed to call it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    /// The operationId, or `METHOD /path` when the spec gives none.
    pub id: String,
    /// Upper case (`GET`).
    pub method: String,
    /// The path template (`/repos/{owner}/{repo}/commits/{ref}`).
    pub path: String,
    /// The base URL from the first `servers` entry (operation, then path,
    /// then document level), variables filled with their defaults, no
    /// trailing slash.
    pub server: String,
    /// Path-level parameters merged with the operation's (which win).
    pub parameters: Vec<Parameter>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    pub name: String,
    pub location: ParamLocation,
    pub required: bool,
    /// GitHub's `x-multi-segment`: a path value that may contain `/`
    /// (branch names), so slashes are kept rather than encoded.
    pub multi_segment: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamLocation {
    Path,
    Query,
    Header,
    Cookie,
}

/// A request with every parameter placed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BuiltRequest {
    /// Server plus filled path, without the query string.
    pub url: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    /// Things worth telling the user, such as parameters the spec doesn't
    /// declare (sent as query parameters anyway, since specs miss filters).
    pub warnings: Vec<String>,
}

/// An operation as it sits in the document.
struct OpRef<'a> {
    path: &'a str,
    method: &'static str,
    op: &'a Value,
    item: &'a Value,
}

impl OpRef<'_> {
    fn id(&self) -> Option<&str> {
        self.op.get("operationId").and_then(Value::as_str)
    }

    fn display_id(&self) -> String {
        self.id().map_or_else(
            || format!("{} {}", self.method.to_ascii_uppercase(), self.path),
            str::to_string,
        )
    }
}

impl Spec {
    /// Find an operation by exact operationId; failing that, by a unique
    /// case-insensitive operationId, or by `METHOD /path`.
    pub fn operation(&self, op_id: &str) -> Result<Operation> {
        let ops: Vec<OpRef<'_>> = self.operations().collect();
        let wanted = op_id.trim();
        let by_method_path = wanted
            .split_once(' ')
            .map(|(m, p)| (m.to_ascii_lowercase(), p.trim()));
        let found = ops
            .iter()
            .find(|o| o.id() == Some(wanted))
            .or_else(|| {
                let loose: Vec<_> = ops
                    .iter()
                    .filter(|o| o.id().is_some_and(|id| id.eq_ignore_ascii_case(wanted)))
                    .collect();
                (loose.len() == 1).then(|| loose[0])
            })
            .or_else(|| {
                by_method_path.and_then(|(m, p)| ops.iter().find(|o| o.method == m && o.path == p))
            });
        match found {
            Some(o) => self.to_operation(o),
            None => Err(Error::Spec(not_found(wanted, &ops))),
        }
    }

    /// The operation object for an [`Operation`] found earlier.
    pub(super) fn operation_value(&self, op: &Operation) -> Option<&Value> {
        self.doc
            .get("paths")?
            .get(&op.path)?
            .get(op.method.to_ascii_lowercase())
    }

    fn operations(&self) -> impl Iterator<Item = OpRef<'_>> {
        self.doc
            .get("paths")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter_map(|(path, item)| self.deref(item).map(|item| (path, item)))
            .flat_map(|(path, item)| {
                METHODS.into_iter().filter_map(move |method| {
                    item.get(method).map(|op| OpRef {
                        path,
                        method,
                        op,
                        item,
                    })
                })
            })
    }

    fn to_operation(&self, o: &OpRef<'_>) -> Result<Operation> {
        Ok(Operation {
            id: o.display_id(),
            method: o.method.to_ascii_uppercase(),
            path: o.path.to_string(),
            server: self.server_url(o)?,
            parameters: self.parameters(o)?,
        })
    }

    fn server_url(&self, o: &OpRef<'_>) -> Result<String> {
        let server = [o.op, o.item, &self.doc]
            .into_iter()
            .find_map(|v| v.get("servers")?.as_array()?.first())
            .map(fill_server_variables)
            // OpenAPI's default when no servers are given.
            .unwrap_or_else(|| "/".to_string());
        let absolute = match Url::parse(&server) {
            Ok(url) => Ok(url),
            Err(_) => self
                .origin
                .as_ref()
                .and_then(|origin| origin.join(&server).ok())
                .ok_or_else(|| {
                    Error::Spec(format!(
                        "{}: server URL `{server}` is relative and the spec wasn't loaded from a URL; use --url instead",
                        o.display_id()
                    ))
                }),
        }?;
        Ok(absolute.as_str().trim_end_matches('/').to_string())
    }

    fn parameters(&self, o: &OpRef<'_>) -> Result<Vec<Parameter>> {
        let list = |v: &Value| -> Result<Vec<Parameter>> {
            v.get("parameters")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|p| self.parameter(p, o))
                .collect()
        };
        let own = list(o.op)?;
        let inherited = list(o.item)?;
        let overridden = |p: &Parameter| {
            own.iter()
                .any(|q| q.name == p.name && q.location == p.location)
        };
        Ok(inherited
            .iter()
            .filter(|p| !overridden(p))
            .cloned()
            .chain(own.iter().cloned())
            .collect())
    }

    fn parameter(&self, value: &Value, o: &OpRef<'_>) -> Result<Parameter> {
        let bad = |what: &str| Error::Spec(format!("{}: {what} parameter {value}", o.display_id()));
        let p = self.deref(value).ok_or_else(|| bad("unresolvable"))?;
        let name = p
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| bad("unnamed"))?;
        let location = match p.get("in").and_then(Value::as_str) {
            Some("path") => ParamLocation::Path,
            Some("query") => ParamLocation::Query,
            Some("header") => ParamLocation::Header,
            Some("cookie") => ParamLocation::Cookie,
            _ => return Err(bad("unplaced (no `in`)")),
        };
        Ok(Parameter {
            name: name.to_string(),
            location,
            // Path parameters are always required, whatever the spec says.
            required: location == ParamLocation::Path
                || p.get("required").and_then(Value::as_bool).unwrap_or(false),
            multi_segment: p
                .get("x-multi-segment")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }
}

fn fill_server_variables(server: &Value) -> String {
    let url = server.get("url").and_then(Value::as_str).unwrap_or("/");
    server
        .get("variables")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .fold(url.to_string(), |url, (name, var)| {
            var.get("default")
                .and_then(Value::as_str)
                .map_or(url.clone(), |d| url.replace(&format!("{{{name}}}"), d))
        })
}

fn not_found(wanted: &str, ops: &[OpRef<'_>]) -> String {
    let needle = wanted.to_ascii_lowercase();
    let close: Vec<String> = ops
        .iter()
        .map(OpRef::display_id)
        .filter(|id| {
            let id = id.to_ascii_lowercase();
            id.contains(&needle) || needle.contains(&id)
        })
        .take(5)
        .collect();
    if close.is_empty() {
        format!("no operation `{wanted}` in the spec")
    } else {
        format!(
            "no operation `{wanted}` in the spec; similar: {}",
            close.join(", ")
        )
    }
}

/// Place `params` into the operation's path, query and headers.
///
/// Parameters the operation doesn't declare go to the query string, with a
/// warning. A path parameter that isn't given is an error naming it.
pub fn build_url(op: &Operation, params: &[(String, String)]) -> Result<BuiltRequest> {
    let declared = |name: &str| {
        op.parameters.iter().find(|p| match p.location {
            ParamLocation::Header => p.name.eq_ignore_ascii_case(name),
            _ => p.name == name,
        })
    };
    let value_of = |name: &str| params.iter().find(|(n, _)| n == name).map(|(_, v)| v);
    let path_names: Vec<&str> = template_names(&op.path).collect();

    let path = op
        .path
        .split('{')
        .enumerate()
        .map(|(i, part)| match (i, part.split_once('}')) {
            (0, _) | (_, None) => Ok(part.to_string()),
            (_, Some((name, rest))) => value_of(name)
                .map(|v| {
                    let keep_slash = declared(name).is_some_and(|p| p.multi_segment);
                    format!("{}{rest}", encode_path_value(v, keep_slash))
                })
                .ok_or_else(|| {
                    Error::Spec(format!(
                        "{}: missing required path parameter `{name}` (add --param={name}=…)",
                        op.id
                    ))
                }),
        })
        .collect::<Result<String>>()?;

    let placed = params
        .iter()
        .filter(|(name, _)| !path_names.contains(&name.as_str()))
        .map(|(name, value)| (name, value, declared(name).map(|p| p.location)));
    let pairs = |want: ParamLocation| -> Vec<(String, String)> {
        placed
            .clone()
            .filter(|(_, _, loc)| {
                *loc == Some(want) || (want == ParamLocation::Query && loc.is_none())
            })
            .map(|(n, v, _)| (n.clone(), v.clone()))
            .collect()
    };
    let undeclared = placed
        .clone()
        .filter(|(_, _, loc)| loc.is_none())
        .map(|(name, _, _)| {
            format!(
                "{}: parameter `{name}` isn't in the spec; sending it as a query parameter",
                op.id
            )
        });
    let cookies = placed
        .clone()
        .filter(|(_, _, loc)| *loc == Some(ParamLocation::Cookie))
        .map(|(name, _, _)| {
            format!(
                "{}: cookie parameter `{name}` isn't supported; not sent",
                op.id
            )
        });
    let missing = op
        .parameters
        .iter()
        .filter(|p| p.required && p.location != ParamLocation::Path)
        .filter(|p| !params.iter().any(|(n, _)| declared(n) == Some(p)))
        .map(|p| {
            format!(
                "{}: required {} parameter `{}` isn't set",
                op.id,
                location_name(p.location),
                p.name
            )
        });

    Ok(BuiltRequest {
        url: format!("{}{path}", op.server),
        query: pairs(ParamLocation::Query),
        headers: pairs(ParamLocation::Header),
        warnings: undeclared.chain(cookies).chain(missing).collect(),
    })
}

fn location_name(location: ParamLocation) -> &'static str {
    match location {
        ParamLocation::Path => "path",
        ParamLocation::Query => "query",
        ParamLocation::Header => "header",
        ParamLocation::Cookie => "cookie",
    }
}

fn template_names(template: &str) -> impl Iterator<Item = &str> {
    template
        .split('{')
        .skip(1)
        .filter_map(|part| part.split_once('}').map(|(name, _)| name))
}

/// Percent-encode a path value. `.` and `..` segments are encoded too, so a
/// value can't climb out of the path it was meant for.
fn encode_path_value(value: &str, keep_slash: bool) -> String {
    let encode = |segment: &str| -> String {
        if segment.chars().all(|c| c == '.') && !segment.is_empty() {
            "%2E".repeat(segment.len())
        } else {
            segment
                .bytes()
                .map(|b| match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                        char::from(b).to_string()
                    }
                    _ => format!("%{b:02X}"),
                })
                .collect()
        }
    };
    if keep_slash {
        value.split('/').map(encode).collect::<Vec<_>>().join("/")
    } else {
        encode(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_path_values() {
        assert_eq!(encode_path_value("a b/c", false), "a%20b%2Fc");
        assert_eq!(encode_path_value("feature/x y", true), "feature/x%20y");
        assert_eq!(encode_path_value("..", false), "%2E%2E");
        assert_eq!(encode_path_value("a/../b", true), "a/%2E%2E/b");
        assert_eq!(encode_path_value("v1.2_~é", false), "v1.2_~%C3%A9");
    }

    #[test]
    fn fills_server_variables() {
        let server = serde_json::json!({
            "url": "https://{region}.example.com/{base}",
            "variables": {"region": {"default": "eu"}, "base": {"default": "v2"}}
        });
        assert_eq!(fill_server_variables(&server), "https://eu.example.com/v2");
    }
}
