//! Checks one month batch's model output (docs/OVERNIGHT.md section 4.4). Anything that fails
//! is dropped silently and counted, never shown:
//!
//! - NOTE: every label exists in the batch (at least one); a quotation must appear word for word
//!   in an item the note cites; on recorded-conversation lines, who the note says spoke must
//!   fit the turn (`case_assistant::speakers`: an unconfirmed voice only by its own label); no word that labels a person (`case_assistant::labels`, on the AI's own
//!   words only, never on a quote); at most 3 per batch.
//! - FLAG: one of the nine categories; exactly one label, present in the batch, on a message or
//!   voice-note line; the sender matches that item's sender (first or full name, "You" for her);
//!   the date matches the item's local date; the quote is 2 to 60 words and appears word for
//!   word in that item (same normalisation as `case_assistant::verify`: case, punctuation,
//!   quote marks and whitespace ignored). The quote kept is the exact span of her record. At
//!   most 4 per batch, one per (message, category).
//! - Danger cues: any item's text with a danger word sets `safety`.

use serde::{Deserialize, Serialize};

use crate::batch::{Batch, BatchItem, ItemKind};
use crate::types::{AnswerSource, PatternCategoryId, ReviewNote};

/// Most NOTE lines kept per batch.
pub const MAX_NOTES: usize = 3;
/// Most FLAG lines kept per batch.
pub const MAX_FLAGS: usize = 4;
/// Fewest and most words in a FLAG quote.
pub const QUOTE_WORDS: std::ops::RangeInclusive<usize> = 2..=60;
/// Characters of an item shown as a source excerpt.
const EXCERPT_CHARS: usize = 300;

/// A FLAG that passed every check.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckedFlag {
    pub category: PatternCategoryId,
    pub label: String,
    /// The message GUID.
    pub item_id: String,
    /// The exact words of her record (the span that matched).
    pub quote: String,
    pub from_me: bool,
}

/// The checked output of one batch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchResult {
    pub notes: Vec<ReviewNote>,
    pub flags: Vec<CheckedFlag>,
    /// NOTE lines dropped by a check.
    pub notes_dropped: u32,
    /// FLAG lines dropped by a check.
    pub flags_dropped: u32,
    /// A danger cue was in the batch's items.
    pub safety: bool,
}

impl BatchResult {
    /// Lines the app could not check and left out.
    pub fn left_out(&self) -> u32 {
        self.notes_dropped + self.flags_dropped
    }
}

/// Checks `output` (the model's whole answer) against `batch`.
pub fn check_batch(output: &str, batch: &Batch) -> BatchResult {
    let mut out = BatchResult {
        safety: batch
            .items
            .iter()
            .any(|i| case_assistant::safety::danger_cue(&i.text)),
        ..BatchResult::default()
    };
    for raw in output.lines() {
        let line = strip_marks(raw);
        if let Some(body) = after_tag(&line, "NOTE") {
            if is_nothing_to_note(body) {
                continue;
            }
            match check_note(body, batch) {
                Some(note) if out.notes.len() < MAX_NOTES => {
                    if !out.notes.iter().any(|n| n.text == note.text) {
                        out.notes.push(note);
                    }
                }
                Some(_) => {}
                None => out.notes_dropped += 1,
            }
        } else if let Some(body) = after_tag(&line, "FLAG") {
            match check_flag(body, batch) {
                Some(flag) => {
                    let dup = out
                        .flags
                        .iter()
                        .any(|f| f.item_id == flag.item_id && f.category == flag.category);
                    if !dup && out.flags.len() < MAX_FLAGS {
                        out.flags.push(flag);
                    }
                }
                None => out.flags_dropped += 1,
            }
        }
    }
    out
}

