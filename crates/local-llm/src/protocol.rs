//! The JSON-lines protocol between the app and the worker process.
//!
//! App -> worker (stdin), one JSON object per line:
//! - `{"op":"generate","system":"..","user":"..","max_tokens":512,"temperature":0.2,"n_ctx":8192,
//!   "keep_prefix":false}`
//! - `{"op":"cancel"}`
//!
//! Worker -> app (stdout), one JSON object per line:
//! - `{"ready":true,"ms":..}` once the model is loaded
//! - `{"token":".."}` streamed text pieces
//! - `{"done":true,"tokens":n,"ms":..,"prompt_tokens":n,"prompt_ms":..,"cancelled":false,
//!   "cached_tokens":n}`
//! - `{"error":"..","code":".."}` (after a load failure the worker exits)

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// A request line sent to the worker.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WorkerRequest {
    Generate(GenerateRequest),
    Cancel,
}

/// One generation. The prompt text holds decrypted case text: it is wiped from memory on drop.
#[derive(Debug, Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct GenerateRequest {
    pub system: String,
    pub user: String,
    pub max_tokens: u32,
    pub temperature: f32,
    #[serde(default = "default_n_ctx")]
    pub n_ctx: u32,
    /// Keep the worker's cached prompt tokens up to the first token that differs from the
    /// previous prompt and read only the rest (docs/OVERNIGHT.md section 2.7). Calls of one
    /// overnight stage share their instructions, which then are read once. `false` (the
    /// default, used by Ask) reads the whole prompt in a fresh context, as before.
    #[serde(default)]
    pub keep_prefix: bool,
}

fn default_n_ctx() -> u32 {
    8192
}

/// A reply line from the worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WorkerReply {
    Token {
        token: String,
    },
    Done {
        done: bool,
        tokens: u32,
        ms: u64,
        #[serde(default)]
        prompt_tokens: u32,
        #[serde(default)]
        prompt_ms: u64,
        #[serde(default)]
        cancelled: bool,
        /// Prompt tokens taken from the cache instead of read (only with `keep_prefix`).
        #[serde(default)]
        cached_tokens: u32,
    },
    Error {
        error: String,
        #[serde(default)]
        code: String,
    },
    Ready {
        ready: bool,
        #[serde(default)]
        ms: u64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_lines_round_trip() {
        let line = r#"{"op":"generate","system":"s","user":"u","max_tokens":20,"temperature":0.2}"#;
        match serde_json::from_str::<WorkerRequest>(line) {
            Ok(WorkerRequest::Generate(g)) => {
                assert_eq!(g.user, "u");
                assert_eq!(g.n_ctx, 8192);
                assert!(!g.keep_prefix);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(
            serde_json::from_str::<WorkerRequest>(r#"{"op":"cancel"}"#),
            Ok(WorkerRequest::Cancel)
        ));
    }

    #[test]
    fn reply_lines_parse() {
        let p = |s: &str| serde_json::from_str::<WorkerReply>(s).ok();
        assert_eq!(
            p(r#"{"token":"hi"}"#),
            Some(WorkerReply::Token { token: "hi".into() })
        );
        assert!(matches!(
            p(r#"{"done":true,"tokens":3,"ms":10}"#),
            Some(WorkerReply::Done {
                tokens: 3,
                cached_tokens: 0,
                ..
            })
        ));
        assert!(matches!(
            p(r#"{"done":true,"tokens":3,"ms":10,"cached_tokens":900}"#),
            Some(WorkerReply::Done {
                cached_tokens: 900,
                ..
            })
        ));
        assert!(matches!(
            p(r#"{"error":"x"}"#),
            Some(WorkerReply::Error { .. })
        ));
        assert!(matches!(
            p(r#"{"ready":true}"#),
            Some(WorkerReply::Ready { .. })
        ));
    }
}
