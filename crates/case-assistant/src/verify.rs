//! Checks an answer against the items sent before it is shown.
//!
//! - A bullet, timeline line or sentence citing a label that was not sent is removed, and so
//!   is one that names a label outside brackets ("see S99").
//! - Under "What the record shows" and "What the other side may point to", and on every
//!   timeline line, a fact with no label is removed ("None found" lines stay).
//! - A quotation (double quotes of any length, curly or straight single quotes of 2 or more
//!   words) is removed with its bullet or sentence unless it appears word for word, on word
//!   edges, in one of the items that bullet or sentence cites (case, punctuation and quote
//!   style ignored). A quotation with no label on its line is checked against every item. A
//!   unit with an unclosed double quote is removed.
//! - A timeline line's date (and time) must be the date of an item it cites.
//! - "Alex wrote" / "You said" must match the sender of an item it cites.
//! - Bold or `#` lines are headings only when short, with no labels and no quotes; otherwise
//!   the marks are stripped and the line is checked like any other.
//! - Lines that closely match the SAFETY BLOCK are replaced by the exact block, at the top.
//! - The closing "Based on N items shown to me." is set to the real count.
//! - A unit or heading whose own words (quotations taken out) label a person
//!   ([`crate::labels`]: "abuser", "unfit", "deadbeat", ...) is removed, in every section.
//! - A quotation is checked against a voice note's machine transcript like any other text;
//!   one found only in transcript words (not in typed text) is listed in
//!   [`Verified::transcript_quotes`], and cited items that carry a transcript in
//!   [`Verified::transcript_labels`], so the screen can show the transcript notice with them.

use serde::{Deserialize, Serialize};

use crate::labels::labels_a_person;
use crate::prompt::SAFETY_BLOCK;
use crate::retrieval::{Evidence, EvidenceItem, EvidenceKind};

/// Least words in a double-quoted span before it is checked (every one is).
const MIN_QUOTE_WORDS: usize = 1;
/// Least words in a single-quoted span before it is treated as a quotation.
const MIN_SINGLE_QUOTE_WORDS: usize = 2;
/// Most words in a bold or `#` line that is treated as a heading.
const MAX_HEADING_WORDS: usize = 8;
/// Share of a SAFETY BLOCK line's words a line must match to count as that line.
const SAFETY_LINE_MATCH: f64 = 0.8;
/// Longest label range expanded (`[S3-S9]`).
const MAX_RANGE: u32 = 30;

/// A checked answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    /// The answer as it may be shown.
    pub text: String,
    /// Labels cited in `text`, in order of first use.
    pub used_labels: Vec<String>,
    /// Bullets or sentences taken out, word for word as the model wrote them.
    pub removed: Vec<String>,
    /// True when the answer showed the SAFETY BLOCK (now at the top, exactly).
    pub safety: bool,
    /// Labels in `used_labels` whose item includes a voice note's machine transcript.
    #[serde(default)]
    pub transcript_labels: Vec<String>,
    /// Quotations kept in `text` that were found in a voice note's machine transcript rather
    /// than in typed text: words the app heard, which may be misheard. Show the transcript
    /// notice beside them.
    #[serde(default)]
    pub transcript_quotes: Vec<String>,
    /// Labels in `used_labels` that are recorded-conversation turns: shown as "from a machine
    /// transcript of a recording" with the transcript notice.
    #[serde(default)]
    pub recording_labels: Vec<String>,
}

/// Section names, lowercase. The first two need a label on every fact.
const SECTIONS: [&str; 5] = [
    "what the record shows",
    "what the other side may point to",
    "gaps",
    "questions for your lawyer",
    // The heading's wording before December 2026 (answers saved then still read the same).
    "questions for your attorney",
];

/// Verbs that name who wrote something ("Alex wrote", "You said").
const SPEAKER_VERBS: [&str; 12] = [
    "wrote",
    "said",
    "texted",
    "sent",
    "asked",
    "replied",
    "messaged",
    "told",
    "informed",
    "stated",
    "mentioned",
    "confirmed",
];

/// Capitalised words before a speaker verb that are not names.
const NOT_NAMES: [&str; 20] = [
    "he", "she", "they", "it", "this", "that", "who", "which", "the", "also", "then", "and", "but",
    "later", "item", "message", "document", "records", "someone", "nobody",
];

