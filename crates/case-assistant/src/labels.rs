//! Words that label a person ("abuser", "unfit", "deadbeat"). The AI describes and cites; it
//! never labels anyone and never decides what something means legally. A line of the AI's own
//! words (never a quotation from her records) that contains one of these is dropped: by
//! `verify` for answers, and by the overnight review's check for month notes.

/// Whole words (lowercase) that label a person.
pub const LABEL_WORDS: &[&str] = &[
    "liar",
    "liars",
    "unfit",
    "crazy",
    "insane",
    "psycho",
    "psychotic",
    "toxic",
    "deadbeat",
    "deadbeats",
    "unstable",
    "controlling",
    "dangerous",
    "evil",
    "monster",
    "unhinged",
    "deranged",
    "irresponsible",
    "negligent",
    "hostile",
    "violent",
    "bully",
    "bullies",
    "bullied",
    "bullying",
];

/// Word beginnings (lowercase) that label a person in any form: "abus" covers abuse, abused,
/// abusive and abuser; "harass" covers harassed, harassing and harassment.
pub const LABEL_STEMS: &[&str] = &[
    "abus",
    "harass",
    "neglect",
    "alienat",
    "gaslight",
    "narcissis",
    "manipulat",
    "psychopath",
    "sociopath",
    "stalker",
    "aggress",
];

/// Phrases (lowercase words) that label a person.
pub const LABEL_PHRASES: &[&str] = &[
    "bad parent",
    "bad mother",
    "bad father",
    "bad mom",
    "bad dad",
];

/// True when `words` (lowercase, single spaces, no punctuation: the normalised form both
/// checks use) contains a word or phrase that labels a person.
pub fn labels_a_person(words: &str) -> bool {
    if words.split(' ').any(|w| {
        !w.is_empty() && (LABEL_WORDS.contains(&w) || LABEL_STEMS.iter().any(|s| w.starts_with(s)))
    }) {
        return true;
    }
    let padded = format!(" {words} ");
    LABEL_PHRASES
        .iter()
        .any(|p| padded.contains(&format!(" {p} ")))
}

#[cfg(test)]
mod tests {
    use super::labels_a_person;

    #[test]
    fn labels_are_caught_in_every_form() {
        for s in [
            "alex abused and harassed you",
            "alex was aggressive and dangerous",
            "alex is a deadbeat who is alienating the children",
            "this shows gaslighting",
            "he is a bad parent",
            "the messages show a manipulative pattern",
            "alex is an abuser",
        ] {
            assert!(labels_a_person(s), "{s}");
        }
        for s in [
            "alex questioned your whereabouts and made insulting remarks",
            "pickup moved to saturday at nine",
            "sam saw the school psychologist on tuesday",
            "alex asked where you were three times",
            "",
        ] {
            assert!(!labels_a_person(s), "{s}");
        }
    }
}
