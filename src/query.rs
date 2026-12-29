//! Queries over an open archive. Chats locked in WhatsApp are never returned:
//! every query here filters on `locked = 0`.

use anyhow::{Result, bail};
use chrono::{Local, TimeZone};
use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

/// A person's best name: address book, then their own, then none.
const CONTACT_NAME: &str = "(SELECT coalesce(nullif(full_name, ''), nullif(push_name, ''))
    FROM contacts WHERE contacts.id = m.sender)";

/// The text a search looks in, as ZapFast's own search does.
const SEARCHED: &str = "coalesce(json_extract(m.content, '$.text'), '') || char(10) ||
    coalesce(json_extract(m.content, '$.caption'), '') || char(10) ||
    coalesce(json_extract(m.content, '$.file_name'), '') || char(10) ||
    coalesce(json_extract(m.content, '$.question'), '') || char(10) ||
    coalesce(json_extract(m.content, '$.display_name'), '') || char(10) ||
    coalesce(json_extract(m.content, '$.name'), '')";

/// SQL `holds(text, needle)`: a substring test that ignores case in any
/// script, unlike `LIKE`. `needle` must already be lowercase.
pub fn register(connection: &Connection) -> Result<()> {
    connection.create_scalar_function(
        "holds",
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let text = context.get::<Option<String>>(0)?.unwrap_or_default();
            let needle = context.get::<String>(1)?;
            Ok(text.to_lowercase().contains(&needle))
        },
    )?;
    Ok(())
}

/// The linked number, with its country code, and the name its owner chose.
/// Either is null until ZapFast has learnt it.
pub fn identity(connection: &Connection) -> Result<(Option<String>, Option<String>)> {
    let meta = |key: &str| {
        connection
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| row.get::<_, String>(0))
            .optional()
    };
    // Stored as `number@server`, with `:device` after the number at times.
    let phone = meta("me_pn")?.map(|jid| jid.split(['@', ':']).next().unwrap_or_default().to_owned());
    Ok((phone, meta("me_name")?))
}

pub struct ChatFilter<'a> {
    pub name: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub unread: bool,
    pub archived: bool,
    pub limit: u32,
}

/// The chats, and whether `limit` left any out.
pub fn chats(connection: &Connection, filter: &ChatFilter) -> Result<(Vec<Value>, bool)> {
    let mut statement = connection.prepare(
        "SELECT id, name, kind, last_activity, unread, archived, pinned FROM chats
         WHERE locked = 0
           AND (?1 IS NULL OR holds(name, ?1))
           AND (?2 IS NULL OR kind = ?2)
           AND (NOT ?3 OR unread > 0)
           AND (?4 OR archived = 0)
         ORDER BY last_activity DESC LIMIT ?5",
    )?;
    let rows = statement.query_map(
        params![
            filter.name.map(str::to_lowercase),
            filter.kind,
            filter.unread,
            filter.archived,
            i64::from(filter.limit) + 1
        ],
        |row| {
            let last: i64 = row.get(3)?;
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "name": row.get::<_, String>(1)?,
                "kind": row.get::<_, String>(2)?,
                "last_activity": time(last),
                "unread": row.get::<_, i64>(4)?,
                "archived": row.get::<_, bool>(5)?,
                "pinned": row.get::<_, bool>(6)?,
            }))
        },
    )?;
    let mut found: Vec<Value> = rows.collect::<rusqlite::Result<_>>()?;
    let has_more = found.len() > filter.limit as usize;
    found.truncate(filter.limit as usize);
    Ok((found, has_more))
}

/// Why a chat argument did not name exactly one chat.
#[derive(Debug)]
pub enum ChatError {
    NotFound(String),
    Ambiguous(String, Vec<Value>),
}

impl std::fmt::Display for ChatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(wanted) => write!(f, "No chat matches \"{wanted}\""),
            Self::Ambiguous(wanted, _) => {
                write!(f, "Several chats match \"{wanted}\"; pass one of their ids")
            }
        }
    }
}

impl std::error::Error for ChatError {}

/// The phone number of the person a chat is with, if it is with one person and
/// the number is known.
pub fn phone_of(connection: &Connection, chat: &str) -> Result<Option<String>> {
    let number = |jid: &str| {
        let (user, server) = jid.split_once('@').unwrap_or((jid, "s.whatsapp.net"));
        (server == "s.whatsapp.net" && !user.is_empty() && user.bytes().all(|b| b.is_ascii_digit()))
            .then(|| user.to_owned())
    };
    if chat.ends_with("@s.whatsapp.net") {
        return Ok(number(chat));
    }
    if !chat.ends_with("@lid") {
        return Ok(None);
    }
    let pn: Option<String> = connection
        .query_row("SELECT pn FROM lids WHERE lid = ?1", [chat], |row| row.get(0))
        .optional()?;
    Ok(pn.as_deref().and_then(number))
}

