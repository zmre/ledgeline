//! Dotted-path lookup into JSON: `a.b.c`, `items[0].name`, optional `$.`
//! prefix; `$` or an empty path is the value itself.

use serde_json::Value;

use crate::config::JsonPath;

/// The value at `path`, if every step exists.
pub fn get<'a>(value: &'a Value, path: &JsonPath) -> Option<&'a Value> {
    steps(&path.0).try_fold(value, |v, step| match step {
        Step::Key(k) => v.get(k),
        Step::Index(i) => v.get(i),
    })
}

enum Step<'a> {
    Key(&'a str),
    Index(usize),
}

fn steps(path: &str) -> impl Iterator<Item = Step<'_>> {
    let path = path.strip_prefix('$').unwrap_or(path);
    let path = path.strip_prefix('.').unwrap_or(path);
    path.split('.')
        .filter(|s| !s.is_empty())
        .flat_map(|segment| {
            let (key, rest) = segment.split_once('[').unwrap_or((segment, ""));
            let indices = rest
                .split('[')
                .filter_map(|i| i.trim_end_matches(']').parse().ok())
                .map(Step::Index);
            (!key.is_empty())
                .then_some(Step::Key(key))
                .into_iter()
                .chain(indices)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn p(s: &str) -> JsonPath {
        JsonPath(s.to_string())
    }

    #[test]
    fn walks_keys_and_indices() {
        let v = json!({"items": [{"a": {"b": 1}}, {"a": {"b": 2}}]});
        assert_eq!(get(&v, &p("$.items[1].a.b")), Some(&json!(2)));
        assert_eq!(get(&v, &p("items[0].a")), Some(&json!({"b": 1})));
        assert_eq!(get(&v, &p("$")), Some(&v));
        assert_eq!(get(&v, &p("")), Some(&v));
        assert_eq!(get(&v, &p("items[5]")), None);
        assert_eq!(get(&v, &p("nope.x")), None);
    }
}
