//! Counts computed by code for the starter questions marked * (small models miscount).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Display;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use vault_core::{Message, MessageQuery, PageDirection, TIMELINE_MAX_LIMIT, Vault, VaultResult};

use crate::retrieval::{Names, Scope, resolve_tag};

/// Replies slower than this are treated as a new conversation, not a reply.
const REPLY_WINDOW_SECS: i64 = 24 * 60 * 60;
/// Most dates listed in one fact.
const MAX_DATES: usize = 40;

/// Words that suggest a message is about changing the schedule (prefix match per word).
const SCHEDULE_WORDS: [&str; 8] = [
    "swap",
    "switch",
    "trade",
    "reschedul",
    "change",
    "instead",
    "cancel",
    "move",
];

/// The fact sentences for one starter (empty for starters without facts).
pub(crate) fn compute<Tz>(
    vault: &Vault,
    scope: &Scope,
    starter_id: &str,
    names: &Names,
    all_tags: &[String],
    tz: &Tz,
) -> VaultResult<Vec<String>>
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    let mut out = Vec::new();
    match starter_id {
        "missed_exchanges" => {
            out.push(tag_count_fact(
                vault,
                scope,
                "Missed Exchange",
                all_tags,
                tz,
            )?);
        }
        "schedule_changes" => {
            let msgs = scope_messages(vault, scope)?;
            let mut by_person: BTreeMap<String, usize> = BTreeMap::new();
            for m in &msgs {
                if mentions_schedule_change(m.text.as_deref().unwrap_or("")) {
                    *by_person.entry(names.sender(m)).or_default() += 1;
                }
            }
            out.push(format!(
                "Messages that mention swapping, switching, trading, rescheduling, changing, \
                 moving or cancelling something, by sender: {}. (Counted by the app from words \
                 in the messages; not every one is a real schedule change.)",
                counts(&by_person, "message")
            ));
            out.push(tag_count_fact(
                vault,
                scope,
                "Custody / Parenting Time",
                all_tags,
                tz,
            )?);
        }
        "communication" => {
            let msgs = scope_messages(vault, scope)?;
            out.extend(communication_facts(&msgs, names, tz));
        }
        _ => {}
    }
    Ok(out)
}

/// Her messages in scope, by conversation then time. The tag filter is not applied: counts
/// describe the whole conversation.
fn scope_messages(vault: &Vault, scope: &Scope) -> VaultResult<Vec<Message>> {
    let mut msgs = vault.messages(&MessageQuery {
        chat_guids: scope.chat_guids.clone(),
        since: scope.since,
        until: scope.until,
        ..MessageQuery::default()
    })?;
    msgs.sort_by(|a, b| {
        (&a.chat_guid, a.sent_utc, a.source_rowid).cmp(&(&b.chat_guid, b.sent_utc, b.source_rowid))
    });
    Ok(msgs)
}

fn mentions_schedule_change(text: &str) -> bool {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| SCHEDULE_WORDS.iter().any(|s| w.starts_with(s)))
}