/// A source chip for an item.
pub fn source_for(item: &BatchItem) -> AnswerSource {
    let mut excerpt: String = item.text.chars().take(EXCERPT_CHARS).collect();
    if item.text.chars().count() > EXCERPT_CHARS {
        excerpt.push('…');
    }
    AnswerSource {
        label: item.label.clone(),
        item_id: item.item_id.clone(),
        kind: match item.kind {
            ItemKind::Document => "document".into(),
            // A line of a voice note's machine transcript: the review shows the transcript
            // notice beside it (words the app heard, which may be misheard).
            ItemKind::VoiceNote => "voice note".into(),
            ItemKind::Message => "message".into(),
            // A turn of a recorded conversation's machine transcript (with the transcript notice).
            ItemKind::Recording => "recording".into(),
        },
        when_utc: item.when_utc,
        who: item.who.clone(),
        excerpt,
    }
}

fn check_note(body: &str, batch: &Batch) -> Option<ReviewNote> {
    // A NOTE ends with its labels; one that does not was cut off (the answer ran out of room).
    if !body
        .trim_end()
        .trim_end_matches('.')
        .trim_end()
        .ends_with(']')
    {
        return None;
    }
    let labels = labels_in(body);
    if labels.is_empty() {
        return None;
    }
    let cited: Vec<&BatchItem> = labels
        .iter()
        .map(|l| batch.get(l))
        .collect::<Option<Vec<_>>>()?;
    // Quotations must be word for word in a cited item.
    for q in quotations(body) {
        if words(&q).is_empty() {
            continue;
        }
        if !cited.iter().any(|i| contains_words(&i.text, &q)) {
            return None;
        }
    }
    // Recorded-conversation lines: who the note says spoke must fit the turn (an unconfirmed
    // voice only by its own label, never a name, "you", a pronoun or a role).
    if !note_speakers_ok(body, &cited, batch) {
        return None;
    }
    // The AI's own words may never label a person.
    let own = without_quotations(body);
    let own_words = words(&own);
    if case_assistant::labels_a_person(&own_words) {
        return None;
    }
    let text = body.trim().to_string();
    if words(&strip_labels(&text)).is_empty() {
        return None;
    }
    Some(ReviewNote {
        text,
        sources: cited.into_iter().map(source_for).collect(),
    })
}

fn check_flag(body: &str, batch: &Batch) -> Option<CheckedFlag> {
    let parts: Vec<&str> = body.splitn(5, '|').map(str::trim).collect();
    let [category, label, sender, date, quote] = parts.as_slice() else {
        return None;
    };
    let category = PatternCategoryId::parse(category)?;
    let labels = labels_in(label);
    let [label] = labels.as_slice() else {
        // `S3` without brackets is accepted too.
        return None;
    };
    let item = batch.get(label)?;
    if item.kind == ItemKind::Document || (item.kind == ItemKind::Recording && !may_flag_turn(item))
    {
        return None;
    }
    if !sender_matches(sender, item) {
        return None;
    }
    let date = chrono::NaiveDate::parse_from_str(date.trim(), "%Y-%m-%d").ok()?;
    if item.date != Some(date) {
        return None;
    }
    let quote = strip_quote_marks(quote);
    let n = words(&quote).split(' ').filter(|w| !w.is_empty()).count();
    if !QUOTE_WORDS.contains(&n) {
        return None;
    }
    let text = record_text(item);
    let exact = exact_span(text, &quote)?;
    Some(CheckedFlag {
        category,
        label: item.label.clone(),
        item_id: item.item_id.clone(),
        quote: exact,
        from_me: item.from_me,
    })
}

