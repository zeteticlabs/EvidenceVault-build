//! Who a sentence says spoke, for lines quoting or citing a recorded conversation
//! (docs/RECORDINGS.md sections 5.1 and 5.2). Shared by the Ask check ([`crate::verify`]) and
//! the overnight NOTE check (`case-review`).
//!
//! The rules never rely on a short list of verbs. A sentence's own words (quotations taken
//! out) are cut into clauses at commas, semicolons, full stops, "and", "but", "while" and
//! dashes. Every name, "you"/"I", subject pronoun (he, she, they), role word ("the other
//! parent") or voice label ("Voice 2") in a clause is a claim about who spoke; the first one
//! in a clause is that clause's speaker.
//!
//! - A quotation bound to a recording turn takes the speaker of the clause just before it,
//!   else the clause just after it, else the nearest clause with a speaker (before, then
//!   after), never crossing another quotation. So `Alex said "X" and you replied "Y"` checks
//!   X against Alex and Y against you, and `"X," said Alex` checks X against Alex.
//! - That speaker must fit the turn: an unconfirmed voice only by its own label (never a name,
//!   "you", a pronoun or a role, and never unlabelled); a confirmed one only as who she named.
//! - Every other clause's speaker (paraphrase: `Alex threatened to keep the children [S3]`)
//!   must be a voice label, or fit the cited turns when all are confirmed, or be the sender of
//!   a cited message.
//!
//! A wrong drop costs a sentence; a wrong keep puts words in someone's mouth, so every doubt
//! falls on the side of dropping.

/// A recording turn as the speaker rules see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpokenTurn<'a> {
    /// "You", a person's name, "Someone else: ...", or the voice's label when not confirmed.
    pub who: &'a str,
    /// True when she named the voice.
    pub confirmed: bool,
    /// The turn's words.
    pub text: &'a str,
}

/// Who a clause says spoke.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Claim {
    /// The voice's own label: "Voice 2", "a voice", "someone", "the recording said".
    Voice,
    /// "you" or "I".
    Me,
    /// he, she, they.
    Pronoun,
    /// "the other parent", "the father", "her ex", ...
    Role,
    /// A name (lowercased).
    Name(String),
}