/// The id of the chat named by an id, a phone number or part of a name. An
/// exact name wins over longer names that contain it.
pub fn resolve(connection: &Connection, wanted: &str) -> Result<String> {
    let lower = wanted.trim().to_lowercase();
    if lower.is_empty() {
        bail!(ChatError::NotFound(wanted.to_owned()));
    }
    let digits: String = lower.chars().filter(char::is_ascii_digit).collect();
    let is_number = digits.len() >= 7
        && lower.chars().all(|c| c.is_ascii_digit() || "+ -()".contains(c));
    let mut statement =
        connection.prepare("SELECT id, name FROM chats WHERE locked = 0 ORDER BY last_activity DESC")?;
    let all: Vec<(String, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;

    // A number may be stored under its privacy id instead.
    let mut ids = vec![wanted.trim().to_owned()];
    if is_number {
        ids.push(format!("{digits}@s.whatsapp.net"));
        let mut lids = connection.prepare("SELECT lid FROM lids WHERE pn = ?1 OR pn = ?2")?;
        let found = lids.query_map(params![digits, format!("{digits}@s.whatsapp.net")], |row| {
            row.get::<_, String>(0)
        })?;
        for lid in found {
            ids.push(lid?);
        }
    }
    for id in &ids {
        if all.iter().any(|(chat, _)| chat == id) {
            return Ok(id.clone());
        }
    }

    let exact: Vec<_> = all.iter().filter(|(_, name)| name.to_lowercase() == lower).collect();
    let matches = if exact.is_empty() {
        all.iter().filter(|(_, name)| name.to_lowercase().contains(&lower)).collect()
    } else {
        exact
    };
    match matches.as_slice() {
        [] => bail!(ChatError::NotFound(wanted.to_owned())),
        [(id, _)] => Ok(id.clone()),
        several => bail!(ChatError::Ambiguous(
            wanted.to_owned(),
            several
                .iter()
                .take(20)
                .map(|(id, name)| json!({ "id": id, "name": name }))
                .collect()
        )),
    }
}

#[derive(Default)]
pub struct MessageFilter<'a> {
    pub chat: Option<&'a str>,
    pub words: &'a [String],
    pub since: Option<i64>,
    pub before: Option<i64>,
    pub limit: u32,
}

pub struct Page {
    pub messages: Vec<Value>,
    /// Whether `limit` left matching messages out.
    pub has_more: bool,
    /// Passed back as `--cursor` to carry on from this page.
    pub next_cursor: Option<String>,
}

/// The newest matching messages, returned oldest first so they read in order.
/// `cursor` carries on into older ones.
pub fn messages(
    connection: &Connection,
    filter: &MessageFilter,
    cursor: Option<&str>,
) -> Result<Page> {
    // A time alone would skip messages sent within the same second.
    let (mut time_limit, mut row_limit) = (None::<i64>, None::<i64>);
    if let Some(cursor) = cursor {
        let (timestamp, row) = split_cursor(cursor)?;
        time_limit = Some(timestamp);
        row_limit = Some(row.parse().map_err(|_| BadCursor)?);
    }
    let mut rows = select(
        connection,
        filter,
        "(?5 IS NULL OR (m.timestamp, m.rowid) < (?5, ?6))",
        [time_limit.into(), row_limit.into()],
        "m.timestamp DESC, m.rowid DESC",
    )?;
    let has_more = rows.len() > filter.limit as usize;
    rows.truncate(filter.limit as usize);
    let next_cursor = rows
        .last()
        .filter(|_| has_more)
        .map(|row| format!("{}:{}", row.timestamp, row.row));
    let mut messages: Vec<Value> = rows.into_iter().map(|row| row.message).collect();
    messages.reverse();
    Ok(Page { messages, has_more, next_cursor })
}

