//! Only touch the FilesMate entry. Keep other servers, comments, ordering and secrets intact.
use super::{Client, Problem, Result};
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use serde_json::{Value, json};
use serde_json_lenient::value::RawValue;
use std::fmt;
use toml_edit::{DocumentMut, Item, Table, value};

const NAME: &str = "filesmate";
const OWNER: &str = "FILESMATE_MCP_CLIENT";
pub(super) enum Server {
    Absent(String),
    Owned(String),
    Manual,
}

#[cfg(test)]
pub(super) fn plan(client: Client, text: &str, exe: &str) -> Result<Server> {
    plan_with(client, text, exe, "--read-only")
}

// Recognize only an exact, owned server entry. A flag elsewhere in a client's
// document (e.g. a comment or another server) never proves ownership.
pub(super) fn registration(client: Client, text: &str, exe: &str) -> Result<(Server, Option<String>)> {
    let legacy = plan_with(client, text, exe, "--read-only");
    if !matches!(legacy, Err(Problem::Conflict)) { return legacy.map(|s|(s,None)); }
    for rest in text.split(super::access::PREFIX).skip(1).take(8) {
        if let Some(id) = rest.get(..32).filter(|s| super::access::valid(s)) {
            let flag = format!("{}{id}",super::access::PREFIX);
            if let Ok(s @ Server::Owned(_)) = plan_with(client,text,exe,&flag) {
                return Ok((s,Some(id.to_owned())))
            }
        }
    }
    Err(Problem::Conflict)
}

pub(super) fn plan_with(client: Client, text: &str, exe: &str, flag:&str) -> Result<Server> {
    let (bom, text) = text
        .strip_prefix('\u{feff}')
        .map_or(("", text), |s| ("\u{feff}", s));
    let mut server = match client {
        Client::Codex => codex(text, exe, flag)?,
        Client::Kivio => kivio(text, exe, flag)?,
        Client::DeepSeek => deepseek(text, exe, flag)?,
        _ => json_plan(client, text, exe, flag)?,
    };
    if let Server::Absent(s) | Server::Owned(s) = &mut server {
        s.insert_str(0, bom)
    }
    Ok(server)
}

fn codex(text: &str, exe: &str, flag: &str) -> Result<Server> {
    let mut doc = text.parse::<DocumentMut>().map_err(|_| Problem::Invalid)?;
    let item = doc.entry("mcp_servers").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    let servers = item.as_table_mut().ok_or(Problem::Invalid)?;
    let existing = servers.get(NAME);
    let new = existing.is_none();
    if let Some(s) = existing {
        let t = s.as_table_like().ok_or(Problem::Conflict)?;
        let same = t.get("command").and_then(Item::as_str) == Some(exe)
            && t.get("args").and_then(Item::as_array).is_some_and(|a| {
                a.iter()
                    .map(|s| s.as_str())
                    .eq([Some("--mcp"), Some(flag)])
            });
        if !same {
            return Err(Problem::Conflict);
        }
        if t.len() == 2 && flag=="--read-only" {
            return Ok(Server::Manual);
        }
        if t.len() != 3
            || !t
                .get("env")
                .and_then(Item::as_table_like)
                .is_some_and(|e| e.len() == 1 && e.get(OWNER).and_then(Item::as_str) == Some(NAME))
        {
            return Err(Problem::Conflict);
        }
        servers.remove(NAME);
    } else {
        let mut t = Table::new();
        t.insert("command", value(exe));
        t.insert(
            "args",
            value(
                ["--mcp", flag]
                    .into_iter()
                    .collect::<toml_edit::Array>(),
            ),
        );
        let mut env = toml_edit::InlineTable::new();
        env.insert(OWNER, NAME.into());
        t.insert("env", value(env));
        servers.insert(NAME, Item::Table(t));
    }
    let mut output = doc.to_string();
    if text.contains("\r\n") {
        output = output.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    Ok(if new {
        Server::Absent(output)
    } else {
        Server::Owned(output)
    })
}

// Borrow the exact member spans so editing a JSONC client doesn't reserialize its settings.
struct Members<'a>(Vec<(String, &'a str, &'a str)>);
impl<'a> Deserialize<'a> for Members<'a> {
    fn deserialize<D: Deserializer<'a>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Object;
        impl<'a> Visitor<'a> for Object {
            type Value = Members<'a>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'a>>(
                self,
                mut a: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut fields = Vec::new();
                let mut seen = std::collections::HashSet::new();
                while let Some((key, v)) = a.next_entry::<&RawValue, &RawValue>()? {
                    let name: String =
                        serde_json::from_str(key.get()).map_err(serde::de::Error::custom)?;
                    if !seen.insert(name.clone()) {
                        return Err(serde::de::Error::custom("duplicate key"));
                    }
                    fields.push((name, key.get(), v.get()));
                }
                Ok(Members(fields))
            }
        }
        d.deserialize_map(Object)
    }
}

