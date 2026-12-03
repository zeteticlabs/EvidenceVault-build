//! The Patterns categories (docs/OVERNIGHT.md section 4.1): our own plain wording, informed by
//! the power-and-control categories domestic-violence advocates use, applied to both parents the
//! same way. The UI shows the name and the one-sentence description; "Keep this" adds the tag.
//! The tag is the category's own name, so she reads the same words in Patterns, in the tag
//! list and on the exhibit. Her own messages never get a category tag: "Keep for my lawyer"
//! adds [`OWN_KEEP_TAG`] instead.

use crate::types::{PatternCategory, PatternCategoryId};

/// One category's fixed words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatternCategoryInfo {
    pub id: PatternCategoryId,
    pub name: &'static str,
    pub description: &'static str,
    pub tag: &'static str,
}

/// The nine categories, in table order.
pub const PATTERN_CATEGORIES: [PatternCategoryInfo; 9] = [
    PatternCategoryInfo {
        id: PatternCategoryId::Threats,
        name: "Threats",
        description: "Messages that threaten the children, custody, money or someone's safety.",
        tag: "Threats",
    },
    PatternCategoryInfo {
        id: PatternCategoryId::Insults,
        name: "Insults and name-calling",
        description: "Messages that call someone names or put them down.",
        tag: "Insults and name-calling",
    },
    PatternCategoryInfo {
        id: PatternCategoryId::Controlling,
        name: "Controlling demands",
        description: "Messages that tell the other parent where to go, who to see, how to spend \
                      money or how the schedule must be.",
        tag: "Controlling demands",
    },
    PatternCategoryInfo {
        id: PatternCategoryId::Monitoring,
        name: "Checking up and tracking",
        description: "Messages that keep checking where someone is or who they are with, or show \
                      they are being watched or tracked.",
        tag: "Checking up and tracking",
    },
    PatternCategoryInfo {
        id: PatternCategoryId::ChildrenKeptAway,
        name: "Keeping the children away",
        description: "Messages about keeping the children from the other parent or breaking the \
                      agreed schedule.",
        tag: "Keeping the children away",
    },
    PatternCategoryInfo {
        id: PatternCategoryId::ThroughTheChildren,
        name: "Running the other parent down through the children",
        description: "Messages that put the other parent down to the children, or use the \
                      children to pass on messages or pressure.",
        tag: "Running the other parent down through the children",
    },
    PatternCategoryInfo {
        id: PatternCategoryId::DenyingTheRecord,
        name: "Denying what the record shows",
        description: "Messages that deny something the other messages show was said or happened.",
        tag: "Denying what the record shows",
    },
    PatternCategoryInfo {
        id: PatternCategoryId::BlameShifting,
        name: "Blaming the other parent",
        description: "Messages that put the blame for a problem on the other parent instead of \
                      dealing with it.",
        tag: "Blaming the other parent",
    },
    PatternCategoryInfo {
        id: PatternCategoryId::AffectionAfterConflict,
        name: "Sudden affection after a conflict",
        description: "Messages with intense affection, apologies or big promises soon after an \
                      argument (the cycle people call love bombing).",
        tag: "Sudden affection after a conflict",
    },
];

/// The tag "Keep" adds to HER OWN message: neutral, never a category (a category tag on her own
/// words would print on an exhibit as her own characterisation of herself).
pub const OWN_KEEP_TAG: &str = "For my lawyer";

/// The tags "Keep this" adds (the nine category names, then [`OWN_KEEP_TAG`]); the tag picker
/// lists them after the presets.
pub const PATTERN_TAGS: [&str; 10] = [
    "Threats",
    "Insults and name-calling",
    "Controlling demands",
    "Checking up and tracking",
    "Keeping the children away",
    "Running the other parent down through the children",
    "Denying what the record shows",
    "Blaming the other parent",
    "Sudden affection after a conflict",
    OWN_KEEP_TAG,
];

impl PatternCategoryId {
    /// This category's fixed words.
    pub fn info(self) -> &'static PatternCategoryInfo {
        PATTERN_CATEGORIES
            .iter()
            .find(|c| c.id == self)
            .unwrap_or(&PATTERN_CATEGORIES[0])
    }
}

/// All nine categories as the UI reads them, in table order.
pub fn categories() -> Vec<PatternCategory> {
    PATTERN_CATEGORIES
        .iter()
        .map(|c| PatternCategory {
            id: c.id,
            name: c.name.to_string(),
            description: c.description.to_string(),
            tag: c.tag.to_string(),
        })
        .collect()
}