const SUBJECT_PRONOUNS: &[&str] = &["he", "she", "they"];
const ROLES: &[&str] = &[
    "parent",
    "coparent",
    "co-parent",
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

/// Verbs of speaking: a capitalised word right before or after one is a name, and "the
/// recording" before one is the voice.
const SPEECH_VERBS: &[&str] = &[
    "wrote",
    "said",
    "says",
    "texted",
    "sent",
    "asked",
    "asks",
    "replied",
    "replies",
    "messaged",
    "told",
    "tells",
    "informed",
    "stated",
    "states",
    "mentioned",
    "confirmed",
    "yelled",
    "yells",
    "shouted",
    "shouts",
    "screamed",
    "screams",
    "responded",
    "responds",
    "insisted",
    "insists",
    "threatened",
    "threatens",
    "admitted",
    "admits",
    "promised",
    "promises",
    "refused",
    "refuses",
    "agreed",
    "agrees",
    "denied",
    "denies",
    "claimed",
    "claims",
    "explained",
    "explains",
    "warned",
    "warns",
    "demanded",
    "demands",
    "answered",
    "answers",
    "repeated",
    "cried",
    "swore",
    "accused",
    "blamed",
    "complained",
    "argued",
    "suggested",
    "offered",
    "whispered",
    "added",
    "adds",
    "called",
    "laughed",
    "interrupted",
    "snapped",
    "begged",
    "pleaded",
    "announced",
    "noted",
    "commented",
];

/// Words that follow a subject but are not speech: a capitalised word before one is a name.
const AFTER_SUBJECT: &[&str] = &[
    "would", "will", "wont", "won't", "can", "cannot", "can't", "could", "couldn't", "did",
    "didn't", "does", "doesn't", "never", "also", "then", "again", "kept", "keeps", "is", "was",
    "has", "had", "wanted", "wants", "went", "came", "began", "started", "hung", "raised",
    "should", "may", "might",
];

/// Capitalised words that are not names (sentence openers, days, months, app words).
const NOT_NAMES: &[&str] = &[
    "he",
    "she",
    "they",
    "it",
    "this",
    "that",
    "these",
    "those",
    "who",
    "which",
    "what",
    "where",
    "when",
    "why",
    "how",
    "whether",
    "the",
    "a",
    "an",
    "also",
    "then",
    "and",
    "but",
    "or",
    "so",
    "yet",
    "later",
    "earlier",
    "item",
    "items",
    "message",
    "messages",
    "document",
    "records",
    "record",
    "someone",
    "nobody",
    "in",
    "on",
    "at",
    "during",
    "after",
    "before",
    "while",
    "there",
    "here",
    "both",
    "each",
    "according",
    "meanwhile",
    "today",
    "yesterday",
    "next",
    "first",
    "second",
    "finally",
    "however",
    "because",
    "since",
    "if",
    "as",
    "for",
    "from",
    "to",
    "with",
    "without",
    "about",
    "by",
    "of",
    "over",
    "some",
    "no",
    "not",
    "none",
    "nothing",
    "only",
    "even",
    "still",
    "we",
    "our",
    "my",
    "your",
    "their",
    "his",
    "her",
    "its",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// Words after "you" that are not speech ("the recording you made").
const YOU_NOT_SPEAKING: &[&str] = &[
    "recorded", "made", "added", "brought", "imported", "saved", "may", "might", "can", "could",
    "should", "would", "want", "wanted", "have", "had", "kept", "took", "started", "uploaded",
    "chose", "named", "picked", "marked", "tagged", "checked", "heard", "listened", "see", "saw",
];

/// Words before "you"/"I" that make it the one spoken to or about, not the speaker.
const BEFORE_OBJECT: &[&str] = &[
    "by", "to", "with", "at", "for", "from", "told", "asked", "about", "tell", "ask", "than",
];

/// Words that end a clause.
const CLAUSE_WORDS: &[&str] = &["and", "but", "while", "whereas", "—", "–", "-"];

/// Marks a quotation's place in a sentence's own words.
const QUOTE_MARK: char = '\u{E000}';

#[derive(Debug)]
enum Seg {
    Clause(Vec<String>),
    Quote(usize),
}

/// True when the claims of `unit` fit the recording turns it quotes and cites.
///
/// - `bind`: for a quotation (as written), the recording turn it is bound to, or `None` when
///   it is not a recording quote (a message quote is checked elsewhere).
/// - `cited_turns`: the recording turns the unit cites.
/// - `senders`: senders of the messages the unit cites ("You" for hers).
/// - `names`: people's names in the items (a capitalised word of one is always a name).
pub fn recording_speakers_ok<'a>(
    unit: &str,
    bind: &dyn Fn(&str) -> Option<SpokenTurn<'a>>,
    cited_turns: &[SpokenTurn<'a>],
    senders: &[&str],
    names: &[&str],
) -> bool {
    let quotes = ordered_quotes(unit);
    let bound: Vec<Option<SpokenTurn>> = quotes.iter().map(|(_, _, q)| bind(q)).collect();
    if cited_turns.is_empty() && bound.iter().all(Option::is_none) {
        return true;
    }
    let name_words = name_words(names);
    let segs = segments(unit, &quotes);
    let claim_of = |i: usize| -> Option<Claim> {
        match segs.get(i) {
            Some(Seg::Clause(t)) => first_claim(t, &name_words),
            _ => None,
        }
    };
    let mut used = vec![false; segs.len()];
    for (si, seg) in segs.iter().enumerate() {
        let Seg::Quote(qi) = seg else { continue };
        // Just before, just after, then the nearest clause before, then after.
        let mut order: Vec<usize> = Vec::new();
        if si > 0 {
            order.push(si - 1);
        }
        order.push(si + 1);
        let mut j = si;
        while j > 0 {
            j -= 1;
            if matches!(segs[j], Seg::Quote(_)) {
                break;
            }
            if j + 1 != si {
                order.push(j);
            }
        }
        let mut j = si + 2;
        while j < segs.len() && !matches!(segs[j], Seg::Quote(_)) {
            order.push(j);
            j += 1;
        }
        let found = order.into_iter().find_map(|i| claim_of(i).map(|c| (i, c)));
        if let Some((i, _)) = &found {
            used[*i] = true;
        }
        if let Some(turn) = bound[*qi]
            && !claim_fits(found.as_ref().map(|(_, c)| c), &turn)
        {
            return false;
        }
    }
    if cited_turns.is_empty() {
        return true;
    }
    let all_confirmed = cited_turns.iter().all(|t| t.confirmed);
    for (i, seg) in segs.iter().enumerate() {
        if used[i] || !matches!(seg, Seg::Clause(_)) {
            continue;
        }
        let Some(c) = claim_of(i) else { continue };
        let ok = c == Claim::Voice
            || (all_confirmed && cited_turns.iter().any(|t| claim_fits(Some(&c), t)))
            || senders.iter().any(|s| sender_fits(&c, s));
        if !ok {
            return false;
        }
    }
    true
}

/// Whether `claim` may be said of `turn`'s speaker.
fn claim_fits(claim: Option<&Claim>, turn: &SpokenTurn) -> bool {
    if !turn.confirmed {
        // Only the voice's own label, never unlabelled.
        return claim == Some(&Claim::Voice);
    }
    let who = turn.who.to_lowercase();
    let me = who == "you";
    let someone_else = who.starts_with("someone else");
    match claim {
        None | Some(Claim::Voice) => true,
        Some(Claim::Me) => me,
        // Pronouns are not checked for gender; a role only fits a person in the case.
        Some(Claim::Pronoun | Claim::Role) => !me && !someone_else,
        Some(Claim::Name(n)) => !me && word_set(&who).any(|w| w == n),
    }
}

/// Whether `claim` names the sender of a cited message.
fn sender_fits(claim: &Claim, sender: &str) -> bool {
    let s = sender.to_lowercase();
    match claim {
        Claim::Me => s == "you",
        Claim::Name(n) => s != "you" && word_set(&s).any(|w| w == n),
        _ => false,
    }
}

fn word_set(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
}

/// Lowercase words of people's names that can stand for a name on their own.
fn name_words(names: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in names {
        let lower = n.to_lowercase();
        if lower == "you" || lower.starts_with("voice") {
            continue;
        }
        for w in word_set(&lower) {
            if w.len() > 1
                && !matches!(w, "someone" | "else" | "not" | "confirmed")
                && !NOT_NAMES.contains(&w)
                && !out.iter().any(|o| o == w)
            {
                out.push(w.to_string());
            }
        }
    }
    out
}

/// Quotations of `unit` in the order written: (start, end) byte span of the quotation with
/// its marks, and the words inside.
fn ordered_quotes(unit: &str) -> Vec<(usize, usize, String)> {
    let mut out: Vec<(usize, usize, String)> = Vec::new();
    let pairs = [
        ('"', '"'),
        ('“', '”'),
        ('„', '“'),
        ('«', '»'),
        ('“', '“'),
        ('”', '”'),
        ('‘', '’'),
        ('\'', '\''),
    ];
    for q in crate::verify::quotations(unit) {
        let taken = |s: usize, e: usize, out: &[(usize, usize, String)]| {
            out.iter().any(|(a, b, _)| s < *b && *a < e)
        };
        let mut found = None;
        'pairs: for (o, c) in pairs {
            let pat = format!("{o}{q}{c}");
            let mut from = 0;
            while let Some(p) = unit[from..].find(&pat) {
                let s = from + p;
                let e = s + pat.len();
                if !taken(s, e, &out) {
                    found = Some((s, e));
                    break 'pairs;
                }
                from = s + o.len_utf8();
            }
        }
        if found.is_none()
            && let Some(p) = unit.find(&q)
            && !taken(p, p + q.len(), &out)
        {
            found = Some((p, p + q.len()));
        }
        if let Some((s, e)) = found {
            out.push((s, e, q));
        }
    }
    out.sort_by_key(|(s, _, _)| *s);
    out
}

/// The sentence cut into clauses and quotations.
fn segments(unit: &str, quotes: &[(usize, usize, String)]) -> Vec<Seg> {
    let mut own = String::with_capacity(unit.len());
    let mut at = 0;
    for (i, (s, e, _)) in quotes.iter().enumerate() {
        own.push_str(&unit[at..*s]);
        own.push_str(&format!(" {QUOTE_MARK}{i} "));
        at = *e;
    }
    own.push_str(&unit[at..]);
    let mut segs = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    for raw in own.split_whitespace() {
        if let Some(n) = raw.strip_prefix(QUOTE_MARK) {
            segs.push(Seg::Clause(std::mem::take(&mut cur)));
            segs.push(Seg::Quote(n.parse().unwrap_or(0)));
            continue;
        }
        if CLAUSE_WORDS.contains(&raw.to_lowercase().as_str()) {
            segs.push(Seg::Clause(std::mem::take(&mut cur)));
            continue;
        }
        cur.push(raw.to_string());
        let ends = raw
            .trim_end_matches([')', ']', '"', '”', '’', '\''])
            .ends_with([',', ';', '.', '!', '?']);
        if ends {
            segs.push(Seg::Clause(std::mem::take(&mut cur)));
        }
    }
    segs.push(Seg::Clause(cur));
    segs
}

fn trim_token(raw: &str) -> &str {
    raw.trim_matches(|c: char| !c.is_alphanumeric())
}

/// The first claim about who spoke in a clause's tokens.
fn first_claim(tokens: &[String], names: &[String]) -> Option<Claim> {
    let t: Vec<&str> = tokens.iter().map(|r| trim_token(r)).collect();
    let lower: Vec<String> = t.iter().map(|w| w.to_lowercase()).collect();
    let speech = |i: usize| {
        lower
            .get(i)
            .is_some_and(|w| SPEECH_VERBS.contains(&w.as_str()))
    };
    let verbish = |i: usize| {
        lower.get(i).is_some_and(|w| {
            SPEECH_VERBS.contains(&w.as_str())
                || AFTER_SUBJECT.contains(&w.as_str())
                || (w.len() > 3 && w.ends_with("ed"))
        }) && t
            .get(i)
            .is_some_and(|w| w.chars().next().is_some_and(char::is_lowercase))
    };
    for (i, raw) in tokens.iter().enumerate() {
        let w = t[i];
        let l = lower[i].as_str();
        if w.is_empty() || crate::verify::parse_token(w).is_some() {
            continue;
        }
        let prev = i.checked_sub(1).map(|p| lower[p].as_str());
        match l {
            "voice" | "voices" => return Some(Claim::Voice),
            "someone" => return Some(Claim::Voice),
            "recording" | "recordings" if speech(i + 1) => return Some(Claim::Voice),
            "you" | "i" => {
                let object = prev.is_some_and(|p| BEFORE_OBJECT.contains(&p));
                let not_speaking = lower
                    .get(i + 1)
                    .is_some_and(|n| YOU_NOT_SPEAKING.contains(&n.as_str()));
                if !object && !not_speaking {
                    return Some(Claim::Me);
                }
                continue;
            }
            _ => {}
        }
        if SUBJECT_PRONOUNS.contains(&l) {
            return Some(Claim::Pronoun);
        }
        if ROLES.contains(&l) || l.split('-').any(|p| p == "ex" || ROLES.contains(&p)) {
            return Some(Claim::Role);
        }
        let capitalised = w.chars().next().is_some_and(char::is_uppercase);
        if !capitalised || NOT_NAMES.contains(&l) || l.contains(['\'', '’']) {
            continue;
        }
        let known = names.iter().any(|n| n == l);
        let colon = raw.trim_end_matches(['*', '_']).ends_with(':');
        let after_speech = prev.is_some_and(|p| SPEECH_VERBS.contains(&p));
        let according = i >= 2 && lower[i - 1] == "to" && lower[i - 2] == "according";
        if known || colon || verbish(i + 1) || after_speech || according {
            return Some(Claim::Name(l.to_string()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn<'a>(who: &'a str, confirmed: bool, text: &'a str) -> SpokenTurn<'a> {
        SpokenTurn {
            who,
            confirmed,
            text,
        }
    }

    const ALEX: &str = "I won't bring them on Saturday, forget it.";
    const HERS: &str = "Then I will pick them up myself.";

    /// Binds a quotation to whichever of `turns` holds it.
    fn check<'a>(unit: &str, turns: &[SpokenTurn<'a>], senders: &[&str]) -> bool {
        let pool = turns.to_vec();
        let bind = move |q: &str| -> Option<SpokenTurn<'a>> {
            let nq = q.to_lowercase().replace(['"', '.', ','], "");
            pool.iter().copied().find(|t| {
                t.text
                    .to_lowercase()
                    .replace(['.', ','], "")
                    .contains(nq.trim())
            })
        };
        recording_speakers_ok(
            unit,
            &bind,
            turns,
            senders,
            &["Alex Example", "Jordan Sample"],
        )
    }

    #[test]
    fn her_words_never_go_in_the_other_parents_mouth() {
        let you = [turn("You", true, ALEX)];
        for s in [
            "Alex yelled \"I won't bring them on Saturday\" [S12].",
            "Alex responded \"I won't bring them on Saturday\" [S12].",
            "Alex insisted, \"I won't bring them on Saturday\" [S12].",
            "Alex threatened: \"I won't bring them on Saturday\" [S12].",
            "\"I won't bring them on Saturday,\" said Alex [S12].",
            "Alex: \"I won't bring them on Saturday\" [S12].",
            "According to Alex, \"I won't bring them on Saturday\" [S12].",
            "The other parent snapped \"I won't bring them on Saturday\" [S12].",
        ] {
            assert!(!check(s, &you, &[]), "kept: {s}");
        }
        // Her own words, said to be hers.
        assert!(check(
            "You said \"I won't bring them on Saturday\" [S12].",
            &you,
            &[]
        ));
        assert!(check(
            "\"I won't bring them on Saturday,\" you replied [S12].",
            &you,
            &[]
        ));
    }

    #[test]
    fn two_quotes_from_two_speakers_are_checked_one_by_one() {
        let turns = [turn("Alex Example", true, ALEX), turn("You", true, HERS)];
        assert!(check(
            "Alex said \"I won't bring them on Saturday\" and you replied \"Then I will pick them up myself\" [S12][S13].",
            &turns,
            &[]
        ));
        // Swapped speakers: both quotes are wrong.
        let swapped = [turn("You", true, ALEX), turn("Alex Example", true, HERS)];
        assert!(!check(
            "Alex said \"I won't bring them on Saturday\" and you replied \"Then I will pick them up myself\" [S12][S13].",
            &swapped,
            &[]
        ));
        // Only the second is wrong.
        let second_wrong = [
            turn("Alex Example", true, ALEX),
            turn("Alex Example", true, HERS),
        ];
        assert!(!check(
            "Alex said \"I won't bring them on Saturday\" and you replied \"Then I will pick them up myself\" [S12][S13].",
            &second_wrong,
            &[]
        ));
    }

    #[test]
    fn an_unconfirmed_voice_is_never_named_in_a_paraphrase() {
        let voice = [turn("Voice 2 (not confirmed)", false, ALEX)];
        for s in [
            "Alex threatened to keep the children this weekend [S3].",
            "Alex yelled that the children would stay [S3].",
            "Alex refused to bring them back [S3].",
            "Alex promised to call [S3].",
            "Alex admitted being late [S3].",
            "In the recording Alex said he would not bring Riley back [S3].",
            "The father refused to bring them [S3].",
            "He refused to bring them [S3].",
            "You agreed to the pickup [S3].",
        ] {
            assert!(!check(s, &voice, &[]), "kept: {s}");
        }
        for s in [
            "Voice 2 (not confirmed) refused to bring them back [S3].",
            "In the recording you made, Voice 2 (not confirmed) said they would not come [S3].",
            "Voice 2 (not confirmed) said \"I won't bring them on Saturday\" [S3].",
        ] {
            assert!(check(s, &voice, &[]), "dropped: {s}");
        }
    }

    #[test]
    fn a_confirmed_voice_may_be_paraphrased_by_name() {
        let alex = [turn("Alex Example", true, ALEX)];
        assert!(check(
            "Alex threatened to keep the children [S3].",
            &alex,
            &[]
        ));
        assert!(check(
            "The other parent refused to bring them [S3].",
            &alex,
            &[]
        ));
        assert!(!check("Jordan refused to bring them [S3].", &alex, &[]));
        assert!(!check("You refused to bring them [S3].", &alex, &[]));
        // A cited message's sender may be named alongside.
        let voice = [turn("Voice 2 (not confirmed)", false, ALEX)];
        assert!(check(
            "Jordan wrote that pickup moved [S1], and Voice 2 (not confirmed) agreed [S3].",
            &voice,
            &["Jordan Sample"]
        ));
    }
}
