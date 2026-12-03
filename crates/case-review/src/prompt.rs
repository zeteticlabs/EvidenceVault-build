//! The month prompt (docs/OVERNIGHT.md section 4.4, used word for word), the words the AI may
//! never use about a person, and the fixed fictional speed-test prompt.

/// System prompt of the month pass. `{ITEMS}` is replaced by the batch's item lines; the
/// instructions come first so the worker reads them once per stage (`keep_prefix`).
pub const MONTH_PROMPT: &str = r#"You read part of a parent's own message records for a child custody case, on her computer.
Work only from the ITEMS below. You are not a lawyer. Do not give legal advice.
In the items, "You" is the parent who keeps these records; call her "you" and everyone else by
the first name shown in the items.

Write two kinds of lines, nothing else: first the FLAG lines, then the NOTE lines.

FLAG lines (at most 4): a message that fits one of these categories, applied to both
parents the same way:
Threats: threatens the children, custody, money or someone's safety.
Insults: calls someone names or puts them down.
Controlling: tells the other parent where to go, who to see, how to spend money or how the schedule must be.
Monitoring: keeps checking where someone is or who they are with, or shows they are watched or tracked.
ChildrenKeptAway: keeps the children from the other parent or breaks the agreed schedule.
ThroughTheChildren: puts the other parent down to the children or uses the children to pass on messages or pressure.
DenyingTheRecord: denies something the other items show was said or happened.
BlameShifting: puts the blame for a problem on the other parent.
AffectionAfterConflict: intense affection, apologies or big promises soon after an argument.
FLAG: <Category> | [S#] | <sender exactly as in the item> | <YYYY-MM-DD> | "<exact words copied from that one item>"

NOTE lines (at most 3, after the FLAG lines): what happened in these items, neutrally:
exchanges of the children, schedule changes and who asked, school and medical matters, and the
tone of the messages. Sum up; do not retell each message.
NOTE: <one short sentence> [S#]
Every NOTE ends with the label of each item it is based on. Stop after the third NOTE.

Rules: describe, do not judge. Never call anyone abusive, a liar, a narcissist or unfit, and
never say what anything means legally. Quote word for word or not at all. If nothing fits a
category, write no FLAG. If there is nothing to note, write: NOTE: Nothing to note.
A recorded conversation's speaker is the one shown on its line. A line whose speaker says
"(not confirmed)" may be called only by that label, never by a name, "you", he, she or a role.

ITEMS
Each item is: [S#] HH:MM sender: text, under the date it was sent.
{ITEMS}"#;

/// The user turn of every month call (short and fixed, so it adds little to read).
pub const MONTH_USER: &str = "Write the FLAG lines for these items, then at most 3 NOTE lines.";

/// Tokens of [`MONTH_PROMPT`]'s instructions (read once per stage when cached).
pub const MONTH_PROMPT_TOKENS: u64 = 690;

/// `max_tokens` of a month call.
pub const MONTH_MAX_TOKENS: u32 = 260;
/// Temperature of a month call.
pub const MONTH_TEMPERATURE: f32 = 0.1;
/// Context size of month and question calls on the overnight run.
pub const OVERNIGHT_N_CTX: u32 = 4096;
/// `max_tokens` of a starter question on the overnight run.
pub const QUESTION_MAX_TOKENS: u32 = 600;
/// Temperature of a starter question on the overnight run.
pub const QUESTION_TEMPERATURE: f32 = 0.2;

/// Words that label a person: the shared list (`case_assistant::labels`), also used by
/// `verify` on answers. A NOTE (the AI's own words) containing one is dropped. Never applied to
/// a FLAG's quote: quotes are her records and stay exactly as written.
pub use case_assistant::labels::{LABEL_PHRASES, LABEL_STEMS, LABEL_WORDS};

/// The month prompt with a batch's item lines filled in (items last, so nothing inside them is
/// ever substituted).
pub fn month_system_prompt(items: &str) -> String {
    MONTH_PROMPT.replace("{ITEMS}", items)
}

/// Fictional item lines for the speed test (Alex Example, Jordan Sample, Sam and Riley), in the
/// month pass's own compact format. With [`MONTH_PROMPT`] this is about 1,000 tokens.
pub const SPEED_PROMPT: &str = "2024-03-04
[S1] 07:41 Alex: I'm running late again, traffic on the bridge. Be there around 6:40 instead of 6.
[S2] 07:52 You: OK. Sam has a spelling test tomorrow so please make sure the homework folder comes back.
[S3] 12:15 Alex: Can we swap this weekend for next weekend? My sister Jordan Sample is visiting.
[S4] 12:31 You: That works if you take Riley to the dentist on the 14th at 3:30. I can't leave work.
2024-03-05
[S5] 08:02 Alex: Fine. Send me the address of the dentist and the insurance card photo.
[S6] 08:10 You: Sent both. Riley's inhaler is in the front pocket of the blue backpack.
[S7] 19:44 Alex: Why do you always change the plan at the last minute? This is the third time.
[S8] 19:58 You: I asked on Monday. Here is the message where you said yes to the swap.
[S9] 20:03 Alex: I didn't see it. Pickup at the school gate at 3:15 then.
2024-03-07
[S10] 09:12 You: Sam's teacher wants a meeting on Thursday at 8:15. Can you come?
[S11] 09:40 Alex: I can't make Thursday. Tell her Friday works for me after 4.
[S12] 10:05 You: She said Friday at 4:30. I'll be there too.
[S13] 18:20 Alex: Riley said she wants to stay with me next weekend too. We'll talk about it.
[S14] 18:31 You: Let's keep to the schedule we agreed and talk about changes with the mediator.
2024-03-09
[S15] 08:45 Alex: Running late, there by 9:15. Tell the kids.
[S16] 09:30 You: We've been waiting since 9. Riley is upset.
[S17] 09:41 Alex: Sorry. I'll make it up to them, ice cream after soccer.
[S18] 21:05 Alex: Thanks for being flexible this week. The kids had a great time with Jordan.";

/// Answer tokens the speed test asks for.
pub const SPEED_ANSWER_TOKENS: u32 = 32;

/// The speed test's prompt: the month instructions with [`SPEED_PROMPT`]'s items.
pub fn speed_prompt() -> String {
    month_system_prompt(SPEED_PROMPT)
}