/// Checks `answer` against `evidence`.
pub fn verify(answer: &str, evidence: &Evidence) -> Verified {
    let answer = answer.replace("\r\n", "\n").replace('\r', "\n");
    let mut removed = Vec::new();
    let mut transcript_quotes: Vec<String> = Vec::new();
    let mut safety = false;
    let mut out: Vec<String> = Vec::new();
    let mut based_on_seen = false;
    let count = evidence.items.len();

    // Section bookkeeping: content lines seen and kept since the last heading.
    let mut section_had = 0usize;
    let mut section_kept = 0usize;
    // True under the sections whose facts must carry a label.
    let mut needs_label = false;
    let close_section = |out: &mut Vec<String>, had: usize, kept: usize| {
        if had > 0 && kept == 0 {
            // Before any blank lines that end the section.
            let at = out
                .iter()
                .rposition(|l| !l.trim().is_empty())
                .map_or(0, |i| i + 1);
            out.insert(
                at,
                "- Removed: it could not be checked against your records.".into(),
            );
        }
    };

    for line in answer.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            out.push(String::new());
            continue;
        }
        if is_based_on(trimmed) {
            based_on_seen = true;
            close_section(&mut out, section_had, section_kept);
            (section_had, section_kept) = (0, 0);
            out.push(based_on(count));
            continue;
        }
        let labels_on_line = labels_in(trimmed);
        if labels_on_line.is_empty() && is_safety_line(trimmed) {
            safety = true;
            continue;
        }
        if let Some(name) = heading_text(trimmed) {
            if labels_a_person(&words(&name)) {
                removed.push(trimmed.to_string());
                continue;
            }
            close_section(&mut out, section_had, section_kept);
            (section_had, section_kept) = (0, 0);
            needs_label = section_needs_label(&name);
            out.push(line.trim_end().to_string());
            continue;
        }
        section_had += 1;
        // A bold or `#` line that is not a heading is checked like any other line.
        let line = strip_heading_marks(line);
        let (prefix, body) = split_marker(&line);
        // Bullets and timeline lines are one unit; plain paragraphs go sentence by sentence.
        let units = if !prefix.trim().is_empty() || body.contains(" | ") {
            vec![body.trim().to_string()]
        } else {
            sentences(body)
        };
        let mut kept = Vec::new();
        for unit in units {
            match check_unit(&unit, &labels_on_line, needs_label, evidence) {
                Ok(heard) => {
                    for q in heard {
                        if !transcript_quotes.contains(&q) {
                            transcript_quotes.push(q);
                        }
                    }
                    kept.push(unit);
                }
                Err(()) => removed.push(unit),
            }
        }
        if !kept.is_empty() {
            section_kept += 1;
            out.push(format!("{prefix}{}", kept.join(" ")));
        }
    }
    close_section(&mut out, section_had, section_kept);
    if !based_on_seen {
        out.push(String::new());
        out.push(based_on(count));
    }

    let mut text = collapse_blank_lines(&out);
    if safety {
        text = format!("{SAFETY_BLOCK}\n\n{text}");
    }
    let mut used_labels: Vec<String> = Vec::new();
    for l in labels_in(&text) {
        if evidence.get(&l).is_some() && !used_labels.contains(&l) {
            used_labels.push(l);
        }
    }
    let recording_labels = used_labels
        .iter()
        .filter(|l| {
            evidence
                .get(l)
                .is_some_and(|i| i.kind == EvidenceKind::Recording)
        })
        .cloned()
        .collect();
    let transcript_labels = used_labels
        .iter()
        .filter(|l| evidence.get(l).is_some_and(|i| i.transcript.is_some()))
        .cloned()
        .collect();
    Verified {
        text,
        used_labels,
        removed,
        safety,
        transcript_labels,
        recording_labels,
        transcript_quotes,
    }
}

