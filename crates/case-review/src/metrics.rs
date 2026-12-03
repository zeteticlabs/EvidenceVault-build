//! Code-computed counts for Patterns (docs/OVERNIGHT.md section 4.3). No AI: the same rules for
//! every person, her included.
//!
//! - Burst: a person sent at least `burst_min_messages` within `burst_window_minutes`; counted
//!   once per window (the next burst starts after the window closes), in the month it began.
//! - Late night: messages sent inside the late-night window in the case time zone (the window
//!   wraps midnight when the start hour is after the end hour).
//! - Reply pressure: runs of at least `pressure_min_run` messages in a row from one person in
//!   one chat before anyone else in that chat wrote; group chats count like one-to-one chats.
//! - Kept / candidates: her "Keep this" decisions and the AI's pending candidates, per category.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Datelike, Months, NaiveDate, Timelike, Utc};
use chrono_tz::Tz;
use vault_core::ReviewMessage;

use crate::batch::month_of;
use crate::types::{
    CandidateState, PatternCategoryId, PatternMetrics, PatternMetricsQuery, PersonMonth, PersonRef,
};

/// Most other people shown (besides her).
pub const MAX_OTHER_PEOPLE: usize = 4;

/// One candidate as the counts need it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidateFact {
    pub message_guid: String,
    pub category: PatternCategoryId,
    pub state: CandidateState,
}

/// The person key of a message: "me" for her, else the sender's handle key.
fn person_of(m: &ReviewMessage) -> Option<String> {
    if crate::batch::is_system_notice(m) {
        None
    } else if m.from_me {
        Some("me".into())
    } else {
        m.sender.clone()
    }
}

fn in_late_window(hour: u32, start: u8, end: u8) -> bool {
    let (s, e) = (u32::from(start), u32::from(end));
    match s.cmp(&e) {
        std::cmp::Ordering::Less => hour >= s && hour < e,
        std::cmp::Ordering::Greater => hour >= s || hour < e,
        std::cmp::Ordering::Equal => false,
    }
}

