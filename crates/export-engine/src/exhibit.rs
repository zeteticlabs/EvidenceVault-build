//! What an exhibit adds to a plain transcript: a tagged-exhibit packet (selected messages
//! with their context and the gaps between them) and the documents that go with it.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};

use vault_core::model::Document;

use crate::{ExportError, Result, TranscriptInput};

/// Everything an exhibit carries besides the transcript itself. The default (no packet, no
/// documents) gives exactly the Phase 1 transcript export.
#[derive(Clone, Debug, Default)]
pub struct ExhibitExtras {
    /// When set, the exhibit is a tagged-exhibit packet: only the packet's messages are laid
    /// out, selected ones marked and tagged, context ones lighter, with a row wherever
    /// messages were left out. When `None`, every message of the transcript input is shown.
    pub packet: Option<TaggedPacket>,
    /// Documents that are part of this exhibit, listed on the cover (`D-1`, `D-2`, ... in this
    /// order) and in the chain-of-custody JSON with name, kind, SHA-256, size and date. Only
    /// the listing is printed; the text field is not used.
    pub documents: Vec<Document>,
    /// Recorded conversations, printed after the messages as `R-1`, `R-2`, ... in this order
    /// (docs/RECORDINGS.md section 5.3).
    pub recordings: Vec<crate::RecordingExhibit>,
}

/// A tagged-exhibit packet: the messages chosen (usually by tag) plus up to
/// `context_messages` neighbours on each side from the same conversation.
///
/// The desktop backend fills this from `vault-core`'s `select_for_exhibit` (see the crate
/// docs for the field mapping).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaggedPacket {
    /// N in the "±N messages of context" rule printed on the cover.
    pub context_messages: u32,
    /// Tags that chose the selected messages, for the cover (e.g. `Threat`). Empty when the
    /// messages were picked one by one.
    pub selected_by_tags: Vec<String>,
    /// Every message in the packet, in any order: the PDF shows them in transcript order
    /// (sent time, then source row). Each GUID must be a message of the transcript input
    /// and appear once.
    pub messages: Vec<PacketMessage>,
}

/// One message of a [`TaggedPacket`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PacketMessage {
    /// `Message::guid`.
    pub guid: String,
    /// Selected (what the exhibit is about) or context (shown to give the surroundings).
    pub role: PacketRole,
    /// Tags on this message, printed under it when it is selected (context messages keep
    /// theirs in the custody JSON and CSV only).
    pub tags: Vec<String>,
    /// Messages of the same conversation between the previous packet message of that
    /// conversation (or the start of the conversation) and this one that are left out.
    /// Printed as a "… N messages not included …" row before this message when above zero.
    pub omitted_before: u64,
    /// Messages of the same conversation after this one that are left out before the next
    /// packet message of the conversation. Set it only on a conversation's last packet
    /// message (the next message's `omitted_before` already counts the others), so a gap is
    /// never printed twice.
    pub omitted_after: u64,
}

/// Why a message is in a packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PacketRole {
    /// Chosen for the exhibit (tagged or picked).
    Selected,
    /// Shown around a selected message.
    Context,
}

impl PacketRole {
    /// `selected` or `context`, as written to the custody JSON and CSV.
    pub fn as_str(self) -> &'static str {
        match self {
            PacketRole::Selected => "selected",
            PacketRole::Context => "context",
        }
    }
}

/// The transcript the exhibit lays out: the input itself, or (for a packet) only the packet's
/// messages with their attachments and conversations. Checks that every packet message is in
/// the input, once.
pub(crate) fn effective_input<'a>(
    input: &'a TranscriptInput,
    extras: &ExhibitExtras,
) -> Result<Cow<'a, TranscriptInput>> {
    let Some(packet) = &extras.packet else {
        return Ok(Cow::Borrowed(input));
    };
    let known: HashSet<&str> = input.messages.iter().map(|m| m.guid.as_str()).collect();
    let mut wanted: HashSet<&str> = HashSet::new();
    for pm in &packet.messages {
        if !known.contains(pm.guid.as_str()) {
            return Err(ExportError::InvalidRequest(format!(
                "the packet names message {}, which is not in the transcript input",
                pm.guid
            )));
        }
        if !wanted.insert(pm.guid.as_str()) {
            return Err(ExportError::InvalidRequest(format!(
                "the packet names message {} more than once",
                pm.guid
            )));
        }
    }

    let messages: Vec<_> = input
        .messages
        .iter()
        .filter(|m| wanted.contains(m.guid.as_str()))
        .cloned()
        .collect();
    let attachment_guids: HashSet<&str> = messages
        .iter()
        .flat_map(|m| m.attachment_guids.iter().map(String::as_str))
        .collect();
    let attachments = input
        .attachments
        .iter()
        .filter(|a| {
            attachment_guids.contains(a.guid.as_str()) || wanted.contains(a.message_guid.as_str())
        })
        .cloned()
        .collect();
    let chat_guids: BTreeSet<&str> = messages
        .iter()
        .filter_map(|m| m.chat_guid.as_deref())
        .collect();
    let chats = input
        .chats
        .iter()
        .filter(|c| chat_guids.contains(c.guid.as_str()))
        .cloned()
        .collect();
    Ok(Cow::Owned(TranscriptInput {
        records: input.records.clone(),
        handles: input.handles.clone(),
        chats,
        messages,
        attachments,
        owner_label: input.owner_label.clone(),
        owner_handle: input.owner_handle.clone(),
        attachment_problems: input.attachment_problems.clone(),
        transcripts: input.transcripts.clone(),
    }))
}

/// Packet facts by message GUID.
pub(crate) fn packet_lookup(extras: &ExhibitExtras) -> HashMap<&str, &PacketMessage> {
    extras
        .packet
        .iter()
        .flat_map(|p| p.messages.iter())
        .map(|pm| (pm.guid.as_str(), pm))
        .collect()
}

/// Tags without blanks or repeats, in their given order.
pub(crate) fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    tags.iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty() && seen.insert(t.to_string()))
        .map(str::to_string)
        .collect()
}
