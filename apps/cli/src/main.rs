//! `evault`: the command-line iOS Evidence Vault.
//!
//! Turns an iPhone backup (plain or encrypted) or a Mac `chat.db` into an encrypted case
//! vault, and the vault into Bates-numbered PDF exhibits with a SHA-256 chain of custody.
//! Everything runs on this computer; nothing is sent anywhere.

mod export;
mod output;
mod secrets;
mod source;
mod timeutil;
mod vaultcmd;
mod workdir;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};

/// Name written into every extraction record and exhibit certificate.
pub const TOOL_NAME: &str = "iOS Evidence Vault (evault CLI)";
/// Version written into every extraction record and exhibit certificate.
pub const TOOL_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Printed once per run of `import` and `export`.
pub const NOT_LEGAL_ADVICE: &str = "Reminder: evault organizes your own records. It is not legal \
     advice. Talk to a licensed family-law attorney before you rely on or file anything.";

#[derive(Parser, Debug)]
#[command(
    name = "evault",
    version,
    about = "Turn your own iPhone messages into court-ready, Bates-numbered PDF exhibits",
    long_about = "Turn your own iPhone backup or Mac Messages database into an encrypted case \
                  vault, then into Bates-numbered PDF exhibits with a SHA-256 chain of custody.\n\n\
                  Everything stays on this computer. Sources are only ever read, never changed.\n\n\
                  Secrets: the vault passphrase comes from EVAULT_PASSPHRASE or a hidden prompt; \
                  an encrypted backup's password from EVAULT_BACKUP_PASSWORD or a hidden prompt.\n\n\
                  This tool is not legal advice."
)]
struct Cli {
    /// Time zone for dates you type and times shown, e.g. America/Los_Angeles
    /// (default: this computer's zone).
    #[arg(long, global = true, value_name = "ZONE")]
    tz: Option<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// List the iPhone backups on this computer.
    Backups {
        /// Folder that holds the backups (default: the Finder / iTunes backup folder).
        #[arg(long, value_name = "PATH")]
        root: Option<PathBuf>,
    },
    /// Create or inspect a case vault.
    #[command(subcommand)]
    Vault(VaultCommand),
    /// List the conversations in a backup or Messages database, most messages first.
    Threads {
        #[command(flatten)]
        source: SourceArgs,
        #[command(flatten)]
        extra: SourceExtras,
    },
    /// Copy chosen conversations from a backup or Messages database into a case vault.
    Import {
        /// The case vault folder.
        #[arg(long, value_name = "DIR")]
        vault: PathBuf,
        #[command(flatten)]
        source: SourceArgs,
        #[command(flatten)]
        extra: SourceExtras,
        /// A person to import: phone number (any format) or email. Every chat they are in is
        /// included. Repeat for several people.
        #[arg(long = "contact", value_name = "HANDLE")]
        contacts: Vec<String>,
        /// A chat GUID to import, as `evault threads` shows it. Repeatable.
        #[arg(long = "chat", value_name = "GUID")]
        chats: Vec<String>,
        /// First day or moment to include, e.g. 2024-03-01 or 2024-03-01T09:00.
        #[arg(long, value_name = "DATE")]
        since: Option<String>,
        /// Last day to include (a bare date includes that whole day), or an exact moment
        /// (not included).
        #[arg(long, value_name = "DATE")]
        until: Option<String>,
    },
    /// Search the messages in a case vault.
    Search {
        /// The case vault folder.
        #[arg(long, value_name = "DIR")]
        vault: PathBuf,
        /// Words to find. "Quoted phrases", AND / OR / NOT between words, and word* prefixes work.
        query: String,
        #[command(flatten)]
        filter: FilterArgs,
        /// Show at most this many messages.
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Write a Bates-numbered PDF exhibit, chain-of-custody.json, messages.csv and SHA256SUMS.
    Export {
        /// The case vault folder.
        #[arg(long, value_name = "DIR")]
        vault: PathBuf,
        #[command(flatten)]
        filter: FilterArgs,
        /// Exhibit label, e.g. A. Used in the Bates numbers (EX-A-0001) and the file name.
        #[arg(long, value_name = "LABEL")]
        exhibit: String,
        /// Bates number of the first page.
        #[arg(long, default_value_t = 1, value_name = "N")]
        bates_start: u64,
        /// Bates prefix (default: EX-<exhibit>-).
        #[arg(long, value_name = "PREFIX")]
        bates_prefix: Option<String>,
        /// Title under the certificate heading (default: "Messages with <names>").
        #[arg(long)]
        title: Option<String>,
        /// A short note for the cover page, e.g. why this date range was chosen.
        #[arg(long, value_name = "TEXT")]
        note: Option<String>,
        /// Add an appendix with every image at full page width.
        #[arg(long)]
        appendix: bool,
        /// A font file (TTF/OTF) for characters the built-in fonts lack, such as emoji or
        /// Chinese, Japanese and Korean text. Repeatable. Its SHA-256 goes into the custody
        /// record. Without one, such characters are listed under their message instead.
        #[arg(long = "font", value_name = "FILE")]
        fonts: Vec<PathBuf>,
        /// Output folder (created if needed; existing exhibit files are never overwritten).
        #[arg(long, value_name = "DIR")]
        out: PathBuf,
    },
    /// Re-hash every stored file and walk the audit chain. Exits non-zero on any problem.
    Verify {
        /// The case vault folder.
        #[arg(long, value_name = "DIR")]
        vault: PathBuf,
    },
    /// Tag a message (tags live beside the messages and never change them).
    Tag {
        /// The case vault folder.
        #[arg(long, value_name = "DIR")]
        vault: PathBuf,
        /// The message GUID, as `evault search` shows it.
        message_guid: String,
        /// The tag, e.g. "Missed Exchange" (built-in tags are listed by `evault vault tags`).
        tag: String,
        /// Remove the tag instead of adding it.
        #[arg(long)]
        remove: bool,
    },
}

#[derive(Subcommand, Debug)]
enum VaultCommand {
    /// Create a new, empty case vault in DIR (DIR must not exist or must be empty).
    Create {
        /// Folder for the new vault.
        dir: PathBuf,
        /// Case name printed on every exhibit page, e.g. "In re Marriage of Example".
        #[arg(long = "case", value_name = "NAME")]
        case_name: String,
        /// Testing only: cheap key derivation that makes the passphrase easy to guess.
        #[arg(long, hide = true)]
        insecure_fast_kdf_for_tests: bool,
    },
    /// Show a vault's case details and import history.
    Info {
        /// The case vault folder.
        dir: PathBuf,
    },
    /// List the tags in a vault: built-in family-law tags first, then your own.
    Tags {
        /// The case vault folder.
        dir: PathBuf,
    },
}

/// Where messages are read from: exactly one of these.
#[derive(Args, Debug)]
#[group(required = true, multiple = false)]
pub struct SourceArgs {
    /// An iPhone backup folder (from `evault backups`).
    #[arg(long, value_name = "PATH")]
    pub backup: Option<PathBuf>,
    /// A Messages database: a Mac's ~/Library/Messages/chat.db or a loose sms.db.
    #[arg(long, value_name = "PATH")]
    pub chat_db: Option<PathBuf>,
}

/// Options that only matter for some sources.
#[derive(Args, Debug)]
pub struct SourceExtras {
    /// With --chat-db: a contacts database (iOS AddressBook.sqlitedb or Mac
    /// AddressBook-v22.abcddb) to show names.
    #[arg(long, value_name = "PATH")]
    pub address_book: Option<PathBuf>,
    /// With --chat-db: the folder holding the Attachments folder (default: the database's
    /// own folder, which is right for ~/Library/Messages).
    #[arg(long, value_name = "DIR")]
    pub attachments: Option<PathBuf>,
    /// Parent folder for the temporary working folder (default: the system temp folder).
    /// The working folder is deleted when the command ends, also on errors and Ctrl-C.
    #[arg(long, value_name = "DIR")]
    pub work_dir: Option<PathBuf>,
}

/// Which messages in a vault a command looks at.
#[derive(Args, Debug)]
pub struct FilterArgs {
    /// Only conversations with this person: phone number (any format), email or contact
    /// name. Repeatable.
    #[arg(long = "contact", value_name = "HANDLE")]
    pub contacts: Vec<String>,
    /// Only this chat GUID. Repeatable.
    #[arg(long = "chat", value_name = "GUID")]
    pub chats: Vec<String>,
    /// First day or moment to include, e.g. 2024-03-01.
    #[arg(long, value_name = "DATE")]
    pub since: Option<String>,
    /// Last day to include (a bare date includes that whole day), or an exact moment
    /// (not included).
    #[arg(long, value_name = "DATE")]
    pub until: Option<String>,
}

fn main() -> ExitCode {
    workdir::install_interrupt_cleanup();
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("evault: error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let tz = timeutil::zone(cli.tz.as_deref())?;
    match cli.command {
        Command::Backups { root } => source::backups(root.as_deref(), tz),
        Command::Vault(VaultCommand::Create {
            dir,
            case_name,
            insecure_fast_kdf_for_tests,
        }) => vaultcmd::create(&dir, &case_name, insecure_fast_kdf_for_tests),
        Command::Vault(VaultCommand::Info { dir }) => vaultcmd::info(&dir, tz),
        Command::Vault(VaultCommand::Tags { dir }) => vaultcmd::tags(&dir),
        Command::Threads { source, extra } => source::threads(&source, &extra, tz),
        Command::Import {
            vault,
            source,
            extra,
            contacts,
            chats,
            since,
            until,
        } => {
            let range = timeutil::Range::parse(since.as_deref(), until.as_deref(), tz)?;
            source::import(&source::ImportPlan {
                vault: &vault,
                source: &source,
                extra: &extra,
                contacts: &contacts,
                chats: &chats,
                range,
                tz,
            })
        }
        Command::Search {
            vault,
            query,
            filter,
            limit,
        } => vaultcmd::search(&vault, &query, &filter, limit, tz),
        Command::Export {
            vault,
            filter,
            exhibit,
            bates_start,
            bates_prefix,
            title,
            note,
            appendix,
            fonts,
            out,
        } => export::export(&export::ExportPlan {
            vault: &vault,
            filter: &filter,
            exhibit: &exhibit,
            bates_start,
            bates_prefix: bates_prefix.as_deref(),
            title: title.as_deref(),
            note: note.as_deref(),
            appendix,
            fonts: &fonts,
            out: &out,
            tz,
        }),
        Command::Verify { vault } => vaultcmd::verify(&vault),
        Command::Tag {
            vault,
            message_guid,
            tag,
            remove,
        } => vaultcmd::tag(&vault, &message_guid, &tag, remove),
    }
}