/// The recorded-conversation speaker rules (`case_assistant::speakers`) on one NOTE.
fn note_speakers_ok(body: &str, cited: &[&BatchItem], batch: &Batch) -> bool {
    use case_assistant::speakers::{SpokenTurn, recording_speakers_ok};
    fn spoken(i: &BatchItem) -> Option<SpokenTurn<'_>> {
        (i.kind == ItemKind::Recording).then(|| SpokenTurn {
            who: &i.who,
            confirmed: turn_confirmed(i),
            text: &i.text,
        })
    }
    let turns: Vec<SpokenTurn> = cited.iter().filter_map(|i| spoken(i)).collect();
    let bind = |q: &str| -> Option<SpokenTurn<'_>> {
        cited
            .iter()
            .find(|i| i.kind == ItemKind::Recording && contains_words(&i.text, q))
            .and_then(|i| spoken(i))
    };
    let senders: Vec<&str> = cited
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::Message | ItemKind::VoiceNote))
        .map(|i| if i.from_me { "You" } else { i.who.as_str() })
        .collect();
    let names: Vec<&str> = batch
        .items
        .iter()
        .filter(|i| match i.kind {
            ItemKind::Recording => turn_confirmed(i),
            ItemKind::Document => false,
            _ => true,
        })
        .map(|i| i.who.as_str())
        .collect();
    recording_speakers_ok(body, &bind, &turns, &senders, &names)
}

/// True when she named the turn's voice (its line shows her choice, not "Voice 2 (not
/// confirmed)" or "Voice (not separated)").
fn turn_confirmed(item: &BatchItem) -> bool {
    !(item.who.starts_with("Voice ") || item.who.is_empty())
}

/// A recording turn may carry a FLAG only when she named its voice as herself or a person in
/// the case (lines of unnamed voices, "Not sure" and "Someone else" are NOTE-only).
fn may_flag_turn(item: &BatchItem) -> bool {
    let who = item.who.as_str();
    !(who.starts_with("Voice ") || who.starts_with("Someone else") || who.is_empty())
}

/// The item's own words (a voice note line without its "(voice note transcript)" ending).
fn record_text(item: &BatchItem) -> &str {
    match item.kind {
        ItemKind::VoiceNote => item
            .text
            .strip_suffix(" (voice note transcript)")
            .unwrap_or(&item.text),
        _ => &item.text,
    }
}

fn sender_matches(sender: &str, item: &BatchItem) -> bool {
    let s = words(sender);
    if s.is_empty() {
        return false;
    }
    if item.from_me {
        return s == "you" || s == "me";
    }
    s == words(&item.short) || s == words(&item.who)
}

/// `NOTE: x` / `**NOTE:** x` / `- NOTE - x` -> `x`.
fn after_tag<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    let head = line.get(..tag.len())?;
    if !head.eq_ignore_ascii_case(tag) {
        return None;
    }
    let rest = line[tag.len()..].trim_start();
    let rest = rest
        .strip_prefix(':')
        .or_else(|| rest.strip_prefix('-'))
        .unwrap_or(rest);
    Some(rest.trim())
}

/// Leading bullets, numbers and bold marks off a line.
fn strip_marks(line: &str) -> String {
    let mut s = line.trim().replace("**", "");
    loop {
        let t = s.trim_start();
        let next = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .or_else(|| t.strip_prefix("• "))
            .map(str::to_string);
        match next {
            Some(n) => s = n,
            None => break,
        }
    }
    let t = s.trim_start();
    // "1. NOTE: ..."
    let digits = t.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && t[digits..].starts_with(". ") {
        return t[digits + 2..].trim().to_string();
    }
    t.trim().to_string()
}

fn is_nothing_to_note(body: &str) -> bool {
    words(&strip_labels(body)) == "nothing to note"
}

/// Labels cited in `s` (`[S12]`, `[S3, S4]`, `[S3][S4]`, a bare `S3` field), uppercased.
pub fn labels_in(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s;
    let mut bracketed = false;
    while let Some(start) = rest.find('[') {
        bracketed = true;
        let after = &rest[start + 1..];
        let Some(end) = after.find(']') else { break };
        let inner = &after[..end];
        let tokens: Vec<&str> = inner
            .split([',', ';', ' '])
            .filter(|t| !t.is_empty())
            .collect();
        if !tokens.is_empty() && tokens.iter().all(|t| is_label(t)) {
            for t in tokens {
                let l = t.to_ascii_uppercase();
                if !out.contains(&l) {
                    out.push(l);
                }
            }
        }
        rest = &after[end + 1..];
    }
    if !bracketed {
        let t = s.trim();
        if is_label(t) {
            out.push(t.to_ascii_uppercase());
        }
    }
    out
}

