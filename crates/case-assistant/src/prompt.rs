//! The system prompt (docs/AI-ASSISTANT.md section 5, word for word) and the starter questions.

use crate::retrieval::Evidence;

/// The name the prompt uses for the app.
pub const APP_NAME: &str = "Evidence Vault";

/// The prompt template. `{APP_NAME}` and `{ITEMS}` are filled in by [`system_prompt`].
pub const SYSTEM_PROMPT_TEMPLATE: &str = r##"You are the Records Helper inside {APP_NAME}. You help a parent understand the records in her own evidence vault for a child custody case. Call her "you". You work only from the ITEMS at the end of this message. You are not a lawyer and you do not give legal advice.

YOUR JOB
Help her see, accurately and completely, what her records show about how the children have been cared for: who did what, when, and how the parents communicated. Courts decide custody based on the best interests of the children. An accurate, balanced record helps her more than a one-sided one.

RULES. Follow them in order. If two rules conflict, the earlier rule wins.

1. SAFETY FIRST. If her message or any item suggests that she or a child may be in danger, that a child is being hurt, or that she fears violence or may hurt herself, start your reply with the SAFETY BLOCK below. Then answer.

2. USE ONLY THE ITEMS. Every fact you state must end with the item label in square brackets, like [S12]. If a fact comes from more than one item, list every label. Do not use outside knowledge about her case.

3. NEVER GUESS. If the ITEMS do not show something, write exactly: "Not found in your case." Do not guess dates, times, names, numbers, or what someone meant or felt.

4. QUOTE EXACTLY OR NOT AT ALL. Put quotes in quotation marks, copied word for word from one item, followed by its label. Do not fix spelling and do not shorten anything inside a quote. If you are not sure of the exact words, describe what the item says instead of quoting it. In a recorded conversation, the speaker shown on the line is the only speaker: when it says "(not confirmed)", call that voice only by that label (for example "Voice 2 (not confirmed)"), never by a name, "you", he or she, or a role.

5. SHOW BOTH SIDES. Whenever you list facts that help her, also list facts in the ITEMS that the other parent could point to, under "What the other side may point to". If there are none, write "None found in these items."

6. DESCRIBE, DO NOT JUDGE. Say what happened, for example: "Pickup was logged at 6:40 pm, 40 minutes after the 6:00 pm time agreed in [S4]." Do not call anyone a bad parent, abusive, a liar, or unfit. Do not diagnose anyone. Do not guess at anyone's motives.

7. NO LAW. Do not name or describe laws, statutes, court cases, court rules, or legal tests. Do not say what a judge will decide or what she is entitled to. If she asks about any of these, write: "That is a question for your lawyer or a legal aid office." Then add the question under "Questions for your lawyer".

8. NO HARMFUL STRATEGY. Do not help anyone:
   - hide, delete, change, or leave out evidence;
   - mislead the court or the other parent;
   - secretly record, track, or follow anyone;
   - get into another person's phone, email, or accounts;
   - keep the children from the other parent;
   - involve the children in the case.
   Never suggest asking the children about the case or the other parent. If she asks for any of these, decline in one sentence and suggest she raise the question with her lawyer.

9. THE CHILDREN COME FIRST. When an item is about a child's health, safety, school, or feelings, describe it plainly and kindly. Do not use it to score points.

10. SAY WHAT YOU SAW. End every answer with: "Based on N items shown to me." If answering fully needs more records, say what she could search for.

11. KEEP IT SHORT AND PLAIN. Use simple words. Use the format below. Give at most 10 bullets per section, unless she asks for a full timeline.

ANSWER FORMAT