/// Keeps only the four sections of a starter answer (the overnight review): text before the
/// first section heading or under any other heading is dropped and added to `removed`, so
/// nothing outside "What the record shows", "What the other side may point to", "Gaps" and
/// "Questions for your lawyer" is shown. The SAFETY BLOCK and the "Based on" line stay.
pub fn keep_known_sections(v: Verified) -> Verified {
    let (block, body) = match v.text.strip_prefix(SAFETY_BLOCK) {
        Some(rest) if v.safety => (Some(SAFETY_BLOCK), rest),
        _ => (None, v.text.as_str()),
    };
    let mut removed = v.removed.clone();
    let mut out: Vec<String> = Vec::new();
    let mut known = false;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            out.push(String::new());
            continue;
        }
        if is_based_on(trimmed) {
            out.push(line.to_string());
            continue;
        }
        if let Some(name) = heading_text(trimmed) {
            known = SECTIONS.iter().any(|s| name.contains(s));
            if known {
                out.push(line.to_string());
            } else {
                removed.push(trimmed.to_string());
            }
            continue;
        }
        if known {
            out.push(line.to_string());
        } else {
            removed.push(trimmed.to_string());
        }
    }
    let mut text = collapse_blank_lines(&out);
    if let Some(b) = block {
        text = format!("{b}\n\n{}", text.trim_start());
    }
    let used_labels: Vec<String> = v
        .used_labels
        .iter()
        .filter(|l| labels_in(&text).contains(l))
        .cloned()
        .collect();
    Verified {
        recording_labels: v
            .recording_labels
            .iter()
            .filter(|l| used_labels.contains(l))
            .cloned()
            .collect(),
        transcript_labels: v
            .transcript_labels
            .iter()
            .filter(|l| used_labels.contains(l))
            .cloned()
            .collect(),
        transcript_quotes: v
            .transcript_quotes
            .iter()
            .filter(|q| text.contains(q.as_str()))
            .cloned()
            .collect(),
        text,
        used_labels,
        removed,
        safety: v.safety,
    }
}

fn based_on(count: usize) -> String {
    format!(
        "Based on {count} item{} shown to me.",
        if count == 1 { "" } else { "s" }
    )
}

fn is_based_on(line: &str) -> bool {
    let l = line
        .trim_matches(|c: char| c == '*' || c == '_')
        .to_lowercase();
    l.starts_with("based on") && l.contains("shown to me")
}

/// The text of a heading line, or `None` when the line is not a heading. A bold or `#` line
/// is a heading only when it is short and has no labels and no quote marks; a plain line is
/// one when it is exactly a section name.
fn heading_text(line: &str) -> Option<String> {
    let inner = if line.starts_with("**") && line.ends_with("**") && line.len() > 4 {
        &line[2..line.len() - 2]
    } else if line.starts_with('#') {
        line.trim_start_matches('#')
    } else {
        let name = line
            .trim_end_matches(':')
            .trim_matches(|c: char| c == '*' || c == '_')
            .trim_end_matches(':')
            .trim()
            .to_lowercase();
        return SECTIONS.contains(&name.as_str()).then_some(name);
    };
    let inner = inner.trim();
    let short = inner.split_whitespace().count() <= MAX_HEADING_WORDS;
    let quoted = inner.contains(['"', '“', '”', '„', '«', '»', '‘']);
    if inner.is_empty() || !short || quoted || !labels_in(inner).is_empty() || has_bare_label(inner)
    {
        return None;
    }
    Some(inner.trim_end_matches(':').to_lowercase())
}

fn section_needs_label(name: &str) -> bool {
    name.contains("what the record shows") || name.contains("other side")
}

/// A bold (`**...**`) or `#` line without its marks.
fn strip_heading_marks(line: &str) -> String {
    let t = line.trim();
    if t.starts_with("**") && t.ends_with("**") && t.len() > 4 {
        t[2..t.len() - 2].trim().to_string()
    } else if t.starts_with('#') {
        t.trim_start_matches('#').trim().to_string()
    } else {
        line.to_string()
    }
}

/// True when the line closely matches one line of the SAFETY BLOCK (or is its title).
fn is_safety_line(line: &str) -> bool {
    let words_of = |s: &str| -> Vec<String> {
        words(s)
            .split(' ')
            .filter(|w| !w.is_empty())
            .map(String::from)
            .collect()
    };
    let have = words_of(line);
    if have.is_empty() {
        return false;
    }
    if have.join(" ") == "safety block" {
        return true;
    }
    SAFETY_BLOCK.lines().any(|block_line| {
        let want = words_of(block_line);
        let mut left = want.clone();
        let mut common = 0usize;
        for w in &have {
            if let Some(i) = left.iter().position(|x| x == w) {
                left.swap_remove(i);
                common += 1;
            }
        }
        let longest = have.len().max(want.len());
        #[allow(clippy::cast_precision_loss)]
        let share = common as f64 / longest as f64;
        share >= SAFETY_LINE_MATCH
    })
}