// The lenient parser accepts trailing commas but its borrowed RawValue reader does not.
// Preserve byte offsets by masking just those commas for the span pass on JSONC files.
fn span_input(text: &str) -> Result<std::borrow::Cow<'_, str>> {
    use std::borrow::Cow;
    if serde_json_lenient::from_str::<&RawValue>(text).is_ok() {
        return Ok(Cow::Borrowed(text));
    }
    let mut bytes = text.as_bytes().to_vec();
    let mut last = None;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                last = None;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 }
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < bytes.len() && &bytes[i..i + 2] != b"*/" {
                    i += 1
                }
                i += 1;
            }
            b',' => last = Some(i),
            b'}' | b']' => {
                if let Some(c) = last.take() {
                    bytes[c] = b' '
                }
            }
            c if c.is_ascii_whitespace() => (),
            _ => last = None,
        }
        i += 1;
    }
    String::from_utf8(bytes)
        .map(Cow::Owned)
        .map_err(|_| Problem::Invalid)
}

fn json_plan(client: Client, text: &str, exe: &str, flag: &str) -> Result<Server> {
    let text = if text.trim().is_empty() { "{}" } else { text };
    let bad = |_| Problem::Invalid;
    let source = span_input(text)?;
    let raw: &RawValue = serde_json_lenient::from_str(&source).map_err(bad)?;
    let root: Members = serde_json_lenient::from_str(raw.get()).map_err(bad)?;
    let key = if client == Client::OpenCode {
        "mcp"
    } else {
        "mcpServers"
    };
    let section = root.0.iter().find(|f| f.0 == key).map(|f| f.2);
    let mut definition = match client {
        Client::OpenCode => {
            json!({"type":"local","command":[exe,"--mcp",flag],"enabled":true})
        }
        Client::Claude => json!({"type":"stdio","command":exe,"args":["--mcp",flag]}),
        Client::Copilot => {
            json!({"type":"stdio","command":exe,"args":["--mcp",flag],"tools":["*"]})
        }
        _ => json!({"command":exe,"args":["--mcp",flag]}),
    };
    let manual = definition.clone();
    definition[if client == Client::OpenCode {
        "environment"
    } else {
        "env"
    }] = json!({(OWNER):NAME});
    let (obj, Members(fields)) = match section {
        Some(obj) => (obj, serde_json_lenient::from_str(obj).map_err(bad)?),
        None => (raw.get(), root),
    };
    let at = |s: &str| s.as_ptr() as usize - source.as_ptr() as usize;
    let mut out = text.to_owned();
    let owned = section
        .is_some()
        .then(|| fields.iter().position(|f| f.0 == NAME))
        .flatten();
    if let Some(i) = owned {
        let (_, k, v) = &fields[i];
        let saved: Value = serde_json_lenient::from_str(v).map_err(bad)?;
        if saved == manual && flag=="--read-only" {
            return Ok(Server::Manual);
        }
        if saved != definition {
            return Err(Problem::Conflict);
        }
        let _: Members = serde_json_lenient::from_str(v).map_err(bad)?;
        let start = at(k);
        let end = at(v) + v.len();
        // Keep comments either side of the property. Consume just one separator.
        let next = fields
            .get(i + 1)
            .map_or(at(obj) + obj.len() - 1, |f| at(f.1));
        if let Some(comma) = separator(&text[end..next]) {
            out.remove(end + comma);
            out.replace_range(start..end, "");
        } else {
            out.replace_range(start..end, "");
            if i > 0 {
                let prev = fields[i - 1].2;
                let p = at(prev) + prev.len();
                out.remove(p + separator(&text[p..start]).ok_or(Problem::Invalid)?);
            }
        }
    } else {
        let sep = if fields.is_empty() { "" } else { "," };
        let entry = if section.is_some() {
            format!("\"{NAME}\": {definition}")
        } else {
            format!("\"{key}\": {{\"{NAME}\": {definition}}}")
        };
        let indent = if section.is_some() { "    " } else { "  " };
        let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let tail = if obj == "{}" { nl } else { "" };
        out.insert_str(at(obj) + 1, &format!("{nl}{indent}{entry}{sep}{tail}"));
    }
    // Parse again and compare every unrelated value before the write.
    let mut expected: Value = serde_json_lenient::from_str(text).map_err(bad)?;
    if owned.is_some() {
        expected[key]
            .as_object_mut()
            .ok_or(Problem::Invalid)?
            .remove(NAME);
    } else {
        expected[key][NAME] = definition;
    }
    if serde_json_lenient::from_str::<Value>(&out).map_err(bad)? != expected {
        return Err(Problem::Invalid);
    }
    Ok(if owned.is_some() {
        Server::Owned(out)
    } else {
        Server::Absent(out)
    })
}