/// Every month from `first` to `last`, inclusive.
fn month_range(first: &str, last: &str) -> Vec<String> {
    let parse = |m: &str| NaiveDate::parse_from_str(&format!("{m}-01"), "%Y-%m-%d").ok();
    let (Some(mut d), Some(end)) = (parse(first), parse(last)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    while d <= end {
        out.push(format!("{:04}-{:02}", d.year(), d.month()));
        match d.checked_add_months(Months::new(1)) {
            Some(n) => d = n,
            None => break,
        }
    }
    out
}

#[derive(Default, Clone)]
struct Acc {
    messages: u64,
    bursts: u64,
    late_night: u64,
    pressure_runs: u64,
    longest_run: u64,
    kept: BTreeMap<PatternCategoryId, u64>,
    candidates: BTreeMap<PatternCategoryId, u64>,
}

impl Acc {
    fn into_row(self, person: &str, month: &str) -> PersonMonth {
        let mut kept = PatternCategoryId::zero_counts();
        kept.extend(self.kept);
        let mut candidates = PatternCategoryId::zero_counts();
        candidates.extend(self.candidates);
        PersonMonth {
            person: person.to_string(),
            month: month.to_string(),
            messages: self.messages,
            bursts: self.bursts,
            late_night: self.late_night,
            pressure_runs: self.pressure_runs,
            longest_run: self.longest_run,
            kept,
            candidates,
        }
    }

    fn add(&mut self, other: &Acc) {
        self.messages += other.messages;
        self.bursts += other.bursts;
        self.late_night += other.late_night;
        self.pressure_runs += other.pressure_runs;
        self.longest_run = self.longest_run.max(other.longest_run);
        for (k, v) in &other.kept {
            *self.kept.entry(*k).or_default() += v;
        }
        for (k, v) in &other.candidates {
            *self.candidates.entry(*k).or_default() += v;
        }
    }
}

/// The counts for `messages` (oldest first, as `Vault::review_messages` returns them).
pub fn metrics(
    messages: &[ReviewMessage],
    names: &HashMap<String, String>,
    candidates: &[CandidateFact],
    tz: Tz,
    query: PatternMetricsQuery,
) -> PatternMetrics {
    // People: her first, then the others by message count.
    let mut per_person: HashMap<String, u64> = HashMap::new();
    for m in messages {
        if let Some(p) = person_of(m) {
            *per_person.entry(p).or_default() += 1;
        }
    }
    let mut others: Vec<(String, u64)> = per_person
        .iter()
        .filter(|(k, _)| k.as_str() != "me")
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    others.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    others.truncate(MAX_OTHER_PEOPLE);
    let mut people = vec![PersonRef {
        key: "me".into(),
        name: "You".into(),
        is_me: true,
    }];
    people.extend(others.iter().map(|(k, _)| PersonRef {
        key: k.clone(),
        name: names.get(k).cloned().unwrap_or_else(|| k.clone()),
        is_me: false,
    }));
    let shown: std::collections::HashSet<&str> = people.iter().map(|p| p.key.as_str()).collect();

    let months = match (messages.first(), messages.last()) {
        (Some(a), Some(b)) => {
            let first = messages
                .iter()
                .map(|m| m.sent_utc)
                .min()
                .unwrap_or(a.sent_utc);
            let last = messages
                .iter()
                .map(|m| m.sent_utc)
                .max()
                .unwrap_or(b.sent_utc);
            month_range(&month_of(first, tz), &month_of(last, tz))
        }
        _ => Vec::new(),
    };

    let mut acc: HashMap<(String, String), Acc> = HashMap::new();
    let mut times: HashMap<String, Vec<DateTime<Utc>>> = HashMap::new();
    let mut by_guid: HashMap<&str, (String, String)> = HashMap::new();
    for m in messages {
        let Some(p) = person_of(m) else { continue };
        let month = month_of(m.sent_utc, tz);
        by_guid
            .entry(m.guid.as_str())
            .or_insert_with(|| (p.clone(), month.clone()));
        if !shown.contains(p.as_str()) {
            continue;
        }
        let a = acc.entry((p.clone(), month)).or_default();
        a.messages += 1;
        let hour = m.sent_utc.with_timezone(&tz).hour();
        if in_late_window(hour, query.late_start_hour, query.late_end_hour) {
            a.late_night += 1;
        }
        times.entry(p).or_default().push(m.sent_utc);
    }

    // Bursts, once per window.
    let window = chrono::Duration::minutes(i64::from(query.burst_window_minutes.max(1)));
    let need = query.burst_min_messages.max(2) as usize;
    for (p, mut ts) in times {
        ts.sort();
        let mut i = 0;
        while i < ts.len() {
            let end = ts[i] + window;
            let j = ts[i..].partition_point(|t| *t <= end) + i;
            if j - i >= need {
                acc.entry((p.clone(), month_of(ts[i], tz)))
                    .or_default()
                    .bursts += 1;
                i = j;
            } else {
                i += 1;
            }
        }
    }

    // Reply pressure: runs per chat.
    let mut chats: HashMap<String, Vec<&ReviewMessage>> = HashMap::new();
    for m in messages {
        chats
            .entry(m.chat_guid.clone().unwrap_or_default())
            .or_default()
            .push(m);
    }
    let min_run = u64::from(query.pressure_min_run.max(2));
    for (_, mut list) in chats {
        list.sort_by_key(|m| m.sent_utc);
        let mut run: Option<(String, u64, String)> = None;
        let close = |run: &mut Option<(String, u64, String)>,
                     acc: &mut HashMap<(String, String), Acc>| {
            if let Some((p, n, month)) = run.take()
                && shown.contains(p.as_str())
            {
                let a = acc.entry((p, month)).or_default();
                a.longest_run = a.longest_run.max(n);
                if n >= min_run {
                    a.pressure_runs += 1;
                }
            }
        };
        for m in list {
            let Some(p) = person_of(m) else { continue };
            match run.as_mut() {
                Some((who, n, _)) if *who == p => *n += 1,
                _ => {
                    close(&mut run, &mut acc);
                    run = Some((p, 1, month_of(m.sent_utc, tz)));
                }
            }
        }
        close(&mut run, &mut acc);
    }

    // Kept and candidate flags.
    for c in candidates {
        let Some((p, month)) = by_guid.get(c.message_guid.as_str()) else {
            continue;
        };
        if !shown.contains(p.as_str()) {
            continue;
        }
        let a = acc.entry((p.clone(), month.clone())).or_default();
        match c.state {
            CandidateState::Kept => *a.kept.entry(c.category).or_default() += 1,
            CandidateState::Pending => *a.candidates.entry(c.category).or_default() += 1,
            CandidateState::NotRelevant => {}
        }
    }

    let mut rows = Vec::new();
    let mut totals = Vec::new();
    for person in &people {
        let mut total = Acc::default();
        for month in &months {
            let a = acc
                .get(&(person.key.clone(), month.clone()))
                .cloned()
                .unwrap_or_default();
            total.add(&a);
            rows.push(a.into_row(&person.key, month));
        }
        totals.push(total.into_row(&person.key, "all"));
    }
    PatternMetrics {
        query,
        timezone: tz.name().to_string(),
        people,
        months,
        rows,
        totals,
    }
}