/// Messages in the order ZapFast saved them, so that one delivered late (after
/// ZapFast had been closed, say) is still new although it was sent earlier.
/// `cursor` is where the last call stopped. With neither a cursor nor a time
/// this returns no messages, only a cursor for "from now on".
pub fn arrivals(
    connection: &Connection,
    filter: &MessageFilter,
    cursor: Option<&str>,
) -> Result<Page> {
    // One snapshot, so nothing saved meanwhile falls between the two reads.
    let snapshot = connection.unchecked_transaction()?;
    let end: Option<(i64, String)> = snapshot
        .query_row("SELECT rowid, id FROM messages ORDER BY rowid DESC LIMIT 1", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let end = end.map_or_else(|| "0:".to_owned(), |(row, id)| format!("{row}:{id}"));
    if cursor.is_none() && filter.since.is_none() {
        return Ok(Page { messages: Vec::new(), has_more: false, next_cursor: Some(end) });
    }

    let mut after = None::<i64>;
    if let Some(cursor) = cursor {
        let (row, id) = split_cursor(cursor)?;
        let there: Option<String> = snapshot
            .query_row("SELECT id FROM messages WHERE rowid = ?1", [row], |found| found.get(0))
            .optional()?;
        // A deleted newest message frees its row for the next one. Step back
        // then: repeating a few messages beats losing one.
        let unchanged = row == 0 || there.as_deref() == Some(id);
        after = Some(if unchanged { row } else { (row - 50).max(0) });
    }
    let mut rows = select(
        &snapshot,
        filter,
        "(?5 IS NULL OR m.rowid > ?5) AND ?6 IS NULL",
        [after.into(), None::<i64>.into()],
        "m.rowid ASC",
    )?;
    let has_more = rows.len() > filter.limit as usize;
    rows.truncate(filter.limit as usize);
    let next_cursor = match rows.last() {
        Some(row) if has_more => format!("{}:{}", row.row, row.id),
        _ => end,
    };
    Ok(Page {
        messages: rows.into_iter().map(|row| row.message).collect(),
        has_more,
        next_cursor: Some(next_cursor),
    })
}

/// A cursor that is not one this tool gave out.
#[derive(Debug)]
pub struct BadCursor;

impl std::fmt::Display for BadCursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Not a cursor from this command; pass `next_cursor` unchanged")
    }
}

impl std::error::Error for BadCursor {}

/// A cursor is a number, a colon, and the rest.
fn split_cursor(cursor: &str) -> Result<(i64, &str), BadCursor> {
    let (first, rest) = cursor.split_once(':').ok_or(BadCursor)?;
    Ok((first.parse().map_err(|_| BadCursor)?, rest))
}

/// When the newest saved message was sent, to show how fresh the archive is.
pub fn newest(connection: &Connection) -> Result<Value> {
    let newest: Option<i64> = connection.query_row(
        "SELECT max(m.timestamp) FROM messages m JOIN chats c ON c.id = m.chat WHERE c.locked = 0",
        [],
        |row| row.get(0),
    )?;
    Ok(time(newest.unwrap_or(0)))
}

struct Row {
    row: i64,
    id: String,
    timestamp: i64,
    message: Value,
}

