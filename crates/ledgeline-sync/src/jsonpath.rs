//! Dotted-path lookup into JSON: `a.b.c`, `items[0].name`, optional `$.`
//! prefix; `$` or an empty path is the value itself. A negative index
//! counts from the end: `data[-1].id` is the last item's id (Stripe's
//! `starting_after` cursor).

use serde_json::Value;

use crate::config::JsonPath;

/// The value at `path`, if every step exists.
pub fn get<'a>(value: &'a Value, path: &JsonPath) -> Option<&'a Value> {
    steps(&path.0).try_fold(value, |v, step| match step {
        Step::Key(k) => v.get(k),
        Step::Index(i) => v.get(i),
        Step::FromEnd(n) => v.get(from_end(v, n)?),
    })
}

/// The position `n` from the end of an array (`1` is the last).
fn from_end(v: &Value, n: usize) -> Option<usize> {
    v.as_array()?.len().checked_sub(n)
}

/// The value at `path`, mutably.
pub fn get_mut<'a>(value: &'a mut Value, path: &JsonPath) -> Option<&'a mut Value> {
    steps(&path.0).try_fold(value, |v, step| match step {
        Step::Key(k) => v.get_mut(k),
        Step::Index(i) => v.get_mut(i),
        Step::FromEnd(n) => {
            let i = from_end(v, n)?;
            v.get_mut(i)
        }
    })
}

enum Step<'a> {
    Key(&'a str),
    Index(usize),
    /// `[-n]`: n from the end, `1` being the last.
    FromEnd(usize),
}

fn steps(path: &str) -> impl Iterator<Item = Step<'_>> {
    let path = path.strip_prefix('$').unwrap_or(path);
    let path = path.strip_prefix('.').unwrap_or(path);
    path.split('.')
        .filter(|s| !s.is_empty())
        .flat_map(|segment| {
            let (key, rest) = segment.split_once('[').unwrap_or((segment, ""));
            let indices = rest.split('[').filter_map(|i| {
                let i = i.trim_end_matches(']');
                match i.strip_prefix('-') {
                    Some(n) => n.parse().ok().filter(|n| *n > 0).map(Step::FromEnd),
                    None => i.parse().ok().map(Step::Index),
                }
            });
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
        assert_eq!(get(&v, &p("items[-1].a.b")), Some(&json!(2)));
        assert_eq!(get(&v, &p("items[-2].a.b")), Some(&json!(1)));
        assert_eq!(get(&v, &p("items[-3]")), None);
        assert_eq!(get(&json!({"data": []}), &p("data[-1].id")), None);
        assert_eq!(get(&json!({"data": {}}), &p("data[-1]")), None);
    }

    #[test]
    fn writes_in_place() {
        let mut v = json!({"items": [{"a": 1}]});
        *get_mut(&mut v, &p("items[0].a")).unwrap() = json!(2);
        assert_eq!(v, json!({"items": [{"a": 2}]}));
        assert!(get_mut(&mut v, &p("items[3]")).is_none());
        *get_mut(&mut v, &p("items[-1].a")).unwrap() = json!(3);
        assert_eq!(v, json!({"items": [{"a": 3}]}));
    }
}
