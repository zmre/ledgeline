//! The helpers a template block may use, all filters:
//!
//! | Filter | Example | Gives |
//! | --- | --- | --- |
//! | `format_amount` | `{{ row.total.value \| format_amount }}`, `(commodity="mi")` | the number in the journal's style for the table's commodity (or the one named); nothing for none |
//! | `sum` | `{{ rows \| sum(attribute="total.value") }}` | the sum of a list of numbers, or of an attribute of each item |
//! | `avg` | `{{ row.series \| avg }}` | their mean (0 for none) |
//! | `sort_by` | `{{ rows \| sort_by(attribute="total.value", reverse=true) }}` | the list sorted by an attribute, numbers as numbers, stable |
//! | `group_by` | `{% for g in rows \| group_by(attribute="section") %}{{ g.key }}…{{ g.items }}` | `[{key, items}]` in order of first appearance |
//! | `top` | `{{ rows \| top(n=3, attribute="total.value") }}` | the `n` largest (default 5) |
//! | `percent` | `{{ part \| percent(of=whole, precision=0) }}` | `"12%"`, or `"–"` when `of` is zero |
//! | `sparkline_svg` | `{{ row.series \| sparkline_svg(width=80, height=20) }}` | an inline `<svg>` polyline in `currentColor` |
//!
//! `group_by` replaces Tera's own (a map) with a list, so the order is the
//! table's. `range()` is capped at [`super::MAX_RANGE`] items.

use std::cmp::Ordering;
use std::fmt::Write as _;

use ledgeline_core::Dec;
use tera::{Kwargs, State, TeraResult, Value};

use crate::table::{DataTable, Quantity, Styles};

/// Register the helpers (and the capped `range`) on `tera`.
pub(super) fn register(tera: &mut tera::Tera, table: &DataTable) {
    let styles = table.styles.clone();
    let commodity = table.default_commodity().unwrap_or_default().to_string();
    tera.register_filter(
        "format_amount",
        move |value: &Value, kwargs: Kwargs, _: &State| -> TeraResult<String> {
            let commodity = kwargs
                .get::<&str>("commodity")?
                .map_or_else(|| commodity.clone(), str::to_string);
            format_amount(&styles, value, &commodity)
        },
    );
    tera.register_filter("sum", sum);
    tera.register_filter("avg", avg);
    tera.register_filter("sort_by", sort_by);
    tera.register_filter("group_by", group_by);
    tera.register_filter("top", top);
    tera.register_filter("percent", percent);
    tera.register_filter("sparkline_svg", sparkline_svg);
    tera.register_function("range", range);
}

fn fail(message: impl Into<String>) -> tera::Error {
    tera::Error::message(message.into())
}

/// Refuse to go on past the render's deadline.
fn in_time() -> TeraResult<()> {
    if super::out_of_time() {
        return Err(fail("out of time"));
    }
    Ok(())
}

/// A number from a value: a number, or a numeric string (an exact
/// `quantity`).
fn as_number(value: &Value) -> Option<f64> {
    value
        .as_number()
        .map(|n| n.as_float())
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
        .filter(|n| n.is_finite())
}

/// The item's `attribute` (a dotted path), or the item itself.
fn pick<'v>(item: &'v Value, attribute: Option<&'v str>) -> Option<&'v Value> {
    match attribute {
        Some(path) => item.get_from_path(path),
        None => Some(item),
    }
}

fn numbers(list: &[Value], kwargs: &Kwargs) -> TeraResult<Vec<f64>> {
    let attribute = kwargs.get::<&str>("attribute")?;
    Ok(list
        .iter()
        .filter_map(|item| pick(item, attribute).and_then(as_number))
        .collect())
}

/// A list to work over. Every helper that reads one comes through here, so
/// this is where a runaway loop around it is stopped.
fn list(value: &Value, filter: &str) -> TeraResult<Vec<Value>> {
    in_time()?;
    value
        .as_array()
        .map(<[Value]>::to_vec)
        .ok_or_else(|| fail(format!("`{filter}` needs a list")))
}

fn format_amount(styles: &Styles, value: &Value, commodity: &str) -> TeraResult<String> {
    if value.is_none() || value.is_undefined() {
        return Ok(String::new());
    }
    let number = as_number(value).ok_or_else(|| fail("`format_amount` needs a number"))?;
    let precision = styles
        .get(commodity)
        .map_or(2, |s| s.precision)
        .min(ledgeline_core::display::MAX_QUANTITY_DECIMALS);
    let text = format!("{number:.prec$}", prec = precision as usize);
    let value =
        Dec::parse(&text, '.').map_err(|_| fail("`format_amount`: the number is too large"))?;
    Ok(styles.format_quantity(&Quantity {
        commodity: commodity.to_string(),
        value,
    }))
}

fn sum(value: &Value, kwargs: Kwargs, _: &State) -> TeraResult<f64> {
    Ok(numbers(&list(value, "sum")?, &kwargs)?.iter().sum())
}

fn avg(value: &Value, kwargs: Kwargs, _: &State) -> TeraResult<f64> {
    let numbers = numbers(&list(value, "avg")?, &kwargs)?;
    if numbers.is_empty() {
        return Ok(0.0);
    }
    // A table has at most 5 000 cells, so the count is exact in an f64.
    #[allow(clippy::cast_precision_loss)]
    Ok(numbers.iter().sum::<f64>() / numbers.len() as f64)
}