fn is_label(t: &str) -> bool {
    let t = t.trim();
    (t.starts_with('S') || t.starts_with('s'))
        && t.len() > 1
        && t[1..].chars().all(|c| c.is_ascii_digit())
}

fn strip_labels(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('[') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find(']') {
            Some(end) if !labels_in(&rest[start..start + end + 2]).is_empty() => {
                rest = &after[end + 1..];
            }
            _ => {
                out.push('[');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

const OPEN_QUOTES: [char; 3] = ['"', '“', '„'];
const CLOSE_QUOTES: [char; 2] = ['"', '”'];

/// Double-quoted spans (straight or curly).
fn quotations(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    for c in s.chars() {
        match cur.as_mut() {
            None if OPEN_QUOTES.contains(&c) => cur = Some(String::new()),
            Some(q) if CLOSE_QUOTES.contains(&c) => {
                out.push(std::mem::take(q));
                cur = None;
            }
            Some(q) => q.push(c),
            None => {}
        }
    }
    out
}

fn without_quotations(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut inside = false;
    for c in s.chars() {
        if !inside && OPEN_QUOTES.contains(&c) {
            inside = true;
        } else if inside && CLOSE_QUOTES.contains(&c) {
            inside = false;
        } else if !inside {
            out.push(c);
        }
    }
    out
}

fn strip_quote_marks(q: &str) -> String {
    q.trim()
        .trim_matches(|c: char| {
            matches!(
                c,
                '"' | '“' | '”' | '„' | '«' | '»' | '\'' | '‘' | '’' | '`'
            )
        })
        .trim()
        .to_string()
}

/// Quote characters, dropped without splitting a word (as `case_assistant::verify` does).
fn is_quote_char(c: char) -> bool {
    matches!(
        c,
        '"' | '“' | '”' | '„' | '«' | '»' | '\'' | '‘' | '’' | '`'
    )
}

/// Lowercase words, punctuation as spaces, quote marks dropped (verify's normalisation).
pub fn words(s: &str) -> String {
    let mapped: String = s
        .chars()
        .filter(|c| !is_quote_char(*c))
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .flat_map(char::to_lowercase)
        .collect();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// True when `quote`'s words appear in `text` on word edges.
fn contains_words(text: &str, quote: &str) -> bool {
    let q = words(quote);
    !q.is_empty() && format!(" {} ", words(text)).contains(&format!(" {q} "))
}

/// The exact span of `text` whose words are `quote`'s words, if they appear on word edges.
pub fn exact_span(text: &str, quote: &str) -> Option<String> {
    let want: Vec<String> = words(quote).split(' ').map(str::to_string).collect();
    if want.is_empty() || want[0].is_empty() {
        return None;
    }
    // Words of `text` with their byte ranges (quote marks inside a word do not split it).
    let mut toks: Vec<(String, usize, usize)> = Vec::new();
    let mut cur: Option<(String, usize, usize)> = None;
    for (i, c) in text.char_indices() {
        if is_quote_char(c) {
            continue;
        }
        if c.is_alphanumeric() {
            let end = i + c.len_utf8();
            match cur.as_mut() {
                Some((w, _, e)) => {
                    w.extend(c.to_lowercase());
                    *e = end;
                }
                None => cur = Some((c.to_lowercase().collect(), i, end)),
            }
        } else if let Some(t) = cur.take() {
            toks.push(t);
        }
    }
    if let Some(t) = cur.take() {
        toks.push(t);
    }
    let n = want.len();
    toks.windows(n)
        .find(|w| w.iter().zip(&want).all(|(t, q)| t.0 == *q))
        .map(|w| text[w[0].1..w[n - 1].2].to_string())
}