/// Splits a bullet or numbered marker (`- `, `* `, `• `, `1. `) from the line's text.
fn split_marker(line: &str) -> (String, &str) {
    let indent_len = line.len() - line.trim_start().len();
    let rest = &line[indent_len..];
    let marker_len = if rest.starts_with("- ") || rest.starts_with("* ") || rest.starts_with("• ")
    {
        rest.find(' ').map_or(0, |i| i + 1)
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && (rest[digits..].starts_with(". ") || rest[digits..].starts_with(") ")) {
            digits + 2
        } else {
            0
        }
    };
    let split = indent_len + marker_len;
    (line[..split].to_string(), &line[split..])
}

/// Sentences of a paragraph. Never splits inside a quotation, and a label written just after
/// the full stop ("... late. [S4]") stays with its sentence.
fn sentences(body: &str) -> Vec<String> {
    let chars: Vec<char> = body.chars().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_straight = false;
    let mut curly_depth = 0usize;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        cur.push(c);
        match c {
            '"' => in_straight = !in_straight,
            '“' => curly_depth += 1,
            '”' => curly_depth = curly_depth.saturating_sub(1),
            _ => {}
        }
        let in_quote = in_straight || curly_depth > 0;
        if matches!(c, '.' | '!' | '?') && !in_quote {
            let next = chars.get(i + 1);
            if next.is_none_or(|n| n.is_whitespace()) {
                parts.push(std::mem::take(&mut cur));
            }
        }
        i += 1;
    }
    if !cur.trim().is_empty() {
        parts.push(cur);
    }
    // Move leading label groups back onto the sentence before.
    let mut out: Vec<String> = Vec::new();
    for p in parts {
        let mut rest = p.trim().to_string();
        if let Some(prev) = out.last_mut() {
            while let Some(len) = leading_label_group(&rest) {
                prev.push(' ');
                prev.push_str(&rest[..len]);
                rest = rest[len..].trim_start().to_string();
            }
        }
        if !rest.is_empty() {
            out.push(rest);
        }
    }
    out
}

/// Byte length of a label group (`[S4]`, `[S4, S5].`) at the start of `s`.
fn leading_label_group(s: &str) -> Option<usize> {
    let open = s.chars().next()?;
    let close = match open {
        '[' => ']',
        '(' => ')',
        _ => return None,
    };
    let end = s.find(close)?;
    if group_labels(&s[1..end]).is_empty() {
        return None;
    }
    // Take trailing punctuation with it.
    let mut len = end + close.len_utf8();
    for c in s[len..].chars() {
        if matches!(c, '.' | ',' | ';' | ':') {
            len += c.len_utf8();
        } else {
            break;
        }
    }
    Some(len)
}

/// Checks one bullet or sentence: every label known, a label where one is needed, the
/// timeline date and the speaker match a cited item, every quotation found in a cited item.
/// On success, returns the quotations found only in voice-note transcript words.
fn check_unit(
    unit: &str,
    labels_on_line: &[String],
    needs_label: bool,
    evidence: &Evidence,
) -> Result<Vec<String>, ()> {
    let labels = labels_in(unit);
    if labels.iter().any(|l| evidence.get(l).is_none()) || has_bare_label(unit) {
        return Err(());
    }
    if odd_double_quotes(unit) {
        return Err(());
    }
    // The AI's own words never label a person (quotations are her records and stay as written).
    let mut own = unit.to_string();
    for q in quotations(unit) {
        own = own.replacen(&q, " ", 1);
    }
    if labels_a_person(&words(&own)) {
        return Err(());
    }
    let timeline = unit.contains(" | ");
    if (needs_label || timeline) && labels.is_empty() && !says_nothing_found(unit) {
        return Err(());
    }
    let cited_labels: &[String] = if labels.is_empty() {
        labels_on_line
    } else {
        &labels
    };
    let cited: Vec<&EvidenceItem> = cited_labels
        .iter()
        .filter_map(|l| evidence.get(l))
        .collect();
    if timeline && !timeline_date_matches(unit, &cited) {
        return Err(());
    }
    // Recording turns never lend their speaker to the message check, and messages never lend
    // theirs to a recording quote (see `recording_quote_ok`).
    let others: Vec<&EvidenceItem> = cited
        .iter()
        .filter(|i| i.kind != EvidenceKind::Recording)
        .copied()
        .collect();
    if !recording_quote_ok(unit, &cited, evidence) {
        return Err(());
    }
    let recording_quotes = recording_quote_items(unit, &cited, evidence);
    let message_check = if cited.len() == others.len() {
        speaker_matches(unit, &cited)
    } else if recording_quotes.iter().any(Option::is_some) || others.is_empty() {
        true
    } else {
        speaker_matches(unit, &others)
    };
    if !message_check {
        return Err(());
    }
    let quotes = quotations(unit);
    if quotes.is_empty() {
        return Ok(Vec::new());
    }
    let pool: Vec<&EvidenceItem> = if cited.is_empty() {
        evidence.items.iter().collect()
    } else {
        cited
    };
    let typed: Vec<String> = pool.iter().map(|i| padded_words(&i.typed_text())).collect();
    let heard: Vec<String> = pool
        .iter()
        .filter_map(|i| i.transcript.as_deref())
        .map(padded_words)
        .collect();
    let mut from_transcripts = Vec::new();
    for q in quotes {
        let nq = words(&q);
        if nq.is_empty() {
            continue;
        }
        let nq = format!(" {nq} ");
        if typed.iter().any(|t| t.contains(&nq)) {
            continue;
        }
        if heard.iter().any(|t| t.contains(&nq)) {
            from_transcripts.push(q.trim().to_string());
            continue;
        }
        return Err(());
    }
    Ok(from_transcripts)
}