/// Numbers before text, numbers by value, text by text, missing last.
fn compare(a: Option<&Value>, b: Option<&Value>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => match (as_number(a), as_number(b)) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => a
                .as_str()
                .unwrap_or_default()
                .cmp(b.as_str().unwrap_or_default()),
        },
    }
}

fn sorted(
    value: &Value,
    kwargs: &Kwargs,
    filter: &str,
    descending: bool,
) -> TeraResult<Vec<Value>> {
    let mut items = list(value, filter)?;
    let attribute = kwargs.get::<&str>("attribute")?;
    items.sort_by(|a, b| {
        let order = compare(pick(a, attribute), pick(b, attribute));
        if descending { order.reverse() } else { order }
    });
    Ok(items)
}

fn sort_by(value: &Value, kwargs: Kwargs, _: &State) -> TeraResult<Vec<Value>> {
    let reverse = kwargs.get::<bool>("reverse")?.unwrap_or(false);
    sorted(value, &kwargs, "sort_by", reverse)
}

fn top(value: &Value, kwargs: Kwargs, _: &State) -> TeraResult<Vec<Value>> {
    let n = kwargs.get::<i64>("n")?.unwrap_or(5);
    let n = usize::try_from(n.max(0)).unwrap_or(0);
    let mut items = sorted(value, &kwargs, "top", true)?;
    items.truncate(n);
    Ok(items)
}

fn group_by(value: &Value, kwargs: Kwargs, _: &State) -> TeraResult<Vec<Value>> {
    let items = list(value, "group_by")?;
    let attribute = kwargs.must_get::<&str>("attribute")?;
    let mut groups: Vec<(Value, Vec<Value>)> = Vec::new();
    for item in items {
        let key = item
            .get_from_path(attribute)
            .cloned()
            .unwrap_or_else(Value::none);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, members)) => members.push(item),
            None => groups.push((key, vec![item])),
        }
    }
    Ok(groups
        .into_iter()
        .map(|(key, items)| {
            let mut map = tera::Map::new();
            map.insert("key".into(), key);
            map.insert("items".into(), Value::from(items));
            Value::from(map)
        })
        .collect())
}

fn percent(value: &Value, kwargs: Kwargs, _: &State) -> TeraResult<String> {
    let part = as_number(value).ok_or_else(|| fail("`percent` needs a number"))?;
    let whole = kwargs
        .get::<&Value>("of")?
        .and_then(as_number)
        .ok_or_else(|| fail("`percent` needs `of=` a number"))?;
    let precision =
        usize::try_from(kwargs.get::<i64>("precision")?.unwrap_or(0).clamp(0, 4)).unwrap_or(0);
    if whole == 0.0 {
        return Ok("–".to_string());
    }
    // Half away from zero, as the renderer's percentages (12.5 → 13).
    let scale = 10f64.powi(i32::try_from(precision).unwrap_or(0));
    let shown = (part / whole * 100.0 * scale).round() / scale;
    Ok(format!("{shown:.precision$}%"))
}

/// The most points a sparkline draws.
const SPARK_POINTS: usize = 400;

fn sparkline_svg(value: &Value, kwargs: Kwargs, _: &State) -> TeraResult<Value> {
    let points: Vec<f64> = list(value, "sparkline_svg")?
        .iter()
        .filter_map(as_number)
        .take(SPARK_POINTS)
        .collect();
    let width = kwargs
        .get::<f64>("width")?
        .unwrap_or(80.0)
        .clamp(8.0, 800.0);
    let height = kwargs
        .get::<f64>("height")?
        .unwrap_or(20.0)
        .clamp(4.0, 200.0);
    let (low, high) = points
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
            (lo.min(v), hi.max(v))
        });
    let span = if high > low { high - low } else { 1.0 };
    let pad = 1.0;
    let mut path = String::new();
    // At most SPARK_POINTS, so the index is exact in an f64.
    #[allow(clippy::cast_precision_loss)]
    let step = if points.len() > 1 {
        (width - 2.0 * pad) / (points.len() - 1) as f64
    } else {
        0.0
    };
    for (i, v) in points.iter().enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let x = pad + step * i as f64;
        let y = if high > low {
            pad + (high - v) / span * (height - 2.0 * pad)
        } else {
            height / 2.0
        };
        let _ = write!(path, "{}{x:.1},{y:.1}", if i == 0 { "" } else { " " });
    }
    let svg = format!(
        "<svg class=\"lr-spark\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\" role=\"img\" aria-hidden=\"true\"><polyline points=\"{path}\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.5\" stroke-linejoin=\"round\" stroke-linecap=\"round\"></polyline></svg>"
    );
    Ok(Value::safe_string(&svg))
}

fn range(kwargs: Kwargs, _: &State) -> TeraResult<Vec<i64>> {
    in_time()?;
    let start = kwargs.get::<i64>("start")?.unwrap_or(0);
    let end = kwargs.must_get::<i64>("end")?;
    let step = kwargs.get::<i64>("step_by")?.unwrap_or(1);
    if step == 0 {
        return Err(fail("`range`: `step_by` can't be 0"));
    }
    let mut out = Vec::new();
    let mut at = start;
    while (step > 0 && at < end) || (step < 0 && at > end) {
        if out.len() as i64 >= super::MAX_RANGE {
            return Err(fail(format!(
                "`range` gives at most {} items in a template block",
                super::MAX_RANGE
            )));
        }
        out.push(at);
        at = at
            .checked_add(step)
            .ok_or_else(|| fail("`range` overflowed"))?;
    }
    Ok(out)
}