/// Up to one more than `limit` rows, to tell whether there are others.
/// `position` is a condition on `?5` and `?6`.
fn select(
    connection: &Connection,
    filter: &MessageFilter,
    position: &str,
    bounds: [rusqlite::types::Value; 2],
    order: &str,
) -> Result<Vec<Row>> {
    let words: Vec<String> = filter.words.iter().map(|word| word.to_lowercase()).collect();
    let mut sql = format!(
        "SELECT m.chat, c.name, m.id, m.sender, coalesce({CONTACT_NAME}, m.sender_name),
                m.from_me, m.timestamp, m.content, m.quoted, m.reactions, m.edited, m.rowid
         FROM messages m JOIN chats c ON c.id = m.chat
         WHERE c.locked = 0 AND json_valid(m.content)
           AND (?1 IS NULL OR m.chat = ?1)
           AND (?2 IS NULL OR m.timestamp >= ?2)
           AND (?3 IS NULL OR m.timestamp < ?3)
           AND {position}"
    );
    // ?4 is the limit and ?5, ?6 the position; the words follow them.
    for index in 0..words.len() {
        sql.push_str(&format!(" AND holds({SEARCHED}, ?{})", index + 7));
    }
    sql.push_str(&format!(" ORDER BY {order} LIMIT ?4"));

    let mut values: Vec<rusqlite::types::Value> = vec![
        filter.chat.map(str::to_owned).into(),
        filter.since.into(),
        filter.before.into(),
        (i64::from(filter.limit) + 1).into(),
    ];
    values.extend(bounds);
    values.extend(words.into_iter().map(rusqlite::types::Value::from));

    let mut statement = connection.prepare(&sql)?;
    let rows = statement.query_map(rusqlite::params_from_iter(values), |row| {
        let mut message = Map::new();
        let id: String = row.get(2)?;
        message.insert("chat".into(), row.get::<_, String>(0)?.into());
        message.insert("chat_name".into(), row.get::<_, String>(1)?.into());
        message.insert("id".into(), id.clone().into());
        message.insert("sender".into(), row.get::<_, String>(3)?.into());
        message.insert("sender_name".into(), row.get::<_, Option<String>>(4)?.into());
        message.insert("from_me".into(), row.get::<_, bool>(5)?.into());
        let timestamp: i64 = row.get(6)?;
        message.insert("timestamp".into(), timestamp.into());
        message.insert("time".into(), time(timestamp));
        content(&row.get::<_, String>(7)?, &mut message);
        if let Some(quoted) = row.get::<_, Option<String>>(8)?.and_then(|q| parse(&q)) {
            message.insert(
                "quoted".into(),
                json!({ "id": quoted["id"], "sender": quoted["sender"], "text": quoted["summary"] }),
            );
        }
        if let Some(Value::Array(reactions)) = parse(&row.get::<_, String>(9)?)
            && !reactions.is_empty()
        {
            message.insert("reactions".into(), reactions.into());
        }
        if row.get::<_, bool>(10)? {
            message.insert("edited".into(), true.into());
        }
        Ok(Row { row: row.get(11)?, id, timestamp, message: Value::Object(message) })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn parse(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

/// Copies the readable parts of a stored message body. Only the listed fields
/// leave the archive, so previews and protocol data stay behind.
fn content(stored: &str, message: &mut Map<String, Value>) {
    let body = parse(stored).unwrap_or_default();
    message.insert("kind".into(), body["kind"].as_str().unwrap_or("unsupported").into());
    for field in [
        "text", "caption", "file_name", "question", "name", "display_name", "address",
        "latitude", "longitude", "seconds", "voice_note",
    ] {
        if !body[field].is_null() {
            message.insert(field.into(), body[field].clone());
        }
    }
    let media = &body["media"];
    if media.is_object() {
        // `path` is set only once ZapFast has downloaded the attachment.
        message.insert(
            "media".into(),
            json!({ "mime": media["mime"], "size": media["size"], "path": media["path"] }),
        );
    }
}

/// Unix seconds as local ISO 8601, or null for a chat with no activity.
fn time(timestamp: i64) -> Value {
    match Local.timestamp_opt(timestamp, 0).single() {
        Some(when) if timestamp > 0 => when.to_rfc3339().into(),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        register(&connection).unwrap();
        connection
            .execute_batch(
                r#"CREATE TABLE chats (id TEXT PRIMARY KEY, name TEXT, kind TEXT,
                       last_activity INTEGER, unread INTEGER, archived INTEGER,
                       pinned INTEGER, locked INTEGER);
                   CREATE TABLE messages (chat TEXT, id TEXT, sender TEXT, sender_name TEXT,
                       from_me INTEGER, timestamp INTEGER, content TEXT, quoted TEXT,
                       reactions TEXT, edited INTEGER);
                   CREATE TABLE contacts (id TEXT, full_name TEXT, push_name TEXT);
                   CREATE TABLE lids (lid TEXT, pn TEXT);
                   INSERT INTO chats VALUES
                       ('15550000001@s.whatsapp.net','Asha','direct',300,2,0,0,0),
                       ('1@g.us','Asha Family','group',200,0,0,0,0),
                       ('99@lid','Ravi','direct',100,0,0,0,0),
                       ('2@g.us','Secret','group',400,5,0,0,1);
                   INSERT INTO lids VALUES ('99@lid','15550000002');
                   INSERT INTO messages VALUES
                       ('15550000001@s.whatsapp.net','a','s',NULL,0,10,
                        '{"kind":"text","text":"Hello ÉCOLE"}',NULL,'[]',0),
                       ('15550000001@s.whatsapp.net','b','s',NULL,1,20,
                        '{"kind":"image","caption":"school","media":{"mime":"image/jpeg","size":5,"url":"x"}}',
                        NULL,'[]',0),
                       ('2@g.us','c','s',NULL,0,30,'{"kind":"text","text":"école"}',NULL,'[]',0);"#,
            )
            .unwrap();
        connection
    }

    #[test]
    fn only_a_person_with_a_known_number_has_one() {
        let connection = archive();
        let phone = |chat| phone_of(&connection, chat).unwrap();
        assert_eq!(phone("15550000001@s.whatsapp.net"), Some("15550000001".into()));
        assert_eq!(phone("99@lid"), Some("15550000002".into()));
        assert_eq!(phone("98@lid"), None);
        assert_eq!(phone("1@g.us"), None);
    }

    #[test]
    fn an_account_is_named_by_its_number() {
        let connection = archive();
        connection
            .execute_batch(
                "CREATE TABLE meta (key TEXT, value TEXT);
                 INSERT INTO meta VALUES ('me_pn', '15550000009:3@s.whatsapp.net');",
            )
            .unwrap();
        assert_eq!(identity(&connection).unwrap(), (Some("15550000009".into()), None));
    }

    fn add(connection: &Connection, id: &str, timestamp: i64) {
        let content = r#"{"kind":"text","text":"x"}"#;
        connection
            .execute(
                "INSERT INTO messages VALUES ('99@lid', ?1, 's', NULL, 0, ?2, ?3, NULL, '[]', 0)",
                params![id, timestamp, content],
            )
            .unwrap();
    }

    fn ids(page: &Page) -> Vec<&str> {
        page.messages.iter().map(|message| message["id"].as_str().unwrap()).collect()
    }

    #[test]
    fn paging_back_keeps_messages_of_the_same_second() {
        let connection = archive();
        add(&connection, "d", 20);
        let filter = MessageFilter { limit: 1, ..Default::default() };
        let mut cursor = None;
        let mut seen = Vec::new();
        loop {
            let page = messages(&connection, &filter, cursor.as_deref()).unwrap();
            seen.extend(ids(&page).into_iter().map(str::to_owned));
            assert_eq!(page.has_more, page.next_cursor.is_some());
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(seen, ["d", "b", "a"]);
        assert!(messages(&connection, &filter, Some("nonsense")).is_err());
    }

    #[test]
    fn new_messages_include_ones_that_arrive_late() {
        let connection = archive();
        let filter = MessageFilter { limit: 1, ..Default::default() };
        let start = arrivals(&connection, &filter, None).unwrap();
        assert!(start.messages.is_empty());
        // Sent long ago, saved only now.
        add(&connection, "late", 1);
        add(&connection, "now", 500);
        let first = arrivals(&connection, &filter, start.next_cursor.as_deref()).unwrap();
        assert_eq!((ids(&first), first.has_more), (vec!["late"], true));
        let second = arrivals(&connection, &filter, first.next_cursor.as_deref()).unwrap();
        assert_eq!((ids(&second), second.has_more), (vec!["now"], false));
        let third = arrivals(&connection, &filter, second.next_cursor.as_deref()).unwrap();
        assert!(third.messages.is_empty());
    }

    #[test]
    fn a_reused_row_is_not_skipped() {
        let connection = archive();
        let filter = MessageFilter { limit: 10, ..Default::default() };
        add(&connection, "gone", 40);
        let cursor = arrivals(&connection, &filter, None).unwrap().next_cursor;
        connection.execute("DELETE FROM messages WHERE id = 'gone'", []).unwrap();
        add(&connection, "replacement", 50);
        let page = arrivals(&connection, &filter, cursor.as_deref()).unwrap();
        assert!(ids(&page).contains(&"replacement"));
    }

    #[test]
    fn locked_chats_never_appear() {
        let connection = archive();
        let all = ChatFilter { name: None, kind: None, unread: false, archived: true, limit: 10 };
        assert_eq!(chats(&connection, &all).unwrap().0.len(), 3);
        assert!(resolve(&connection, "Secret").is_err());
        assert!(resolve(&connection, "2@g.us").is_err());
        let filter = MessageFilter { words: &["école".into()], limit: 10, ..Default::default() };
        let found = messages(&connection, &filter, None).unwrap().messages;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["id"], "a");
    }

    #[test]
    fn a_chat_is_found_by_name_number_or_privacy_id() {
        let connection = archive();
        assert_eq!(resolve(&connection, "asha").unwrap(), "15550000001@s.whatsapp.net");
        assert_eq!(resolve(&connection, "+1 555 000 0002").unwrap(), "99@lid");
        let error = resolve(&connection, "ash").unwrap_err();
        assert!(matches!(error.downcast_ref(), Some(ChatError::Ambiguous(_, m)) if m.len() == 2));
    }

    #[test]
    fn messages_read_in_order_without_protocol_fields() {
        let connection = archive();
        let filter = MessageFilter { limit: 2, ..Default::default() };
        let found = messages(&connection, &filter, None).unwrap().messages;
        assert_eq!(found[0]["id"], "a");
        assert_eq!(found[1]["media"]["mime"], "image/jpeg");
        assert!(found[1]["media"].get("url").is_none());
    }
}