fn separator(mut gap: &str) -> Option<usize> {
    let n = gap.len();
    loop {
        gap = gap.trim_start();
        if gap.starts_with(',') {
            return Some(n - gap.len());
        }
        gap = if let Some(rest) = gap.strip_prefix("//") {
            rest.split_once('\n')?.1
        } else {
            gap.strip_prefix("/*")?.split_once("*/")?.1
        };
    }
}

// Kivio's settings document can contain unrelated credentials. Edit only the
// chatTools.servers array and leave both global and assistant permissions alone.
fn kivio(text: &str, exe: &str, flag: &str) -> Result<Server> {
    let text = if text.trim().is_empty() { "{}" } else { text };
    let invalid = |_| Problem::Invalid;
    let mut expected: Value = serde_json::from_str(text).map_err(invalid)?;
    let mut obj = text.trim();
    let mut out = text.to_owned();
    let at = |s: &str| s.as_ptr() as usize - text.as_ptr() as usize;
    let entry = json!({
        "id":NAME, "name":"FilesMate", "enabled":true, "transport":"stdio",
        "command":exe, "args":["--mcp",flag], "env":{(OWNER):NAME},
        "headers":{}, "url":"", "cwd":null, "enabledTools":[]
    });
    let mut owned = false;
    for key in ["settings", "chatTools", "servers"] {
        let Members(fields) = serde_json_lenient::from_str(obj).map_err(|_| Problem::Invalid)?;
        let Some((_, _, child)) = fields.iter().find(|f| f.0 == key) else {
            let array = json!([entry]);
            let value = match key {
                "settings" => json!({"chatTools":{"servers":array}}),
                "chatTools" => json!({"servers":array}),
                _ => array,
            };
            let comma = if fields.is_empty() { "" } else { "," };
            out.insert_str(at(obj) + 1, &format!("\"{key}\":{value}{comma}"));
            break;
        };
        obj = child;
        if key != "servers" {
            continue;
        }
        let servers: Vec<&RawValue> =
            serde_json_lenient::from_str(obj).map_err(|_| Problem::Invalid)?;
        let mut position = None;
        for (i, raw) in servers.iter().enumerate() {
            let _: Members =
                serde_json_lenient::from_str(raw.get()).map_err(|_| Problem::Invalid)?;
            let mut item: Value = serde_json::from_str(raw.get()).map_err(invalid)?;
            if !["id", "name"].iter().any(|k| {
                item[*k]
                    .as_str()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case(NAME))
            }) {
                continue;
            }
            // A user can turn off FilesMate in Kivio. Never re-enable it here.
            if item["enabled"] == false {
                item["enabled"] = json!(true);
            }
            if position.is_some() || item != entry {
                return Err(Problem::Conflict);
            }
            position = Some(i);
        }
        if let Some(i) = position {
            owned = true;
            let start = at(servers[i].get());
            let end = start + servers[i].get().len();
            let range = if let Some(next) = servers.get(i + 1) {
                start..at(next.get())
            } else if i > 0 {
                let prev = servers[i - 1].get();
                at(prev) + prev.len()..end
            } else {
                start..end
            };
            out.replace_range(range, "");
            expected["settings"]["chatTools"]["servers"]
                .as_array_mut()
                .ok_or(Problem::Invalid)?
                .remove(i);
        } else {
            let comma = if servers.is_empty() { "" } else { "," };
            out.insert_str(at(obj) + 1, &format!("{entry}{comma}"));
        }
    }
    if !owned {
        let servers = &mut expected["settings"]["chatTools"]["servers"];
        if servers.is_null() {
            *servers = json!([]);
        }
        servers
            .as_array_mut()
            .ok_or(Problem::Invalid)?
            .insert(0, entry);
    }
    if serde_json::from_str::<Value>(&out).map_err(invalid)? != expected {
        return Err(Problem::Invalid);
    }
    Ok(if owned {
        Server::Owned(out)
    } else {
        Server::Absent(out)
    })
}

