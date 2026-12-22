//! Guacamole's `user-mapping.xml` (its default authentication): each `<authorize>` is a user
//! with a password and the connections it may use, given inside it. A user with one unnamed
//! connection gives its `<protocol>` and `<param>`s straight in `<authorize>`; Guacamole names
//! that connection `DEFAULT`.
//!
//! The same connection given to several users (the same name, protocol and parameters) is one
//! connection here, which each of them may use; the same name with other parameters is another.

use std::collections::BTreeMap;

use quick_xml::events::{BytesStart, Event};

use super::{Connection, Export, Source, User};

/// One `<authorize>`'s connection as it is read.
#[derive(Default)]
struct Pending {
    name: String,
    protocol: String,
    params: BTreeMap<String, String>,
}

fn attr(e: &BytesStart, name: &[u8]) -> Result<Option<String>, String> {
    for a in e.attributes() {
        let a = a.map_err(|e| format!("user-mapping.xml: {e}"))?;
        if a.key.as_ref() == name {
            let v = a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map_err(|e| format!("user-mapping.xml: {e}"))?;
            return Ok(Some(v.into_owned()));
        }
    }
    Ok(None)
}

pub fn read(bytes: &[u8]) -> Result<Export, String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "user-mapping.xml isn't UTF-8".to_owned())?
        .trim_start_matches('\u{feff}');
    let mut reader = quick_xml::Reader::from_str(text);
    let mut stack: Vec<String> = Vec::new();
    let mut root_seen = false;
    let mut users: Vec<(String, Vec<Pending>)> = Vec::new();
    // The element whose text is being read: protocol, or param with its name.
    let mut text_of: Option<(String, Option<String>)> = None;
    let mut buffer = String::new();
    let mut user: Option<(String, Vec<Pending>, Pending)> = None;
    let mut connection: Option<Pending> = None;
    loop {
        let event = reader
            .read_event()
            .map_err(|e| format!("user-mapping.xml: {e}"))?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let empty = matches!(event, Event::Empty(_));
                let tag = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                match (stack.last().map(String::as_str), tag.as_str()) {
                    (None, "user-mapping") => root_seen = true,
                    (None, other) => {
                        return Err(format!(
                            "not a user-mapping.xml: its root is <{other}>, not <user-mapping>"
                        ));
                    }
                    (Some("user-mapping"), "authorize") => {
                        let name = attr(e, b"username")?
                            .ok_or("user-mapping.xml: an <authorize> without its username")?;
                        user = Some((name, Vec::new(), Pending::default()));
                    }
                    (Some("authorize"), "connection") => {
                        let name = attr(e, b"name")?
                            .ok_or("user-mapping.xml: a <connection> without its name")?;
                        connection = Some(Pending {
                            name,
                            ..Pending::default()
                        });
                    }
                    (Some("authorize" | "connection"), "protocol") => {
                        text_of = Some(("protocol".to_owned(), None));
                        buffer.clear();
                    }
                    (Some("authorize" | "connection"), "param") => {
                        let name = attr(e, b"name")?
                            .ok_or("user-mapping.xml: a <param> without its name")?;
                        text_of = Some(("param".to_owned(), Some(name)));
                        buffer.clear();
                    }
                    _ => {}
                }
                if empty {
                    // An empty element ends at once: as its End would.
                    end(
                        &tag,
                        &mut text_of,
                        &mut buffer,
                        &mut connection,
                        &mut user,
                        &mut users,
                    );
                } else {
                    stack.push(tag);
                }
            }
            Event::Text(t) => {
                if text_of.is_some() {
                    buffer.push_str(
                        &t.xml10_content()
                            .map_err(|e| format!("user-mapping.xml: {e}"))?,
                    );
                }
            }
            Event::CData(t) => {
                if text_of.is_some() {
                    buffer.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Event::GeneralRef(r) => {
                if text_of.is_some() {
                    if let Some(c) = r
                        .resolve_char_ref()
                        .map_err(|e| format!("user-mapping.xml: {e}"))?
                    {
                        buffer.push(c);
                    } else {
                        let name = r.decode().map_err(|e| format!("user-mapping.xml: {e}"))?;
                        let resolved = quick_xml::escape::resolve_predefined_entity(&name)
                            .ok_or_else(|| {
                                format!("user-mapping.xml: an entity &{name}; it doesn't define")
                            })?;
                        buffer.push_str(resolved);
                    }
                }
            }
            Event::End(e) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                stack.pop();
                end(
                    &tag,
                    &mut text_of,
                    &mut buffer,
                    &mut connection,
                    &mut user,
                    &mut users,
                );
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !root_seen {
        return Err("not a user-mapping.xml: it has no <user-mapping>".to_owned());
    }
    // A file cut short after a whole element is well-formed so far: read in part, it would
    // import part of the users.
    if let Some(open) = stack.last() {
        return Err(format!(
            "user-mapping.xml ends inside <{open}>: its <user-mapping> never closes, so the file \
             is cut short; copy it whole and import again"
        ));
    }
    Ok(export(users))
}

/// An element's end: what it held goes to its parent.
fn end(
    tag: &str,
    text_of: &mut Option<(String, Option<String>)>,
    buffer: &mut String,
    connection: &mut Option<Pending>,
    user: &mut Option<(String, Vec<Pending>, Pending)>,
    users: &mut Vec<(String, Vec<Pending>)>,
) {
    match tag {
        "protocol" | "param" => {
            let Some((_, param)) = text_of.take() else {
                return;
            };
            let value = std::mem::take(buffer);
            let target = match (connection.as_mut(), user.as_mut()) {
                (Some(c), _) => c,
                (None, Some((_, _, own))) => own,
                (None, None) => return,
            };
            match param {
                None => target.protocol = value.trim().to_owned(),
                Some(name) => {
                    target.params.insert(name, value);
                }
            }
        }
        "connection" => {
            if let (Some(c), Some((_, list, _))) = (connection.take(), user.as_mut()) {
                list.push(c);
            }
        }
        "authorize" => {
            if let Some((name, mut list, own)) = user.take() {
                if !own.protocol.is_empty() {
                    list.insert(
                        0,
                        Pending {
                            name: "DEFAULT".to_owned(),
                            ..own
                        },
                    );
                }
                users.push((name, list));
            }
        }
        _ => {}
    }
}

fn export(users: Vec<(String, Vec<Pending>)>) -> Export {
    let mut connections: Vec<Connection> = Vec::new();
    let mut out_users: BTreeMap<String, User> = BTreeMap::new();
    for (name, list) in users {
        let user = out_users.entry(name.clone()).or_insert_with(|| User {
            name: name.clone(),
            ..User::default()
        });
        for p in list {
            let same = connections
                .iter()
                .find(|c| c.name == p.name && c.protocol == p.protocol && c.params == p.params);
            let key = match same {
                Some(c) => c.key.clone(),
                None => {
                    let key = (connections.len() + 1).to_string();
                    connections.push(Connection {
                        key: key.clone(),
                        name: p.name,
                        protocol: p.protocol,
                        params: p.params,
                        ..Connection::default()
                    });
                    key
                }
            };
            user.connections.insert(key);
        }
    }
    let users: Vec<User> = out_users.into_values().collect();
    let summary = format!(
        "{} connection{}, {} user{}",
        connections.len(),
        if connections.len() == 1 { "" } else { "s" },
        users.len(),
        if users.len() == 1 { "" } else { "s" },
    );
    Export {
        source: Source::UserMapping,
        summary,
        connections,
        users,
        groups: Vec::new(),
        connection_groups: Vec::new(),
        notes: Vec::new(),
    }
}