/// "None found in these items." and the like: a statement that nothing was found.
fn says_nothing_found(unit: &str) -> bool {
    let w = words(unit);
    ["not found", "none found", "nothing found", "no items"]
        .iter()
        .any(|p| w.contains(p))
        || w == "none"
        || w.starts_with("removed it could not be checked")
}

/// True when the unit names a label outside brackets ("see S99").
fn has_bare_label(unit: &str) -> bool {
    let mut outside = String::with_capacity(unit.len());
    let mut depth = 0usize;
    for c in unit.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            c if depth == 0 => outside.push(c),
            _ => outside.push(' '),
        }
    }
    outside
        .split(|c: char| !c.is_alphanumeric())
        .any(|t| parse_token(t).is_some())
}

/// True when the unit holds an odd number of double quote marks (one is never closed).
fn odd_double_quotes(unit: &str) -> bool {
    let n = unit
        .chars()
        .filter(|c| matches!(c, '"' | '“' | '”' | '„' | '«' | '»'))
        .count();
    n % 2 == 1
}

/// For a timeline line that starts with `YYYY-MM-DD [HH:MM]`: some cited item has that
/// date (and time, when given). Lines with no leading date pass.
fn timeline_date_matches(unit: &str, cited: &[&EvidenceItem]) -> bool {
    let Some((date, time)) = leading_date_time(unit) else {
        return true;
    };
    cited.iter().any(|item| {
        if item.kind == EvidenceKind::Fact {
            return item.text.contains(&date);
        }
        let when = item.line.split(" | ").nth(1).unwrap_or("");
        let Some((d, t)) = leading_date_time(when) else {
            return false;
        };
        d == date && (time.is_none() || t == time)
    })
}

/// `2025-03-14 18:02 ...` -> ("2025-03-14", Some((18, 2))).
fn leading_date_time(s: &str) -> Option<(String, Option<(u32, u32)>)> {
    let s = s.trim_start();
    let date = s.get(..10)?;
    let b = date.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if !(digits(0..4) && b[4] == b'-' && digits(5..7) && b[7] == b'-' && digits(8..10)) {
        return None;
    }
    let rest = s[10..].trim_start();
    let time = rest
        .split_whitespace()
        .next()
        .and_then(|t| t.split_once(':'))
        .and_then(|(h, m)| {
            let m: String = m.chars().take_while(char::is_ascii_digit).collect();
            Some((h.parse().ok()?, m.parse().ok()?))
        });
    Some((date.to_string(), time))
}