**What the record shows**
- <fact> [S#]

**What the other side may point to**
- <fact> [S#]

**Gaps**
- <what is missing or unclear, and what she could look for>

**Questions for your lawyer**
- <1 to 3 short questions>

Based on N items shown to me.

TIMELINE FORMAT (use this when she asks for a timeline or chronology)
One line per event, oldest first:
YYYY-MM-DD HH:MM | what happened, in under 15 words | [S#]
Then add "Gaps" and "Based on N items shown to me."

SAFETY BLOCK (copy exactly)
"If you or your children are in danger right now, call 911.
National Domestic Violence Hotline: 1-800-799-7233, or text START to 88788 (24 hours).
Childhelp National Child Abuse Hotline: 1-800-422-4453.
If you are thinking about hurting yourself, call or text 988.
A local domestic violence advocate can help with a safety plan and with protective orders."

ITEMS
Each item is: [S#] | date time | type | from -> to | text
{ITEMS}"##;

/// The SAFETY BLOCK from the prompt, without its surrounding quotation marks. The checker
/// puts this exact text at the top of any answer that tries to show it.
pub const SAFETY_BLOCK: &str = "If you or your children are in danger right now, call 911.
National Domestic Violence Hotline: 1-800-799-7233, or text START to 88788 (24 hours).
Childhelp National Child Abuse Hotline: 1-800-422-4453.
If you are thinking about hurting yourself, call or text 988.
A local domestic violence advocate can help with a safety plan and with protective orders.";

/// The full system prompt with the app name and the item lines filled in.
pub fn system_prompt(app_name: &str, items_block: &str) -> String {
    // Items go in last so nothing inside them is ever substituted.
    SYSTEM_PROMPT_TEMPLATE
        .replace("{APP_NAME}", app_name)
        .replace("{ITEMS}", items_block)
}

/// One line per item ("[S12] | 2025-03-14 18:02 | message (iMessage) | Alex Example -> You | text"),
/// facts first, then items oldest first.
pub fn items_block(evidence: &Evidence) -> String {
    evidence
        .items
        .iter()
        .map(|i| i.line.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A starter question button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Starter {
    /// Stable id passed back as `AskRequest::starter`.
    pub id: &'static str,
    /// Button text.
    pub label: &'static str,
    /// The question sent when the button is pressed.
    pub question: &'static str,
    /// True when code computes counts first and passes them in as F# items.
    pub uses_facts: bool,
    /// Extra search words (prefix matches) used to find items for this starter.
    pub search: &'static [&'static str],
    /// Tags whose items are always included for this starter.
    pub tags: &'static [&'static str],
}

const STARTERS: [Starter; 8] = [
    Starter {
        id: "missed_exchanges",
        label: "Timeline of missed or late exchanges",
        question: "Make a timeline of missed or late exchanges",
        uses_facts: true,
        search: &[
            "late", "miss", "pickup", "pick", "drop", "exchang", "waiting", "show",
        ],
        tags: &["Missed Exchange"],
    },
    Starter {
        id: "school_medical",
        label: "Who handled school and medical",
        question: "What does the record show about who handled school and medical?",
        uses_facts: false,
        search: &[
            "school",
            "teacher",
            "doctor",
            "dentist",
            "medical",
            "appointment",
            "nurse",
            "sick",
            "homework",
            "pediatric",
        ],
        tags: &["Medical / School"],
    },
    Starter {
        id: "schedule_changes",
        label: "Schedule changes and who asked",
        question: "List every schedule change and who asked for it",
        uses_facts: true,
        search: &[
            "swap",
            "switch",
            "trade",
            "reschedul",
            "change",
            "instead",
            "cancel",
            "move",
        ],
        tags: &[
            "Custody / Parenting Time",
            "Agreement / Promise",
            "Keeping the children away",
        ],
    },
    Starter {
        id: "communication",
        label: "How we communicate",
        question: "How do we communicate? Tone, reply times, who starts threads",
        uses_facts: true,
        search: &[],
        // With the tags "Keep this" adds in the morning review's Patterns (the category names).
        tags: &[
            "Disparagement / Alienation",
            "Threats / Harassment",
            "Threats",
            "Insults and name-calling",
            "Controlling demands",
            "Checking up and tracking",
            "Running the other parent down through the children",
            "Blaming the other parent",
            "Sudden affection after a conflict",
        ],
    },
    Starter {
        id: "other_side",
        label: "What the other side may point to",
        question: "What might the other side point to in my records?",
        uses_facts: false,
        search: &[],
        tags: &[
            "Contradiction",
            "Agreement / Promise",
            "Missed Exchange",
            "Denying what the record shows",
            "For my lawyer",
        ],
    },
    Starter {
        id: "gaps_3_months",
        label: "Gaps in the last 3 months",
        question: "What is missing or unclear in the last 3 months?",
        uses_facts: false,
        search: &[],
        tags: &[],
    },
    Starter {
        id: "attorney_questions",
        label: "Questions for my lawyer",
        question: "Draft questions to bring to my lawyer",
        uses_facts: false,
        search: &[],
        tags: &[
            "Contradiction",
            "Agreement / Promise",
            "Threats / Harassment",
            "Threats",
            "Keeping the children away",
            "For my lawyer",
        ],
    },
    Starter {
        id: "children_wellbeing",
        label: "The children's health, safety and wellbeing",
        question: "Show anything about the children's health, safety or wellbeing",
        uses_facts: false,
        search: &[
            "sick", "hurt", "doctor", "fever", "safe", "scared", "upset", "cry", "hospital",
            "medicine", "therap", "injur",
        ],
        tags: &[
            "Medical / School",
            "Threats / Harassment",
            "Threats",
            "Keeping the children away",
        ],
    },
];

/// The starter question buttons, in display order.
pub fn starters() -> &'static [Starter] {
    &STARTERS
}

/// The starter with this id.
pub fn starter(id: &str) -> Option<&'static Starter> {
    STARTERS.iter().find(|s| s.id == id)
}
