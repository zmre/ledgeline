//! Reading the XML property lists Apple's command-line tools print.

use std::collections::BTreeMap;

use quick_xml::events::Event;
use quick_xml::{Reader, XmlVersion};

/// One value of a property list. Dates and data are read as text: nothing here
/// needs them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Value {
    Dict(BTreeMap<String, Value>),
    Array(Vec<Value>),
    Text(String),
    Bool(bool),
}

impl Value {
    pub(super) fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Dict(entries) => entries.get(key),
            _ => None,
        }
    }

    /// The text of a string or a number.
    pub(super) fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    pub(super) fn bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub(super) fn items(&self) -> &[Value] {
        match self {
            Self::Array(items) => items,
            _ => &[],
        }
    }
}

/// A dictionary or array still being read, and the last key seen in it.
struct Open {
    value: Value,
    key: Option<String>,
}

impl Open {
    fn add(&mut self, value: Value) {
        match &mut self.value {
            Value::Dict(entries) => {
                if let Some(key) = self.key.take() {
                    entries.insert(key, value);
                }
            }
            Value::Array(items) => items.push(value),
            Value::Text(_) | Value::Bool(_) => {}
        }
    }
}

/// The property list in `xml`, or `None` if it isn't one.
pub(super) fn parse(xml: &str) -> Option<Value> {
    let mut reader = Reader::from_str(xml);
    let mut open: Vec<Open> = Vec::new();
    let mut text = String::new();
    loop {
        let done = match reader.read_event().ok()? {
            Event::Start(tag) => {
                text.clear();
                let value = match tag.name().as_ref() {
                    "dict" => Value::Dict(BTreeMap::new()),
                    "array" => Value::Array(Vec::new()),
                    _ => continue,
                };
                open.push(Open { value, key: None });
                continue;
            }
            Event::Text(part) => {
                text.push_str(&part.xml_content(XmlVersion::Explicit1_0));
                continue;
            }
            Event::GeneralRef(reference) => {
                text.push(match reference.resolve_char_ref().ok()? {
                    Some(character) => character,
                    None => named_character(&reference.xml_content(XmlVersion::Explicit1_0))?,
                });
                continue;
            }
            Event::Empty(tag) => match tag.name().as_ref() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                "dict" => Value::Dict(BTreeMap::new()),
                "array" => Value::Array(Vec::new()),
                _ => Value::Text(String::new()),
            },
            Event::End(tag) => match tag.name().as_ref() {
                "plist" => continue,
                "key" => {
                    open.last_mut()?.key = Some(std::mem::take(&mut text));
                    continue;
                }
                "dict" | "array" => open.pop()?.value,
                _ => Value::Text(std::mem::take(&mut text)),
            },
            Event::Eof => return None,
            _ => continue,
        };
        match open.last_mut() {
            Some(parent) => parent.add(done),
            None => return Some(done),
        }
    }
}

/// The five characters XML names.
fn named_character(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nested_values_and_escapes() {
        let read = parse(
            "<?xml version=\"1.0\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"x\">\n\
             <plist version=\"1.0\"><dict>\n\
             <key>yes</key><true/>\n<key>no</key>\n<false/>\n\
             <key>count</key><integer>512</integer>\n\
             <key>empty</key><array/>\n\
             <key>list</key><array><string>Tom &amp; J&#228;nis &lt;1&gt;</string>\
             <dict><key>a</key><string></string></dict></array>\n\
             </dict></plist>",
        )
        .expect("a property list");
        assert_eq!(read.get("yes").and_then(Value::bool), Some(true));
        assert_eq!(read.get("no").and_then(Value::bool), Some(false));
        assert_eq!(read.get("count").and_then(Value::text), Some("512"));
        assert!(read.get("empty").expect("empty").items().is_empty());
        let list = read.get("list").expect("list").items();
        assert_eq!(list[0].text(), Some("Tom & Jänis <1>"));
        assert_eq!(list[1].get("a").and_then(Value::text), Some(""));
        assert!(read.get("missing").is_none());
    }

    #[test]
    fn what_isnt_one_is_refused() {
        for text in [
            "",
            "hdiutil: info failed",
            "<plist><dict>",
            "<plist></plist>",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }
}