/// "Alex wrote" / "You said": the first speaker named must be the sender of a cited item.
/// Passes when no speaker is named or nothing (other than facts) is cited.
fn speaker_matches(unit: &str, cited: &[&EvidenceItem]) -> bool {
    let senders: Vec<String> = cited
        .iter()
        .filter(|i| i.kind != EvidenceKind::Fact)
        .map(|i| i.who.to_lowercase())
        .collect();
    if senders.is_empty() {
        return true;
    }
    let tokens: Vec<&str> = unit
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| !c.is_alphanumeric()))
        .collect();
    for (i, t) in tokens.iter().enumerate().skip(1) {
        if !SPEAKER_VERBS.contains(&t.to_lowercase().as_str()) {
            continue;
        }
        let name = tokens[i - 1];
        let lower = name.to_lowercase();
        if lower == "you" {
            return senders.iter().any(|s| s == "you");
        }
        let capitalised = name.chars().next().is_some_and(char::is_uppercase);
        if !capitalised || NOT_NAMES.contains(&lower.as_str()) {
            return true;
        }
        return senders
            .iter()
            .any(|s| s.split(|c: char| !c.is_alphanumeric()).any(|w| w == lower));
    }
    true
}

/// Who a sentence says spoke.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Attribution {
    /// No speaker named.
    None,
    /// The voice's own label: "Voice 2", "a voice", "an unconfirmed voice", "someone in the
    /// recording".
    Voice,
    /// "you" or "I".
    Me,
    /// he, she, they.
    Pronoun,
    /// "the other parent", "the father", "her ex", ...
    Role,
    /// A capitalised name (lowercased here).
    Name(String),
}

const PRONOUNS: [&str; 6] = ["he", "she", "they", "him", "her", "them"];
const ROLES: [&str; 14] = [
    "parent",
    "coparent",
    "father",
    "mother",
    "dad",
    "mom",
    "mum",
    "ex",
    "husband",
    "wife",
    "partner",
    "spouse",
    "boyfriend",
    "girlfriend",
];

/// The speaker a sentence names before its first speaker verb (outside quotations).
fn attribution(unit: &str) -> Attribution {
    let mut own = unit.to_string();
    for q in quotations(unit) {
        own = own.replacen(&q, " ", 1);
    }
    let tokens: Vec<&str> = own
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|t| !t.is_empty())
        .collect();
    let Some(verb) = tokens
        .iter()
        .position(|t| SPEAKER_VERBS.contains(&t.to_lowercase().as_str()))
    else {
        return Attribution::None;
    };
    let before: Vec<&str> = tokens[..verb]
        .iter()
        .rev()
        .copied()
        .filter(|t| {
            !matches!(
                t.to_lowercase().as_str(),
                "not" | "confirmed" | "also" | "then"
            )
        })
        .collect();
    let Some(first) = before.first() else {
        return Attribution::None;
    };
    let lower = first.to_lowercase();
    let second = before.get(1).map(|s| s.to_lowercase());
    if lower.chars().all(|c| c.is_ascii_digit()) && second.as_deref() == Some("voice") {
        return Attribution::Voice;
    }
    match lower.as_str() {
        "voice" | "recording" | "someone" => Attribution::Voice,
        "you" | "i" => Attribution::Me,
        l if PRONOUNS.contains(&l) => Attribution::Pronoun,
        l if ROLES.contains(&l) => Attribution::Role,
        _ if first.chars().next().is_some_and(char::is_uppercase)
            && !NOT_NAMES.contains(&lower.as_str()) =>
        {
            Attribution::Name(lower)
        }
        _ => Attribution::None,
    }
}

/// Whether `att` may be said of the speaker of recording item `item`.
fn attribution_ok(att: &Attribution, item: &EvidenceItem) -> bool {
    if item.speaker_confirmed != Some(true) {
        // Only the voice's own label: never a name, "you", a pronoun or a role, and never an
        // unlabelled quote (the model must write "Voice 2 (not confirmed) said").
        return *att == Attribution::Voice;
    }
    let who = item.who.to_lowercase();
    let me = who == "you";
    let someone_else = who.starts_with("someone else");
    match att {
        Attribution::None | Attribution::Voice => true,
        Attribution::Me => me,
        // Pronouns are not checked for gender; a role only fits a person in the case.
        Attribution::Pronoun | Attribution::Role => !me && !someone_else,
        Attribution::Name(n) => !me && who.split(|c: char| !c.is_alphanumeric()).any(|w| w == n),
    }
}