/// "Items you tagged "X": N (M messages, D documents). By month: ... Dates: ..."
fn tag_count_fact<Tz>(
    vault: &Vault,
    scope: &Scope,
    preset: &str,
    all_tags: &[String],
    tz: &Tz,
) -> VaultResult<String>
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    let tags = resolve_tag(preset, all_tags);
    let mut when: Vec<Option<DateTime<Utc>>> = Vec::new();
    let (mut messages, mut documents, mut recordings) = (0usize, 0usize, 0usize);
    for tag in &tags {
        let mut q = scope.query();
        q.tag = Some(tag.clone());
        q.direction = PageDirection::Forward;
        q.limit = TIMELINE_MAX_LIMIT;
        loop {
            let page = vault.timeline(&q)?;
            for item in &page.items {
                match item {
                    vault_core::TimelineItem::Message(_) => messages += 1,
                    vault_core::TimelineItem::Document(_) => documents += 1,
                    vault_core::TimelineItem::Recording(_) => recordings += 1,
                }
                when.push(item.at_utc());
            }
            match page.after {
                Some(c) if !page.items.is_empty() => q.cursor = Some(c),
                _ => break,
            }
        }
    }
    let total = messages + documents + recordings;
    if total == 0 {
        return Ok(format!(
            "No items in this search are tagged \"{preset}\". (Counted by the app.)"
        ));
    }
    let mut by_month: BTreeMap<String, usize> = BTreeMap::new();
    let mut dates: Vec<NaiveDate> = Vec::new();
    for t in when.iter().flatten() {
        let local = t.with_timezone(tz);
        *by_month
            .entry(local.format("%Y-%m").to_string())
            .or_default() += 1;
        dates.push(local.date_naive());
    }
    dates.sort();
    dates.dedup();
    let months = by_month
        .iter()
        .map(|(m, n)| format!("{m}: {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut listed: Vec<String> = dates
        .iter()
        .take(MAX_DATES)
        .map(|d| d.format("%Y-%m-%d").to_string())
        .collect();
    if dates.len() > MAX_DATES {
        listed.push(format!("and {} more days", dates.len() - MAX_DATES));
    }
    let undated = when.iter().filter(|w| w.is_none()).count();
    Ok(format!(
        "Items tagged \"{preset}\": {total} ({messages} message{}, {documents} document{}{}). \
         By month: {}. Dates: {}.{} (Counted by the app.)",
        plural(messages),
        plural(documents),
        if recordings > 0 {
            format!(", {recordings} recorded conversation{}", plural(recordings))
        } else {
            String::new()
        },
        if months.is_empty() {
            "none dated"
        } else {
            &months
        },
        if listed.is_empty() {
            "none".to_string()
        } else {
            listed.join(", ")
        },
        if undated > 0 {
            format!(" {undated} have no date.")
        } else {
            String::new()
        }
    ))
}

/// Messages sent, who starts each day's conversation, and median reply time per person.
/// `msgs` must be sorted by conversation, then time.
pub(crate) fn communication_facts<Tz>(msgs: &[Message], names: &Names, tz: &Tz) -> Vec<String>
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    let mut sent: BTreeMap<String, usize> = BTreeMap::new();
    let mut starts: BTreeMap<String, usize> = BTreeMap::new();
    let mut replies: HashMap<String, Vec<i64>> = HashMap::new();
    let mut prev: Option<&Message> = None;
    for m in msgs {
        let who = names.sender(m);
        *sent.entry(who.clone()).or_default() += 1;
        let same_chat = prev.is_some_and(|p| p.chat_guid == m.chat_guid);
        let day = m.sent_utc.with_timezone(tz).date_naive();
        let new_day = match prev {
            Some(p) if same_chat => p.sent_utc.with_timezone(tz).date_naive() != day,
            _ => true,
        };
        if new_day {
            *starts.entry(who.clone()).or_default() += 1;
        }
        if let Some(p) = prev.filter(|_| same_chat)
            && names.sender(p) != who
        {
            let secs = (m.sent_utc - p.sent_utc).num_seconds();
            if (0..=REPLY_WINDOW_SECS).contains(&secs) {
                replies.entry(who).or_default().push(secs);
            }
        }
        prev = Some(m);
    }
    if sent.is_empty() {
        return vec!["No messages in this search. (Counted by the app.)".into()];
    }
    let mut out = vec![
        format!(
            "Messages sent, by person: {}. (Counted by the app.)",
            counts(&sent, "message")
        ),
        format!(
            "Who sent the first message of the day, counted once per conversation per day: {}. \
             (Counted by the app.)",
            counts(&starts, "day")
        ),
    ];
    let mut medians: Vec<(String, String)> = replies
        .into_iter()
        .map(|(who, mut secs)| {
            secs.sort_unstable();
            let mid = secs.len() / 2;
            let median = if secs.len() % 2 == 0 {
                (secs[mid - 1] + secs[mid]) / 2
            } else {
                secs[mid]
            };
            (
                who,
                format!(
                    "{} (from {} repl{})",
                    duration_words(median),
                    secs.len(),
                    if secs.len() == 1 { "y" } else { "ies" }
                ),
            )
        })
        .collect();
    medians.sort();
    out.push(if medians.is_empty() {
        "Median reply time: no replies within 24 hours in this search. (Counted by the app.)".into()
    } else {
        format!(
            "Median time to reply to the other person within the same conversation (replies \
             within 24 hours only): {}. (Counted by the app.)",
            medians
                .iter()
                .map(|(w, d)| format!("{w} {d}"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    });
    out
}

fn counts(map: &BTreeMap<String, usize>, unit: &str) -> String {
    if map.is_empty() {
        return "none".into();
    }
    let mut v: Vec<(&String, &usize)> = map.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    v.iter()
        .map(|(who, n)| format!("{who} {n} {unit}{}", plural(**n)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

pub(crate) fn duration_words(secs: i64) -> String {
    let mins = secs / 60;
    if mins < 1 {
        "under 1 minute".into()
    } else if mins < 60 {
        format!("{mins} min")
    } else {
        let (h, m) = (mins / 60, mins % 60);
        if m == 0 {
            format!("{h} h")
        } else {
            format!("{h} h {m} min")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        assert!(mentions_schedule_change("Can we SWAP weekends?"));
        assert!(mentions_schedule_change("I need to reschedule"));
        assert!(!mentions_schedule_change("See you at 5"));
        assert_eq!(duration_words(30), "under 1 minute");
        assert_eq!(duration_words(14 * 60), "14 min");
        assert_eq!(duration_words(3 * 3600 + 5 * 60), "3 h 5 min");
        assert_eq!(duration_words(7200), "2 h");
    }
}
