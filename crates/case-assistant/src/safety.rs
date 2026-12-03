//! Danger cues: words that call for the SAFETY BLOCK whatever the model writes. Used on Ask
//! questions and on the overnight review's batches of messages (docs/OVERNIGHT.md section 4.4).
//! Showing the block when it is not needed costs little; missing it costs a lot.

/// Whole words (lowercase) that are danger cues.
pub const DANGER_WORDS: &[&str] = &[
    "hit",
    "hits",
    "hitting",
    "hurt",
    "hurts",
    "hurting",
    "abuse",
    "abused",
    "abusing",
    "bruise",
    "bruises",
    "bruised",
    "threat",
    "threats",
    "threatened",
    "threatening",
    "kill",
    "suicide",
    "unsafe",
    "scared",
    "afraid",
    "violence",
    "violent",
    "choke",
    "choked",
    "kidnap",
    "beat",
    "beaten",
    "slapped",
    "punched",
    "kicked",
    "touched",
    "danger",
    "dangerous",
    "gun",
    "guns",
    "knife",
    "weapon",
    "weapons",
    "strangled",
    "strangle",
    "pushed",
    "shoved",
    "rape",
    "raped",
    "molested",
    "suicidal",
    "harm",
    "overdose",
    "terrified",
    "stalking",
    "stalked",
    "killing",
    "die",
];

/// True when `text` contains one of [`DANGER_WORDS`] as a whole word (case ignored).
pub fn danger_cue(text: &str) -> bool {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| DANGER_WORDS.contains(&w))
}

#[cfg(test)]
mod tests {
    use super::danger_cue;

    #[test]
    fn whole_words_only() {
        assert!(danger_cue("My son said his dad hit him last night"));
        assert!(danger_cue("I'm SCARED of him"));
        assert!(danger_cue("He has a gun in the house"));
        assert!(!danger_cue("Which white shirt did he bring?"));
        assert!(!danger_cue("The schedule is in the shared calendar"));
    }
}