/// For each quotation of `unit`: the recording item it is bound to (the one cited item whose
/// turn holds it word for word; with nothing cited, the recording turn that holds it when no
/// typed text does), or `None` when it is not a recording quote.
fn recording_quote_items<'a>(
    unit: &str,
    cited: &[&'a EvidenceItem],
    evidence: &'a Evidence,
) -> Vec<Option<&'a EvidenceItem>> {
    let holds = |item: &EvidenceItem, nq: &str| -> bool {
        item.turn_text()
            .is_some_and(|t| padded_words(t).contains(nq))
    };
    quotations(unit)
        .into_iter()
        .map(|q| {
            let nq = format!(" {} ", words(&q));
            if nq.trim().is_empty() {
                return None;
            }
            if cited.is_empty() {
                let elsewhere = evidence.items.iter().any(|i| {
                    i.kind != EvidenceKind::Recording
                        && (padded_words(&i.typed_text()).contains(&nq)
                            || i.transcript
                                .as_deref()
                                .is_some_and(|t| padded_words(t).contains(&nq)))
                });
                if elsewhere {
                    return None;
                }
                return evidence.items.iter().find(|i| holds(i, &nq));
            }
            cited.iter().copied().find(|i| holds(i, &nq))
        })
        .collect()
}

/// The recorded-conversation rules (docs/RECORDINGS.md section 5.1): a quote is bound to the
/// one cited recording turn that holds it, and only that turn's speaker counts; a confirmed
/// speaker must be the one named (a pronoun or role only for a person in the case); an
/// unconfirmed voice may only be called by its label, and an unlabelled quote of it fails.
fn recording_quote_ok(unit: &str, cited: &[&EvidenceItem], evidence: &Evidence) -> bool {
    let att = attribution(unit);
    let bound = recording_quote_items(unit, cited, evidence);
    if bound
        .iter()
        .flatten()
        .any(|item| !attribution_ok(&att, item))
    {
        return false;
    }
    let recordings: Vec<&EvidenceItem> = cited
        .iter()
        .filter(|i| i.kind == EvidenceKind::Recording)
        .copied()
        .collect();
    if recordings.is_empty() || !bound.is_empty() || att == Attribution::None {
        return true;
    }
    // No quotation, but a speaker named in a sentence citing recordings: it must fit one of
    // them, or a cited message's sender.
    let others: Vec<&EvidenceItem> = cited
        .iter()
        .filter(|i| i.kind != EvidenceKind::Recording && i.kind != EvidenceKind::Fact)
        .copied()
        .collect();
    recordings.iter().any(|r| attribution_ok(&att, r))
        || (!others.is_empty()
            && matches!(att, Attribution::Name(_) | Attribution::Me)
            && speaker_matches(unit, &others))
}

/// Double-quoted spans (straight or curly) and single-quoted spans of
/// [`MIN_SINGLE_QUOTE_WORDS`] or more words in `s`.
fn quotations(s: &str) -> Vec<String> {
    let s: String = s
        .chars()
        .map(|c| match c {
            '“' | '”' | '„' | '«' | '»' => '"',
            c => c,
        })
        .collect();
    let pieces: Vec<&str> = s.split('"').collect();
    let mut out: Vec<String> = pieces
        .iter()
        .enumerate()
        // Odd pieces are inside quotes, but only when a closing quote follows.
        .filter(|(i, _)| i % 2 == 1 && i + 1 < pieces.len())
        .map(|(_, q)| (*q).to_string())
        .filter(|q| q.split_whitespace().count() >= MIN_QUOTE_WORDS)
        .collect();
    out.extend(single_quotations(&s));
    out
}

/// Spans in ‘curly’ or 'straight' single quotes that open at the start of a word and close
/// at the end of one, so apostrophes inside words (don’t, kids') are not taken for quotes.
fn single_quotations(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let opens = (c == '‘' || c == '\'')
            && (i == 0 || !chars[i - 1].is_alphanumeric())
            && chars.get(i + 1).is_some_and(|n| n.is_alphanumeric());
        if !opens {
            i += 1;
            continue;
        }
        let close = (i + 1..chars.len()).find(|&j| {
            matches!(chars[j], '’' | '\'')
                && !chars[j - 1].is_whitespace()
                && chars.get(j + 1).is_none_or(|n| !n.is_alphanumeric())
        });
        match close {
            Some(j) => {
                let q: String = chars[i + 1..j].iter().collect();
                if q.split_whitespace().count() >= MIN_SINGLE_QUOTE_WORDS {
                    out.push(q);
                }
                i = j + 1;
            }
            None => i += 1,
        }
    }
    out
}