// DSH applies an ordered list of Cordis patches. Never re-emit other patches,
// especially tagged values such as !!js, or replace a profile's settings.
fn deepseek(text: &str, exe: &str, flag: &str) -> Result<Server> {
    use yaml_serde::Value as Yaml;
    let row = json!({"insert":[{
        "id":"filesmate-mcp", "name":"@deepseek-ai/dsh-mcp-client",
        "config":{"serverName":NAME, "transport":"stdio","command":exe,
                  "args":["--mcp",flag], "env":{(OWNER):NAME}}
    }]});
    // A JSON flow mapping is a single YAML node, including Windows paths with
    // spaces, quotes or non-ASCII characters. Only this exact row is removable.
    let line = format!("- {row}");
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let parse = |s: &str| -> Result<Vec<Yaml>> {
        if s.lines()
            .all(|l| l.trim().is_empty() || l.trim_start().starts_with('#'))
        {
            return Ok(Vec::new());
        }
        yaml_serde::from_str(s).map_err(|_| Problem::Invalid)
    };
    fn conflicts(v: &Yaml) -> bool {
        match v {
            Yaml::Mapping(map) => map.iter().any(|(k, v)| {
                let name = v.as_str().unwrap_or("").trim();
                matches!(k.as_str(), Some("id" | "serverName"))
                    && (name.eq_ignore_ascii_case(NAME)
                        || name.eq_ignore_ascii_case("filesmate-mcp"))
                    || conflicts(v)
            }),
            Yaml::Sequence(entries) => entries.iter().any(conflicts),
            Yaml::Tagged(t) => conflicts(&t.value),
            _ => false,
        }
    }
    let mut patches = parse(text)?;
    let expected = yaml_serde::to_value(&row).map_err(|_| Problem::Invalid)?;
    if let Some(i) = patches.iter().position(conflicts) {
        if patches.remove(i) != expected || patches.iter().any(conflicts) {
            return Err(Problem::Conflict);
        }
        let start = text
            .split_inclusive('\n')
            .scan(0, |offset, s| {
                let from = *offset;
                *offset += s.len();
                Some((from, s))
            })
            .find(|(_, s)| s.trim_end() == line)
            .ok_or(Problem::Conflict)?;
        let mut out = text.to_owned();
        out.replace_range(
            start.0..start.0 + start.1.len(),
            if patches.is_empty() { "[]\n" } else { "" },
        );
        if parse(&out)? != patches {
            return Err(Problem::Conflict);
        }
        return Ok(Server::Owned(out));
    }
    let mut out = text.to_owned();
    if patches.is_empty() && text.trim() == "[]" {
        out.clear()
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push_str(newline);
    }
    out.push_str(&line);
    out.push_str(newline);
    patches.push(expected);
    if parse(&out)? != patches {
        return Err(Problem::Invalid);
    }
    Ok(Server::Absent(out))
}