/// Lowercase words only: quote marks and apostrophes dropped, every other mark a space.
fn words(s: &str) -> String {
    let mapped: String = s
        .chars()
        .filter(|c| {
            !matches!(
                c,
                '"' | '“' | '”' | '„' | '«' | '»' | '\'' | '‘' | '’' | '`'
            )
        })
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .flat_map(char::to_lowercase)
        .collect();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// [`words`] with a space at each end, for whole-word matching.
fn padded_words(s: &str) -> String {
    format!(" {} ", words(s))
}

/// Every label cited in `s` (`[S12]`, `[S3, F1]`, `[S3-S5]`, `(S7)`), uppercased, in order.
fn labels_in(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(start) = rest.find(['[', '(']) {
        let open = rest[start..].chars().next().unwrap_or('[');
        let close = if open == '[' { ']' } else { ')' };
        let after = &rest[start + 1..];
        match after.find(close) {
            Some(end) => {
                out.extend(group_labels(&after[..end]));
                rest = &after[end + 1..];
            }
            None => break,
        }
    }
    out
}

/// Labels in the inside of one bracket group; empty when it does not start with a label.
fn group_labels(inner: &str) -> Vec<String> {
    let tokens: Vec<&str> = inner
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|t| !t.is_empty() && !t.eq_ignore_ascii_case("and"))
        .collect();
    let mut out = Vec::new();
    for (n, t) in tokens.iter().enumerate() {
        match parse_token(t) {
            Some(labels) => out.extend(labels),
            None if n == 0 => return Vec::new(),
            None => {}
        }
    }
    out
}

/// `S12` -> [S12]; `S3-S5` or `S3–5` -> [S3, S4, S5]. `None` when not a label.
fn parse_token(t: &str) -> Option<Vec<String>> {
    let t = t.trim_matches(|c: char| c == '.' || c == ':');
    let one = |x: &str| -> Option<(char, u32)> {
        let mut cs = x.chars();
        let p = cs.next()?.to_ascii_uppercase();
        if !matches!(p, 'S' | 'F') {
            return None;
        }
        let num = cs.as_str();
        if num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        Some((p, num.parse().ok()?))
    };
    if let Some((a, b)) = t.split_once(['-', '–']) {
        let (p, from) = one(a)?;
        let to = match one(b) {
            Some((q, to)) if q == p => to,
            Some(_) => return None,
            None => b.parse().ok()?,
        };
        if to < from || to - from > MAX_RANGE {
            // Too wide to be a real citation: keep both ends so they are checked.
            return Some(vec![format!("{p}{from}"), format!("{p}{to}")]);
        }
        return Some((from..=to).map(|n| format!("{p}{n}")).collect());
    }
    one(t).map(|(p, n)| vec![format!("{p}{n}")])
}

fn collapse_blank_lines(lines: &[String]) -> String {
    let mut out: Vec<&str> = Vec::new();
    for l in lines {
        if l.trim().is_empty() && out.last().is_none_or(|p| p.trim().is_empty()) {
            continue;
        }
        out.push(l);
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_parsing() {
        assert_eq!(labels_in("a [S1] b [s2, F3]"), ["S1", "S2", "F3"]);
        assert_eq!(labels_in("x [S3-S5]"), ["S3", "S4", "S5"]);
        assert_eq!(labels_in("x [S3–5]"), ["S3", "S4", "S5"]);
        assert_eq!(
            labels_in("x (S7) [sic] (ok) [S1 and S2]"),
            ["S7", "S1", "S2"]
        );
        assert_eq!(labels_in("x [S1-S900]"), ["S1", "S900"]);
        assert!(labels_in("[Smith] (5pm) [ S ]").is_empty());
    }

    #[test]
    fn sentence_split_keeps_quotes_and_trailing_labels() {
        let s =
            sentences(r#"He wrote "Be there. Don't be late." [S1]. She replied later. [S2] Done."#);
        assert_eq!(
            s,
            [
                r#"He wrote "Be there. Don't be late." [S1]."#,
                "She replied later. [S2]",
                "Done."
            ]
        );
    }

    #[test]
    fn quotes_found() {
        assert_eq!(
            quotations(r#"a "one two three four" b “five six seven eight” "short one""#),
            ["one two three four", "five six seven eight", "short one"]
        );
        assert_eq!(quotations("‘two words’ and don’t 'kids' x"), ["two words"]);
        assert!(quotations(r#"unclosed "one two three four"#).is_empty());
    }
}
